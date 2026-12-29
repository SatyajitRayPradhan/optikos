//! Cross-platform OS accessibility driver contract and permission reporting schemas.
//!
//! Defines the [`PlatformDriver`] trait implemented by native OS backends (`optikos-win`,
//! `optikos-linux`, `optikos-mac`) and the headless [`crate::mock::MockDriver`], along
//! with [`PermissionReport`] for readiness diagnostics (`optikos doctor`).

use serde::{Deserialize, Serialize};

use crate::action::{Action, ActionOptions, ActionOutcome};
use crate::error::OptikosResult;
use crate::event::{EventFilter, EventStream};
use crate::geometry::{DisplayInfo, Point};
use crate::node::UiNode;
use crate::query::{NodeTarget, SelectorQuery};
use crate::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};

/// OS accessibility readiness and permission diagnostic report returned by
/// [`PlatformDriver::check_permissions`] (`optikos doctor`).
///
/// Summarizes whether the host process can query accessibility trees and inject synthetic
/// input, alongside remediation guidance and the active display DPI topology.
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

/// Abstract cross-platform OS accessibility perception and actuation contract implemented
/// by `optikos-win`, `optikos-linux`, `optikos-mac`, and [`crate::mock::MockDriver`].
///
/// Requires `Send + Sync` so driver instances can be shared safely across CLI runners,
/// event loops, and FFI boundaries.
pub trait PlatformDriver: Send + Sync {
    /// Returns the static identifier for this driver's target platform.
    ///
    /// Typically one of `"windows"`, `"linux"`, `"macos"`, or `"mock"`. Used in snapshot
    /// metadata, diagnostic reports, and error messages.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    ///
    /// # Returns
    /// - A static string slice naming the platform.
    fn platform_name(&self) -> &'static str;

    /// Verifies OS-level accessibility permissions, IPC bus readiness, and display DPI
    /// topology.
    ///
    /// Called by diagnostic workflows (such as `optikos doctor`) before attempting tree
    /// capture or input synthesis.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    ///
    /// # Returns
    /// - `Ok(PermissionReport)` describing current access status, diagnostics, and active
    ///   displays.
    /// - `Err(OptikosError)` if probing platform permissions or display metadata fails.
    fn check_permissions(&self) -> OptikosResult<PermissionReport>;

    /// Traverses and extracts a normalized semantic UI tree for the given `scope` and
    /// `options`.
    ///
    /// Implementations typically apply pruning, deterministic hashing, and secret redaction
    /// before returning the resulting [`UiSnapshot`].
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    /// - `scope`: Target capture scope (for example, active window or full desktop).
    /// - `options`: Depth, timeout, pruning, and redaction settings.
    ///
    /// # Returns
    /// - `Ok(UiSnapshot)` containing the captured window contexts, normalized node trees, and
    ///   capture statistics.
    /// - `Err(OptikosError)` if capture fails or times out.
    fn capture_snapshot(
        &self,
        scope: &CaptureScope,
        options: &SnapshotOptions,
    ) -> OptikosResult<UiSnapshot>;

    /// Evaluates a [`SelectorQuery`] against the target `scope`, returning all matching
    /// [`UiNode`] entries.
    ///
    /// Drivers may satisfy this by capturing a snapshot internally and running
    /// [`SelectorQuery::evaluate`], or by using a native platform-accelerated search path.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    /// - `scope`: Target capture scope to search.
    /// - `query`: Compiled selector expression to evaluate.
    /// - `options`: Snapshot capture options controlling traversal bounds.
    ///
    /// # Returns
    /// - `Ok(Vec<UiNode>)` containing every node matching `query` (possibly empty).
    /// - `Err(OptikosError)` if capture or query evaluation fails.
    fn query_nodes(
        &self,
        scope: &CaptureScope,
        query: &SelectorQuery,
        options: &SnapshotOptions,
    ) -> OptikosResult<Vec<UiNode>>;

    /// Dispatches a semantic control pattern action or Tier 2 hardware fallback against a
    /// resolved target.
    ///
    /// Respects guard and dispatch flags in `options`, including stale-snapshot verification
    /// (`expected_snapshot_id`), semantic-only or hardware-only overrides, auto-scrolling, and
    /// post-action settlement.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    /// - `action`: Canonical [`Action`] command to execute.
    /// - `options`: Execution guards, scrolling options, and [`crate::action::SettlePolicy`].
    ///
    /// # Returns
    /// - `Ok(ActionOutcome)` summarizing the dispatch tier used, optional resolved target
    ///   metadata, and elapsed duration.
    /// - `Err(OptikosError)` if target resolution fails, a guard rejects the action, or OS
    ///   execution returns an error.
    fn execute_action(
        &self,
        action: &Action,
        options: &ActionOptions,
    ) -> OptikosResult<ActionOutcome>;

    /// Resolves the topmost exposed UI element at physical screen coordinates `point`.
    ///
    /// Used to detect modal overlays or Z-order window occlusion before issuing raw pointer
    /// synthesis or verifying visual click targets.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    /// - `point`: Physical screen coordinate to probe.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` for the topmost element at `point`, or `Ok(None)` if no element
    ///   occupies that coordinate.
    /// - `Err(OptikosError)` if the OS hit-test query fails.
    fn hit_test(&self, point: Point) -> OptikosResult<Option<UiNode>>;

    /// Opens a bounded real-time stream of native OS accessibility events matching `filter`.
    ///
    /// Allows callers to react to UI focus shifts, structure mutations, or window lifecycle
    /// changes without polling full snapshots.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    /// - `filter`: [`EventFilter`] restricting which event kinds and scopes are forwarded.
    ///
    /// # Returns
    /// - `Ok(EventStream)` yielding matching accessibility events.
    /// - `Err(OptikosError)` if the platform event listener cannot be registered.
    fn subscribe_events(&self, filter: EventFilter) -> OptikosResult<EventStream>;

    /// Releases any retained native OS element handles or cached snapshots held by the driver.
    ///
    /// The default implementation is a no-op for stateless drivers; stateful drivers should
    /// override this to drop their internal [`crate::cache::HandleRegistry`] or platform
    /// handle tables immediately.
    ///
    /// # Inputs
    /// - `&mut` not required; `&self` allows clearing interior-mutable driver caches safely.
    fn clear_cache(&self) {}

    /// Optional hook allowing drivers to resolve a [`NodeTarget`] directly against live OS
    /// state without requiring a full snapshot capture.
    ///
    /// The default implementation always returns `Ok(None)`, signaling that callers should
    /// fall back to cached or freshly captured snapshots.
    ///
    /// # Inputs
    /// - `&self`: The driver instance.
    /// - `_target`: Target descriptor (`@ref`, `#stable_hash`, or [`SelectorQuery`]) to
    ///   resolve.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` if resolved live, `Ok(None)` if unsupported or not overridden, or
    ///   `Err(OptikosError)` if live resolution fails.
    fn resolve_target(&self, _target: &NodeTarget) -> OptikosResult<Option<UiNode>> {
        Ok(None)
    }
}