//! `optikos-mac` — macOS Accessibility (`AXUIElement` + `CGEvent`) backend
//! implementing [`optikos_core::driver::PlatformDriver`].
//!
//! Organizes native FFI bindings (`ax_sys`), role and attribute mapping (`ax_map`),
//! accessibility tree capture and display enumeration (`tree`), semantic and hardware
//! actuation (`actions`), and event streaming (`events`). Compiles cleanly as a guarded
//! stub on non-macOS hosts.

pub mod actions;
pub mod ax_map;
pub mod ax_sys;
pub mod events;
pub mod tree;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(target_os = "macos")]
use std::time::{SystemTime, UNIX_EPOCH};

use optikos_core::action::{Action, ActionOptions, ActionOutcome};
use optikos_core::driver::{PermissionReport, PlatformDriver};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{EventFilter, EventStream};
use optikos_core::geometry::Point;
use optikos_core::node::UiNode;
use optikos_core::query::{NodeTarget, SelectorQuery};
use optikos_core::security::{
    AccessControlPolicy, ConfirmationHook, ExecutionGuard, ExecutionGuardPolicy,
};
#[cfg(target_os = "macos")]
use optikos_core::security::{
    append_audit_record, is_destructive_label, ConfirmationDecision,
};
use optikos_core::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};

/// Internal mutable state held behind a [`Mutex`] inside [`MacDriver`].
struct DriverState {
    /// Most recently captured [`UiSnapshot`], used for `@ref` and `#stable_hash` lookups.
    last_snapshot: Option<UiSnapshot>,
    /// Live `AXUIElement` handle registry backing direct semantic actions on macOS.
    #[cfg(target_os = "macos")]
    handle_registry: crate::tree::HandleRegistry,
    /// Stateful runtime rate-limiter, loop breaker, and emergency kill-switch guard.
    guard: ExecutionGuard,
    /// Active process-level access-control and redaction policy.
    access_policy: AccessControlPolicy,
    /// Configuration snapshot backing `guard`.
    guard_policy: ExecutionGuardPolicy,
    /// Optional host callback invoked prior to destructive actions.
    confirmation_hook: Option<Arc<dyn ConfirmationHook>>,
}

/// macOS Accessibility (`AXUIElement` + `CGEvent`) platform driver implementing
/// [`PlatformDriver`].
pub struct MacDriver {
    /// Monotonic atomic counter assigned to each captured snapshot.
    next_snapshot_id: AtomicU64,
    /// Synchronized driver state shared across perception and actuation calls.
    state: Mutex<DriverState>,
}

impl MacDriver {
    /// Initializes a new [`MacDriver`] instance with default access-control and
    /// execution-guard policies.
    ///
    /// # Returns
    /// - `Ok(MacDriver)` ready for permission checks, snapshot capture, and actuation.
    pub fn new() -> OptikosResult<Self> {
        let guard_policy = ExecutionGuardPolicy::default();
        Ok(Self {
            next_snapshot_id: AtomicU64::new(1),
            state: Mutex::new(DriverState {
                last_snapshot: None,
                #[cfg(target_os = "macos")]
                handle_registry: crate::tree::HandleRegistry::default(),
                guard: ExecutionGuard::new(guard_policy.clone()),
                access_policy: AccessControlPolicy::default(),
                guard_policy,
                confirmation_hook: None,
            }),
        })
    }

