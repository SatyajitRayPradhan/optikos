use serde::{Deserialize, Serialize};

use crate::geometry::DisplayInfo;
use crate::node::{UiNode, WindowContext};

/// Target scope restricting which windows or subtrees are traversed during
/// a perception pass (SPEC §4.1).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[non_exhaustive]
pub enum CaptureScope {
    /// Captures the current OS foreground window plus owned popups/modals (default).
    #[default]
    ActiveWindow,
    /// Captures all visible top-level application windows ordered by Z-order.
    Desktop,
    /// Captures visible windows owned by a specific OS Process ID.
    ProcessId(u32),
    /// Captures a specific native window (`HWND`, `CGWindowID`, or D-Bus window path hash).
    WindowHandle(u64),
    /// Captures visible windows matching an executable name or title substring/pattern.
    AppNameOrTitle(String),
    /// Anchors traversal at a specific `@ref` or `#stable_hash` resolved from the live cache.
    SubtreeRoot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ref_id: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stable_hash: Option<u64>,
    },
}

/// Configurable resource budgets and filtering flags for a single snapshot capture
/// pass (SPEC §4.2.B, §4.3.A).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotOptions {
    /// Maximum tree depth to descend (`default: 32`, `hard ceiling: 128`).
    pub max_depth: u32,
    /// Maximum surviving nodes emitted before halting (`default: 2_500`, `hard ceiling: 25_000`).
    pub max_nodes: usize,
    /// Wall-clock capture budget in milliseconds (`default: 1_500`, `hard ceiling: 10_000`).
    pub timeout_ms: u64,
    /// Per-IPC-call timeout in milliseconds (`default: 150`, `hard ceiling: 1_000`).
    pub per_call_ipc_timeout_ms: u64,
    /// Whether to retain nodes clipped outside their parent scroll viewport (`default: false`).
    pub include_offscreen: bool,
    /// Whether to include minimized or OS-cloaked windows (`default: false`).
    pub include_hidden_windows: bool,
    /// When `true`, prunes non-interactive read-only content for a minimal action surface (`default: false`).
    pub interactive_only: bool,
    /// When `true`, preserves raw OS diagnostic attributes in `node.platform_meta` (`default: false`).
    pub include_raw_meta: bool,
}

impl SnapshotOptions {
    pub const DEFAULT_MAX_DEPTH: u32 = 32;
    pub const HARD_MAX_DEPTH: u32 = 128;

    pub const DEFAULT_MAX_NODES: usize = 2_500;
    pub const HARD_MAX_NODES: usize = 25_000;

    pub const DEFAULT_TIMEOUT_MS: u64 = 1_500;
    pub const HARD_TIMEOUT_MS: u64 = 10_000;

    pub const DEFAULT_PER_CALL_IPC_TIMEOUT_MS: u64 = 150;
    pub const HARD_PER_CALL_IPC_TIMEOUT_MS: u64 = 1_000;

    /// Clamps caller-supplied budgets to the specification's non-negotiable hard ceilings
    /// so untrusted or misconfigured requests cannot exhaust host memory or stall threads.
    #[must_use]
    pub fn clamped(mut self) -> Self {
        self.max_depth = self.max_depth.clamp(1, Self::HARD_MAX_DEPTH);
        self.max_nodes = self.max_nodes.clamp(1, Self::HARD_MAX_NODES);
        self.timeout_ms = self.timeout_ms.clamp(10, Self::HARD_TIMEOUT_MS);
        self.per_call_ipc_timeout_ms = self
            .per_call_ipc_timeout_ms
            .clamp(5, Self::HARD_PER_CALL_IPC_TIMEOUT_MS);
        self
    }
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self {
            max_depth: Self::DEFAULT_MAX_DEPTH,
            max_nodes: Self::DEFAULT_MAX_NODES,
            timeout_ms: Self::DEFAULT_TIMEOUT_MS,
            per_call_ipc_timeout_ms: Self::DEFAULT_PER_CALL_IPC_TIMEOUT_MS,
            include_offscreen: false,
            include_hidden_windows: false,
            interactive_only: false,
            include_raw_meta: false,
        }
    }
}

/// Diagnostic telemetry metrics recorded during a snapshot capture pass (SPEC §3.4.A).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CaptureStats {
    /// Total raw accessibility elements visited in the OS driver before pruning.
    pub raw_nodes_visited: usize,
    /// Number of noise/wrapper nodes eliminated by the semantic pruning pipeline.
    pub pruned_nodes_dropped: usize,
    /// Final number of semantic `UiNode` items emitted in `roots`.
    pub total_nodes_emitted: usize,
    /// End-to-end capture and pruning wall-clock latency in milliseconds.
    pub capture_duration_ms: u64,
    /// `true` if traversal halted early due to `max_depth`, `max_nodes`, or `timeout_ms`.
    pub truncated_by_depth_or_budget: bool,
}

