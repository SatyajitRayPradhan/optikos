//! Deterministic, thread-safe in-memory [`PlatformDriver`] implementation for headless
//! testing and action replay.
//!
//! Defines [`MockDriver`] to simulate OS accessibility trees, permission states,
//! security policies, hit-testing, synthetic event broadcasts, and action execution
//! without requiring live windowing or platform accessibility APIs.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::action::{Action, ActionOptions, ActionOutcome, ExecutionStatus, ResolvedTargetInfo};
use crate::cache::HandleRegistry;
use crate::capabilities::Capabilities;
use crate::driver::{PermissionReport, PlatformDriver};
use crate::error::{OptikosError, OptikosResult};
use crate::event::{
    ChangedProperty, EventFilter, EventNodeSummary, EventPublisher, EventStream, UiEvent,
    DEFAULT_EVENT_CHANNEL_CAPACITY,
};
use crate::geometry::{BoundingBox, DisplayInfo, Point};
use crate::hash::assign_tree_hashes;
use crate::node::{NodeValue, ToggleState, UiNode, WindowContext};
use crate::prune::prune_and_number_roots;
use crate::query::{NodeTarget, SelectorQuery};
use crate::security::{sanitize_and_redact_tree, AccessControlPolicy};
use crate::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};

/// Internal mutable state held behind a [`Mutex`] inside [`MockDriver`].
///
/// Tracks the synthetic UI scene, display topology, simulated permissions, security
/// policy, cached snapshot history, active event subscribers, and executed action log.
#[derive(Debug)]
struct MockState {
    /// Monotonic counter incremented on each captured snapshot.
    next_snapshot_id: u64,
    /// Simulated OS accessibility API permission state.
    accessibility_granted: bool,
    /// Simulated synthetic input-injection permission state.
    input_injection_available: bool,
    /// Simulated active monitor layout and DPI scale factors.
    displays: Vec<DisplayInfo>,
    /// Top-level window contexts describing the current mock scene.
    windows: Vec<WindowContext>,
    /// Raw unpruned UI tree roots staged for snapshot capture and mutation.
    raw_roots: Vec<UiNode>,
    /// Active [`AccessControlPolicy`] enforced during mock capture and actuation.
    policy: AccessControlPolicy,
    /// Bounded ring buffer caching captured snapshots for `@ref` and `#hash` resolution.
    registry: HandleRegistry,
    /// Connected [`EventPublisher`] handles for active [`EventStream`] subscribers.
    subscribers: Vec<EventPublisher>,
    /// Chronological log of all [`Action`] payloads executed against this driver.
    recorded_actions: Vec<Action>,
}

/// Deterministic, thread-safe in-memory [`PlatformDriver`] for headless unit and
/// integration testing, selector verification, and action replay.
///
/// Wraps [`MockState`] in a [`Mutex`] so a single driver instance can be safely shared
/// across threads while preserving repeatable snapshot IDs and deterministic hashing.
#[derive(Debug)]
pub struct MockDriver {
    /// Mutex-guarded in-memory simulation state.
    state: Mutex<MockState>,
}

/// Creates a default [`MockDriver`] by delegating to [`MockDriver::new`].
///
/// # Returns
/// - An empty [`MockDriver`] configured with a `1920x1080` primary display and granted
///   permissions.
impl Default for MockDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl MockDriver {
    /// Creates an empty [`MockDriver`] configured with a default `1920x1080` primary display
    /// at `1.0x` scale factor (`"mock-display-1"`).
    ///
    /// Initializes `next_snapshot_id` to `1`, enables both simulated accessibility and input
    /// injection permissions, and uses default [`AccessControlPolicy`] and [`HandleRegistry`]
    /// settings.
    ///
    /// # Returns
    /// - A ready-to-use [`MockDriver`] with no staged windows or nodes.
    #[must_use]
    pub fn new() -> Self {
        let primary_bounds = BoundingBox::from_physical(0, 0, 1920, 1080, 1.0);
        let default_display = DisplayInfo {
            id: "mock-display-1".into(),
            bounds: primary_bounds,
            scale_factor: 1.0,
            is_primary: true,
        };

        Self {
            state: Mutex::new(MockState {
                next_snapshot_id: 1,
                accessibility_granted: true,
                input_injection_available: true,
                displays: vec![default_display],
                windows: Vec::new(),
                raw_roots: Vec::new(),
                policy: AccessControlPolicy::default(),
                registry: HandleRegistry::default(),
                subscribers: Vec::new(),
                recorded_actions: Vec::new(),
            }),
        }
    }

