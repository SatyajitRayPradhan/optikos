//! Incremental snapshot diffing and delta operation generation for `optikos-core`.
//!
//! Compares consecutive [`UiSnapshot`] instances to emit compact [`SnapshotDelta`]
//! envelopes containing [`DeltaOp`] entries (`Added`, `Removed`, `Modified`, and
//! `FocusMoved`), or signals `full_snapshot_required` when the proportion of changed nodes
//! exceeds [`DEFAULT_FULL_SYNC_THRESHOLD`].

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::geometry::BoundingBox;
use crate::node::{NodeValue, UiNode};
use crate::role::Role;
use crate::snapshot::UiSnapshot;

/// Default maximum ratio of added/removed nodes (`0.60` = 60%) before the diff engine
/// signals that a full snapshot resync is more efficient than transmitting an incremental
/// delta.
pub const DEFAULT_FULL_SYNC_THRESHOLD: f32 = 0.60;

/// Incremental delta operation emitted between two consecutive [`UiSnapshot`] instances.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum DeltaOp {
    /// A new node or subtree appeared (`+` marker in `CompactDsl`).
    Added {
        /// Deterministic hash of the parent node, or `None` when added at root level.
        parent_hash: Option<u64>,
        /// Zero-based position among the parent's children.
        sibling_index: usize,
        /// Newly added [`UiNode`] (including its descendants).
        node: UiNode,
    },
    /// A node present in `base_snapshot_id` disappeared (`-` marker in `CompactDsl`).
    Removed {
        /// Deterministic hash of the removed node.
        stable_hash: u64,
        /// Ephemeral `@ref` ID the node carried in the base snapshot.
        former_ref_id: u32,
        /// Semantic [`Role`] of the removed node.
        role: Role,
    },
    /// A matched node changed one or more mutable fields (`~` marker in `CompactDsl`).
    Modified {
        /// Deterministic hash identifying the modified node across both snapshots.
        stable_hash: u64,
        /// Ephemeral `@ref` ID assigned to the node in the target snapshot.
        new_ref_id: u32,
        /// Updated `name` field (`Some(None)` indicates the name was cleared; `None` means unchanged).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<Option<String>>,
        /// Updated `value` field (`Some(None)` indicates the value was cleared; `None` means unchanged).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Option<NodeValue>>,
        /// Updated [`Capabilities`] bitmask when changed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capabilities: Option<Capabilities>,
        /// Updated [`BoundingBox`] (`Some(None)` indicates bounds were cleared; `None` means unchanged).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bounds: Option<Option<BoundingBox>>,
    },
    /// Keyboard focus shifted between nodes (`>` marker in `CompactDsl`).
    FocusMoved {
        /// Deterministic hash of the previously focused node, if any.
        previous_hash: Option<u64>,
        /// Deterministic hash of the newly focused node.
        new_hash: u64,
        /// Ephemeral `@ref` ID of the newly focused node in the target snapshot.
        new_ref_id: u32,
    },
}

/// Compact incremental diff envelope between `base_snapshot_id` and `target_snapshot_id`.
///
/// When `full_snapshot_required` is `true`, callers should transmit or render a full
/// target snapshot instead of applying `operations`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDelta {
    /// Monotonic identifier of the baseline snapshot.
    pub base_snapshot_id: u64,
    /// Monotonic identifier of the target snapshot.
    pub target_snapshot_id: u64,
    /// `true` when the change ratio exceeded the configured threshold, indicating a full
    /// resync is preferable to incremental patching.
    pub full_snapshot_required: bool,
    /// Computed ratio of structural changes relative to the larger snapshot size.
    pub change_ratio: f32,
    /// Ordered list of incremental [`DeltaOp`] mutations between the two snapshots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<DeltaOp>,
}

impl SnapshotDelta {
    /// Returns `true` if zero structural, state, or focus changes occurred between the base
    /// and target snapshots.
    ///
    /// Returns `false` whenever `full_snapshot_required` is `true` or `operations` contains
    /// at least one [`DeltaOp`].
    ///
    /// # Inputs
    /// - `&self`: The [`SnapshotDelta`] to inspect.
    ///
    /// # Returns
    /// - `true` when no full resync is required and `operations` is empty; `false` otherwise.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.full_snapshot_required && self.operations.is_empty()
    }
}

