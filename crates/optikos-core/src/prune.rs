//! Bottom-up 6-stage semantic tree pruning and pre-order `@ref` numbering pipeline.
//!
//! Removes zero-area, offscreen, decorative, and redundant nodes, flattens anonymous
//! structural wrappers, optionally projects interactive-only subtrees, and assigns
//! contiguous monotonic `ref_id` handles (`1..=N`) to the surviving [`UiNode`] trees.

use crate::capabilities::Capabilities;
use crate::hash::normalize_label;
use crate::node::UiNode;
use crate::role::Role;
use crate::snapshot::{CaptureStats, SnapshotOptions};

/// Executes the 6-stage bottom-up semantic pruning pipeline across `roots`, updates
/// capture statistics, and assigns contiguous pre-order `ref_id` handles (`1..=N`).
///
/// Records the node count before and after pruning to update `stats.pruned_nodes_dropped`
/// and `stats.total_nodes_emitted`, then walks the surviving forest in pre-order to
/// assign monotonic `ref_id` values starting at `1`.
///
/// # Inputs
/// - `roots`: Mutable vector of root [`UiNode`] trees to prune and number in place.
/// - `options`: [`SnapshotOptions`] controlling offscreen retention and interactive-only
///   projection.
/// - `stats`: Mutable [`CaptureStats`] updated with pruned and emitted node counts.
pub fn prune_and_number_roots(
    roots: &mut Vec<UiNode>,
    options: &SnapshotOptions,
    stats: &mut CaptureStats,
) {
    let before_count: usize = roots.iter().map(UiNode::subtree_len).sum();

    let mut pruned_roots = Vec::with_capacity(roots.len());
    for root in roots.drain(..) {
        pruned_roots.extend(prune_node(root, options, true));
    }
    *roots = pruned_roots;

    let after_count: usize = roots.iter().map(UiNode::subtree_len).sum();
    stats.pruned_nodes_dropped = stats
        .pruned_nodes_dropped
        .saturating_add(before_count.saturating_sub(after_count));
    stats.total_nodes_emitted = after_count;

    // Post-pruning monotonic pre-order ref_id assignment starting at @1 (SPEC §4.3.B).
    let mut next_ref: u32 = 1;
    for root in roots.iter_mut() {
        assign_preorder_refs(root, &mut next_ref);
    }
}

/// Recursively prunes `node` bottom-up, returning zero, one, or multiple hoisted nodes
/// when an anonymous layout wrapper is flattened.
///
/// Enforces password redaction via [`UiNode::enforce_password_redaction`], prunes all
/// children first, and then applies six sequential stages:
/// 1. **Zero-Area & Offscreen Filtering**: Drops non-root, non-virtualized leaf nodes
///    with empty bounds, and drops non-root nodes marked `OFFSCREEN` unless
///    `options.include_offscreen` is `true`.
/// 2. **Decorative & Empty Node Removal**: Drops non-root leaf `Separator`, `Image`, or
///    `Label` nodes lacking text metadata and interactive capabilities.
/// 3. **Redundant Child Label Deduplication**: Clears children of collapsible parents
///    whose descendants only repeat the parent's normalized label.
/// 4. **Anonymous Container Hoisting**: Flattens non-root structural wrappers without
///    semantic payload, interactive flags, or `VIRTUALIZED` capability by returning their
///    children directly.
/// 5. **Single-Child Pass-Through Collapse**: Collapses non-root, non-interactive nodes
///    without semantic payload that wrap a single child of the same [`Role`].
/// 6. **Interactive-Only Projection**: When `options.interactive_only` is `true`, drops
///    non-root leaf `Label`, `Heading`, `Image`, or `Separator` nodes that are neither
///    interactive nor focusable.
///
/// # Inputs
/// - `node`: Owned [`UiNode`] to prune recursively.
/// - `options`: [`SnapshotOptions`] governing pruning behavior.
/// - `is_root`: `true` for top-level window roots so they are never dropped or hoisted.
///
/// # Returns
/// - A `Vec<UiNode>` containing `0` nodes (dropped), `1` node (retained), or `1+`
///   hoisted children when a wrapper is flattened.
fn prune_node(mut node: UiNode, options: &SnapshotOptions, is_root: bool) -> Vec<UiNode> {
    node.enforce_password_redaction();

    // Recurse into children first (bottom-up pass).
    let mut surviving_children = Vec::with_capacity(node.children.len());
    for child in node.children.drain(..) {
        surviving_children.extend(prune_node(child, options, false));
    }
    node.children = surviving_children;

    // Stage 1: Zero-Area & Offscreen Filtering (SPEC §4.3.A.1)
    if !is_root && !node.capabilities.contains(Capabilities::VIRTUALIZED) {
        if let Some(bounds) = &node.bounds {
            if bounds.is_empty() && node.children.is_empty() {
                return Vec::new();
            }
        }
        if !options.include_offscreen && node.capabilities.contains(Capabilities::OFFSCREEN) {
            return Vec::new();
        }
    }

    // Stage 2: Decorative & Empty Node Removal (SPEC §4.3.A.2)
    if !is_root
        && node.children.is_empty()
        && matches!(node.role, Role::Separator | Role::Image | Role::Label)
        && !has_text_metadata(&node)
        && !node.capabilities.is_interactive()
    {
        return Vec::new();
    }

    // Stage 3: Redundant Child Label Deduplication (SPEC §4.3.A.3)
    if node.role.can_collapse_child_labels() {
        if let Some(parent_name) = node.name.as_deref() {
            let norm_parent = normalize_label(parent_name);
            if !norm_parent.is_empty() && all_children_are_redundant_labels(&node.children, &norm_parent) {
                node.children.clear();
            }
        }
    }

    // Stage 4: Anonymous Container Hoisting / Wrapper Flattening (SPEC §4.3.A.4)
    if !is_root
        && node.role.is_structural_wrapper()
        && !has_semantic_payload(&node)
        && !node.capabilities.is_interactive()
        && !node.capabilities.contains(Capabilities::VIRTUALIZED)
    {
        return node.children;
    }

    // Stage 5: Single-Child Pass-Through Collapse (SPEC §4.3.A.5)
    if !is_root
        && node.children.len() == 1
        && !has_semantic_payload(&node)
        && !node.capabilities.is_interactive()
        && node.children[0].role == node.role
    {
        return node.children;
    }

    // Stage 6: Interactive-Only Projection (Optional Mode, SPEC §4.3.A.6)
    if options.interactive_only
        && !is_root
        && node.children.is_empty()
        && matches!(node.role, Role::Label | Role::Heading | Role::Image | Role::Separator)
        && !node.capabilities.is_interactive()
        && !node.capabilities.contains(Capabilities::FOCUSABLE)
    {
        return Vec::new();
    }

    vec![node]
}

