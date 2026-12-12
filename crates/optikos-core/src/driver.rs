use serde::{Deserialize, Serialize};

use crate::action::{Action, ActionOptions, ActionOutcome};
use crate::error::OptikosResult;
use crate::event::{EventFilter, EventStream};
use crate::geometry::{DisplayInfo, Point};
use crate::node::UiNode;
use crate::query::{NodeTarget, SelectorQuery};
use crate::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};

/// OS accessibility readiness and permission diagnostic report returned by
/// `PlatformDriver::check_permissions` (`optikos doctor`, SPEC §2.3, §9.3.A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PermissionReport {
    /// Target OS identifier (`"windows"`, `"linux"`, `"macos"`, or `"mock"`).
    pub platform: &'static str,
    /// `true` if the host process has OS accessibility API access enabled.
    pub accessibility_granted: bool,
    /// `true` if synthetic mouse/keyboard hardware fallback is permitted in this session.
    pub input_injection_available: bool,
    /// Human-readable remediation steps when permissions or bus connections are missing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
    /// Detected active monitor layout and DPI scale factors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub displays: Vec<DisplayInfo>,
}

/// Abstract cross-platform OS accessibility perception and actuation contract
/// implemented by `optikos-win`, `optikos-linux`, `optikos-mac`, and `MockDriver` (SPEC §2.3).
pub trait PlatformDriver: Send + Sync {
    /// Returns the static platform identifier (`"windows"`, `"linux"`, `"macos"`, or `"mock"`).
    fn platform_name(&self) -> &'static str;

    /// Verifies OS-level accessibility permissions, IPC bus readiness, and display DPI topology.
    fn check_permissions(&self) -> OptikosResult<PermissionReport>;

    /// Traverses and extracts a normalized semantic UI tree for the given `scope` and `options`.
    fn capture_snapshot(
        &self,
        scope: &CaptureScope,
        options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot>;

    /// Evaluates a `SelectorQuery` against the target `scope`, returning matching nodes.
    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>>;

    /// Dispatches a semantic pattern action or hardware fallback against a resolved target.
    fn execute_action(
        &self,
        action: &Action,
        options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome>;

    /// Resolves the topmost exposed UI element at physical screen coordinates `point`
    /// to detect modal or Z-order window occlusion (SPEC §2.3, §6.2.B).
    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>>;

    /// Opens a bounded real-time stream of native OS accessibility events matching `filter`.
    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream>;

    /// Releases any retained native OS element handles held by the driver cache (SPEC §5.4.A).
    fn clear_cache(&self) {}

    /// Optional hook allowing drivers to resolve a `NodeTarget` directly against live state.
    fn resolve_target(&self, _target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        Ok(None)
    }
}