    /// Updates the active [`AccessControlPolicy`] (allowlist, denylist, and read-only
    /// rules).
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `policy`: New [`AccessControlPolicy`] to install.
    ///
    /// # Returns
    /// - `Ok(())` on success.
    /// - `Err(OptikosError::Driver)` if the internal state mutex is poisoned.
    pub fn set_access_policy(&self, policy: AccessControlPolicy) -> OptikosResult<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
        guard.access_policy = policy;
        Ok(())
    }

    /// Updates the runtime [`ExecutionGuardPolicy`] (rate limiting, loop breaking, and audit
    /// logging) and rebuilds the internal [`ExecutionGuard`].
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `policy`: New [`ExecutionGuardPolicy`] to apply.
    ///
    /// # Returns
    /// - `Ok(())` on success.
    /// - `Err(OptikosError::Driver)` if the internal state mutex is poisoned.
    pub fn set_guard_policy(&self, policy: ExecutionGuardPolicy) -> OptikosResult<()> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
        guard.guard = ExecutionGuard::new(policy.clone());
        guard.guard_policy = policy;
        Ok(())
    }

    /// Registers or clears the optional [`ConfirmationHook`] callback used to gate
    /// destructive actions.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `hook`: `Some(Arc<dyn ConfirmationHook>)` to install, or `None` to clear.
    ///
    /// # Returns
    /// - `Ok(())` on success.
    /// - `Err(OptikosError::Driver)` if the internal state mutex is poisoned.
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
    ///
    /// Silently ignores a poisoned mutex so abort requests never panic.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    pub fn trigger_abort(&self) {
        if let Ok(guard) = self.state.lock() {
            guard.guard.trigger_abort();
        }
    }

    /// Resolves a [`NodeTarget`] into a `(UiNode, process_name)` pair using the cached
    /// snapshot or a fresh `ActiveWindow` capture when needed.
    ///
    /// - **`RefId`**: Looks up the node strictly in `last_snapshot`, returning
    ///   [`OptikosError::ElementNotFound`] if no snapshot exists or
    ///   [`OptikosError::StaleRef`] if the `@ref` is absent.
    /// - **`StableHash`**: Checks `last_snapshot` first and falls back to a fresh
    ///   `ActiveWindow` capture if not found.
    /// - **`Query`**: Captures a fresh `ActiveWindow` snapshot, evaluates the selector, and
    ///   requires an unambiguous single match (returning [`OptikosError::AmbiguousTarget`]
    ///   when multiple nodes match).
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `target`: [`NodeTarget`] to resolve.
    ///
    /// # Returns
    /// - `Ok((UiNode, String))` containing the matched node clone and its owning process
    ///   name.
    /// - `Err(OptikosError)` on missing/stale/ambiguous target, poisoned mutex, unsupported
    ///   variant, or capture failure.
    fn resolve_node_from_cache(&self, target: &NodeTarget) -> OptikosResult<(UiNode, String)> {
        match target {
            NodeTarget::RefId(ref_id) => {
                let current_id = self.next_snapshot_id.load(Ordering::Relaxed).saturating_sub(1);
                let guard = self
                    .state
                    .lock()
                    .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
                let snap = guard
                    .last_snapshot
                    .as_ref()
                    .ok_or_else(|| OptikosError::ElementNotFound {
                        target: format!("@{ref_id} (no snapshot captured yet)"),
                    })?;
                let node =
                    find_node_by_ref(&snap.roots, *ref_id).ok_or(OptikosError::StaleRef {
                        snapshot_id: snap.snapshot_id,
                        ref_id: *ref_id,
                        current_snapshot_id: current_id,
                    })?;
                let proc_name = window_process_for_node(snap, &node);
                Ok((node, proc_name))
            }
            NodeTarget::StableHash(hash) => {
                if let Ok(guard) = self.state.lock() {
                    if let Some(snap) = guard.last_snapshot.as_ref() {
                        if let Some(found) = find_node_by_hash(&snap.roots, *hash) {
                            let proc_name = window_process_for_node(snap, &found);
                            return Ok((found, proc_name));
                        }
                    }
                }
                let fresh = self.capture_snapshot(
                    &CaptureScope::ActiveWindow,
                    &SnapshotOptions::default(),
                )?;
                let node = find_node_by_hash(&fresh.roots, *hash).ok_or_else(|| {
                    OptikosError::ElementNotFound {
                        target: format!("#{hash:016x}"),
                    }
                })?;
                let proc_name = window_process_for_node(&fresh, &node);
                Ok((node, proc_name))
            }
            NodeTarget::Query(query) => {
                let snap = self.capture_snapshot(
                    &CaptureScope::ActiveWindow,
                    &SnapshotOptions::default(),
                )?;
                let matches = query.evaluate(&snap);
                match matches.len() {
                    0 => Err(OptikosError::ElementNotFound {
                        target: query.raw.clone(),
                    }),
                    1 => {
                        let node = matches[0].clone();
                        let proc_name = window_process_for_node(&snap, &node);
                        Ok((node, proc_name))
                    }
                    match_count => Err(OptikosError::AmbiguousTarget {
                        query: query.raw.clone(),
                        match_count,
                        matched_refs: matches.iter().map(|n| n.ref_id).collect(),
                    }),
                }
            }
            other => Err(OptikosError::InvalidArgument(format!(
                "unsupported NodeTarget variant: {other:?}"
            ))),
        }
    }
}

