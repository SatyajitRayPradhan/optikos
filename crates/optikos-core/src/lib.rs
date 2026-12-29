//! `optikos-core` — Cross-platform semantic UI perception, pruning, deterministic
//! hashing, query evaluation, security policy enforcement, and actuation contract.
//!
//! This crate forms the platform-agnostic core of Optikos. Native OS backends
//! (`optikos-win`, `optikos-linux`, `optikos-mac`), C-ABI bindings (`optikos-ffi`),
//! and the command-line runner (`optikos-cli`) depend exclusively on the schemas and
//! [`driver::PlatformDriver`] trait defined here.

/// UI interaction commands, options, target resolution info, and execution outcomes.
pub mod action;
/// In-memory handle registry mapping snapshot `ref_id` values to platform element handles.
pub mod cache;
/// Bitflags describing supported interaction and state capabilities on a [`node::UiNode`].
pub mod capabilities;
/// Text (`CompactDsl`, `Json`, `JsonPretty`) and binary (`OPTK`) snapshot/delta codecs.
pub mod codec;
/// Incremental snapshot diffing and delta operation generation.
pub mod diff;
/// Core [`driver::PlatformDriver`] trait and OS permission reporting schemas.
pub mod driver;
/// Structured error types and [`error::OptikosResult`] alias across `optikos-core`.
pub mod error;
/// Accessibility event types, filters, and publisher/stream dispatch primitives.
pub mod event;
/// Physical/logical coordinates, bounding boxes, and display DPI metadata.
pub mod geometry;
/// Label normalization and deterministic structural hashing for UI nodes.
pub mod hash;
/// In-memory mock driver implementation for headless testing and integration suites.
pub mod mock;
/// Core semantic UI tree node, value, toggle state, and window context types.
pub mod node;
/// Tree pruning, wrapper flattening, and sequential `ref_id` assignment.
pub mod prune;
/// Selector query parser, AST, and snapshot evaluation engine.
pub mod query;
/// Platform-agnostic semantic UI role enumeration.
pub mod role;
/// Access control policies, secret redaction, destructive-action guards, and audit logging.
pub mod security;
/// Capture scope, snapshot options, statistics, and [`snapshot::UiSnapshot`] container.
pub mod snapshot;

/// Ergonomic re-exports of the primary types and traits across `optikos-core`.
pub mod prelude {
    pub use crate::action::{
        Action, ActionOptions, ActionOutcome, ExecutionStatus, KeyCode, ModifierMask, MouseButton,
        ResolvedTargetInfo, ScrollAmount, ScrollDirection, SettlePolicy, TextEntryMode,
    };
    pub use crate::cache::HandleRegistry;
    pub use crate::capabilities::Capabilities;
    pub use crate::codec::{
        decode_binary_frame, encode_binary_frame, encode_delta, encode_snapshot, FormatOptions,
        OutputFormat,
    };
    pub use crate::diff::{compute_delta, DeltaOp, SnapshotDelta, DEFAULT_FULL_SYNC_THRESHOLD};
    pub use crate::driver::{PermissionReport, PlatformDriver};
    pub use crate::error::{OptikosError, OptikosResult};
    pub use crate::event::{
        ChangedProperty, EventFilter, EventNodeSummary, EventPublisher, EventStream,
        LivePoliteness, StructureChangeType, UiEvent, WindowEventKind,
    };
    pub use crate::geometry::{BoundingBox, DisplayInfo, Point};
    pub use crate::hash::{assign_tree_hashes, normalize_label};
    pub use crate::mock::MockDriver;
    pub use crate::node::{
        ContentProvenance, NodeValue, PlatformMeta, ToggleState, UiNode, WindowContext,
        REDACTED_VALUE,
    };
    pub use crate::prune::prune_and_number_roots;
    pub use crate::query::{NodeTarget, PositionalFilter, Predicate, SelectorExpr, SelectorQuery};
    pub use crate::role::Role;
    pub use crate::security::{
        append_audit_record, is_destructive_label, sanitize_and_redact_tree, AccessControlPolicy,
        AccessPolicyMode, ConfirmationDecision, ConfirmationHook, ExecutionGuard,
        ExecutionGuardPolicy, ZeroizingSecret,
    };
    pub use crate::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};
}