/// Internal flattened tree record used during snapshot diffing.
///
/// Pairs a borrowed [`UiNode`] with its parent link, sibling position, and precomputed
/// subtree digest so structural comparisons avoid repeated recursive traversals.
#[derive(Debug, Clone)]
struct FlatEntry<'a> {
    /// Borrowed reference to the node in either the base or target snapshot.
    node: &'a UiNode,
    /// Deterministic `stable_hash` of the parent node, or `None` for root nodes.
    parent_hash: Option<u64>,
    /// Zero-based index among the parent's children.
    sibling_index: usize,
    /// Precomputed digest summarizing this node and its entire descendant subtree.
    subtree_digest: u64,
}

/// Computes a deterministic incremental [`SnapshotDelta`] between `prev` and `next`.
///
/// Flattens both snapshot trees while computing Merkle-style XXH3 subtree digests, indexes
/// entries by `stable_hash`, and executes a three-pass diff:
/// 1. **Removed nodes**: Emits [`DeltaOp::Removed`] for any `stable_hash` present in
///    `prev` but absent from `next`.
/// 2. **Added and modified nodes**: Emits [`DeltaOp::Added`] for new subtrees (tracking
///    descendant hashes so child nodes are not emitted twice) and short-circuits unchanged
///    subtrees when `subtree_digest` matches; otherwise compares mutable fields via
///    `diff_matched_node`.
/// 3. **Focus transitions**: Emits [`DeltaOp::FocusMoved`] if the currently focused node
///    in `next` differs from the focused node in `prev`.
///
/// Finally, computes `change_ratio` as `added_or_removed_count / max(|prev|, |next|, 1)`
/// and sets `full_snapshot_required` when it exceeds `max_change_ratio` (falling back to
/// [`DEFAULT_FULL_SYNC_THRESHOLD`] if `max_change_ratio` is non-positive or non-finite).
///
/// # Inputs
/// - `prev`: Baseline [`UiSnapshot`] to diff from.
/// - `next`: Target [`UiSnapshot`] to diff to.
/// - `max_change_ratio`: Threshold above which `full_snapshot_required` is set to `true`.
///
/// # Returns
/// - A [`SnapshotDelta`] describing the transition from `prev` to `next`.
#[must_use]
pub fn compute_delta(
    prev: &UiSnapshot,
    next: &UiSnapshot,
    max_change_ratio: f32,
) -> SnapshotDelta {
    let mut prev_entries = Vec::new();
    let mut prev_digests = HashMap::new();
    for (idx, root) in prev.roots.iter().enumerate() {
        flatten_with_digest(root, None, idx, &mut prev_entries, &mut prev_digests);
    }

    let mut next_entries = Vec::new();
    let mut next_digests = HashMap::new();
    for (idx, root) in next.roots.iter().enumerate() {
        flatten_with_digest(root, None, idx, &mut next_entries, &mut next_digests);
    }

    let prev_map: HashMap<u64, &FlatEntry<'_>> = prev_entries
        .iter()
        .map(|entry| (entry.node.stable_hash, entry))
        .collect();
    let next_map: HashMap<u64, &FlatEntry<'_>> = next_entries
        .iter()
        .map(|entry| (entry.node.stable_hash, entry))
        .collect();

    let mut operations = Vec::new();
    let mut added_or_removed_count: usize = 0;

    // Track subtrees already emitted via a parent `Added` op so we don't emit duplicate
    // child `Added` entries for descendants of a newly inserted container.
    let mut emitted_added_subtrees: HashSet<u64> = HashSet::new();

    // 1. Detect Removed nodes
    for entry in &prev_entries {
        let hash = entry.node.stable_hash;
        if !next_map.contains_key(&hash) {
            added_or_removed_count = added_or_removed_count.saturating_add(1);
            operations.push(DeltaOp::Removed {
                stable_hash: hash,
                former_ref_id: entry.node.ref_id,
                role: entry.node.role,
            });
        }
    }

    // 2. Detect Added and Modified nodes (short-circuiting unchanged subtrees)
    for entry in &next_entries {
        let hash = entry.node.stable_hash;
        if emitted_added_subtrees.contains(&hash) {
            continue;
        }

        match prev_map.get(&hash) {
            None => {
                added_or_removed_count = added_or_removed_count.saturating_add(entry.node.subtree_len());
                collect_subtree_hashes(entry.node, &mut emitted_added_subtrees);
                operations.push(DeltaOp::Added {
                    parent_hash: entry.parent_hash,
                    sibling_index: entry.sibling_index,
                    node: entry.node.clone(),
                });
            }
            Some(prev_entry) => {
                // Subtree short-circuit: if Merkle subtree digest matches, skip node & descendants.
                if prev_entry.subtree_digest == entry.subtree_digest {
                    continue;
                }

                if let Some(mod_op) = diff_matched_node(prev_entry.node, entry.node) {
                    operations.push(mod_op);
                }
            }
        }
    }

    // 3. Emit FocusMoved if active keyboard focus shifted to a distinct node
    let prev_focus = find_focused_node(prev);
    let next_focus = find_focused_node(next);
    if let Some(nf) = next_focus {
        let prev_focus_hash = prev_focus.map(|pf| pf.stable_hash);
        if prev_focus_hash != Some(nf.stable_hash) {
            operations.push(DeltaOp::FocusMoved {
                previous_hash: prev_focus_hash,
                new_hash: nf.stable_hash,
                new_ref_id: nf.ref_id,
            });
        }
    }

    let baseline_total = prev_entries.len().max(next_entries.len()).max(1);
    let change_ratio = (added_or_removed_count as f32) / (baseline_total as f32);
    let threshold = if max_change_ratio > 0.0 && max_change_ratio.is_finite() {
        max_change_ratio
    } else {
        DEFAULT_FULL_SYNC_THRESHOLD
    };
    let full_snapshot_required = change_ratio > threshold;

    SnapshotDelta {
        base_snapshot_id: prev.snapshot_id,
        target_snapshot_id: next.snapshot_id,
        full_snapshot_required,
        change_ratio,
        operations,
    }
}