impl PlatformDriver for MacDriver {
    /// Returns the static platform identifier `"macos"`.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    ///
    /// # Returns
    /// - `"macos"`.
    fn platform_name(&self) -> &'static str {
        "macos"
    }

    /// Checks macOS Accessibility trust status (`AXIsProcessTrusted`) and enumerates active
    /// displays.
    ///
    /// On macOS, sets both `accessibility_granted` and `input_injection_available` to the
    /// `AXIsProcessTrusted()` result and appends guidance pointing to
    /// `System Settings -> Privacy & Security -> Accessibility` when untrusted. On non-macOS
    /// hosts, returns `false` for both flags with a diagnostic message.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    ///
    /// # Returns
    /// - `Ok(PermissionReport)` describing current permission flags, diagnostics, and
    ///   display topology.
    #[cfg(target_os = "macos")]
    fn check_permissions(&self) -> OptikosResult<PermissionReport> {
        let trusted = unsafe { crate::ax_sys::AXIsProcessTrusted() };
        let displays = crate::tree::enumerate_displays();
        let mut diagnostics = Vec::new();
        if !trusted {
            diagnostics.push(
                "Accessibility permission is not granted. Enable this terminal/app in System Settings -> Privacy & Security -> Accessibility."
                    .to_owned(),
            );
        }
        Ok(PermissionReport {
            platform: "macos",
            accessibility_granted: trusted,
            input_injection_available: trusted,
            diagnostics,
            displays,
        })
    }

    /// Checks macOS Accessibility trust status (`AXIsProcessTrusted`) and enumerates active
    /// displays.
    ///
    /// On macOS, sets both `accessibility_granted` and `input_injection_available` to the
    /// `AXIsProcessTrusted()` result and appends guidance pointing to
    /// `System Settings -> Privacy & Security -> Accessibility` when untrusted. On non-macOS
    /// hosts, returns `false` for both flags with a diagnostic message.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    ///
    /// # Returns
    /// - `Ok(PermissionReport)` describing current permission flags, diagnostics, and
    ///   display topology.
    #[cfg(not(target_os = "macos"))]
    fn check_permissions(&self) -> OptikosResult<PermissionReport> {
        Ok(PermissionReport {
            platform: "macos",
            accessibility_granted: false,
            input_injection_available: false,
            diagnostics: vec!["optikos-mac compiled on a non-macOS host".to_owned()],
            displays: Vec::new(),
        })
    }

    /// Captures a macOS accessibility [`UiSnapshot`] for `scope` and stores it as
    /// `last_snapshot`.
    ///
    /// On macOS, verifies `AXIsProcessTrusted()` first, allocates the next monotonic
    /// `snapshot_id`, and delegates to `tree::capture_mac_snapshot_with_registry` while
    /// updating `handle_registry`. On non-macOS hosts, returns
    /// [`OptikosError::UnsupportedOnPlatform`].
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `scope`: [`CaptureScope`] restricting which windows or subtree to capture.
    /// - `options`: [`SnapshotOptions`] governing traversal budgets and filtering.
    ///
    /// # Returns
    /// - `Ok(UiSnapshot)` containing the captured snapshot.
    /// - `Err(OptikosError::AccessibilityPermissionDenied)` on macOS when untrusted.
    /// - `Err(OptikosError::UnsupportedOnPlatform)` on non-macOS hosts.
    /// - `Err(OptikosError::Driver)` if the internal state mutex is poisoned.
    #[cfg(target_os = "macos")]
    fn capture_snapshot(
        &self,
        scope: &CaptureScope,
        options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot> {
        if !unsafe { crate::ax_sys::AXIsProcessTrusted() } {
            return Err(OptikosError::AccessibilityPermissionDenied {
                guidance: "Enable Accessibility access in System Settings -> Privacy & Security -> Accessibility".into(),
            });
        }
        let id = self.next_snapshot_id.fetch_add(1, Ordering::Relaxed);
        let mut state = self
            .state
            .lock()
            .map_err(|_| OptikosError::Driver("driver state mutex poisoned".into()))?;
        let snap = crate::tree::capture_mac_snapshot_with_registry(
            id,
            scope,
            options,
            Some(&mut state.handle_registry),
        )?;
        state.last_snapshot = Some(snap.clone());
        Ok(snap)
    }

    /// Captures a macOS accessibility [`UiSnapshot`] for `scope` and stores it as
    /// `last_snapshot`.
    ///
    /// On macOS, verifies `AXIsProcessTrusted()` first, allocates the next monotonic
    /// `snapshot_id`, and delegates to `tree::capture_mac_snapshot_with_registry` while
    /// updating `handle_registry`. On non-macOS hosts, returns
    /// [`OptikosError::UnsupportedOnPlatform`].
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `scope`: [`CaptureScope`] restricting which windows or subtree to capture.
    /// - `options`: [`SnapshotOptions`] governing traversal budgets and filtering.
    ///
    /// # Returns
    /// - `Ok(UiSnapshot)` containing the captured snapshot.
    /// - `Err(OptikosError::AccessibilityPermissionDenied)` on macOS when untrusted.
    /// - `Err(OptikosError::UnsupportedOnPlatform)` on non-macOS hosts.
    /// - `Err(OptikosError::Driver)` if the internal state mutex is poisoned.
    #[cfg(not(target_os = "macos"))]
    fn capture_snapshot(
        &self,
        _scope: &CaptureScope,
        _options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot> {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "MacDriver::capture_snapshot".into(),
            reason: "MacDriver requires macOS".into(),
        })
    }

    /// Captures a fresh macOS snapshot for `scope` and returns cloned [`UiNode`] entries
    /// matching the declarative [`SelectorQuery`].
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `scope`: [`CaptureScope`] to capture before evaluating `query`.
    /// - `query`: Compiled [`SelectorQuery`] to evaluate against the snapshot.
    /// - `options`: [`SnapshotOptions`] governing traversal budgets and filtering.
    ///
    /// # Returns
    /// - `Ok(Vec<UiNode>)` containing matched node clones (possibly empty).
    /// - `Err(OptikosError)` propagated from [`MacDriver::capture_snapshot`].
    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>> {
        let snap = self.capture_snapshot(scope, options)?;
        Ok(query.evaluate(&snap).into_iter().cloned().collect())
    }

    /// Validates Accessibility trust, resolves any action target against access-control and
    /// execution-guard policies, dispatches the action on macOS, and appends an optional
    /// audit log record.
    ///
    /// On macOS:
    /// 1. Verifies `AXIsProcessTrusted()`, returning
    ///    [`OptikosError::AccessibilityPermissionDenied`] if untrusted.
    /// 2. Delegates to `actions::execute_mac_action` with a target-resolver closure that
    ///    calls [`MacDriver::resolve_node_from_cache`], enforces
    ///    [`AccessControlPolicy::check_actuation`] and `ExecutionGuard::check_and_record`,
    ///    and invokes the optional [`ConfirmationHook`] for destructive labels when enabled.
    /// 3. Appends an audit record via `append_audit_record` if `audit_log_path` is set and
    ///    a target was resolved.
    ///
    /// On non-macOS hosts, returns [`OptikosError::UnsupportedOnPlatform`].
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `action`: The [`Action`] to execute.
    /// - `options`: [`ActionOptions`] controlling `force_hardware` and related behavior.
    ///
    /// # Returns
    /// - `Ok(ActionOutcome)` reporting execution status, resolved target metadata, and
    ///   elapsed time.
    /// - `Err(OptikosError)` if trust checks, policies, confirmation, target resolution, or
    ///   dispatch fail.
    #[cfg(target_os = "macos")]
    fn execute_action(
        &self,
        action: &Action,
        options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome> {
        if !unsafe { crate::ax_sys::AXIsProcessTrusted() } {
            return Err(OptikosError::AccessibilityPermissionDenied {
                guidance: "Enable Accessibility access in System Settings -> Privacy & Security -> Accessibility".into(),
            });
        }

        let mut audit_ctx: Option<(String, u64, optikos_core::role::Role)> = None;
        let outcome = crate::actions::execute_mac_action(
            action,
            options.force_hardware,
            |target| {
                let (node, proc_name) = self.resolve_node_from_cache(target)?;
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

                audit_ctx = Some((proc_name, node.stable_hash, node.role));
                Ok(node)
            },
        )?;

        if let Some((proc_name, stable_hash, role)) = audit_ctx {
            if let Ok(state) = self.state.lock() {
                if let Some(path) = state.guard_policy.audit_log_path.as_deref() {
                    let ts_ms = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map(|d| d.as_millis() as u64)
                        .unwrap_or(0);
                    let _ = append_audit_record(
                        path,
                        ts_ms,
                        &proc_name,
                        stable_hash,
                        role,
                        action.verb_tag(),
                        &format!("{:?}", outcome.status),
                        outcome.elapsed_ms,
                    );
                }
            }
        }

        Ok(outcome)
    }

    /// Validates Accessibility trust, resolves any action target against access-control and
    /// execution-guard policies, dispatches the action on macOS, and appends an optional
    /// audit log record.
    ///
    /// On macOS:
    /// 1. Verifies `AXIsProcessTrusted()`, returning
    ///    [`OptikosError::AccessibilityPermissionDenied`] if untrusted.
    /// 2. Delegates to `actions::execute_mac_action` with a target-resolver closure that
    ///    calls [`MacDriver::resolve_node_from_cache`], enforces
    ///    [`AccessControlPolicy::check_actuation`] and `ExecutionGuard::check_and_record`,
    ///    and invokes the optional [`ConfirmationHook`] for destructive labels when enabled.
    /// 3. Appends an audit record via `append_audit_record` if `audit_log_path` is set and
    ///    a target was resolved.
    ///
    /// On non-macOS hosts, returns [`OptikosError::UnsupportedOnPlatform`].
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `action`: The [`Action`] to execute.
    /// - `options`: [`ActionOptions`] controlling `force_hardware` and related behavior.
    ///
    /// # Returns
    /// - `Ok(ActionOutcome)` reporting execution status, resolved target metadata, and
    ///   elapsed time.
    /// - `Err(OptikosError)` if trust checks, policies, confirmation, target resolution, or
    ///   dispatch fail.
    #[cfg(not(target_os = "macos"))]
    fn execute_action(
        &self,
        _action: &Action,
        _options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome> {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "MacDriver::execute_action".into(),
            reason: "MacDriver requires macOS".into(),
        })
    }

    /// Queries the macOS accessibility hierarchy for the deepest visible [`UiNode`] located
    /// at physical screen coordinate `point`.
    ///
    /// Delegates to `tree::mac_hit_test` on macOS and returns
    /// [`OptikosError::UnsupportedOnPlatform`] on non-macOS hosts.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `point`: Physical screen coordinate [`Point`] to test.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` when an accessible element occupies `point`, or `Ok(None)`.
    /// - `Err(OptikosError)` on macOS hit-test failure or non-macOS hosts.
    #[cfg(target_os = "macos")]
    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>> {
        crate::tree::mac_hit_test(point)
    }

    /// Queries the macOS accessibility hierarchy for the deepest visible [`UiNode`] located
    /// at physical screen coordinate `point`.
    ///
    /// Delegates to `tree::mac_hit_test` on macOS and returns
    /// [`OptikosError::UnsupportedOnPlatform`] on non-macOS hosts.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `point`: Physical screen coordinate [`Point`] to test.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` when an accessible element occupies `point`, or `Ok(None)`.
    /// - `Err(OptikosError)` on macOS hit-test failure or non-macOS hosts.
    #[cfg(not(target_os = "macos"))]
    fn hit_test(&self, _point: Point) -> OptikosResult<Option<UiNode>> {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "MacDriver::hit_test".into(),
            reason: "MacDriver requires macOS".into(),
        })
    }

    /// Opens a macOS accessibility event stream filtered by `filter`.
    ///
    /// Delegates to `events::subscribe_mac_events` on macOS and returns
    /// [`OptikosError::UnsupportedOnPlatform`] on non-macOS hosts.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `filter`: [`EventFilter`] selecting which event categories to forward.
    ///
    /// # Returns
    /// - `Ok(EventStream)` receiving matching accessibility events.
    /// - `Err(OptikosError)` on event subscription failure or non-macOS hosts.
    #[cfg(target_os = "macos")]
    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream> {
        crate::events::subscribe_mac_events(filter)
    }

    /// Opens a macOS accessibility event stream filtered by `filter`.
    ///
    /// Delegates to `events::subscribe_mac_events` on macOS and returns
    /// [`OptikosError::UnsupportedOnPlatform`] on non-macOS hosts.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `filter`: [`EventFilter`] selecting which event categories to forward.
    ///
    /// # Returns
    /// - `Ok(EventStream)` receiving matching accessibility events.
    /// - `Err(OptikosError)` on event subscription failure or non-macOS hosts.
    #[cfg(not(target_os = "macos"))]
    fn subscribe_events(&self, _filter: EventFilter) -> OptikosResult<EventStream> {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "MacDriver::subscribe_events".into(),
            reason: "MacDriver requires macOS".into(),
        })
    }

    /// Clears the cached `last_snapshot` and, on macOS, flushes both the internal
    /// `HandleRegistry` and the module-level `actions::clear_mac_handle_cache()` cache.
    ///
    /// Silently ignores a poisoned state mutex.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    fn clear_cache(&self) {
        if let Ok(mut guard) = self.state.lock() {
            guard.last_snapshot = None;
            #[cfg(target_os = "macos")]
            guard.handle_registry.clear();
        }
        #[cfg(target_os = "macos")]
        crate::actions::clear_mac_handle_cache();
    }

    /// Resolves a [`NodeTarget`] via [`MacDriver::resolve_node_from_cache`], converting
    /// `ElementNotFound` and `StaleRef` errors into `Ok(None)`.
    ///
    /// # Inputs
    /// - `&self`: The [`MacDriver`] instance.
    /// - `target`: [`NodeTarget`] (`@ref`, `#stable_hash`, or [`SelectorQuery`]) to resolve.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` when found.
    /// - `Ok(None)` when the target is missing or stale.
    /// - `Err(OptikosError)` for any other resolution error.
    fn resolve_target(&self, target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        match self.resolve_node_from_cache(target) {
            Ok((node, _)) => Ok(Some(node)),
            Err(OptikosError::ElementNotFound { .. } | OptikosError::StaleRef { .. }) => Ok(None),
            Err(err) => Err(err),
        }
    }
}

