pub mod actions;
pub mod ax_map;
pub mod ax_sys;
pub mod events;
pub mod tree;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use optikos_core::action::{Action, ActionOptions, ActionOutcome};
use optikos_core::driver::{PermissionReport, PlatformDriver};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{EventFilter, EventStream};
use optikos_core::geometry::Point;
use optikos_core::node::UiNode;
use optikos_core::query::{NodeTarget, SelectorQuery};
use optikos_core::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};

/// macOS Accessibility (`AXUIElement` + `CGEvent`) platform driver (SPEC §10.3).
pub struct MacDriver {
    next_snapshot_id: AtomicU64,
    last_snapshot: Mutex<Option<UiSnapshot>>,
}

impl MacDriver {
    /// Initializes a new `MacDriver` instance.
    pub fn new() -> OptikosResult<Self> {
        Ok(Self {
            next_snapshot_id: AtomicU64::new(1),
            last_snapshot: Mutex::new(None),
        })
    }

    fn resolve_node_from_cache(&self, target: &NodeTarget) -> OptikosResult<UiNode> {
        match target {
            NodeTarget::RefId(ref_id) => {
                let current_id = self.next_snapshot_id.load(Ordering::Relaxed).saturating_sub(1);
                let guard = self
                    .last_snapshot
                    .lock()
                    .map_err(|_| OptikosError::Driver("snapshot lock poisoned".into()))?;
                let snap = guard.as_ref().ok_or_else(|| OptikosError::ElementNotFound {
                    target: format!("@{ref_id} (no snapshot captured yet)"),
                })?;
                find_node_by_ref(&snap.roots, *ref_id).ok_or(OptikosError::StaleRef {
                    snapshot_id: snap.snapshot_id,
                    ref_id: *ref_id,
                    current_snapshot_id: current_id,
                })
            }
            NodeTarget::StableHash(hash) => {
                if let Ok(guard) = self.last_snapshot.lock() {
                    if let Some(snap) = guard.as_ref() {
                        if let Some(found) = find_node_by_hash(&snap.roots, *hash) {
                            return Ok(found);
                        }
                    }
                }
                let fresh = self.capture_snapshot(
                    &CaptureScope::ActiveWindow,
                    &SnapshotOptions::default(),
                )?;
                find_node_by_hash(&fresh.roots, *hash).ok_or_else(|| OptikosError::ElementNotFound {
                    target: format!("#{hash:016x}"),
                })
            }
            NodeTarget::Query(query) => {
                let mut matches = self.query_nodes(
                    &CaptureScope::ActiveWindow,
                    query,
                    &SnapshotOptions::default(),
                )?;
                match matches.len() {
                    0 => Err(OptikosError::ElementNotFound {
                        target: query.raw.clone(),
                    }),
                    1 => Ok(matches.remove(0)),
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
    fn platform_name(&self) -> &'static str {
        "macos"
    }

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
        let snap = crate::tree::capture_mac_snapshot(id, scope, options)?;
        if let Ok(mut guard) = self.last_snapshot.lock() {
            *guard = Some(snap.clone());
        }
        Ok(snap)
    }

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

    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>> {
        let snap = self.capture_snapshot(scope, options)?;
        Ok(query.evaluate(&snap).into_iter().cloned().collect())
    }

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
        crate::actions::execute_mac_action(action, options.force_hardware, |target| {
            self.resolve_node_from_cache(target)
        })
    }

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

    #[cfg(target_os = "macos")]
    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>> {
        crate::tree::mac_hit_test(point)
    }

    #[cfg(not(target_os = "macos"))]
    fn hit_test(&self, _point: Point) -> OptikosResult<Option<UiNode>> {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "MacDriver::hit_test".into(),
            reason: "MacDriver requires macOS".into(),
        })
    }

    #[cfg(target_os = "macos")]
    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream> {
        crate::events::subscribe_mac_events(filter)
    }

    #[cfg(not(target_os = "macos"))]
    fn subscribe_events(&self, _filter: EventFilter) -> OptikosResult<EventStream> {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "MacDriver::subscribe_events".into(),
            reason: "MacDriver requires macOS".into(),
        })
    }

    fn clear_cache(&self) {
        if let Ok(mut guard) = self.last_snapshot.lock() {
            *guard = None;
        }
        #[cfg(target_os = "macos")]
        crate::actions::clear_mac_handle_cache();
    }

    fn resolve_target(&self, target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        match self.resolve_node_from_cache(target) {
            Ok(node) => Ok(Some(node)),
            Err(OptikosError::ElementNotFound { .. } | OptikosError::StaleRef { .. }) => Ok(None),
            Err(err) => Err(err),
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::MacDriver;
    use crate::ax_map::{infer_ax_capabilities, is_sensitive_ax_field, map_ax_role};
    use optikos_core::capabilities::Capabilities;
    use optikos_core::driver::PlatformDriver;
    use optikos_core::role::Role;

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