/// Recursively flattens a [`UiNode`] subtree into `out` while computing a deterministic
/// 64-bit XXH3 Merkle subtree digest.
///
/// Reserves the node's slot in `out` before descending so pre-order traversal ordering is
/// preserved, then backfills `subtree_digest` once all children finish. The digest folds:
/// - `node.stable_hash` and `node.capabilities.bits()` (little-endian)
/// - Tagged `name` bytes (`0x01` prefix) when present
/// - Tagged JSON-serialized `value` bytes (`0x02` prefix) when present
/// - Tagged physical `bounds` coordinates (`0x03` prefix, little-endian) when present
/// - Each child's recursive `subtree_digest` in sibling order
///
/// # Inputs
/// - `node`: Root [`UiNode`] of the subtree to flatten and hash.
/// - `parent_hash`: Deterministic `stable_hash` of the parent node, or `None` for roots.
/// - `sibling_index`: Zero-based index of `node` within its parent's children.
/// - `out`: Destination vector accumulating pre-order [`FlatEntry`] records.
/// - `digests`: Map recording `node.stable_hash -> subtree_digest` for fast lookup.
///
/// # Returns
/// - The computed 64-bit XXH3 Merkle digest covering `node` and all of its descendants.
fn flatten_with_digest<'a>(
    node: &'a UiNode,
    parent_hash: Option<u64>,
    sibling_index: usize,
    out: &mut Vec<FlatEntry<'a>>,
    digests: &mut HashMap<u64, u64>,
) -> u64 {
    use xxhash_rust::xxh3::Xxh3;

    let entry_idx = out.len();
    out.push(FlatEntry {
        node,
        parent_hash,
        sibling_index,
        subtree_digest: 0,
    });

    let mut hasher = Xxh3::new();
    hasher.update(&node.stable_hash.to_le_bytes());
    hasher.update(&node.capabilities.bits().to_le_bytes());
    if let Some(name) = &node.name {
        hasher.update(&[1]);
        hasher.update(name.as_bytes());
    }
    if let Some(val) = &node.value {
        hasher.update(&[2]);
        if let Ok(json_bytes) = serde_json::to_vec(val) {
            hasher.update(&json_bytes);
        }
    }
    if let Some(bounds) = &node.bounds {
        hasher.update(&[3]);
        hasher.update(&bounds.x.to_le_bytes());
        hasher.update(&bounds.y.to_le_bytes());
        hasher.update(&bounds.width.to_le_bytes());
        hasher.update(&bounds.height.to_le_bytes());
    }

    for (idx, child) in node.children.iter().enumerate() {
        let child_digest = flatten_with_digest(child, Some(node.stable_hash), idx, out, digests);
        hasher.update(&child_digest.to_le_bytes());
    }

    let digest = hasher.digest();
    out[entry_idx].subtree_digest = digest;
    digests.insert(node.stable_hash, digest);
    digest
}