/// Finds the owning window's `process_name` for `node` inside `snap` by matching bounds
/// containment, falling back to the first window in `snap.windows` or an empty string.
///
/// # Inputs
/// - `snap`: [`UiSnapshot`] containing window metadata.
/// - `node`: Target [`UiNode`] whose owning process name is requested.
///
/// # Returns
/// - Owning `process_name` `String`, or `""` if `snap.windows` is empty.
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

/// Recursively searches `nodes` in pre-order for a [`UiNode`] matching `ref_id`.
///
/// # Inputs
/// - `nodes`: Slice of [`UiNode`] trees to search.
/// - `ref_id`: Ephemeral `@ref` identifier to locate.
///
/// # Returns
/// - `Some(UiNode)` clone of the first matching node, or `None`.
fn find_node_by_ref(nodes: &[UiNode], ref_id: u32) -> Option<UiNode> {
    for node in nodes {
        if node.ref_id == ref_id {
            return Some(node.clone());
        }
        if let Some(found) = find_node_by_ref(&node.children, ref_id) {
            return Some(found);
        }
    }
    None
}

/// Recursively searches `nodes` in pre-order for a [`UiNode`] matching `stable_hash`.
///
/// # Inputs
/// - `nodes`: Slice of [`UiNode`] trees to search.
/// - `hash`: Deterministic 64-bit `stable_hash` fingerprint to locate.
///
/// # Returns
/// - `Some(UiNode)` clone of the first matching node, or `None`.
fn find_node_by_hash(nodes: &[UiNode], hash: u64) -> Option<UiNode> {
    for node in nodes {
        if node.stable_hash == hash {
            return Some(node.clone());
        }
        if let Some(found) = find_node_by_hash(&node.children, hash) {
            return Some(found);
        }
    }
    None
}

