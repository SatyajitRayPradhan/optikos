//! Criterion micro-benchmark suite for `optikos-core`'s hot-path pipeline.
//!
//! Measures performance across synthetic UI trees of 100 to 1,000 nodes for:
//! - Tree pruning, numbering, and deterministic hashing (`prune_and_hash`)
//! - Selector query evaluation (`query_evaluate_1000_nodes`)
//! - Incremental snapshot diffing (`diff_1000_nodes_1_change`)
//! - Snapshot serialization to `CompactDsl`, `Json`, and binary `OPTK` (`codec_encode_1000_nodes`)

use std::collections::HashSet;
use std::hint::black_box;

use criterion::{criterion_group, criterion_main, BenchmarkId, Criterion};
use optikos_core::capabilities::Capabilities;
use optikos_core::codec::{encode_binary_frame, encode_snapshot, FormatOptions, OutputFormat};
use optikos_core::diff::{compute_delta, DEFAULT_FULL_SYNC_THRESHOLD};
use optikos_core::geometry::BoundingBox;
use optikos_core::hash::assign_tree_hashes;
use optikos_core::node::{NodeValue, UiNode};
use optikos_core::prune::prune_and_number_roots;
use optikos_core::query::SelectorQuery;
use optikos_core::role::Role;
use optikos_core::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};

/// Generates a synthetic `"Benchmark Window"` [`UiNode`] tree sized approximately to
/// `node_count` nodes.
///
/// Distributes child nodes evenly across `Panel` groups (roughly 20 nodes per group),
/// cycling roles across [`Role::Button`], [`Role::TextField`] (with
/// [`Capabilities::EDITABLE`] and a sample [`NodeValue::Text`]), and [`Role::Group`].
///
/// # Inputs
/// - `node_count`: Approximate target number of leaf nodes to generate.
///
/// # Returns
/// - A single-element `Vec<UiNode>` containing the root window node.
fn build_synthetic_tree(node_count: usize) -> Vec<UiNode> {
    let mut root = UiNode::new(Role::Window, Capabilities::empty());
    root.name = Some("Benchmark Window".into());
    root.bounds = Some(BoundingBox::from_physical(0, 0, 1920, 1080, 1.0));

    let groups = (node_count / 20).max(1);
    let per_group = (node_count / groups).max(1);

    for g in 0..groups {
        let mut panel = UiNode::new(Role::Group, Capabilities::empty());
        panel.name = Some(format!("Panel {g}"));
        panel.bounds = Some(BoundingBox::from_physical(0, (g * 40) as i32, 1920, 40, 1.0));

        for i in 0..per_group {
            let role = if i % 3 == 0 {
                Role::Button
            } else if i % 3 == 1 {
                Role::TextField
            } else {
                Role::Group
            };
            let caps = if role == Role::TextField {
                Capabilities::EDITABLE
            } else {
                Capabilities::empty()
            };
            let mut child = UiNode::new(role, caps);
            child.name = Some(format!("Item {g}-{i}"));
            child.bounds = Some(BoundingBox::from_physical(
                (i * 100) as i32,
                (g * 40) as i32,
                96,
                32,
                1.0,
            ));
            if role == Role::TextField {
                child.value = Some(NodeValue::Text {
                    text: "sample value".into(),
                    caret_offset: Some(12),
                    selection: None,
                });
            }
            panel.children.push(child);
        }
        root.children.push(panel);
    }

    vec![root]
}

/// Builds a synthetic [`UiSnapshot`] that has already been pruned, numbered, and hashed.
///
/// Runs [`prune_and_number_roots`] and [`assign_tree_hashes`] (with app ID `"bench-app"`)
/// on a tree produced by [`build_synthetic_tree`], then wraps it in a [`UiSnapshot`] for
/// reuse in query, diff, and codec benchmarks.
///
/// # Inputs
/// - `node_count`: Approximate target number of nodes in the snapshot.
///
/// # Returns
/// - A prepared [`UiSnapshot`] ready for downstream evaluation benchmarks.
fn build_prepared_snapshot(node_count: usize) -> UiSnapshot {
    let mut roots = build_synthetic_tree(node_count);
    let mut stats = CaptureStats::default();
    prune_and_number_roots(&mut roots, &SnapshotOptions::default(), &mut stats);
    let mut used = HashSet::new();
    assign_tree_hashes(&mut roots, "bench-app", &mut used);

    let mut snap = UiSnapshot::new(1, 0, "bench", CaptureScope::ActiveWindow);
    snap.roots = roots;
    snap.stats = stats;
    snap
}

