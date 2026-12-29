//! `optikos-linux` — Linux AT-SPI2 D-Bus accessibility perception and X11/Wayland
//! actuation backend implementing [`optikos_core::driver::PlatformDriver`].
//!
//! Combines AT-SPI2 tree traversal and semantic actions (`dbus_atspi`), display/session
//! topology detection (`display`), event streaming (`events`), X11/Wayland input synthesis
//! (`input`), XDG Desktop Portal diagnostics (`portal`), and canonical role mapping
//! (`role_map`).

pub mod dbus_atspi;
pub mod display;
pub mod events;
pub mod input;
pub mod portal;
pub mod role_map;

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use optikos_core::action::{
    Action, ActionOptions, ActionOutcome, ExecutionStatus, MouseButton, ResolvedTargetInfo,
    SettlePolicy, TextEntryMode,
};
use optikos_core::cache::HandleRegistry;
use optikos_core::capabilities::Capabilities;
use optikos_core::driver::{PermissionReport, PlatformDriver};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{EventFilter, EventStream};
use optikos_core::geometry::Point;
use optikos_core::hash::assign_tree_hashes;
use optikos_core::node::{ToggleState, UiNode};
use optikos_core::prune::prune_and_number_roots;
use optikos_core::query::{NodeTarget, SelectorQuery};
use optikos_core::security::{
    append_audit_record, is_destructive_label, sanitize_and_redact_tree, AccessControlPolicy,
    ConfirmationDecision, ConfirmationHook, ExecutionGuard, ExecutionGuardPolicy, ZeroizingSecret,
};
use optikos_core::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};

use dbus_atspi::{
    atspi_component_focus_or_scroll, atspi_do_action, atspi_hit_test, atspi_select_object,
    atspi_set_range_value, atspi_set_text, bind_hashes_to_handles, capture_atspi_trees,
    probe_and_enable_atspi, AtspiObjectRef,
};
use display::{query_displays, SessionKind};
use events::subscribe_atspi_events;
use input::{
    clipboard_paste_text, drag_and_drop, is_hardware_input_available, key_combo, key_transition,
    mouse_click_at, mouse_move, scroll_wheel, type_unicode_text, window_activate, window_close,
    window_maximize, window_minimize, window_restore,
};
use portal::probe_wayland_portals;

/// Internal mutable state held behind a [`Mutex`] inside [`LinuxDriver`].
struct LinuxDriverState {
    /// Monotonic counter assigned to each captured snapshot.
    next_snapshot_id: u64,
    /// Detected active display server session (`X11`, `Wayland`, or headless).
    session: SessionKind,
    /// Cache mapping ephemeral `@ref` IDs and `#stable_hash` values to captured metadata.
    registry: HandleRegistry,
    /// Live AT-SPI2 D-Bus object references indexed by node `stable_hash`.
    live_handles: HashMap<u64, AtspiObjectRef>,
    /// Active process-level access-control and redaction policy.
    policy: AccessControlPolicy,
    /// Stateful runtime rate-limiter, loop breaker, and emergency kill-switch guard.
    guard: ExecutionGuard,
    /// Configuration snapshot backing `guard`.
    guard_policy: ExecutionGuardPolicy,
    /// Optional host callback invoked prior to destructive actions.
    confirmation_hook: Option<Box<dyn ConfirmationHook>>,
}

/// Native Linux accessibility driver backed by AT-SPI2 D-Bus (`zbus`) and X11/Wayland
/// input synthesis (`x11rb` `XTEST` / EWMH / XDG portal diagnostics).
pub struct LinuxDriver {
    /// Synchronized driver state shared across perception and actuation calls.
    state: Mutex<LinuxDriverState>,
}

impl LinuxDriver {
    /// Initializes a new [`LinuxDriver`], detecting the active display server (`X11` vs.
    /// `Wayland`) and verifying AT-SPI2 accessibility bus availability on Linux.
    ///
    /// On Linux targets, calls `probe_and_enable_atspi()` and returns
    /// [`OptikosError::AccessibilityPermissionDenied`] with remediation guidance if the
    /// accessibility bus cannot be reached or enabled.
    ///
    /// # Returns
    /// - `Ok(LinuxDriver)` initialized with default access-control and execution-guard
    ///   policies.
    /// - `Err(OptikosError::AccessibilityPermissionDenied)` on Linux when AT-SPI2 is
    ///   unavailable.
    pub fn new() -> OptikosResult<Self> {
        let session = SessionKind::detect();

        #[cfg(target_os = "linux")]
        {
            if let Err(guidance) = probe_and_enable_atspi() {
                return Err(OptikosError::AccessibilityPermissionDenied { guidance });
            }
        }

        let guard_policy = ExecutionGuardPolicy::default();
        Ok(Self {
            state: Mutex::new(LinuxDriverState {
                next_snapshot_id: 1,
                session,
                registry: HandleRegistry::default(),
                live_handles: HashMap::new(),
                policy: AccessControlPolicy::default(),
                guard: ExecutionGuard::new(guard_policy.clone()),
                guard_policy,
                confirmation_hook: None,
            }),
        })
    }

