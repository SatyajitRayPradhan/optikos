use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use optikos_core::action::{
    Action, ActionOptions, ActionOutcome, ExecutionStatus, MouseButton, ResolvedTargetInfo,
    ScrollAmount, ScrollDirection, SettlePolicy,
};
use optikos_core::capabilities::Capabilities;
use optikos_core::driver::{PermissionReport, PlatformDriver};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{EventFilter, EventStream, DEFAULT_EVENT_CHANNEL_CAPACITY};
use optikos_core::geometry::Point;
use optikos_core::hash::assign_tree_hashes;
use optikos_core::node::{ToggleState, UiNode, WindowContext};
use optikos_core::prune::prune_and_number_roots;
use optikos_core::query::{NodeTarget, SelectorQuery};
use optikos_core::role::Role;
use optikos_core::security::{
    append_audit_record, is_destructive_label, sanitize_and_redact_tree, AccessControlPolicy,
    ConfirmationDecision, ConfirmationHook, ExecutionGuard, ExecutionGuardPolicy,
};
use optikos_core::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationVirtualizedItemPattern,
    UIA_CONTROLTYPE_ID, UIA_VirtualizedItemPatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetWindowThreadProcessId, IsWindow, WindowFromPoint, GA_ROOT,
};

use crate::dpi::{ensure_per_monitor_v2_dpi, enumerate_displays};
use crate::events::{
    now_epoch_ms, register_uia_event_handlers, MutationClock, SubscriberHub, UiaEventRegistration,
};
use crate::input::{
    enter_text, send_key_chord, send_key_edge, send_key_press, send_mouse_click, send_mouse_drag,
    send_mouse_move, send_mouse_wheel, uia_invoke, uia_scroll_container, uia_scroll_into_view,
    uia_select, uia_set_expanded, uia_set_range_value, uia_toggle,
};
use crate::mta_worker::MtaWorker;
use crate::tree::{extract_window_tree, WinHandleCache};
use crate::uia_map::{extract_cached_patterns, map_control_type_to_role};
use crate::window::{
    activate_window, check_uipi_access, read_window_title, resolve_windows,
    set_window_visual_state, WindowVisualOp,
};

struct DriverState {
    latest_snapshot: Option<UiSnapshot>,
    handle_cache: WinHandleCache,
    guard: ExecutionGuard,
    access_policy: AccessControlPolicy,
    guard_policy: ExecutionGuardPolicy,
    confirmation_hook: Option<Arc<dyn ConfirmationHook>>,
}

/// Native Windows UI Automation + Win32 `PlatformDriver` implementation (SPEC §10.1).
pub struct WindowsDriver {
    uia: IUIAutomation,
    _mta_worker: MtaWorker,
    next_snapshot_id: AtomicU64,
    mutation_clock: Arc<MutationClock>,
    subscriber_hub: Arc<SubscriberHub>,
    _event_registration: Option<UiaEventRegistration>,
    state: Mutex<DriverState>,
}

// `CUIAutomation` initialized in MTA mode is free-threaded across threads.
unsafe impl Send for WindowsDriver {}
unsafe impl Sync for WindowsDriver {}

impl WindowsDriver {
    /// Initializes COM (MTA), creates the `CUIAutomation` singleton, spawns the
    /// dedicated MTA worker thread, and registers global UIA event listeners for
    /// `SettlePolicy::UntilTreeQuiet` and `subscribe_events`.
    pub fn new() -> OptikosResult<Self> {
        ensure_per_monitor_v2_dpi();

        let mta_worker = MtaWorker::spawn()?;

        unsafe {
            // S_FALSE (0x00000001) or RPC_E_CHANGED_MODE (0x80010106) are acceptable if the
            // caller already initialized COM on this thread.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let uia: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.map_err(
                |e| OptikosError::Driver(format!("CoCreateInstance(CUIAutomation) failed: {e}")),
            )?;

        let mutation_clock = Arc::new(MutationClock::new());
        let subscriber_hub = Arc::new(SubscriberHub::new());
        let event_registration = register_uia_event_handlers(
            &uia,
            Arc::clone(&mutation_clock),
            Arc::clone(&subscriber_hub),
        )
            .ok();

        let guard_policy = ExecutionGuardPolicy::default();
        let state = DriverState {
            latest_snapshot: None,
            handle_cache: WinHandleCache::default(),
            guard: ExecutionGuard::new(guard_policy.clone()),
            access_policy: AccessControlPolicy::default(),
            guard_policy,
            confirmation_hook: None,
        };

        Ok(Self {
            uia,
            _mta_worker: mta_worker,
            next_snapshot_id: AtomicU64::new(1),
            mutation_clock,
            subscriber_hub,
            _event_registration: event_registration,
            state: Mutex::new(state),
        })
    }

