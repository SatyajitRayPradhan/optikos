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

#[derive(Debug)]
struct MockState {
    next_snapshot_id: u64,
    accessibility_granted: bool,
    input_injection_available: bool,
    displays: Vec<DisplayInfo>,
    windows: Vec<WindowContext>,
    raw_roots: Vec<UiNode>,
    policy: AccessControlPolicy,
    registry: HandleRegistry,
    subscribers: Vec<EventPublisher>,
    recorded_actions: Vec<Action>,
}

/// Deterministic, thread-safe in-memory `PlatformDriver` for headless unit/integration
/// testing, selector verification, and action replay (SPEC §10.1).
#[derive(Debug)]
pub struct MockDriver {
    state: Mutex<MockState>,
}

impl Default for MockDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl MockDriver {
    /// Creates an empty `MockDriver` with a default `1920x1080` primary display.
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

    /// Replaces the mock window metadata and raw unpruned UI tree roots.
    pub fn set_scene(&self, windows: Vec<WindowContext>, raw_roots: Vec<UiNode>) {
        let mut guard = self.lock_state();
        guard.windows = windows;
        guard.raw_roots = raw_roots;
    }

    /// Configures simulated OS accessibility and input-injection permissions.
    pub fn set_permissions(&self, accessibility_granted: bool, input_injection_available: bool) {
        let mut guard = self.lock_state();
        guard.accessibility_granted = accessibility_granted;
        guard.input_injection_available = input_injection_available;
    }

    /// Overrides the `AccessControlPolicy` enforced during mock capture and actuation.
    pub fn set_policy(&self, policy: AccessControlPolicy) {
        self.lock_state().policy = policy;
    }

    /// Returns a snapshot of all `Action` payloads executed against this mock driver.
    #[must_use]
    pub fn recorded_actions(&self) -> Vec<Action> {
        self.lock_state().recorded_actions.clone()
    }

    /// Broadcasts a synthetic `UiEvent` to all active `EventStream` subscribers.
    pub fn emit_event(&self, event: UiEvent) {
        let mut guard = self.lock_state();
        guard.subscribers.retain(|pub_tx| pub_tx.publish(event.clone()));
    }

    fn lock_state(&self) -> MutexGuard<'_, MockState> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl PlatformDriver for MockDriver {
    fn platform_name(&self) -> &'static str {
        "mock"
    }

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

    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream> {
        let (publisher, stream) = EventStream::bounded(DEFAULT_EVENT_CHANNEL_CAPACITY, filter);
        self.lock_state().subscribers.push(publisher);
        Ok(stream)
    }

    fn clear_cache(&self) {
        self.lock_state().registry.clear();
    }

    fn resolve_target(&self, target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        let guard = self.lock_state();
        match guard.registry.resolve_target(target, None, true) {
            Ok(node) => Ok(Some(node)),
            Err(OptikosError::ElementNotFound { .. }) => Ok(None),
            Err(other) => Err(other),
        }
    }
}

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

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::role::Role;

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