/// Recursively collects the 64-bit `stable_hash` of `node` and every descendant into `out`.
///
/// Called after emitting a [`DeltaOp::Added`] operation for a newly inserted container so
/// subsequent pre-order iterations in [`compute_delta`] skip its descendants instead of
/// emitting redundant per-child `Added` operations.
///
/// # Inputs
/// - `node`: Root [`UiNode`] of the subtree whose hashes should be recorded.
/// - `out`: Mutable [`HashSet`] accumulating visited `stable_hash` values.
fn collect_subtree_hashes(node: &UiNode, out: &mut HashSet<u64>) {
    out.insert(node.stable_hash);
    for child in &node.children {
        collect_subtree_hashes(child, out);
    }
}

/// Compares mutable fields of two matched [`UiNode`] instances sharing the same
/// `stable_hash` and builds a [`DeltaOp::Modified`] operation if any differ.
///
/// Checks `name`, `value`, `capabilities`, and `bounds` individually. For optional fields
/// (`name`, `value`, `bounds`), `Some(None)` indicates the field was cleared in `next`,
/// `Some(Some(val))` indicates it changed to `val`, and `None` indicates it remained
/// unchanged.
///
/// # Inputs
/// - `prev`: Baseline [`UiNode`] from the previous snapshot.
/// - `next`: Updated [`UiNode`] from the target snapshot.
///
/// # Returns
/// - `Some(DeltaOp::Modified { .. })` when at least one mutable field changed.
/// - `None` when all compared fields are equal (for example, when only a descendant
///   changed and caused the Merkle `subtree_digest` mismatch).
fn diff_matched_node(prev: &UiNode, next: &UiNode) -> Option<DeltaOp> {
    let name_diff = if prev.name != next.name {
        Some(next.name.clone())
    } else {
        None
    };
    let value_diff = if prev.value != next.value {
        Some(next.value.clone())
    } else {
        None
    };
    let cap_diff = if prev.capabilities != next.capabilities {
        Some(next.capabilities)
    } else {
        None
    };
    let bounds_diff = if prev.bounds != next.bounds {
        Some(next.bounds)
    } else {
        None
    };

    if name_diff.is_none() && value_diff.is_none() && cap_diff.is_none() && bounds_diff.is_none() {
        None
    } else {
        Some(DeltaOp::Modified {
            stable_hash: next.stable_hash,
            new_ref_id: next.ref_id,
            name: name_diff,
            value: value_diff,
            capabilities: cap_diff,
            bounds: bounds_diff,
        })
    }
}

/// Returns the first node carrying [`Capabilities::FOCUSED`] in `snapshot`, if any.
///
/// Thin convenience entry point over [`find_focused_in_nodes`] that searches starting from
/// `snapshot.roots` in depth-first pre-order. Used by [`compute_delta`] to detect focus
/// transitions between snapshots.
///
/// # Inputs
/// - `snapshot`: The [`UiSnapshot`] to search.
///
/// # Returns
/// - `Some(&UiNode)` for the first focused node encountered, or `None` if no node has
///   [`Capabilities::FOCUSED`] set.
fn find_focused_node(snapshot: &UiSnapshot) -> Option<&UiNode> {
    find_focused_in_nodes(&snapshot.roots)
}

