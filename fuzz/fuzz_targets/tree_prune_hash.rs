//! Fuzz target for `optikos_core::prune::prune_and_number_roots` and
//! `optikos_core::hash::assign_tree_hashes`.
//!
//! Constructs bounded, arbitrary UI trees (up to 64 nodes) from raw fuzz bytes to verify that
//! tree pruning, node numbering, and deterministic hash assignment handle deep chains, wide
//! sibling lists, and unnamed/named nodes without panicking or looping infinitely.
//!
//! Run with:
//! `cargo +nightly fuzz run tree_prune_hash`

#![no_main]

use std::collections::HashSet;

use libfuzzer_sys::fuzz_target;
use optikos_core::capabilities::Capabilities;
use optikos_core::hash::assign_tree_hashes;
use optikos_core::node::UiNode;
use optikos_core::prune::prune_and_number_roots;
use optikos_core::role::Role;
use optikos_core::snapshot::{CaptureStats, SnapshotOptions};

fuzz_target!(|data: &[u8]| {
    if data.is_empty() {
        return;
    }

    // Representative subset of UI roles cycled via fuzz byte modulo indexing.
    let roles = [
        Role::Window,
        Role::Group,
        Role::Button,
        Role::TextField,
        Role::Label,
        Role::List,
        Role::ListItem,
    ];

    let mut root = UiNode::new(Role::Window, Capabilities::empty());
    let mut current = &mut root;

    // Build a bounded adversarial chain/tree from fuzz bytes (up to 64 nodes):
    // - Lower bits select the node's `Role`.
    // - Bit 7 (`0x80`) toggles whether the node receives a synthetic name.
    // - Bit 6 (`0x40`) descends into the newly added child, increasing tree depth.
    for (i, &b) in data.iter().take(64).enumerate() {
        let role = roles[(b as usize) % roles.len()];
        let mut node = UiNode::new(role, Capabilities::empty());
        if b & 0x80 != 0 {
            node.name = Some(format!("n{i}_{b}"));
        }
        current.children.push(node);
        let last = current.children.len() - 1;
        if b & 0x40 != 0 {
            current = &mut current.children[last];
        }
    }

    // Run pruning and deterministic ID numbering under default snapshot options.
    let mut roots = vec![root];
    let mut stats = CaptureStats::default();
    prune_and_number_roots(&mut roots, &SnapshotOptions::default(), &mut stats);

    // Assign stable structural hashes across the pruned tree, tracking used hashes
    // to detect collisions.
    let mut used = HashSet::new();
    assign_tree_hashes(&mut roots, "fuzz-app", &mut used);
});