/// Self-contained semantic perception envelope returned by a capture pass (SPEC §3.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiSnapshot {
    /// Monotonic session sequence number binding ephemeral `@ref` identifiers.
    pub snapshot_id: u64,
    /// Unix epoch timestamp in milliseconds recorded at capture completion.
    pub timestamp_ms: u64,
    /// Target OS identifier (`"windows"`, `"linux"`, or `"macos"`).
    pub os: String,
    /// Capture scope used to produce this snapshot.
    pub scope: CaptureScope,
    /// Active physical monitor geometry and DPI topology table.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub displays: Vec<DisplayInfo>,
    /// Metadata for each captured top-level window.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<WindowContext>,
    /// Root semantic UI trees for the captured windows or subtree.
    #[serde(default)]
    pub roots: Vec<UiNode>,
    /// Performance and truncation metrics for this capture pass.
    #[serde(default)]
    pub stats: CaptureStats,
}

impl UiSnapshot {
    /// Creates an empty `UiSnapshot` envelope ready to be populated by a driver or pipeline.
    #[must_use]
    pub fn new(snapshot_id: u64, timestamp_ms: u64, os: impl Into<String>, scope: CaptureScope) -> Self {
        Self {
            snapshot_id,
            timestamp_ms,
            os: os.into(),
            scope,
            displays: Vec::new(),
            windows: Vec::new(),
            roots: Vec::new(),
            stats: CaptureStats::default(),
        }
    }

    /// Visits every node in `roots` in deterministic pre-order depth-first order.
    pub fn for_each_node<F>(&self, mut visitor: F)
    where
        F: FnMut(&UiNode),
    {
        fn walk<F: FnMut(&UiNode)>(node: &UiNode, visitor: &mut F) {
            visitor(node);
            for child in &node.children {
                walk(child, visitor);
            }
        }

        for root in &self.roots {
            walk(root, &mut visitor);
        }
    }

    /// Finds a node by its ephemeral `ref_id` within this snapshot.
    #[must_use]
    pub fn find_by_ref(&self, ref_id: u32) -> Option<&UiNode> {
        fn search(node: &UiNode, ref_id: u32) -> Option<&UiNode> {
            if node.ref_id == ref_id {
                return Some(node);
            }
            for child in &node.children {
                if let Some(found) = search(child, ref_id) {
                    return Some(found);
                }
            }
            None
        }

        self.roots.iter().find_map(|root| search(root, ref_id))
    }

    /// Finds the first node matching a deterministic 64-bit `stable_hash`.
    #[must_use]
    pub fn find_by_hash(&self, stable_hash: u64) -> Option<&UiNode> {
        fn search(node: &UiNode, stable_hash: u64) -> Option<&UiNode> {
            if node.stable_hash == stable_hash {
                return Some(node);
            }
            for child in &node.children {
                if let Some(found) = search(child, stable_hash) {
                    return Some(found);
                }
            }
            None
        }

        self.roots.iter().find_map(|root| search(root, stable_hash))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capabilities::Capabilities;
    use crate::role::Role;

    #[test]
    fn options_clamp_to_hard_ceilings() {
        let excessive = SnapshotOptions {
            max_depth: 999,
            max_nodes: 500_000,
            timeout_ms: 60_000,
            per_call_ipc_timeout_ms: 9_999,
            ..SnapshotOptions::default()
        }
            .clamped();

        assert_eq!(excessive.max_depth, SnapshotOptions::HARD_MAX_DEPTH);
        assert_eq!(excessive.max_nodes, SnapshotOptions::HARD_MAX_NODES);
        assert_eq!(excessive.timeout_ms, SnapshotOptions::HARD_TIMEOUT_MS);
        assert_eq!(
            excessive.per_call_ipc_timeout_ms,
            SnapshotOptions::HARD_PER_CALL_IPC_TIMEOUT_MS
        );
    }

    #[test]
    fn snapshot_lookup_by_ref_and_hash() {
        let mut snap = UiSnapshot::new(1, 1_700_000_000_000, "windows", CaptureScope::ActiveWindow);
        let mut btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        btn.ref_id = 2;
        btn.stable_hash = 0xdead_beef_cafe_babe;
        btn.name = Some("Submit".into());

        let mut root = UiNode::new(Role::Window, Capabilities::empty());
        root.ref_id = 1;
        root.stable_hash = 0x1111_2222_3333_4444;
        root.children.push(btn);
        snap.roots.push(root);

        assert_eq!(
            snap.find_by_ref(2).and_then(|n| n.name.as_deref()),
            Some("Submit")
        );
        assert_eq!(snap.find_by_hash(0xdead_beef_cafe_babe).map(|n| n.ref_id), Some(2));
        assert!(snap.find_by_ref(99).is_none());
    }
}