    /// Replaces the mock top-level window metadata and raw unpruned UI tree roots.
    ///
    /// Subsequent calls to `capture_snapshot`, `query_nodes`, and `execute_action` operate on
    /// the newly staged scene.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `windows`: Replacement [`WindowContext`] list.
    /// - `raw_roots`: Replacement unpruned [`UiNode`] roots.
    pub fn set_scene(&self, windows: Vec<WindowContext>, raw_roots: Vec<UiNode>) {
        let mut guard = self.lock_state();
        guard.windows = windows;
        guard.raw_roots = raw_roots;
    }

    /// Configures the simulated OS accessibility and synthetic input-injection permissions
    /// reported by [`PlatformDriver::check_permissions`].
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `accessibility_granted`: Whether simulated accessibility API access is enabled.
    /// - `input_injection_available`: Whether simulated mouse/keyboard injection is allowed.
    pub fn set_permissions(&self, accessibility_granted: bool, input_injection_available: bool) {
        let mut guard = self.lock_state();
        guard.accessibility_granted = accessibility_granted;
        guard.input_injection_available = input_injection_available;
    }

    /// Overrides the [`AccessControlPolicy`] enforced during mock capture and actuation.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `policy`: Replacement security and access control policy.
    pub fn set_policy(&self, policy: AccessControlPolicy) {
        self.lock_state().policy = policy;
    }

    /// Returns a cloned snapshot of all [`Action`] payloads executed against this mock driver
    /// in chronological order.
    ///
    /// Useful in tests for asserting which actions were dispatched and in what sequence.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    ///
    /// # Returns
    /// - A `Vec<Action>` containing copies of all recorded actions.
    #[must_use]
    pub fn recorded_actions(&self) -> Vec<Action> {
        self.lock_state().recorded_actions.clone()
    }

    /// Broadcasts a synthetic [`UiEvent`] to all active [`EventStream`] subscribers.
    ///
    /// Retains only subscribers whose [`EventPublisher::publish`] call returns `true`,
    /// automatically pruning disconnected or filtered-out publishers? Wait: actually
    /// `publish` returns `false` for filtered-out events too, so note that behavior clearly:
    /// any publisher for which `publish` returns `false` is removed from `subscribers`.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `event`: Synthetic [`UiEvent`] to clone and broadcast.
    pub fn emit_event(&self, event: UiEvent) {
        let mut guard = self.lock_state();
        guard.subscribers.retain(|pub_tx| pub_tx.publish(event.clone()));
    }