/// Benchmarks [`prune_and_number_roots`] followed by [`assign_tree_hashes`] across tree
/// sizes of 100, 500, and 1,000 nodes.
///
/// Clones a prebuilt template tree on each iteration so tree construction overhead is
/// excluded from the measurement.
fn bench_prune_and_hash(c: &mut Criterion) {
    let mut group = c.benchmark_group("prune_and_hash");
    for size in [100usize, 500, 1_000] {
        group.bench_with_input(BenchmarkId::from_parameter(size), &size, |b, &n| {
            let template = build_synthetic_tree(n);
            b.iter(|| {
                let mut roots = template.clone();
                let mut stats = CaptureStats::default();
                prune_and_number_roots(&mut roots, &SnapshotOptions::default(), &mut stats);
                let mut used = HashSet::new();
                assign_tree_hashes(&mut roots, "bench-app", &mut used);
                black_box((roots, stats))
            });
        });
    }
    group.finish();
}

/// Benchmarks [`SelectorQuery::evaluate`] for the selector `"role=Button"` against a
/// prepared 1,000-node [`UiSnapshot`].
fn bench_query_evaluate(c: &mut Criterion) {
    let snap = build_prepared_snapshot(1_000);
    let query = SelectorQuery::parse("role=Button").expect("valid selector");
    c.bench_function("query_evaluate_1000_nodes", |b| {
        b.iter(|| black_box(query.evaluate(&snap).len()));
    });
}

/// Benchmarks [`compute_delta`] between two 1,000-node snapshots differing by a single
/// renamed button (`"Updated Button"`).
fn bench_diff_snapshot(c: &mut Criterion) {
    let snap_a = build_prepared_snapshot(1_000);
    let mut snap_b = snap_a.clone();
    snap_b.snapshot_id = 2;
    if let Some(first_panel) = snap_b.roots.first_mut().and_then(|r| r.children.first_mut()) {
        if let Some(btn) = first_panel.children.first_mut() {
            btn.name = Some("Updated Button".into());
        }
    }

    c.bench_function("diff_1000_nodes_1_change", |b| {
        b.iter(|| black_box(compute_delta(&snap_a, &snap_b, DEFAULT_FULL_SYNC_THRESHOLD)));
    });
}

/// Benchmarks encoding a prepared 1,000-node [`UiSnapshot`] into three wire formats:
/// - `compact_dsl`: [`OutputFormat::CompactDsl`] with bounds and hashes enabled
/// - `json`: [`OutputFormat::Json`] with bounds and hashes enabled
/// - `binary_optk`: Binary `OPTK` framing via [`encode_binary_frame`]
fn bench_codec_encode(c: &mut Criterion) {
    let snap = build_prepared_snapshot(1_000);
    let dsl_opts = FormatOptions {
        format: OutputFormat::CompactDsl,
        include_bounds: true,
        include_hashes: true,
        max_tokens: None,
    };
    let json_opts = FormatOptions {
        format: OutputFormat::Json,
        include_bounds: true,
        include_hashes: true,
        max_tokens: None,
    };

    let mut group = c.benchmark_group("codec_encode_1000_nodes");
    group.bench_function("compact_dsl", |b| {
        b.iter(|| black_box(encode_snapshot(&snap, dsl_opts.clone()).unwrap()));
    });
    group.bench_function("json", |b| {
        b.iter(|| black_box(encode_snapshot(&snap, json_opts.clone()).unwrap()));
    });
    group.bench_function("binary_optk", |b| {
        b.iter(|| black_box(encode_binary_frame(&snap).unwrap()));
    });
    group.finish();
}

// Registers all core benchmarks and generates the Criterion harness entry point.
criterion_group!(
    benches,
    bench_prune_and_hash,
    bench_query_evaluate,
    bench_diff_snapshot,
    bench_codec_encode
);
criterion_main!(benches);