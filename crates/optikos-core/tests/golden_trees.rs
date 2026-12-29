//! Golden-file regression test for `optikos-core`'s pruning, hashing, and encoding pipeline.
//!
//! Loads or constructs an anonymized `"Sign In"` dialog tree, runs
//! [`prune_and_number_roots`] and [`assign_tree_hashes`], encodes the resulting
//! [`UiSnapshot`] as both `CompactDsl` and `Json`, and compares against checked-in golden
//! fixtures under `tests/golden/`. Set `OPTIKOS_UPDATE_GOLDEN=1` (or `true`) to regenerate
//! the fixtures.

use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::PathBuf;

use optikos_core::capabilities::Capabilities;
use optikos_core::codec::{encode_snapshot, FormatOptions, OutputFormat};
use optikos_core::geometry::BoundingBox;
use optikos_core::hash::assign_tree_hashes;
use optikos_core::node::{NodeValue, UiNode};
use optikos_core::prune::prune_and_number_roots;
use optikos_core::role::Role;
use optikos_core::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};

/// Resolves the workspace-level `tests/golden` directory relative to `CARGO_MANIFEST_DIR`.
///
/// # Returns
/// - A [`PathBuf`] pointing to `<workspace_root>/tests/golden`.
fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("golden")
}

/// Checks whether the `OPTIKOS_UPDATE_GOLDEN` environment variable enables fixture updates.
///
/// Returns `true` when set to `"1"` or `"true"` (ASCII case-insensitive), and `false`
/// otherwise or when unset.
fn should_update() -> bool {
    env::var("OPTIKOS_UPDATE_GOLDEN")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Constructs the synthetic `"Sign In"` dialog [`UiNode`] tree used to generate or fall
/// back to the golden fixture.
///
/// Includes a window containing an empty wrapper group (to exercise pruning), a
/// `"Credentials"` group, an editable `"Username"` text field with caret metadata, and
/// `"Cancel"` / `"Continue"` buttons—all with fixed physical bounds at `1.0` scale.
///
/// # Returns
/// - A single-element `Vec<UiNode>` containing the root dialog window.
fn build_anonymized_dialog() -> Vec<UiNode> {
    let mut window = UiNode::new(Role::Window, Capabilities::empty());
    window.name = Some("Sign In".into());
    window.bounds = Some(BoundingBox::from_physical(100, 100, 480, 320, 1.0));

    // Empty wrapper group to exercise pruning.
    let mut empty_wrapper = UiNode::new(Role::Group, Capabilities::empty());
    let mut inner_group = UiNode::new(Role::Group, Capabilities::empty());
    inner_group.name = Some("Credentials".into());
    inner_group.bounds = Some(BoundingBox::from_physical(120, 140, 440, 180, 1.0));

    let mut username = UiNode::new(Role::TextField, Capabilities::EDITABLE);
    username.name = Some("Username".into());
    username.bounds = Some(BoundingBox::from_physical(140, 160, 400, 32, 1.0));
    username.value = Some(NodeValue::Text {
        text: "anon_user".into(),
        caret_offset: Some(9),
        selection: None,
    });

    let mut ok_btn = UiNode::new(Role::Button, Capabilities::empty());
    ok_btn.name = Some("Continue".into());
    ok_btn.bounds = Some(BoundingBox::from_physical(340, 260, 100, 36, 1.0));

    let mut cancel_btn = UiNode::new(Role::Button, Capabilities::empty());
    cancel_btn.name = Some("Cancel".into());
    cancel_btn.bounds = Some(BoundingBox::from_physical(230, 260, 100, 36, 1.0));

    inner_group.children.push(username);
    inner_group.children.push(cancel_btn);
    inner_group.children.push(ok_btn);
    empty_wrapper.children.push(inner_group);
    window.children.push(empty_wrapper);

    vec![window]
}

/// Compares `actual` output against the golden file at `path`, or overwrites it when
/// [`should_update()`] is `true`.
///
/// Normalizes `\r\n` to `\n` before asserting equality so Windows CRLF checkouts do not
/// trigger false-positive mismatches.
///
/// # Inputs
/// - `path`: Path to the expected golden fixture file.
/// - `actual`: Newly generated DSL or JSON string to verify or write.
///
/// # Panics
/// - Panics if reading/writing the fixture fails, or if normalized contents differ.
fn check_or_update(path: &PathBuf, actual: &str) {
    if should_update() {
        fs::write(path, actual).expect("failed to write golden file");
        return;
    }

    let expected = fs::read_to_string(path).unwrap_or_else(|e| {
        panic!(
            "failed to read golden file {}: {e}\nRun with OPTIKOS_UPDATE_GOLDEN=1 to generate it.",
            path.display()
        )
    });

    // Normalize CRLF vs LF so Windows git checkouts don't cause false failures.
    assert_eq!(
        actual.replace("\r\n", "\n"),
        expected.replace("\r\n", "\n"),
        "golden mismatch for {}",
        path.display()
    );
}

/// End-to-end golden test covering pruning, deterministic hashing, and snapshot encoding.
///
/// Loads `tests/golden/raw_dialog.json` (or builds it via [`build_anonymized_dialog`] when
/// missing or updating), runs [`prune_and_number_roots`] and [`assign_tree_hashes`] with
/// app ID `"golden-app"`, wraps the roots in a [`UiSnapshot`], encodes both
/// [`OutputFormat::CompactDsl`] and [`OutputFormat::Json`] (with bounds and hashes enabled),
/// and validates the outputs against `expected_pruned.dsl` and `expected_pruned.json`.
#[test]
fn golden_dialog_prune_hash_and_encode() {
    let dir = golden_dir();
    fs::create_dir_all(&dir).expect("golden dir should exist");

    let raw_path = dir.join("raw_dialog.json");
    let dsl_path = dir.join("expected_pruned.dsl");
    let json_path = dir.join("expected_pruned.json");

    let mut roots: Vec<UiNode> = if should_update() || !raw_path.exists() {
        let built = build_anonymized_dialog();
        if should_update() {
            let raw_json = serde_json::to_string_pretty(&built).expect("serialize raw fixture");
            fs::write(&raw_path, raw_json).expect("write raw_dialog.json");
        }
        built
    } else {
        let raw_text = fs::read_to_string(&raw_path).expect("read raw_dialog.json");
        serde_json::from_str(&raw_text).expect("deserialize raw_dialog.json")
    };

    let mut stats = CaptureStats::default();
    prune_and_number_roots(&mut roots, &SnapshotOptions::default(), &mut stats);

    let mut used = HashSet::new();
    assign_tree_hashes(&mut roots, "golden-app", &mut used);

    let mut snap = UiSnapshot::new(1, 0, "golden", CaptureScope::ActiveWindow);
    snap.roots = roots;
    snap.stats = stats;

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

    let actual_dsl = encode_snapshot(&snap, dsl_opts).expect("encode compact dsl");
    let actual_json = encode_snapshot(&snap, json_opts).expect("encode json");

    check_or_update(&dsl_path, &actual_dsl);
    check_or_update(&json_path, &actual_json);
}