/// Unit tests verifying [`MacDriver`] metadata and deterministic `ax_map` role,
/// capability, and sensitive-field mappings.
#[cfg(test)]
mod tests {
    use super::MacDriver;
    use crate::ax_map::{infer_ax_capabilities, is_sensitive_ax_field, map_ax_role};
    use optikos_core::capabilities::Capabilities;
    use optikos_core::driver::PlatformDriver;
    use optikos_core::role::Role;

    /// Verifies [`MacDriver::new`] reports `"macos"` as its platform name and confirms
    /// `map_ax_role`, `infer_ax_capabilities`, and `is_sensitive_ax_field` handle buttons,
    /// secure text fields, and tab buttons deterministically.
    #[test]
    fn mac_driver_metadata_and_role_mapping_are_deterministic() {
        let driver = MacDriver::new().unwrap();
        assert_eq!(driver.platform_name(), "macos");

        assert_eq!(map_ax_role("AXButton", None), Role::Button);
        assert_eq!(
            map_ax_role("AXTextField", Some("AXSecureTextField")),
            Role::TextField
        );
        assert_eq!(
            map_ax_role("AXRadioButton", Some("AXTabButton")),
            Role::Tab
        );

        let caps = infer_ax_capabilities(
            Role::TextField,
            "AXTextField",
            Some("AXSecureTextField"),
            true,
            true,
            false,
            true,
        );
        assert!(caps.contains(Capabilities::PASSWORD));
        assert!(caps.contains(Capabilities::EDITABLE));
        assert!(caps.contains(Capabilities::FOCUSED));
        assert!(is_sensitive_ax_field(
            "AXTextField",
            Some("AXSecureTextField"),
            None,
            None
        ));
    }
}