    /// Updates the active `AccessControlPolicy` (allowlist/denylist/read-only rules).
    pub fn set_access_policy(&self, policy: AccessControlPolicy) -> OptikosResult<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
        guard.access_policy = policy;
        Ok(())
    }

    /// Updates the runtime `ExecutionGuardPolicy` (rate-limit, loop-breaker, audit log).
    pub fn set_guard_policy(&self, policy: ExecutionGuardPolicy) -> OptikosResult<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
        guard.guard = ExecutionGuard::new(policy.clone());
        guard.guard_policy = policy;
        Ok(())
    }

    /// Registers a `ConfirmationHook` callback for gating destructive actions.
    pub fn set_confirmation_hook(
        &self,
        hook: Option<Arc<dyn ConfirmationHook>>,
    ) -> OptikosResult<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
        guard.confirmation_hook = hook;
        Ok(())
    }

    /// Triggers the emergency kill-switch to abort any in-flight or subsequent action.
    pub fn trigger_abort(&self) {
        if let Ok(guard) = self.state.lock() {
            guard.guard.trigger_abort();
        }
    }

    fn resolve_action_target(
        &self,
        target: &NodeTarget,
        options: &ActionOptions,
    ) -> OptikosResult<(UiNode, Option<IUIAutomationElement>, String)> {
        match target {
            NodeTarget::RefId(ref_id) => {
                let state = self
                    .state
                    .lock()
                    .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
                let snap =
                    state
                        .latest_snapshot
                        .as_ref()
                        .ok_or_else(|| OptikosError::ElementNotFound {
                            target: format!("@{ref_id} (no snapshot captured yet)"),
                        })?;

                if let Some(expected) = options.expected_snapshot_id {
                    if expected != snap.snapshot_id {
                        return Err(OptikosError::StaleRef {
                            snapshot_id: expected,
                            ref_id: *ref_id,
                            current_snapshot_id: snap.snapshot_id,
                        });
                    }
                }

                let node = snap
                    .find_by_ref(*ref_id)
                    .cloned()
                    .ok_or_else(|| OptikosError::ElementNotFound {
                        target: format!("@{ref_id}"),
                    })?;
                let elem = state.handle_cache.get_by_ref(snap.snapshot_id, *ref_id);
                let proc_name = window_process_for_node(snap, &node);
                Ok((node, elem, proc_name))
            }

            NodeTarget::StableHash(hash) => {
                {
                    let state = self
                        .state
                        .lock()
                        .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
                    if let Some(snap) = state.latest_snapshot.as_ref() {
                        if let Some(node) = snap.find_by_hash(*hash).cloned() {
                            let elem = state.handle_cache.get_by_hash(*hash);
                            let proc_name = window_process_for_node(snap, &node);
                            return Ok((node, elem, proc_name));
                        }
                    }
                }

                let fresh = self
                    .capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())?;
                let node = fresh
                    .find_by_hash(*hash)
                    .cloned()
                    .ok_or_else(|| OptikosError::ElementNotFound {
                        target: format!("#{hash:016x}"),
                    })?;
                let elem = self
                    .state
                    .lock()
                    .ok()
                    .and_then(|s| s.handle_cache.get_by_hash(*hash));
                let proc_name = window_process_for_node(&fresh, &node);
                Ok((node, elem, proc_name))
            }

            NodeTarget::Query(query) => {
                let snap = self
                    .capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())?;
                let matches = query.evaluate(&snap);
                if matches.is_empty() {
                    if options.scroll_to_find {
                        let max_pages = options.max_scroll_pages.max(1);
                        for _ in 0..max_pages {
                            let _ = send_mouse_wheel(
                                None,
                                ScrollDirection::Down,
                                ScrollAmount::Page,
                            );
                            thread::sleep(Duration::from_millis(60));
                            let next_snap = self.capture_snapshot(
                                &CaptureScope::ActiveWindow,
                                &SnapshotOptions::default(),
                            )?;
                            let found = query.evaluate(&next_snap);
                            if !found.is_empty() {
                                let node = found[0].clone();
                                let elem = self.state.lock().ok().and_then(|s| {
                                    s.handle_cache
                                        .get_by_ref(next_snap.snapshot_id, node.ref_id)
                                });
                                let proc_name = window_process_for_node(&next_snap, &node);
                                return Ok((node, elem, proc_name));
                            }
                        }
                    }

                    return Err(OptikosError::ElementNotFound {
                        target: query.raw.clone(),
                    });
                }
                if matches.len() > 1 && !options.allow_first_match {
                    return Err(OptikosError::AmbiguousTarget {
                        query: query.raw.clone(),
                        match_count: matches.len(),
                        matched_refs: matches.iter().map(|n| n.ref_id).collect(),
                    });
                }
                let node = matches[0].clone();
                let elem = self
                    .state
                    .lock()
                    .ok()
                    .and_then(|s| s.handle_cache.get_by_ref(snap.snapshot_id, node.ref_id));
                let proc_name = window_process_for_node(&snap, &node);
                Ok((node, elem, proc_name))
            }

            _ => Err(OptikosError::InvalidArgument(
                "unsupported NodeTarget variant".into(),
            )),
        }
    }

    fn apply_settle_policy(&self, settle: &SettlePolicy) -> OptikosResult<()> {
        match settle {
            SettlePolicy::None => Ok(()),
            SettlePolicy::FixedDelay(ms) => {
                thread::sleep(Duration::from_millis((*ms).clamp(10, 2_000)));
                Ok(())
            }
            SettlePolicy::UntilTreeQuiet {
                quiet_window_ms,
                max_wait_ms,
            } => {
                self.mutation_clock
                    .wait_until_quiet(*quiet_window_ms, *max_wait_ms);
                Ok(())
            }
            SettlePolicy::VerifyCondition {
                condition,
                timeout_ms,
            } => {
                let timeout = Duration::from_millis((*timeout_ms).clamp(50, 10_000));
                let start = Instant::now();
                let opts = SnapshotOptions {
                    timeout_ms: (*timeout_ms).min(1_500),
                    ..SnapshotOptions::default()
                };
                while start.elapsed() < timeout {
                    if let Ok(snap) = self.capture_snapshot(&CaptureScope::ActiveWindow, &opts) {
                        if !condition.evaluate(&snap).is_empty() {
                            return Ok(());
                        }
                    }
                    thread::sleep(Duration::from_millis(40));
                }
                Err(OptikosError::PostConditionTimeout {
                    condition: condition.raw.clone(),
                    timeout_ms: *timeout_ms,
                })
            }
            _ => Ok(()),
        }
    }
}