/// Returns `true` if `node` carries any non-empty user-facing text metadata or value.
///
/// Checks `name`, `description`, and `placeholder` for non-whitespace content, or
/// whether `value` is `Some`.
///
/// # Inputs
/// - `node`: The [`UiNode`] to inspect.
///
/// # Returns
/// - `true` if any text field is non-empty or `value` is present; `false` otherwise.
fn has_text_metadata(node: &UiNode) -> bool {
    node.name.as_deref().is_some_and(|s| !s.trim().is_empty())
        || node
        .description
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || node
        .placeholder
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || node.value.is_some()
}

/// Returns `true` if `node` carries text metadata, a keyboard shortcut, or a developer
/// `automation_id`.
///
/// Used by wrapper flattening and pass-through collapse stages to avoid discarding
/// containers that hold meaningful labels, accelerators, or stable automation identifiers.
///
/// # Inputs
/// - `node`: The [`UiNode`] to inspect.
///
/// # Returns
/// - `true` if [`has_text_metadata`] is `true` or `shortcut`/`automation_id` contains
///   non-whitespace text; `false` otherwise.
fn has_semantic_payload(node: &UiNode) -> bool {
    has_text_metadata(node)
        || node
        .shortcut
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || node.automation_id().is_some_and(|s| !s.trim().is_empty())
}

/// Returns `true` if `children` consists exclusively of non-interactive leaf
/// [`Role::Label`] nodes whose combined normalized text matches `norm_parent_name`.
///
/// Joins each child's normalized accessible name with a single space and compares the
/// result case-insensitively (`eq_ignore_ascii_case`) against `norm_parent_name`. Used by
/// Stage 3 of `prune_node` to eliminate duplicated inner text labels inside controls such
/// as buttons.
///
/// # Inputs
/// - `children`: Slice of child [`UiNode`] entries to inspect.
/// - `norm_parent_name`: Normalized accessible name of the parent control.
///
/// # Returns
/// - `true` when `children` is non-empty, every child is a non-interactive leaf `Label`,
///   and the space-joined normalized child text equals `norm_parent_name` ignoring ASCII
///   case; `false` otherwise.
fn all_children_are_redundant_labels(children: &[UiNode], norm_parent_name: &str) -> bool {
    if children.is_empty() {
        return false;
    }

    let mut combined = String::new();
    for child in children {
        if child.role != Role::Label || !child.children.is_empty() || child.capabilities.is_interactive() {
            return false;
        }
        if let Some(child_name) = child.name.as_deref() {
            let norm_child = normalize_label(child_name);
            if !norm_child.is_empty() {
                if !combined.is_empty() {
                    combined.push(' ');
                }
                combined.push_str(&norm_child);
            }
        }
    }

    !combined.is_empty() && combined.eq_ignore_ascii_case(norm_parent_name)
}