    /// Acquires the internal [`MockState`] mutex guard, recovering transparently if the mutex
    /// was poisoned by an earlier panic.
    ///
    /// Uses `unwrap_or_else(std::sync::PoisonError::into_inner)` so subsequent test steps or
    /// cleanup assertions do not cascade-panic on a poisoned lock.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    ///
    /// # Returns
    /// - A [`MutexGuard`] granting exclusive access to [`MockState`].
    fn lock_state(&self) -> MutexGuard<'_, MockState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl PlatformDriver for MockDriver {
    /// Returns the static mock platform identifier `"mock"`.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    ///
    /// # Returns
    /// - The static string `"mock"`.
    fn platform_name(&self) -> &'static str {
        "mock"
    }

    /// Returns a [`PermissionReport`] reflecting the currently configured simulated
    /// accessibility and input-injection permissions.
    ///
    /// Appends human-readable diagnostic messages when either simulated permission is disabled
    /// and clones the active mock display list into the report.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    ///
    /// # Returns
    /// - `Ok(PermissionReport)` describing mock permission state, diagnostics, and displays.
    fn check_permissions(&self) -> OptikosResult<PermissionReport> {
        let guard = self.lock_state();
        let mut diagnostics = Vec::new();
        if !guard.accessibility_granted {
            diagnostics.push("Mock accessibility permission disabled".into());
        }
        if !guard.input_injection_available {
            diagnostics.push("Mock input injection disabled".into());
        }

        Ok(PermissionReport {
            platform: "mock",
            accessibility_granted: guard.accessibility_granted,
            input_injection_available: guard.input_injection_available,
            diagnostics,
            displays: guard.displays.clone(),
        })
    }

    /// Captures a normalized, hashed [`UiSnapshot`] from the currently staged mock scene.
    ///
    /// Validates simulated accessibility permissions, enforces the active
    /// [`AccessControlPolicy`] on the primary window's process name (clearing roots and
    /// marking windows `access_blocked` when denied), runs [`sanitize_and_redact_tree`],
    /// prunes and numbers nodes via [`prune_and_number_roots`], assigns deterministic
    /// `stable_hash` values via [`assign_tree_hashes`], and inserts the snapshot into the
    /// internal [`HandleRegistry`].
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `scope`: Requested [`CaptureScope`] recorded on the returned snapshot.
    /// - `options`: [`SnapshotOptions`] clamped before pruning and traversal.
    ///
    /// # Returns
    /// - `Ok(UiSnapshot)` containing the processed mock scene and capture metrics.
    /// - `Err(OptikosError::AccessibilityPermissionDenied)` when simulated accessibility
    ///   permission is disabled.
    fn capture_snapshot(
        &self,
        scope: &CaptureScope,
        options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot> {
        let start = Instant::now();
        let clamped_opts = options.clone().clamped();
        let mut guard = self.lock_state();

        if !guard.accessibility_granted {
            return Err(OptikosError::AccessibilityPermissionDenied {
                guidance: "Enable mock accessibility permission via MockDriver::set_permissions".into(),
            });
        }

        let snapshot_id = guard.next_snapshot_id;
        guard.next_snapshot_id = guard.next_snapshot_id.saturating_add(1);

        let mut roots = guard.raw_roots.clone();
        let raw_nodes_visited: usize = roots.iter().map(UiNode::subtree_len).sum();

        let primary_process = guard
            .windows
            .first()
            .map_or("mock.exe", |w| w.process_name.as_str())
            .to_owned();

        // Check process access policy
        if !guard.policy.can_perceive(&primary_process) {
            for win in &mut guard.windows {
                win.access_blocked = true;
            }
            roots.clear();
        }

        // Sanitize, redact passwords, prune noise, and assign deterministic hashes
        sanitize_and_redact_tree(&mut roots, &guard.policy);
        let mut stats = CaptureStats {
            raw_nodes_visited,
            ..CaptureStats::default()
        };
        prune_and_number_roots(&mut roots, &clamped_opts, &mut stats);

        let mut used_hashes = HashSet::new();
        assign_tree_hashes(&mut roots, &primary_process, &mut used_hashes);

        stats.capture_duration_ms = u64::try_from(start.elapsed().as_millis()).unwrap_or(0);

        let mut snapshot = UiSnapshot::new(snapshot_id, now_epoch_ms(), "mock", scope.clone());
        snapshot.displays = guard.displays.clone();
        snapshot.windows = guard.windows.clone();
        snapshot.roots = roots;
        snapshot.stats = stats;

        guard.registry.insert(snapshot.clone());
        Ok(snapshot)
    }

    /// Captures a fresh mock snapshot for `scope` and evaluates `query` against it.
    ///
    /// Delegates snapshot creation to [`PlatformDriver::capture_snapshot`] so pruning,
    /// redaction, and hashing rules match normal captures, then clones all nodes matching
    /// [`SelectorQuery::evaluate`].
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `scope`: Target [`CaptureScope`] to snapshot and search.
    /// - `query`: [`SelectorQuery`] predicate to evaluate.
    /// - `options`: [`SnapshotOptions`] passed through to `capture_snapshot`.
    ///
    /// # Returns
    /// - `Ok(Vec<UiNode>)` containing cloned matching nodes (possibly empty).
    /// - `Err(OptikosError)` if snapshot capture fails.
    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>> {
        let snapshot = self.capture_snapshot(scope, options)?;
        Ok(query.evaluate(&snapshot).into_iter().cloned().collect())
    }

    /// Executes an [`Action`] against the in-memory mock scene, recording it and applying
    /// deterministic state mutations.
    ///
    /// Appends `action` to `recorded_actions`, verifies actuation permission via
    /// `AccessControlPolicy::check_actuation`, resolves optional targets through
    /// `HandleRegistry::resolve_target`, rejects controls marked [`Capabilities::DISABLED`],
    /// delegates mutation and event synthesis to `apply_mock_mutation`, and broadcasts any
    /// emitted events to active subscribers.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `action`: Canonical [`Action`] command to record and apply.
    /// - `options`: Execution guards including `expected_snapshot_id`, `allow_first_match`,
    ///   and `force_hardware`.
    ///
    /// # Returns
    /// - `Ok(ActionOutcome)` containing the execution status, optional
    ///   [`ResolvedTargetInfo`], and elapsed time in milliseconds.
    /// - `Err(OptikosError)` if policy denies actuation, target resolution fails, the target
    ///   is disabled, or the mutation fails.
    fn execute_action(
        &self,
        action: &Action,
        options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome> {
        let start = Instant::now();
        let mut guard = self.lock_state();
        guard.recorded_actions.push(action.clone());

        let primary_process = guard
            .windows
            .first()
            .map_or("mock.exe", |w| w.process_name.as_str())
            .to_owned();
        guard.policy.check_actuation(&primary_process)?;

        let Some(target) = action.target() else {
            return Ok(ActionOutcome {
                status: if options.force_hardware {
                    ExecutionStatus::ExecutedHardwareFallback
                } else {
                    ExecutionStatus::ExecutedSemantic
                },
                resolved_target: None,
                elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
            });
        };

        let resolved = guard.registry.resolve_target(
            target,
            options.expected_snapshot_id,
            options.allow_first_match,
        )?;

        if resolved.capabilities.contains(Capabilities::DISABLED) {
            return Err(OptikosError::InvalidControlState {
                ref_id: resolved.ref_id,
                role: resolved.role.to_string(),
                action: action.verb_tag().into(),
                reason: "control has Capabilities::DISABLED".into(),
            });
        }

        // Apply deterministic state mutations to `raw_roots` matching by name/role
        let mut status = if options.force_hardware {
            ExecutionStatus::ExecutedHardwareFallback
        } else {
            ExecutionStatus::ExecutedSemantic
        };

        let target_name = resolved.name.clone();
        let target_role = resolved.role;
        let window_id = guard.windows.first().map_or(0, |w| w.window_id);
        let mut emitted_events = Vec::new();

        apply_mock_mutation(
            &mut guard.raw_roots,
            target_role,
            target_name.as_deref(),
            resolved.stable_hash,
            window_id,
            action,
            &mut status,
            &mut emitted_events,
        )?;

        for ev in emitted_events {
            guard.subscribers.retain(|pub_tx| pub_tx.publish(ev.clone()));
        }

        Ok(ActionOutcome {
            status,
            resolved_target: Some(ResolvedTargetInfo {
                ref_id: resolved.ref_id,
                stable_hash: resolved.stable_hash,
            }),
            elapsed_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(0),
        })
    }

    /// Resolves the deepest node in the latest cached snapshot whose physical bounding box
    /// contains `point`.
    ///
    /// Traverses `registry.latest()` in pre-order via `for_each_node`, overwriting `hit` on
    /// each match so the last (deepest) overlapping descendant wins.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `point`: Physical screen coordinate to test against node bounds.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` for the deepest matching node, or `Ok(None)` if no snapshot is
    ///   cached or no node bounds contain `point`.
    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>> {
        let guard = self.lock_state();
        let Some(latest) = guard.registry.latest() else {
            return Ok(None);
        };

        // Deepest node in pre-order whose physical bounding box contains `point`.
        let mut hit: Option<UiNode> = None;
        latest.for_each_node(|node| {
            if let Some(bounds) = &node.bounds {
                if bounds.contains_point(point.x, point.y) {
                    hit = Some(node.clone());
                }
            }
        });
        Ok(hit)
    }

    /// Opens a bounded [`EventStream`] registered to receive synthetic events emitted by
    /// [`MockDriver::emit_event`] or action mutations.
    ///
    /// Uses [`DEFAULT_EVENT_CHANNEL_CAPACITY`] for the underlying channel and appends the
    /// paired [`EventPublisher`] to the mock driver's subscriber list.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `filter`: [`EventFilter`] applied to events published on this subscription.
    ///
    /// # Returns
    /// - `Ok(EventStream)` ready to receive matching mock [`UiEvent`] items.
    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream> {
        let (publisher, stream) = EventStream::bounded(DEFAULT_EVENT_CHANNEL_CAPACITY, filter);
        self.lock_state().subscribers.push(publisher);
        Ok(stream)
    }

    /// Clears all cached snapshots from the mock driver's internal [`HandleRegistry`].
    ///
    /// Leaves the staged `raw_roots`, `windows`, and `recorded_actions` intact.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    fn clear_cache(&self) {
        self.lock_state().registry.clear();
    }

    /// Attempts to resolve `target` against the mock driver's [`HandleRegistry`] using
    /// `expected_snapshot_id = None` and `allow_first_match = true`.
    ///
    /// Converts `OptikosError::ElementNotFound` into `Ok(None)` while propagating all other
    /// resolution errors.
    ///
    /// # Inputs
    /// - `&self`: The [`MockDriver`] instance.
    /// - `target`: [`NodeTarget`] descriptor to resolve.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` if matched, `Ok(None)` if not found, or `Err(OptikosError)` for
    ///   stale references, invalid selectors, or other lookup failures.
    fn resolve_target(&self, target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        let guard = self.lock_state();
        match guard.registry.resolve_target(target, None, true) {
            Ok(node) => Ok(Some(node)),
            Err(OptikosError::ElementNotFound { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }
}

/// Recursively locates the first node matching `(target_role, target_name)` and applies a
/// deterministic in-memory mutation for `action`.
///
/// Handles state transitions and optional synthetic event generation:
/// - `Action::Toggle`: Flips or sets `CHECKED` and `NodeValue::Toggle`, marks
///   `NoOpAlreadyInTargetState` when unchanged, and emits `UiEvent::PropertyChanged` for
///   `Capabilities`.
/// - `Action::SetText` / `AppendText` / `ClearText`: Updates `NodeValue::Text`, enforces
///   password redaction via `enforce_password_redaction`, and emits `PropertyChanged` for
///   `SetText`.
/// - `Action::SetRangeValue`: Writes `NodeValue::Range` normalized to `0.0..=100.0`.
/// - `Action::Select` / `Expand` / `Collapse`: Updates `SELECTED` or `EXPANDED`, setting
///   `NoOpAlreadyInTargetState` when already in the requested state.
/// - `Action::Focus`: Sets `FOCUSED` and emits `UiEvent::FocusChanged`.
/// - Other action variants succeed without mutating the mock node.
///
/// # Inputs
/// - `nodes`: Mutable slice of raw [`UiNode`] trees to search and mutate.
/// - `target_role`: Semantic [`crate::role::Role`] used to match the target node.
/// - `target_name`: Optional accessible name used alongside `target_role` to match the
///   target node.
/// - `stable_hash`: Pre-resolved 64-bit hash attached to emitted events.
/// - `window_id`: Owning window identifier attached to emitted events.
/// - `action`: Canonical [`Action`] to simulate.
/// - `status`: Mutable [`ExecutionStatus`] updated to `NoOpAlreadyInTargetState` for
///   idempotent no-ops.
/// - `events`: Output vector receiving synthetic [`UiEvent`] items generated by the
///   mutation.
///
/// # Returns
/// - `Ok(true)` if a matching node was found and mutated; `Ok(false)` otherwise.
#[allow(clippy::too_many_arguments)]
fn apply_mock_mutation(
    nodes: &mut [UiNode],
    target_role: crate::role::Role,
    target_name: Option<&str>,
    stable_hash: u64,
    window_id: u64,
    action: &Action,
    status: &mut ExecutionStatus,
    events: &mut Vec<UiEvent>,
) -> OptikosResult<bool> {
    for node in nodes.iter_mut() {
        if node.role == target_role && node.name.as_deref() == target_name {
            match action {
                Action::Toggle { desired_state, .. } => {
                    let currently_checked = node.capabilities.contains(Capabilities::CHECKED);
                    let next_checked = match desired_state {
                        Some(ToggleState::On) => true,
                        Some(ToggleState::Off) => false,
                        _ => !currently_checked,
                    };
                    if next_checked == currently_checked {
                        *status = ExecutionStatus::NoOpAlreadyInTargetState;
                    } else if next_checked {
                        node.capabilities.insert(Capabilities::CHECKED);
                        node.value = Some(NodeValue::Toggle(ToggleState::On));
                    } else {
                        node.capabilities.remove(Capabilities::CHECKED);
                        node.value = Some(NodeValue::Toggle(ToggleState::Off));
                    }
                    events.push(UiEvent::PropertyChanged {
                        timestamp_ms: now_epoch_ms(),
                        window_id,
                        stable_hash,
                        property: ChangedProperty::Capabilities(node.capabilities),
                    });
                }
                Action::SetText {
                    text, clear_first, ..
                } => {
                    let next_text = if *clear_first {
                        text.clone()
                    } else {
                        let existing = node
                            .value
                            .as_ref()
                            .and_then(NodeValue::as_text)
                            .unwrap_or("");
                        format!("{existing}{text}")
                    };
                    node.value = Some(NodeValue::text(next_text));
                    node.enforce_password_redaction();
                    events.push(UiEvent::PropertyChanged {
                        timestamp_ms: now_epoch_ms(),
                        window_id,
                        stable_hash,
                        property: ChangedProperty::Value(node.value.clone()),
                    });
                }
                Action::AppendText { text, .. } => {
                    let existing = node
                        .value
                        .as_ref()
                        .and_then(NodeValue::as_text)
                        .unwrap_or("");
                    node.value = Some(NodeValue::text(format!("{existing}{text}")));
                    node.enforce_password_redaction();
                }
                Action::ClearText { .. } => {
                    node.value = Some(NodeValue::text(""));
                    node.enforce_password_redaction();
                }
                Action::SetRangeValue { value, .. } => {
                    node.value = Some(NodeValue::Range {
                        current: *value,
                        min: 0.0,
                        max: 100.0,
                        step: None,
                    });
                }
                Action::Select { .. } => {
                    if node.capabilities.contains(Capabilities::SELECTED) {
                        *status = ExecutionStatus::NoOpAlreadyInTargetState;
                    } else {
                        node.capabilities.insert(Capabilities::SELECTED);
                    }
                }
                Action::Expand { .. } => {
                    if node.capabilities.contains(Capabilities::EXPANDED) {
                        *status = ExecutionStatus::NoOpAlreadyInTargetState;
                    } else {
                        node.capabilities.insert(Capabilities::EXPANDED);
                    }
                }
                Action::Collapse { .. } => {
                    if !node.capabilities.contains(Capabilities::EXPANDED) {
                        *status = ExecutionStatus::NoOpAlreadyInTargetState;
                    } else {
                        node.capabilities.remove(Capabilities::EXPANDED);
                    }
                }
                Action::Focus { .. } => {
                    node.capabilities.insert(Capabilities::FOCUSED);
                    events.push(UiEvent::FocusChanged {
                        timestamp_ms: now_epoch_ms(),
                        window_id,
                        node: EventNodeSummary::from(&*node),
                        previous_hash: None,
                    });
                }
                _ => {}
            }
            return Ok(true);
        }

        if apply_mock_mutation(
            &mut node.children,
            target_role,
            target_name,
            stable_hash,
            window_id,
            action,
            status,
            events,
        )? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Returns the current wall-clock time as milliseconds elapsed since `UNIX_EPOCH`.
///
/// Falls back to `0` if the system clock precedes the Unix epoch, and saturates to
/// `u64::MAX` if the millisecond count overflows `u64`.
///
/// # Returns
/// - Current timestamp in Unix epoch milliseconds (`u64`).
fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Unit tests verifying [`MockDriver`] end-to-end snapshot capture, target resolution,
/// and semantic action execution workflows.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::role::Role;

    /// Verifies a complete capture → actuate → recapture cycle on [`MockDriver`].
    ///
    /// Stages a synthetic `"Settings"` window (`settings.exe`, `800×600`) containing a
    /// toggleable `"Dark Mode"` checkbox, then asserts that:
    /// 1. The first [`PlatformDriver::capture_snapshot`] assigns `ref_id = 2` to the checkbox.
    /// 2. [`PlatformDriver::execute_action`] with `Action::Toggle` (`desired_state: Some(On)`)
    ///    and `expected_snapshot_id` set to `snap1.snapshot_id` succeeds with
    ///    [`ExecutionStatus::ExecutedSemantic`].
    /// 3. A subsequent snapshot reflects [`Capabilities::CHECKED`] on the checkbox.
    #[test]
    fn end_to_end_capture_query_actuate_and_diff_workflow() {
        let driver = MockDriver::new();
        let win_bounds = BoundingBox::from_physical(0, 0, 800, 600, 1.0);
        let window = WindowContext {
            window_id: 0x101,
            pid: 4242,
            process_name: "settings.exe".into(),
            title: "Settings".into(),
            bounds: win_bounds,
            is_focused: true,
            z_order: 0,
            access_blocked: false,
        };

        let mut root = UiNode::new(Role::Window, Capabilities::empty());
        root.name = Some("Settings".into());
        root.bounds = Some(win_bounds);

        let mut chk = UiNode::new(
            Role::CheckBox,
            Capabilities::TOGGLEABLE | Capabilities::FOCUSABLE,
        );
        chk.name = Some("Dark Mode".into());
        chk.bounds = Some(BoundingBox::from_physical(40, 80, 180, 28, 1.0));
        root.children.push(chk);

        driver.set_scene(vec![window], vec![root]);

        let snap1 = driver
            .capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())
            .unwrap();
        assert_eq!(snap1.roots[0].children[0].ref_id, 2);

        let outcome = driver
            .execute_action(
                &Action::Toggle {
                    target: NodeTarget::RefId(2),
                    desired_state: Some(ToggleState::On),
                },
                &ActionOptions {
                    expected_snapshot_id: Some(snap1.snapshot_id),
                    ..ActionOptions::default()
                },
            )
            .unwrap();
        assert_eq!(outcome.status, ExecutionStatus::ExecutedSemantic);

        let snap2 = driver
            .capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())
            .unwrap();
        assert!(snap2.roots[0].children[0]
            .capabilities
            .contains(Capabilities::CHECKED));
    }
}