impl PlatformDriver for WindowsDriver {
    fn platform_name(&self) -> &'static str {
        "windows"
    }

    fn check_permissions(&self) -> OptikosResult<PermissionReport> {
        let displays = enumerate_displays();
        let root_ok = unsafe { self.uia.GetRootElement() }.is_ok();
        let mut diagnostics = Vec::new();
        if !root_ok {
            diagnostics.push(
                "IUIAutomation::GetRootElement failed; verify desktop session and COM MTA state."
                    .into(),
            );
        }

        Ok(PermissionReport {
            platform: "windows",
            accessibility_granted: root_ok,
            input_injection_available: true,
            diagnostics,
            displays,
        })
    }

    fn capture_snapshot(
        &self,
        scope: &CaptureScope,
        options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot> {
        let start = Instant::now();
        let opts = options.clone().clamped();
        let snapshot_id = self.next_snapshot_id.fetch_add(1, Ordering::SeqCst);

        let access_policy = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?
            .access_policy
            .clone();

        let resolved_windows = resolve_windows(scope, opts.include_hidden_windows)?;
        let displays = enumerate_displays();

        let mut windows_meta: Vec<WindowContext> = Vec::with_capacity(resolved_windows.len());
        let mut raw_roots: Vec<(WindowContext, UiNode)> = Vec::new();
        let mut temp_element_map: HashMap<usize, IUIAutomationElement> = HashMap::new();
        let mut stats = CaptureStats::default();

        for mut win in resolved_windows {
            let blocked_by_policy = !access_policy.can_perceive(&win.context.process_name);
            let blocked_by_uipi = check_uipi_access(win.hwnd, win.context.pid).is_err();

            if blocked_by_policy || blocked_by_uipi {
                win.context.access_blocked = true;
                windows_meta.push(win.context);
                continue;
            }

            windows_meta.push(win.context.clone());

            if let Ok(Some(raw_tree)) =
                extract_window_tree(&self.uia, win.hwnd, &opts, &mut stats)
            {
                let mut offset_map = HashMap::new();
                let mut root_node = raw_tree.into_ui_node(&mut offset_map);

                let base_offset = temp_element_map.len() as u32 + 1;
                remap_temp_ids(&mut root_node, base_offset, &offset_map, &mut temp_element_map);

                raw_roots.push((win.context, root_node));
            }
        }

        let mut final_roots: Vec<UiNode> = Vec::new();
        let mut used_hashes: HashSet<u64> = HashSet::new();

        for (win_ctx, root_node) in raw_roots {
            let mut single = vec![root_node];
            prune_and_number_roots(&mut single, &opts, &mut stats);
            sanitize_and_redact_tree(&mut single, &access_policy);
            assign_tree_hashes(&mut single, &win_ctx.process_name, &mut used_hashes);
            final_roots.extend(single);
        }

        let mut global_ref: u32 = 1;
        let mut handle_bindings: Vec<(u32, u64, IUIAutomationElement)> = Vec::new();
        for root in &mut final_roots {
            bind_final_refs_and_handles(
                root,
                &mut global_ref,
                &temp_element_map,
                &mut handle_bindings,
            );
        }

        stats.total_nodes_emitted = usize::try_from(global_ref.saturating_sub(1)).unwrap_or(0);
        stats.capture_duration_ms =
            u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);

        let mut snapshot = UiSnapshot::new(snapshot_id, now_epoch_ms(), "windows", scope.clone());
        snapshot.displays = displays;
        snapshot.windows = windows_meta;
        snapshot.roots = final_roots;
        snapshot.stats = stats;

        if let Ok(mut state) = self.state.lock() {
            state
                .handle_cache
                .insert_snapshot_handles(snapshot_id, handle_bindings);
            state.latest_snapshot = Some(snapshot.clone());
        }

        Ok(snapshot)
    }

    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>> {
        let snapshot = self.capture_snapshot(scope, options)?;
        Ok(query.evaluate(&snapshot).into_iter().cloned().collect())
    }

    fn execute_action(
        &self,
        action: &Action,
        options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome> {
        let start = Instant::now();

        match action {
            Action::ActivateWindow { window_id } => {
                let hwnd = HWND(*window_id as usize as *mut std::ffi::c_void);
                activate_window(hwnd)?;
                self.apply_settle_policy(&options.settle)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedSemantic,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::MinimizeWindow { window_id } => {
                let hwnd = HWND(*window_id as usize as *mut std::ffi::c_void);
                set_window_visual_state(hwnd, WindowVisualOp::Minimize)?;
                self.apply_settle_policy(&options.settle)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedSemantic,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::MaximizeWindow { window_id } => {
                let hwnd = HWND(*window_id as usize as *mut std::ffi::c_void);
                set_window_visual_state(hwnd, WindowVisualOp::Maximize)?;
                self.apply_settle_policy(&options.settle)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedSemantic,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::RestoreWindow { window_id } => {
                let hwnd = HWND(*window_id as usize as *mut std::ffi::c_void);
                set_window_visual_state(hwnd, WindowVisualOp::Restore)?;
                self.apply_settle_policy(&options.settle)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedSemantic,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::CloseWindow { window_id } => {
                let hwnd = HWND(*window_id as usize as *mut std::ffi::c_void);
                set_window_visual_state(hwnd, WindowVisualOp::Close)?;
                self.apply_settle_policy(&options.settle)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedSemantic,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::MouseMove { point } => {
                send_mouse_move(*point)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedHardwareFallback,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::MouseClickAt {
                point,
                button,
                click_count,
            } => {
                send_mouse_click(*point, *button, *click_count, options.restore_cursor)?;
                self.apply_settle_policy(&options.settle)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedHardwareFallback,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::KeyDown { key } => {
                send_key_edge(key.clone(), false)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedHardwareFallback,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            Action::KeyUp { key } => {
                send_key_edge(key.clone(), true)?;
                return Ok(ActionOutcome {
                    status: ExecutionStatus::ExecutedHardwareFallback,
                    resolved_target: None,
                    elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
                });
            }
            _ => {}
        }

        if let Some(target) = action.target() {
            let (node, elem_opt, proc_name) = self.resolve_action_target(target, options)?;

            {
                let mut state = self
                    .state
                    .lock()
                    .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
                state.access_policy.check_actuation(&proc_name)?;
                state
                    .guard
                    .check_and_record(action.verb_tag(), node.stable_hash)?;

                if state.guard_policy.require_confirmation_for_destructive {
                    let label = node.name.as_deref().unwrap_or("");
                    if is_destructive_label(label) {
                        if let Some(hook) = state.confirmation_hook.as_ref() {
                            match hook.confirm_destructive_action(
                                &proc_name,
                                node.role,
                                label,
                                action.verb_tag(),
                            ) {
                                ConfirmationDecision::Allow => {}
                                ConfirmationDecision::Deny => {
                                    return Err(OptikosError::ConfirmationDenied {
                                        reason: format!(
                                            "user denied {} on '{label}'",
                                            action.verb_tag()
                                        ),
                                    });
                                }
                                ConfirmationDecision::Timeout => {
                                    return Err(OptikosError::ConfirmationDenied {
                                        reason: "destructive action confirmation timed out".into(),
                                    });
                                }
                            }
                        }
                    }
                }
            }

            if node.capabilities.contains(Capabilities::DISABLED) {
                return Err(OptikosError::InvalidControlState {
                    ref_id: node.ref_id,
                    role: node.role.as_str().into(),
                    action: action.verb_tag().into(),
                    reason: "target control is disabled".into(),
                });
            }

            if options.auto_scroll_into_view
                && node.capabilities.contains(Capabilities::OFFSCREEN)
            {
                if let Some(el) = elem_opt.as_ref() {
                    let _ = uia_scroll_into_view(el);
                }
            }

            let status =
                self.dispatch_targeted_action(action, options, &node, elem_opt.as_ref())?;

            self.apply_settle_policy(&options.settle)?;

            let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);
            if let Ok(state) = self.state.lock() {
                if let Some(path) = state.guard_policy.audit_log_path.as_deref() {
                    let _ = append_audit_record(
                        path,
                        now_epoch_ms(),
                        &proc_name,
                        node.stable_hash,
                        node.role,
                        action.verb_tag(),
                        &format!("{status:?}"),
                        elapsed_ms,
                    );
                }
            }

            Ok(ActionOutcome {
                status,
                resolved_target: Some(ResolvedTargetInfo {
                    ref_id: node.ref_id,
                    stable_hash: node.stable_hash,
                }),
                elapsed_ms,
            })
        } else {
            match action {
                Action::KeyPress { key, .. } => {
                    send_key_press(key.clone(), Default::default())?;
                }
                Action::KeyCombo {
                    modifiers, key, ..
                } => {
                    send_key_chord(key.clone(), *modifiers)?;
                }
                Action::Scroll {
                    direction, amount, ..
                } => {
                    send_mouse_wheel(None, *direction, *amount)?;
                }
                _ => {
                    return Err(OptikosError::InvalidArgument(format!(
                        "action {} requires a target",
                        action.verb_tag()
                    )));
                }
            }

            self.apply_settle_policy(&options.settle)?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
            })
        }
    }

    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>> {
        let win_pt = POINT {
            x: point.x,
            y: point.y,
        };
        let hwnd = unsafe { WindowFromPoint(win_pt) };
        if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
            return Ok(None);
        }

        let root_hwnd = unsafe { GetAncestor(hwnd, GA_ROOT) };
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(root_hwnd, Some(&mut pid));
        }

        if check_uipi_access(root_hwnd, pid).is_err() {
            let mut node = UiNode::new(Role::Window, Capabilities::OCCLUDED);
            node.name = Some(read_window_title(root_hwnd));
            return Ok(Some(node));
        }

        let Ok(elem) = (unsafe { self.uia.ElementFromPoint(win_pt) }) else {
            return Ok(None);
        };

        let ct = unsafe { elem.CurrentControlType() }.unwrap_or(UIA_CONTROLTYPE_ID(0));
        let role = map_control_type_to_role(ct, false);
        let is_enabled = unsafe { elem.CurrentIsEnabled() }.is_ok_and(|b| b.as_bool());
        let is_offscreen = unsafe { elem.CurrentIsOffscreen() }.is_ok_and(|b| b.as_bool());
        let is_focusable = unsafe { elem.CurrentIsKeyboardFocusable() }.is_ok_and(|b| b.as_bool());
        let has_focus = unsafe { elem.CurrentHasKeyboardFocus() }.is_ok_and(|b| b.as_bool());
        let is_password = unsafe { elem.CurrentIsPassword() }.is_ok_and(|b| b.as_bool());

        let extracted = extract_cached_patterns(
            &elem,
            role,
            is_enabled,
            is_offscreen,
            is_focusable,
            has_focus,
            is_password,
        );

        let mut node = UiNode::new(role, extracted.capabilities);
        node.name = if is_password {
            None
        } else {
            unsafe { elem.CurrentName() }
                .ok()
                .and_then(|b| String::try_from(&b).ok())
        };
        node.value = extracted.value;
        node.enforce_password_redaction();
        Ok(Some(node))
    }

    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream> {
        let (publisher, stream) = EventStream::bounded(DEFAULT_EVENT_CHANNEL_CAPACITY, filter);
        self.subscriber_hub.add_subscriber(publisher);
        Ok(stream)
    }

    fn clear_cache(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.handle_cache.clear();
            state.latest_snapshot = None;
        }
    }

    fn resolve_target(&self, target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        match self.resolve_action_target(target, &ActionOptions::default()) {
            Ok((node, _, _)) => Ok(Some(node)),
            Err(OptikosError::ElementNotFound { .. }) => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl WindowsDriver {
    fn dispatch_targeted_action(
        &self,
        action: &Action,
        options: &ActionOptions,
        node: &UiNode,
        elem_opt: Option<&IUIAutomationElement>,
    ) -> OptikosResult<ExecutionStatus> {
        match action {
            Action::Click { .. } => {
                if !options.force_hardware {
                    if let Some(el) = elem_opt {
                        if uia_invoke(el).is_ok() {
                            return Ok(ExecutionStatus::ExecutedSemantic);
                        }
                    }
                }
                if options.semantic_only {
                    return Err(OptikosError::InvalidControlState {
                        ref_id: node.ref_id,
                        role: node.role.as_str().into(),
                        action: "Click".into(),
                        reason: "semantic InvokePattern unavailable and semantic_only=true".into(),
                    });
                }
                let pt = self.verify_clickable_center(node)?;
                send_mouse_click(pt, MouseButton::Left, 1, options.restore_cursor)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::DoubleClick { .. } => {
                let pt = self.verify_clickable_center(node)?;
                send_mouse_click(pt, MouseButton::Left, 2, options.restore_cursor)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::RightClick { .. } => {
                let pt = self.verify_clickable_center(node)?;
                send_mouse_click(pt, MouseButton::Right, 1, options.restore_cursor)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::Toggle { desired_state, .. } => {
                if let Some(desired) = desired_state {
                    let already = match desired {
                        ToggleState::On => node.capabilities.contains(Capabilities::CHECKED),
                        ToggleState::Off => {
                            !node.capabilities.contains(Capabilities::CHECKED)
                                && !node.capabilities.contains(Capabilities::INDETERMINATE)
                        }
                        ToggleState::Indeterminate => {
                            node.capabilities.contains(Capabilities::INDETERMINATE)
                        }
                    };
                    if already {
                        return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
                    }
                }
                if !options.force_hardware {
                    if let Some(el) = elem_opt {
                        if uia_toggle(el).is_ok() {
                            return Ok(ExecutionStatus::ExecutedSemantic);
                        }
                    }
                }
                if options.semantic_only {
                    return Err(OptikosError::Driver(
                        "TogglePattern unavailable in semantic_only mode".into(),
                    ));
                }
                let pt = self.verify_clickable_center(node)?;
                send_mouse_click(pt, MouseButton::Left, 1, options.restore_cursor)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::Select { .. } => {
                if node.capabilities.contains(Capabilities::SELECTED) {
                    return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
                }
                if let Some(el) = elem_opt {
                    if uia_select(el).is_ok() {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
                if options.semantic_only {
                    return Err(OptikosError::Driver(
                        "SelectionItemPattern unavailable in semantic_only mode".into(),
                    ));
                }
                let pt = self.verify_clickable_center(node)?;
                send_mouse_click(pt, MouseButton::Left, 1, options.restore_cursor)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::Expand { .. } => {
                if node.capabilities.contains(Capabilities::EXPANDED) {
                    return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
                }
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("Expand requires live UIA element handle".into())
                })?;
                uia_set_expanded(el, true)?;
                Ok(ExecutionStatus::ExecutedSemantic)
            }

            Action::Collapse { .. } => {
                if !node.capabilities.contains(Capabilities::EXPANDED) {
                    return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
                }
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("Collapse requires live UIA element handle".into())
                })?;
                uia_set_expanded(el, false)?;
                Ok(ExecutionStatus::ExecutedSemantic)
            }

            Action::ScrollIntoView { .. } => {
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("ScrollIntoView requires live UIA element handle".into())
                })?;
                uia_scroll_into_view(el)?;
                Ok(ExecutionStatus::ExecutedSemantic)
            }

            Action::RealizeItem { .. } => {
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("RealizeItem requires live UIA element handle".into())
                })?;
                uia_realize_item(el)?;
                Ok(ExecutionStatus::ExecutedSemantic)
            }

            Action::SetText {
                text,
                clear_first,
                entry_mode,
                ..
            } => {
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("SetText requires live UIA element handle".into())
                })?;
                let center = node.bounds.as_ref().map(|b| b.center());
                enter_text(
                    el,
                    node.capabilities,
                    text,
                    *clear_first,
                    *entry_mode,
                    options.key_delay_ms,
                    center,
                )
            }

            Action::AppendText {
                text, entry_mode, ..
            } => {
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("AppendText requires live UIA element handle".into())
                })?;
                let center = node.bounds.as_ref().map(|b| b.center());
                enter_text(
                    el,
                    node.capabilities,
                    text,
                    false,
                    *entry_mode,
                    options.key_delay_ms,
                    center,
                )
            }

            Action::ClearText { .. } => {
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("ClearText requires live UIA element handle".into())
                })?;
                let center = node.bounds.as_ref().map(|b| b.center());
                enter_text(
                    el,
                    node.capabilities,
                    "",
                    true,
                    Default::default(),
                    0,
                    center,
                )
            }

            Action::SetRangeValue { value, .. } => {
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("SetRangeValue requires live UIA element handle".into())
                })?;
                uia_set_range_value(el, *value)?;
                Ok(ExecutionStatus::ExecutedSemantic)
            }

            Action::Scroll {
                direction, amount, ..
            } => {
                if let Some(el) = elem_opt {
                    if uia_scroll_container(el, *direction, *amount)? {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
                let pt = node.bounds.as_ref().map(|b| b.center());
                send_mouse_wheel(pt, *direction, *amount)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::Focus { .. } => {
                if node.capabilities.contains(Capabilities::FOCUSED) {
                    return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
                }
                let el = elem_opt.ok_or_else(|| {
                    OptikosError::Driver("Focus requires live UIA element handle".into())
                })?;
                unsafe { el.SetFocus() }
                    .map_err(|e| OptikosError::Driver(format!("SetFocus failed: {e}")))?;
                Ok(ExecutionStatus::ExecutedSemantic)
            }

            Action::KeyPress { key, .. } => {
                if let Some(el) = elem_opt {
                    let _ = unsafe { el.SetFocus() };
                }
                send_key_press(key.clone(), Default::default())?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::KeyCombo {
                modifiers, key, ..
            } => {
                if let Some(el) = elem_opt {
                    let _ = unsafe { el.SetFocus() };
                }
                send_key_chord(key.clone(), *modifiers)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            Action::DragAndDrop { destination, .. } => {
                let start_pt = self.verify_clickable_center(node)?;
                let (dest_node, _, _) = self.resolve_action_target(destination, options)?;
                let end_pt = self.verify_clickable_center(&dest_node)?;
                send_mouse_drag(start_pt, end_pt, MouseButton::Left)?;
                Ok(ExecutionStatus::ExecutedHardwareFallback)
            }

            _ => Err(OptikosError::InvalidArgument(format!(
                "unhandled action variant: {}",
                action.verb_tag()
            ))),
        }
    }

    fn verify_clickable_center(&self, node: &UiNode) -> OptikosResult<Point> {
        let Some(bounds) = node.bounds.as_ref() else {
            return Err(OptikosError::TargetOffscreen {
                ref_id: node.ref_id,
            });
        };
        if bounds.is_empty() || node.capabilities.contains(Capabilities::OFFSCREEN) {
            return Err(OptikosError::TargetOffscreen {
                ref_id: node.ref_id,
            });
        }

        let center = bounds.center();
        let win_pt = POINT {
            x: center.x,
            y: center.y,
        };
        let top_hwnd = unsafe { WindowFromPoint(win_pt) };
        if !top_hwnd.is_invalid() {
            let top_root = unsafe { GetAncestor(top_hwnd, GA_ROOT) };
            let mut top_pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(top_root, Some(&mut top_pid));
            }
            if check_uipi_access(top_root, top_pid).is_err() {
                return Err(OptikosError::TargetOccluded {
                    ref_id: node.ref_id,
                    x: center.x,
                    y: center.y,
                });
            }
        }

        Ok(center)
    }
}

fn uia_realize_item(el: &IUIAutomationElement) -> OptikosResult<()> {
    let pat: IUIAutomationVirtualizedItemPattern =
        unsafe { el.GetCurrentPatternAs(UIA_VirtualizedItemPatternId) }
            .map_err(|e| OptikosError::Driver(format!("VirtualizedItemPattern unavailable: {e}")))?;
    unsafe { pat.Realize() }
        .map_err(|e| OptikosError::Driver(format!("VirtualizedItemPattern::Realize failed: {e}")))
}

fn window_process_for_node(snap: &UiSnapshot, node: &UiNode) -> String {
    snap.windows
        .iter()
        .find(|w| {
            node.bounds
                .as_ref()
                .is_some_and(|b| b.is_within(&w.bounds))
        })
        .or_else(|| snap.windows.first())
        .map(|w| w.process_name.clone())
        .unwrap_or_default()
}

fn remap_temp_ids(
    node: &mut UiNode,
    offset: u32,
    local_map: &HashMap<usize, IUIAutomationElement>,
    global_map: &mut HashMap<usize, IUIAutomationElement>,
) {
    let old_id = node.ref_id as usize;
    let new_id = node.ref_id.saturating_add(offset);
    node.ref_id = new_id;
    if let Some(el) = local_map.get(&old_id) {
        global_map.insert(new_id as usize, el.clone());
    }
    for child in &mut node.children {
        remap_temp_ids(child, offset, local_map, global_map);
    }
}

fn bind_final_refs_and_handles(
    node: &mut UiNode,
    next_ref: &mut u32,
    temp_map: &HashMap<usize, IUIAutomationElement>,
    bindings: &mut Vec<(u32, u64, IUIAutomationElement)>,
) {
    let temp_key = node.ref_id as usize;
    let final_ref = *next_ref;
    *next_ref = next_ref.saturating_add(1);
    node.ref_id = final_ref;

    if let Some(el) = temp_map.get(&temp_key) {
        bindings.push((final_ref, node.stable_hash, el.clone()));
    }

    for child in &mut node.children {
        bind_final_refs_and_handles(child, next_ref, temp_map, bindings);
    }
}