/// Recursively searches a slice of [`UiNode`] trees in depth-first pre-order for the
/// first node carrying [`Capabilities::FOCUSED`].
///
/// Checks each node before descending into its children so the earliest focused node in
/// tree order is returned immediately without scanning the remainder of the snapshot.
///
/// # Inputs
/// - `nodes`: Slice of sibling [`UiNode`] entries to inspect.
///
/// # Returns
/// - `Some(&UiNode)` referencing the first focused node found, or `None` if none match.
fn find_focused_in_nodes(nodes: &[UiNode]) -> Option<&UiNode> {
    for node in nodes {
        if node.capabilities.contains(Capabilities::FOCUSED) {
            return Some(node);
        }
        if let Some(found) = find_focused_in_nodes(&node.children) {
            return Some(found);
        }
    }
    None
}

/// Unit tests verifying [`compute_delta`] detection of node modifications, subtree
/// additions, and keyboard focus transitions.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::CaptureScope;

    /// Builds a synthetic [`UiSnapshot`] representing a window with a `"Remember me"` checkbox
    /// and an optional `"Continue"` button.
    ///
    /// Sets fixed `stable_hash` values (`0x1000` window, `0x2000` checkbox, `0x3000` button)
    /// so consecutive snapshots align reliably across diff assertions.
    ///
    /// # Inputs
    /// - `id`: Monotonic snapshot ID (also added to `1_000` for the timestamp).
    /// - `checked`: When `true`, adds [`Capabilities::CHECKED`] and [`Capabilities::FOCUSED`]
    ///   to the checkbox.
    /// - `extra_btn`: When `true`, appends a clickable `"Continue"` button (`ref_id = 3`,
    ///   `stable_hash = 0x3000`) to the window.
    ///
    /// # Returns
    /// - A populated [`UiSnapshot`] for diff test assertions.
    fn make_snapshot(id: u64, checked: bool, extra_btn: bool) -> UiSnapshot {
        let mut snap = UiSnapshot::new(id, 1_000 + id, "windows", CaptureScope::ActiveWindow);
        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        win.ref_id = 1;
        win.stable_hash = 0x1000;

        let mut chk_caps = Capabilities::TOGGLEABLE | Capabilities::FOCUSABLE;
        if checked {
            chk_caps |= Capabilities::CHECKED | Capabilities::FOCUSED;
        }
        let mut chk = UiNode::new(Role::CheckBox, chk_caps);
        chk.ref_id = 2;
        chk.stable_hash = 0x2000;
        chk.name = Some("Remember me".into());

        win.children.push(chk);

        if extra_btn {
            let mut btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
            btn.ref_id = 3;
            btn.stable_hash = 0x3000;
            btn.name = Some("Continue".into());
            win.children.push(btn);
        }

        snap.roots.push(win);
        snap
    }

    /// Verifies that [`compute_delta`] simultaneously emits `Modified`, `Added`, and
    /// `FocusMoved` operations when a checkbox is checked and focused alongside a newly
    /// added button.
    ///
    /// Diffs `make_snapshot(1, false, false)` against `make_snapshot(2, true, true)` using
    /// [`DEFAULT_FULL_SYNC_THRESHOLD`], asserting `full_snapshot_required` is `false` and
    /// that `operations` contains:
    /// - `DeltaOp::Modified` for `stable_hash: 0x2000`
    /// - `DeltaOp::Added` for the new `"Continue"` button
    /// - `DeltaOp::FocusMoved` with `new_hash: 0x2000`
    #[test]
    fn detects_modified_checkbox_added_button_and_focus_shift() {
        let s1 = make_snapshot(1, false, false);
        let s2 = make_snapshot(2, true, true);

        let delta = compute_delta(&s1, &s2, DEFAULT_FULL_SYNC_THRESHOLD);
        assert!(!delta.full_snapshot_required);
        assert!(delta
            .operations
            .iter()
            .any(|op| matches!(op, DeltaOp::Modified { stable_hash: 0x2000, .. })));
        assert!(delta
            .operations
            .iter()
            .any(|op| matches!(op, DeltaOp::Added { .. })));
        assert!(delta
            .operations
            .iter()
            .any(|op| matches!(op, DeltaOp::FocusMoved { new_hash: 0x2000, .. })));
    }
}