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

    // Build a bounded adversarial chain/tree from fuzz bytes (up to 64 nodes).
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

    let mut roots = vec![root];
    let mut stats = CaptureStats::default();
    prune_and_number_roots(&mut roots, &SnapshotOptions::default(), &mut stats);

    let mut used = HashSet::new();
    assign_tree_hashes(&mut roots, "fuzz-app", &mut used);
});