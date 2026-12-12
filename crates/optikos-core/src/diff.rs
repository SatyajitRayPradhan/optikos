use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::geometry::BoundingBox;
use crate::node::{NodeValue, UiNode};
use crate::role::Role;
use crate::snapshot::UiSnapshot;

/// Default maximum ratio of added/removed nodes (`0.60` = 60%) before the diff
/// engine signals that a full snapshot resync is more efficient than a delta (SPEC §4.4.C).
pub const DEFAULT_FULL_SYNC_THRESHOLD: f32 = 0.60;

/// Incremental delta operation emitted between two consecutive snapshots (SPEC §4.4.B).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum DeltaOp {
    /// A new node/subtree appeared (`+` marker in Compact DSL).
    Added {
        parent_hash: Option<u64>,
        sibling_index: usize,
        node: UiNode,
    },
    /// A node present in `base_snapshot_id` disappeared (`-` marker in Compact DSL).
    Removed {
        stable_hash: u64,
        former_ref_id: u32,
        role: Role,
    },
    /// A matched node changed one or more mutable fields (`~` marker in Compact DSL).
    Modified {
        stable_hash: u64,
        new_ref_id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Option<NodeValue>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        capabilities: Option<Capabilities>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bounds: Option<Option<BoundingBox>>,
    },
    /// Keyboard focus shifted between existing nodes (`>` marker in Compact DSL).
    FocusMoved {
        previous_hash: Option<u64>,
        new_hash: u64,
        new_ref_id: u32,
    },
}

/// Compact incremental diff envelope between `base_snapshot_id` and `target_snapshot_id` (SPEC §4.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDelta {
    pub base_snapshot_id: u64,
    pub target_snapshot_id: u64,
    pub full_snapshot_required: bool,
    pub change_ratio: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operations: Vec<DeltaOp>,
}

impl SnapshotDelta {
    /// Returns `true` if zero structural, state, or focus changes occurred.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        !self.full_snapshot_required && self.operations.is_empty()
    }
}

#[derive(Debug, Clone)]
struct FlatEntry<'a> {
    node: &'a UiNode,
    parent_hash: Option<u64>,
    sibling_index: usize,
    subtree_digest: u64,
}

/// Computes a deterministic incremental `SnapshotDelta` between `prev` and `next` (SPEC §4.4).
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

fn collect_subtree_hashes(node: &UiNode, out: &mut HashSet<u64>) {
    out.insert(node.stable_hash);
    for child in &node.children {
        collect_subtree_hashes(child, out);
    }
}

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

fn find_focused_node(snapshot: &UiSnapshot) -> Option<&UiNode> {
    find_focused_in_nodes(&snapshot.roots)
}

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
#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::CaptureScope;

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