/// Canonical crate version string reported in diagnostics and FFI metadata.
pub const CORE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// End-to-end integration tests exercising the full `optikos-core` pipeline using
/// [`MockDriver`].
#[cfg(test)]
mod integration_tests {
    use crate::prelude::*;

    /// Verifies capture, password redaction, DSL encoding, selector querying, text actuation,
    /// and incremental delta computation against a synthetic `"Account Portal"` scene.
    ///
    /// Builds a mock window with a `"Username"` field, a `"Password"` field containing
    /// `"top-secret-password"`, and a `"Sign In"` button, then:
    /// 1. Captures an initial snapshot, encodes it as `CompactDsl`, and asserts the password
    ///    value is replaced with `"[REDACTED]"`.
    /// 2. Queries `role=TextField && name="Username"` and executes [`Action::SetText`] with
    ///    `expected_snapshot_id` set to the first snapshot.
    /// 3. Captures a second snapshot, computes a [`SnapshotDelta`], and verifies a single
    ///    incremental operation reflecting the updated value without requiring a full sync.
    #[test]
    fn full_pipeline_capture_dsl_query_actuate_and_delta() {
        let driver = MockDriver::new();
        let win_bounds = BoundingBox::from_physical(0, 0, 1280, 720, 1.5);
        let window = WindowContext {
            window_id: 0xfeed_face,
            pid: 9001,
            process_name: "portal.exe".into(),
            title: "Account Portal".into(),
            bounds: win_bounds,
            is_focused: true,
            z_order: 0,
            access_blocked: false,
        };

        let mut root = UiNode::new(Role::Window, Capabilities::empty());
        root.name = Some("Account Portal".into());
        root.bounds = Some(win_bounds);

        let mut user_input = UiNode::new(Role::TextField, Capabilities::EDITABLE | Capabilities::FOCUSABLE);
        user_input.name = Some("Username".into());
        user_input.bounds = Some(BoundingBox::from_physical(100, 120, 300, 36, 1.5));

        let mut pass_input = UiNode::new(
            Role::TextField,
            Capabilities::EDITABLE | Capabilities::FOCUSABLE | Capabilities::PASSWORD,
        );
        pass_input.name = Some("Password".into());
        pass_input.value = Some(NodeValue::text("top-secret-password"));
        pass_input.bounds = Some(BoundingBox::from_physical(100, 170, 300, 36, 1.5));

        let mut submit_btn = UiNode::new(Role::Button, Capabilities::CLICKABLE | Capabilities::FOCUSABLE);
        submit_btn.name = Some("Sign In".into());
        submit_btn.bounds = Some(BoundingBox::from_physical(100, 220, 140, 40, 1.5));

        root.children = vec![user_input, pass_input, submit_btn];
        driver.set_scene(vec![window], vec![root]);

        // 1. Capture & render CompactDsl
        let snap1 = driver
            .capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())
            .unwrap();
        let dsl1 = encode_snapshot(&snap1, FormatOptions::default()).unwrap();
        assert!(dsl1.contains("val=\"[REDACTED]\""));
        assert!(!dsl1.contains("top-secret-password"));

        // 2. Query & type username
        let query = SelectorQuery::parse(r#"role=TextField && name="Username""#).unwrap();
        let matches = query.evaluate(&snap1);
        assert_eq!(matches.len(), 1);
        let user_ref = matches[0].ref_id;

        driver
            .execute_action(
                &Action::SetText {
                    target: NodeTarget::RefId(user_ref),
                    text: "satyajit".into(),
                    clear_first: true,
                    entry_mode: TextEntryMode::Auto,
                },
                &ActionOptions {
                    expected_snapshot_id: Some(snap1.snapshot_id),
                    ..ActionOptions::default()
                },
            )
            .unwrap();

        // 3. Re-capture & compute incremental delta
        let snap2 = driver
            .capture_snapshot(&CaptureScope::ActiveWindow, &SnapshotOptions::default())
            .unwrap();
        let delta = compute_delta(&snap1, &snap2, DEFAULT_FULL_SYNC_THRESHOLD);
        assert!(!delta.full_snapshot_required);
        assert_eq!(delta.operations.len(), 1);

        let delta_dsl = encode_delta(&delta, FormatOptions::default()).unwrap();
        assert!(delta_dsl.contains("val=\"satyajit\""));
    }
}