/// Recursively assigns contiguous monotonic `ref_id` handles in depth-first pre-order.
///
/// Sets `node.ref_id` to `*next_ref`, increments `*next_ref` with saturating addition,
/// and visits each child in sibling order so `@ref` IDs match the top-to-bottom reading
/// order of `CompactDsl` output.
///
/// # Inputs
/// - `node`: Mutable [`UiNode`] to number along with its descendants.
/// - `next_ref`: Running monotonic counter incremented for each visited node.
fn assign_preorder_refs(node: &mut UiNode, next_ref: &mut u32) {
    node.ref_id = *next_ref;
    *next_ref = next_ref.saturating_add(1);
    for child in &mut node.children {
        assign_preorder_refs(child, next_ref);
    }
}

/// Unit tests verifying wrapper flattening, duplicate label collapsing, decorative node
/// removal, pre-order `@ref` numbering, and `interactive_only` projection in
/// [`prune_and_number_roots`].
#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::BoundingBox;

    /// Verifies that anonymous structural wrappers (`Group`/`Pane`), empty decorative images,
    /// and duplicate inner button labels are pruned in a single pass with accurate statistics.
    ///
    /// Constructs a 6-node tree (`Window -> Group -> Pane -> [Button("Submit") ->
    /// Label("Submit"), Image]`), runs [`prune_and_number_roots`], and asserts:
    /// - Only the `Window` (`ref_id = 1`) and `Button` (`ref_id = 2`) survive.
    /// - The button's redundant inner `Label` is removed.
    /// - `stats.total_nodes_emitted` equals `2` and `stats.pruned_nodes_dropped` equals `4`.
    #[test]
    fn flattens_anonymous_wrappers_and_collapses_duplicate_button_label() {
        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        win.name = Some("App".into());

        // Anonymous Group -> Pane -> Button("Submit") -> Label("Submit")
        let mut group = UiNode::new(Role::Group, Capabilities::empty());
        let mut pane = UiNode::new(Role::Pane, Capabilities::empty());
        let mut btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        btn.name = Some("Submit".into());
        btn.bounds = Some(BoundingBox::from_physical(10, 10, 80, 30, 1.0));

        let mut inner_label = UiNode::new(Role::Label, Capabilities::empty());
        inner_label.name = Some("Submit".into());
        btn.children.push(inner_label);

        // Empty decorative image
        let empty_img = UiNode::new(Role::Image, Capabilities::empty());

        pane.children = vec![btn, empty_img];
        group.children = vec![pane];
        win.children = vec![group];

        let mut roots = vec![win];
        let mut stats = CaptureStats {
            raw_nodes_visited: 6,
            ..CaptureStats::default()
        };
        prune_and_number_roots(&mut roots, &SnapshotOptions::default(), &mut stats);

        assert_eq!(roots[0].ref_id, 1);
        assert_eq!(roots[0].children.len(), 1);
        let surviving_btn = &roots[0].children[0];
        assert_eq!(surviving_btn.role, Role::Button);
        assert_eq!(surviving_btn.ref_id, 2);
        assert!(surviving_btn.children.is_empty());
        assert_eq!(stats.total_nodes_emitted, 2);
        assert_eq!(stats.pruned_nodes_dropped, 4);
    }

    /// Verifies that enabling `SnapshotOptions::interactive_only` removes static
    /// non-interactive headings while retaining interactive controls.
    ///
    /// Builds a `Window` containing a static `Heading("Welcome")` and a clickable
    /// `Button("Continue")`, prunes with `interactive_only: true`, and asserts only the
    /// `Button` remains as a child of the window.
    #[test]
    fn interactive_only_strips_static_labels_and_headings() {
        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        let mut heading = UiNode::new(Role::Heading, Capabilities::empty());
        heading.name = Some("Welcome".into());
        let mut btn = UiNode::new(Role::Button, Capabilities::CLICKABLE);
        btn.name = Some("Continue".into());
        win.children = vec![heading, btn];

        let mut roots = vec![win];
        let opts = SnapshotOptions {
            interactive_only: true,
            ..SnapshotOptions::default()
        };
        prune_and_number_roots(&mut roots, &opts, &mut CaptureStats::default());

        assert_eq!(roots[0].children.len(), 1);
        assert_eq!(roots[0].children[0].role, Role::Button);
    }
}