    /// Overrides the [`AccessControlPolicy`] enforced during perception and actuation.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `policy`: New [`AccessControlPolicy`] to install.
    pub fn set_access_policy(&self, policy: AccessControlPolicy) {
        self.lock_state().policy = policy;
    }

    /// Overrides the [`ExecutionGuardPolicy`] governing rate limits, loop detection, corner
    /// abort, and audit logs, resetting the internal [`ExecutionGuard`] with the new policy.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `policy`: New [`ExecutionGuardPolicy`] to apply.
    pub fn set_guard_policy(&self, policy: ExecutionGuardPolicy) {
        let mut guard = self.lock_state();
        guard.guard = ExecutionGuard::new(policy.clone());
        guard.guard_policy = policy;
    }

    /// Registers or clears the optional [`ConfirmationHook`] used for destructive action
    /// gating.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `hook`: `Some(Box<dyn ConfirmationHook>)` to install, or `None` to clear.
    pub fn set_confirmation_hook(&self, hook: Option<Box<dyn ConfirmationHook>>) {
        self.lock_state().confirmation_hook = hook;
    }

    /// Acquires the internal `LinuxDriverState` mutex, recovering gracefully from a poisoned
    /// lock via `PoisonError::into_inner`.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    ///
    /// # Returns
    /// - A `MutexGuard` granting exclusive access to [`LinuxDriverState`].
    fn lock_state(&self) -> MutexGuard<'_, LinuxDriverState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Waits for UI stability after an actuation according to the requested [`SettlePolicy`].
    ///
    /// Supports:
    /// - `None`: Returns immediately.
    /// - `FixedDelay(ms)`: Sleeps for `ms` clamped to `1..=2_000`.
    /// - `UntilTreeQuiet`: Subscribes to AT-SPI2 window/structure/property events and loops
    ///   until no event arrives within `quiet_window_ms` (`10..=500`) or `max_wait_ms`
    ///   (`20..=5_000`) elapses. Falls back to sleeping `quiet_window_ms` if event
    ///   subscription fails.
    /// - `VerifyCondition`: Polls `ActiveWindow` snapshots every `25 ms` until `condition`
    ///   matches at least one node or `timeout_ms` (`50..=10_000`) expires.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `settle`: [`SettlePolicy`] controlling post-action wait behavior.
    ///
    /// # Returns
    /// - `Ok(())` once the settle condition is satisfied.
    /// - `Err(OptikosError::PostConditionTimeout)` if `VerifyCondition` expires before
    ///   matching.
    fn settle_after_action(&self, settle: &SettlePolicy) -> OptikosResult<()> {
        match settle {
            SettlePolicy::None => Ok(()),
            SettlePolicy::FixedDelay(ms) => {
                std::thread::sleep(Duration::from_millis((*ms).clamp(1, 2_000)));
                Ok(())
            }
            SettlePolicy::UntilTreeQuiet {
                quiet_window_ms,
                max_wait_ms,
            } => {
                let quiet = Duration::from_millis((*quiet_window_ms).clamp(10, 500));
                let max_wait = Duration::from_millis((*max_wait_ms).clamp(20, 5_000));
                let start = Instant::now();

                let Ok(stream) = subscribe_atspi_events(EventFilter {
                    include_focus: false,
                    include_window: true,
                    include_structure: true,
                    include_property: true,
                    include_live_region: false,
                    ..EventFilter::default()
                }) else {
                    std::thread::sleep(quiet);
                    return Ok(());
                };

                while start.elapsed() < max_wait {
                    if stream.recv_timeout(quiet).is_none() {
                        break;
                    }
                }
                Ok(())
            }
            SettlePolicy::VerifyCondition {
                condition,
                timeout_ms,
            } => {
                let deadline =
                    Instant::now() + Duration::from_millis((*timeout_ms).clamp(50, 10_000));
                let opts = SnapshotOptions::default();
                while Instant::now() < deadline {
                    if let Ok(snap) = self.capture_snapshot(&CaptureScope::ActiveWindow, &opts) {
                        if !condition.evaluate(&snap).is_empty() {
                            return Ok(());
                        }
                    }
                    std::thread::sleep(Duration::from_millis(25));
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

impl PlatformDriver for LinuxDriver {
    /// Returns the static platform identifier `"linux"`.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    ///
    /// # Returns
    /// - `"linux"`.
    fn platform_name(&self) -> &'static str {
        "linux"
    }

    /// Probes AT-SPI2 D-Bus connectivity, active display topology, and input-synthesis
    /// availability for the detected Linux session (`X11`, `Wayland`, or `Headless`).
    ///
    /// Always queries displays and attempts `probe_and_enable_atspi()`. Then checks
    /// `is_hardware_input_available(session)` and appends session-specific diagnostics:
    /// - **X11**: Reports whether the `XTEST` extension is active.
    /// - **Wayland**: Probes XDG Desktop Portals (`RemoteDesktop` and `InputCapture`) via
    ///   `probe_wayland_portals()`, updating `input_injection_available` to
    ///   `portal.remote_desktop_available` when either portal is present, or noting that global
    ///   coordinate injection is restricted by the compositor.
    /// - **Headless**: Notes that neither `DISPLAY` nor `WAYLAND_DISPLAY` is set.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    ///
    /// # Returns
    /// - `Ok(PermissionReport)` populated with `platform: "linux"`, permission flags,
    ///   display geometry, and human-readable diagnostic messages.
    fn check_permissions(&self) -> OptikosResult<PermissionReport> {
        let session = self.lock_state().session;
        let displays = query_displays(session);
        let mut diagnostics = Vec::new();

        let accessibility_granted = match probe_and_enable_atspi() {
            Ok(addr) => {
                diagnostics.push(format!("AT-SPI2 bus connected: {addr}"));
                true
            }
            Err(err) => {
                diagnostics.push(err);
                false
            }
        };

        let mut input_injection_available = is_hardware_input_available(session);
        match session {
            SessionKind::X11 => {
                if input_injection_available {
                    diagnostics.push("X11 XTEST input synthesis active".into());
                } else {
                    diagnostics.push("X11 session detected, but XTEST extension unavailable".into());
                }
            }
            SessionKind::Wayland => {
                let portal = probe_wayland_portals();
                if portal.remote_desktop_available || portal.input_capture_available {
                    input_injection_available = portal.remote_desktop_available;
                    diagnostics.push(format!(
                        "Wayland XDG portal detected (RemoteDesktop={}, v{}; InputCapture={}, v{})",
                        portal.remote_desktop_available,
                        portal.remote_desktop_version,
                        portal.input_capture_available,
                        portal.input_capture_version,
                    ));
                } else {
                    diagnostics.push(
                        "Wayland session detected: semantic AT-SPI2 actuation active; global XTest coordinate injection restricted by compositor".into(),
                    );
                }
                diagnostics.extend(portal.diagnostics);
            }
            SessionKind::Headless => {
                diagnostics.push("No DISPLAY or WAYLAND_DISPLAY environment variable set".into());
            }
        }

        Ok(PermissionReport {
            platform: "linux",
            accessibility_granted,
            input_injection_available,
            diagnostics,
            displays,
        })
    }

    /// Captures a sanitized, pruned, numbered, and deterministically hashed [`UiSnapshot`]
    /// from the Linux AT-SPI2 accessibility tree.
    ///
    /// Clamps `options` via [`SnapshotOptions::clamped`], optionally resolves a live
    /// `AtspiObjectRef` anchor when `scope` is [`CaptureScope::SubtreeRoot`], then executes
    /// the full perception pipeline:
    /// 1. Queries active display topology and calls `capture_atspi_trees`.
    /// 2. Runs [`sanitize_and_redact_tree`] to enforce byte ceilings, provenance tags, and
    ///    credential redaction.
    /// 3. Runs [`prune_and_number_roots`] to flatten noise wrappers and assign pre-order
    ///    `@ref` IDs (`1..=N`).
    /// 4. Assigns deterministic 64-bit `stable_hash` fingerprints via `assign_tree_hashes` and
    ///    binds them to live D-Bus handles via `bind_hashes_to_handles`.
    /// 5. Allocates the next monotonic `snapshot_id`, records elapsed wall-clock latency, and
    ///    inserts the snapshot and live handles into internal driver state.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `scope`: [`CaptureScope`] restricting which windows or subtree to traverse.
    /// - `options`: [`SnapshotOptions`] specifying budgets and filtering flags.
    ///
    /// # Returns
    /// - `Ok(UiSnapshot)` containing the complete semantic snapshot and telemetry stats.
    /// - `Err(OptikosError::InvalidArgument)` if `SubtreeRoot` omits both `ref_id` and
    ///   `stable_hash`.
    /// - `Err(OptikosError)` propagated from anchor resolution or AT-SPI2 tree capture.
    fn capture_snapshot(
        &self,
        scope: &CaptureScope,
        options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot> {
        let start = Instant::now();
        let clamped_opts = options.clone().clamped();

        let (session, policy, subtree_anchor) = {
            let guard = self.lock_state();
            let anchor = if let CaptureScope::SubtreeRoot {
                ref_id,
                stable_hash,
            } = scope
            {
                let target = if let Some(r) = ref_id {
                    NodeTarget::RefId(*r)
                } else if let Some(h) = stable_hash {
                    NodeTarget::StableHash(*h)
                } else {
                    return Err(OptikosError::InvalidArgument(
                        "CaptureScope::SubtreeRoot requires ref_id or stable_hash".into(),
                    ));
                };
                let resolved = guard.registry.resolve_target(&target, None, true)?;
                guard.live_handles.get(&resolved.stable_hash).cloned()
            } else {
                None
            };
            (guard.session, guard.policy.clone(), anchor)
        };

        let displays = query_displays(session);
        let mut batch = capture_atspi_trees(
            scope,
            &clamped_opts,
            &displays,
            &policy,
            subtree_anchor.as_ref(),
        )?;

        sanitize_and_redact_tree(&mut batch.roots, &policy);

        let mut stats = CaptureStats {
            raw_nodes_visited: batch.raw_nodes_visited,
            truncated_by_depth_or_budget: batch.truncated,
            ..CaptureStats::default()
        };
        prune_and_number_roots(&mut batch.roots, &clamped_opts, &mut stats);

        let primary_process = batch
            .windows
            .first()
            .map_or("linux-app", |w| w.process_name.as_str())
            .to_owned();
        let mut used_hashes = HashSet::new();
        assign_tree_hashes(&mut batch.roots, &primary_process, &mut used_hashes);

        let bound_handles = bind_hashes_to_handles(&batch.roots, &batch.live_handles);
        stats.capture_duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);

        let mut guard = self.lock_state();
        let snapshot_id = guard.next_snapshot_id;
        guard.next_snapshot_id = guard.next_snapshot_id.saturating_add(1);

        let mut snapshot = UiSnapshot::new(snapshot_id, now_epoch_ms(), "linux", scope.clone());
        snapshot.displays = displays;
        snapshot.windows = batch.windows;
        snapshot.roots = batch.roots;
        snapshot.stats = stats;

        guard.registry.insert(snapshot.clone());
        guard.live_handles.extend(bound_handles);

        Ok(snapshot)
    }

    /// Captures a fresh snapshot for `scope` and returns cloned [`UiNode`] entries matching
    /// the declarative [`SelectorQuery`].
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `scope`: [`CaptureScope`] to capture before evaluating the selector.
    /// - `query`: Compiled [`SelectorQuery`] to evaluate against the captured snapshot.
    /// - `options`: [`SnapshotOptions`] controlling capture budgets and filtering.
    ///
    /// # Returns
    /// - `Ok(Vec<UiNode>)` containing matched node clones in pre-order (possibly empty).
    /// - `Err(OptikosError)` propagated from [`LinuxDriver::capture_snapshot`].
    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>> {
        let snapshot = self.capture_snapshot(scope, options)?;
        Ok(query.evaluate(&snapshot).into_iter().cloned().collect())
    }

    /// Validates policy and runtime guards, resolves the action target, dispatches the
    /// action via AT-SPI2 semantic calls or X11/Wayland input synthesis, and waits for UI
    /// stability according to `options.settle`.
    ///
    /// For **global (targetless) actions**, enforces `guard.check_and_record(verb, 0)`,
    /// dispatches via `dispatch_global_action`, settles, and returns
    /// [`ExecutionStatus::ExecutedHardwareFallback`].
    ///
    /// For **targeted actions**:
    /// 1. Checks [`AccessControlPolicy::check_actuation`] on the primary window's process.
    /// 2. Resolves `target` from `HandleRegistry`, retrying once after a fresh
    ///    `ActiveWindow` capture if a `Query` or `StableHash` target is not yet cached.
    /// 3. Rejects disabled controls and text mutations on read-only controls with
    ///    [`OptikosError::InvalidControlState`].
    /// 4. Enforces `guard.check_and_record`, invokes the optional [`ConfirmationHook`] for
    ///    destructive labels when enabled, and scrolls offscreen targets into view when
    ///    `options.auto_scroll_into_view` is `true`.
    /// 5. Resolves any `DragAndDrop` destination, dispatches via `dispatch_targeted_action`,
    ///    settles, and appends an audit log entry if `audit_log_path` is configured.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `action`: The [`Action`] to execute.
    /// - `options`: [`ActionOptions`] controlling snapshot guards, scrolling, settlement,
    ///   and fallback behavior.
    ///
    /// # Returns
    /// - `Ok(ActionOutcome)` reporting execution status, resolved target info, and elapsed
    ///   time in milliseconds.
    /// - `Err(OptikosError)` if policy, guard, target resolution, control-state, confirmation,
    ///   dispatch, or post-condition verification fails.
    fn execute_action(
        &self,
        action: &Action,
        options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome> {
        let start = Instant::now();

        let (session, primary_process) = {
            let guard = self.lock_state();
            let proc_name = guard
                .registry
                .latest()
                .and_then(|s| s.windows.first())
                .map_or("linux-app", |w| w.process_name.as_str())
                .to_owned();
            guard.policy.check_actuation(&proc_name)?;
            (guard.session, proc_name)
        };

        let Some(target) = action.target() else {
            {
                let mut guard = self.lock_state();
                guard.guard.check_and_record(action.verb_tag(), 0)?;
            }
            dispatch_global_action(session, action, options)?;
            self.settle_after_action(&options.settle)?;
            return Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
            });
        };

        let mut resolved = {
            let guard = self.lock_state();
            guard.registry.resolve_target(
                target,
                options.expected_snapshot_id,
                options.allow_first_match,
            )
        };

        if matches!(resolved, Err(OptikosError::ElementNotFound { .. }))
            && matches!(target, NodeTarget::Query(_) | NodeTarget::StableHash(_))
        {
            let _ =
                self.capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())?;
            let guard = self.lock_state();
            resolved = guard.registry.resolve_target(
                target,
                options.expected_snapshot_id,
                options.allow_first_match,
            );
        }

        let resolved = resolved?;

        if resolved.capabilities.contains(Capabilities::DISABLED) {
            return Err(OptikosError::InvalidControlState {
                ref_id: resolved.ref_id,
                role: resolved.role.to_string(),
                action: action.verb_tag().into(),
                reason: "control has Capabilities::DISABLED".into(),
            });
        }

        if matches!(
            action,
            Action::SetText { .. } | Action::AppendText { .. } | Action::ClearText { .. }
        ) && resolved.capabilities.contains(Capabilities::READONLY)
        {
            return Err(OptikosError::InvalidControlState {
                ref_id: resolved.ref_id,
                role: resolved.role.to_string(),
                action: action.verb_tag().into(),
                reason: "control has Capabilities::READONLY".into(),
            });
        }

        let live_obj = {
            let mut guard = self.lock_state();
            guard
                .guard
                .check_and_record(action.verb_tag(), resolved.stable_hash)?;

            if guard.guard_policy.require_confirmation_for_destructive {
                let label = resolved.name.as_deref().unwrap_or("");
                if is_destructive_label(label) {
                    if let Some(hook) = &guard.confirmation_hook {
                        let decision = hook.confirm_destructive_action(
                            &primary_process,
                            resolved.role,
                            label,
                            action.verb_tag(),
                        );
                        if decision != ConfirmationDecision::Allow {
                            return Err(OptikosError::ConfirmationDenied {
                                reason: format!("confirmation hook returned {decision:?}"),
                            });
                        }
                    }
                }
            }

            guard.live_handles.get(&resolved.stable_hash).cloned()
        };

        if resolved.capabilities.contains(Capabilities::OFFSCREEN) && options.auto_scroll_into_view
        {
            if let Some(ref obj) = live_obj {
                let _ = atspi_component_focus_or_scroll(obj, true);
            }
        }

        let drag_dest = if let Action::DragAndDrop { destination, .. } = action {
            let guard = self.lock_state();
            Some(guard.registry.resolve_target(
                destination,
                options.expected_snapshot_id,
                options.allow_first_match,
            )?)
        } else {
            None
        };

        let status = dispatch_targeted_action(
            session,
            &resolved,
            drag_dest.as_ref(),
            live_obj.as_ref(),
            action,
            options,
        )?;

        self.settle_after_action(&options.settle)?;

        let elapsed_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);
        let audit_path = self.lock_state().guard_policy.audit_log_path.clone();
        if let Some(path) = audit_path {
            let _ = append_audit_record(
                &path,
                now_epoch_ms(),
                &primary_process,
                resolved.stable_hash,
                resolved.role,
                action.verb_tag(),
                &format!("{status:?}"),
                elapsed_ms,
            );
        }

        Ok(ActionOutcome {
            status,
            resolved_target: Some(ResolvedTargetInfo {
                ref_id: resolved.ref_id,
                stable_hash: resolved.stable_hash,
            }),
            elapsed_ms,
        })
    }

    /// Queries the AT-SPI2 accessibility tree for the deepest visible [`UiNode`] located at
    /// the physical screen coordinate `point`.
    ///
    /// Reads the active [`SessionKind`], retrieves current monitor geometry via
    /// `query_displays`, and delegates to `atspi_hit_test`.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `point`: Physical screen coordinate [`Point`] to hit-test.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` when an accessible element occupies `point`, or `Ok(None)` if
    ///   none matches.
    /// - `Err(OptikosError)` if AT-SPI2 hit-testing fails.
    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>> {
        let session = self.lock_state().session;
        let displays = query_displays(session);
        atspi_hit_test(point, &displays)
    }

    /// Opens an AT-SPI2 D-Bus accessibility event stream filtered by `filter`.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `filter`: [`EventFilter`] selecting focus, window, structure, property, or
    ///   live-region notifications.
    ///
    /// # Returns
    /// - `Ok(EventStream)` receiving matching accessibility events.
    /// - `Err(OptikosError)` if D-Bus signal subscription fails.
    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream> {
        subscribe_atspi_events(filter)
    }

    /// Clears all cached snapshots in `HandleRegistry` and drops all stored live AT-SPI2
    /// object references (`live_handles`).
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    fn clear_cache(&self) {
        let mut guard = self.lock_state();
        guard.registry.clear();
        guard.live_handles.clear();
    }

    /// Resolves a [`NodeTarget`] against the latest cached snapshot without triggering a new
    /// AT-SPI2 capture.
    ///
    /// Uses `allow_first_match = true` and no expected snapshot ID constraint.
    ///
    /// # Inputs
    /// - `&self`: The [`LinuxDriver`] instance.
    /// - `target`: [`NodeTarget`] (`@ref`, `#stable_hash`, or [`SelectorQuery`]) to look up.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` if the target is found in the cache.
    /// - `Ok(None)` if [`OptikosError::ElementNotFound`] occurs.
    /// - `Err(OptikosError)` for any other resolution error.
    fn resolve_target(&self, target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        let guard = self.lock_state();
        match guard.registry.resolve_target(target, None, true) {
            Ok(node) => Ok(Some(node)),
            Err(OptikosError::ElementNotFound { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }
}

/// Dispatches targetless (global) pointer, keyboard, scroll, and window-management
/// actions through the Linux `input` backend.
///
/// Supports `MouseMove`, `MouseClickAt`, `Scroll`, `KeyPress`, `KeyCombo`, `KeyDown`,
/// `KeyUp`, `ActivateWindow`, `MinimizeWindow`, `MaximizeWindow`, `RestoreWindow`, and
/// `CloseWindow`.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (`X11`, `Wayland`, or `Headless`).
/// - `action`: Global [`Action`] variant to execute.
/// - `options`: [`ActionOptions`] supplying cursor-restoration behavior.
///
/// # Returns
/// - `Ok(())` when the input or window-management command succeeds.
/// - `Err(OptikosError::InvalidArgument)` if `action` requires a [`NodeTarget`].
/// - `Err(OptikosError)` propagated from the `input` backend on failure.
fn dispatch_global_action(
    session: SessionKind,
    action: &Action,
    options: &ActionOptions,
) -> OptikosResult<()> {
    match action {
        Action::MouseMove { point } => mouse_move(session, *point),
        Action::MouseClickAt {
            point,
            button,
            click_count,
        } => mouse_click_at(session, *point, *button, *click_count, options.restore_cursor),
        Action::Scroll {
            direction, amount, ..
        } => scroll_wheel(session, None, *direction, *amount),
        Action::KeyPress { key, .. } => {
            key_combo(session, optikos_core::action::ModifierMask::empty(), key)
        }
        Action::KeyCombo { modifiers, key, .. } => key_combo(session, *modifiers, key),
        Action::KeyDown { key } => key_transition(session, key, true),
        Action::KeyUp { key } => key_transition(session, key, false),
        Action::ActivateWindow { window_id } => window_activate(session, *window_id),
        Action::MinimizeWindow { window_id } => window_minimize(session, *window_id),
        Action::MaximizeWindow { window_id } => window_maximize(session, *window_id),
        Action::RestoreWindow { window_id } => window_restore(session, *window_id),
        Action::CloseWindow { window_id } => window_close(session, *window_id),
        _ => Err(OptikosError::InvalidArgument(format!(
            "action '{}' requires a valid NodeTarget",
            action.verb_tag()
        ))),
    }
}

/// Dispatches a targeted [`Action`] against a resolved [`UiNode`], preferring semantic
/// AT-SPI2 D-Bus interfaces and falling back to X11/Wayland hardware input synthesis when
/// permitted by `options`.
///
/// Enforces key safety and state invariants:
/// - **Idempotent state checks**: `Toggle`, `Select`, `Expand`, and `Collapse` return
///   [`ExecutionStatus::NoOpAlreadyInTargetState`] when the node already matches the
///   requested state.
/// - **Password protection**: `SetText` wraps password payloads in [`ZeroizingSecret`]
///   and rejects [`TextEntryMode::ClipboardPaste`] on `Capabilities::PASSWORD` fields
///   with [`OptikosError::ActionBlockedByPolicy`].
/// - **Fallback gating**: `Click` and `SetText` honor `options.semantic_only` and
///   `options.force_hardware`.
/// - **Delegation**: `AppendText` and `ClearText` delegate to `SetText` with
///   `clear_first: false` and `clear_first: true` respectively.
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
/// - `resolved`: Target [`UiNode`] resolved from the snapshot registry.
/// - `drag_dest`: Optional resolved destination [`UiNode`] required for `DragAndDrop`.
/// - `live_obj`: Optional live `AtspiObjectRef` D-Bus handle for semantic calls.
/// - `action`: Targeted [`Action`] variant to execute.
/// - `options`: [`ActionOptions`] controlling fallback, semantic-only mode, cursor
///   restoration, and typing delay.
///
/// # Returns
/// - `Ok(ExecutionStatus)` indicating `ExecutedSemantic`, `ExecutedHardwareFallback`, or
///   `NoOpAlreadyInTargetState`.
/// - `Err(OptikosError)` if policy checks, semantic-only requirements, bounds lookup, or
///   backend calls fail.
fn dispatch_targeted_action(
    session: SessionKind,
    resolved: &UiNode,
    drag_dest: Option<&UiNode>,
    live_obj: Option<&AtspiObjectRef>,
    action: &Action,
    options: &ActionOptions,
) -> OptikosResult<ExecutionStatus> {
    match action {
        Action::Click { .. } => {
            if !options.force_hardware {
                if let Some(obj) = live_obj {
                    if atspi_do_action(obj, &["click", "press", "activate", "jump"]).unwrap_or(false)
                    {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
            }
            if options.semantic_only {
                return Err(OptikosError::InvalidControlState {
                    ref_id: resolved.ref_id,
                    role: resolved.role.to_string(),
                    action: "Click".into(),
                    reason: "semantic AT-SPI2 Action unavailable and semantic_only=true".into(),
                });
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::DoubleClick { .. } => {
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 2, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::RightClick { .. } => {
            if !options.force_hardware {
                if let Some(obj) = live_obj {
                    if atspi_do_action(obj, &["menu", "context", "right"]).unwrap_or(false) {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Right, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::Toggle { desired_state, .. } => {
            let currently_checked = resolved.capabilities.contains(Capabilities::CHECKED);
            if let Some(desired) = desired_state {
                let want_checked = match desired {
                    ToggleState::On => true,
                    ToggleState::Off => false,
                    ToggleState::Indeterminate => currently_checked,
                };
                if want_checked == currently_checked {
                    return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
                }
            }

            if !options.force_hardware {
                if let Some(obj) = live_obj {
                    if atspi_do_action(obj, &["toggle", "click", "press", "activate"])
                        .unwrap_or(false)
                    {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::Select { .. } => {
            if resolved.capabilities.contains(Capabilities::SELECTED) {
                return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
            }
            if !options.force_hardware {
                if let Some(obj) = live_obj {
                    if atspi_select_object(obj).unwrap_or(false) {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::Expand { .. } => {
            if resolved.capabilities.contains(Capabilities::EXPANDED) {
                return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
            }
            if !options.force_hardware {
                if let Some(obj) = live_obj {
                    if atspi_do_action(obj, &["expand", "open", "toggle", "click"]).unwrap_or(false)
                    {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::Collapse { .. } => {
            if !resolved.capabilities.contains(Capabilities::EXPANDED) {
                return Ok(ExecutionStatus::NoOpAlreadyInTargetState);
            }
            if !options.force_hardware {
                if let Some(obj) = live_obj {
                    if atspi_do_action(obj, &["contract", "collapse", "close", "toggle", "click"])
                        .unwrap_or(false)
                    {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::ScrollIntoView { .. } => {
            if let Some(obj) = live_obj {
                if atspi_component_focus_or_scroll(obj, true).unwrap_or(false) {
                    return Ok(ExecutionStatus::ExecutedSemantic);
                }
            }
            Err(OptikosError::Driver(
                "Component.ScrollTo not supported by target widget".into(),
            ))
        }

        Action::SetText {
            text,
            clear_first,
            entry_mode,
            ..
        } => {
            let is_password = resolved.capabilities.contains(Capabilities::PASSWORD);
            let secret_guard = if is_password {
                Some(ZeroizingSecret::new(text.clone()))
            } else {
                None
            };
            let payload = secret_guard
                .as_ref()
                .map_or(text.as_str(), ZeroizingSecret::as_str);

            if is_password && *entry_mode == TextEntryMode::ClipboardPaste {
                return Err(OptikosError::ActionBlockedByPolicy {
                    process_name: "password-field".into(),
                    reason: "ClipboardPaste is strictly forbidden on PASSWORD fields (SPEC §6.3.B)"
                        .into(),
                });
            }

            if !options.force_hardware
                && matches!(entry_mode, TextEntryMode::Auto | TextEntryMode::SemanticValue)
            {
                if let Some(obj) = live_obj {
                    if atspi_set_text(obj, payload, *clear_first).unwrap_or(false) {
                        return Ok(ExecutionStatus::ExecutedSemantic);
                    }
                }
                if *entry_mode == TextEntryMode::SemanticValue || options.semantic_only {
                    return Err(OptikosError::Driver(
                        "AT-SPI2 EditableText unavailable for SemanticValue text entry".into(),
                    ));
                }
            }

            if let Some(b) = &resolved.bounds {
                let _ = mouse_click_at(session, b.center(), MouseButton::Left, 1, false);
                if let Some(obj) = live_obj {
                    let _ = atspi_component_focus_or_scroll(obj, false);
                }
                std::thread::sleep(Duration::from_millis(50));
            } else if let Some(obj) = live_obj {
                let _ = atspi_component_focus_or_scroll(obj, false);
                std::thread::sleep(Duration::from_millis(50));
            }

            if *entry_mode == TextEntryMode::ClipboardPaste {
                clipboard_paste_text(session, payload, *clear_first)?;
                return Ok(ExecutionStatus::ExecutedHardwareFallback);
            }

            type_unicode_text(session, payload, *clear_first, options.key_delay_ms)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::AppendText {
            text, entry_mode, ..
        } => dispatch_targeted_action(
            session,
            resolved,
            None,
            live_obj,
            &Action::SetText {
                target: NodeTarget::RefId(resolved.ref_id),
                text: text.clone(),
                clear_first: false,
                entry_mode: *entry_mode,
            },
            options,
        ),

        Action::ClearText { .. } => dispatch_targeted_action(
            session,
            resolved,
            None,
            live_obj,
            &Action::SetText {
                target: NodeTarget::RefId(resolved.ref_id),
                text: String::new(),
                clear_first: true,
                entry_mode: TextEntryMode::Auto,
            },
            options,
        ),

        Action::SetRangeValue { value, .. } => {
            if let Some(obj) = live_obj {
                if atspi_set_range_value(obj, *value).unwrap_or(false) {
                    return Ok(ExecutionStatus::ExecutedSemantic);
                }
            }
            Err(OptikosError::Driver(
                "AT-SPI2 Value interface unavailable for SetRangeValue".into(),
            ))
        }

        Action::Scroll {
            direction, amount, ..
        } => {
            let pt = resolved.bounds.as_ref().map(|b| b.center());
            scroll_wheel(session, pt, *direction, *amount)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::KeyPress { key, .. } => {
            if let Some(obj) = live_obj {
                let _ = atspi_component_focus_or_scroll(obj, false);
            }
            key_combo(session, optikos_core::action::ModifierMask::empty(), key)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::KeyCombo { modifiers, key, .. } => {
            if let Some(obj) = live_obj {
                let _ = atspi_component_focus_or_scroll(obj, false);
            }
            key_combo(session, *modifiers, key)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::Focus { .. } => {
            if let Some(obj) = live_obj {
                if atspi_component_focus_or_scroll(obj, false).unwrap_or(false) {
                    return Ok(ExecutionStatus::ExecutedSemantic);
                }
            }
            let pt = require_bounds_center(resolved)?;
            mouse_click_at(session, pt, MouseButton::Left, 1, options.restore_cursor)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        Action::DragAndDrop { .. } => {
            let src_pt = require_bounds_center(resolved)?;
            let dest_node = drag_dest.ok_or_else(|| {
                OptikosError::InvalidArgument(
                    "DragAndDrop requires a resolved destination node".into(),
                )
            })?;
            let dst_pt = require_bounds_center(dest_node)?;
            drag_and_drop(session, src_pt, dst_pt)?;
            Ok(ExecutionStatus::ExecutedHardwareFallback)
        }

        _ => Err(OptikosError::InvalidArgument(format!(
            "unsupported targeted action '{}'",
            action.verb_tag()
        ))),
    }
}

/// Returns the center [`Point`] of `node.bounds` after verifying the node is on-screen
/// and has non-empty dimensions.
///
/// Rejects nodes with missing bounds, empty bounds, or the [`Capabilities::OFFSCREEN`]
/// flag so hardware pointer fallbacks do not click stale or clipped coordinates.
///
/// # Inputs
/// - `node`: Borrowed [`UiNode`] whose bounding box center is required.
///
/// # Returns
/// - `Ok(Point)` at the center of `node.bounds`.
/// - `Err(OptikosError::TargetOffscreen)` if bounds are absent, empty, or marked
///   offscreen.
fn require_bounds_center(node: &UiNode) -> OptikosResult<Point> {
    let Some(bounds) = &node.bounds else {
        return Err(OptikosError::TargetOffscreen {
            ref_id: node.ref_id,
        });
    };
    if bounds.is_empty() || node.capabilities.contains(Capabilities::OFFSCREEN) {
        return Err(OptikosError::TargetOffscreen {
            ref_id: node.ref_id,
        });
    }
    Ok(bounds.center())
}

/// Returns the current Unix epoch timestamp in milliseconds.
///
/// Falls back to `0` if the system clock precedes `UNIX_EPOCH`, and saturates to
/// `u64::MAX` on integer conversion overflow.
///
/// # Returns
/// - Current wall-clock time in milliseconds since the Unix epoch (`u64`).
fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Unit tests verifying AT-SPI2 role/redaction mapping metadata and non-Linux host
/// guard behavior for [`LinuxDriver`].
#[cfg(test)]
mod tests {
    use super::*;
    use optikos_core::node::REDACTED_VALUE;
    use optikos_core::role::Role;

    /// Verifies the shared [`REDACTED_VALUE`] sentinel string (`"[REDACTED]"`) and confirms
    /// that AT-SPI2 password-text role ID `40` maps to [`Role::TextField`] with
    /// [`Capabilities::PASSWORD`] set.
    #[test]
    fn linux_driver_platform_metadata_and_redaction_sentinel() {
        assert_eq!(REDACTED_VALUE, "[REDACTED]");
        let (role, caps) = role_map::map_atspi_role(40);
        assert_eq!(role, Role::TextField);
        assert!(caps.contains(Capabilities::PASSWORD));
    }

    /// Verifies that on non-Linux hosts [`LinuxDriver::new`] succeeds, reports `"linux"` as
    /// its platform name, and returns `accessibility_granted: false` from
    /// [`LinuxDriver::check_permissions`].
    #[cfg(not(target_os = "linux"))]
    #[test]
    fn non_linux_host_reports_expected_platform_guard() {
        let driver = LinuxDriver::new().expect("LinuxDriver::new succeeds on non-Linux hosts");
        assert_eq!(driver.platform_name(), "linux");
        let report = driver.check_permissions().unwrap();
        assert_eq!(report.platform, "linux");
        assert!(!report.accessibility_granted);
    }
}