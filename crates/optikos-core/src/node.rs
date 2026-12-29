//! Core semantic UI node, control value, provenance, and top-level window context types
//! for `optikos-core`.
//!
//! Defines [`REDACTED_VALUE`], [`ToggleState`], [`NodeValue`], [`ContentProvenance`],
//! [`PlatformMeta`], and [`WindowContext`] used across snapshot capture, diffing,
//! serialization, and security redaction pipelines.

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::geometry::BoundingBox;
use crate::role::Role;

/// Sentinel value replacing password and credential contents at extraction time to
/// prevent secrets from entering snapshots, logs, or LLM prompts.
pub const REDACTED_VALUE: &str = "[REDACTED]";

/// Tri-state toggle value exposed by checkboxes, switches, and toggle buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToggleState {
    /// Control is unchecked, inactive, or switched off.
    Off,
    /// Control is checked, active, or switched on.
    On,
    /// Control is in a mixed or partially selected state.
    Indeterminate,
}

/// Typed control value union carried by stateful UI controls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NodeValue {
    /// Text string contents with optional caret offset and active selection range
    /// `(start, end)`.
    Text {
        /// Current text contents of the control (or [`REDACTED_VALUE`] for passwords).
        text: String,
        /// Optional zero-based character or byte offset of the input caret.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caret_offset: Option<usize>,
        /// Optional active text selection range `(start, end)`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection: Option<(usize, usize)>,
    },
    /// Bounded numeric range value for sliders, spin buttons, scrollbars, and progress
    /// indicators.
    Range {
        /// Current numeric value within `[min, max]`.
        current: f64,
        /// Minimum allowed numeric value.
        min: f64,
        /// Maximum allowed numeric value.
        max: f64,
        /// Optional discrete step increment advertised by the control.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
    },
    /// Binary or tri-state toggle state.
    Toggle(ToggleState),
}

impl NodeValue {
    /// Convenience constructor for a plain [`NodeValue::Text`] value without caret or
    /// selection metadata.
    ///
    /// # Inputs
    /// - `value`: Any value convertible into a `String`.
    ///
    /// # Returns
    /// - A [`NodeValue::Text`] variant with `caret_offset: None` and `selection: None`.
    #[must_use]
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text {
            text: value.into(),
            caret_offset: None,
            selection: None,
        }
    }

    /// Returns the underlying string slice if this value is [`NodeValue::Text`].
    ///
    /// # Inputs
    /// - `&self`: The [`NodeValue`] to inspect.
    ///
    /// # Returns
    /// - `Some(&str)` referencing `text` when `self` is [`NodeValue::Text`]; `None` for
    ///   range or toggle values.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }
}

/// Trust boundary classification distinguishing native OS controls from embedded web
/// document content.
///
/// Used by serialization codecs to isolate untrusted content inside explicit delimiter
/// blocks and mitigate prompt-injection risks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ContentProvenance {
    /// Native operating system control or desktop application chrome (default).
    #[default]
    TrustedChrome,
    /// Content originating inside a `Role::Document` web, Electron, or iframe subtree.
    UntrustedContent,
}

/// Optional raw OS diagnostic attributes and virtualization metadata attached when
/// `include_raw_meta` is enabled or on virtualized containers.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PlatformMeta {
    /// Developer automation ID (`AutomationId`, `AXIdentifier`, `accessible-id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automation_id: Option<String>,
    /// Native toolkit window or widget class name (`ClassName`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_name: Option<String>,
    /// Raw OS role string or numeric discriminant before normalization.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native_role: Option<String>,
    /// Native subrole string (for example, macOS `AXSubrole`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_subrole: Option<String>,
    /// Trust provenance marker for prompt-injection isolation.
    #[serde(default)]
    pub provenance: ContentProvenance,
    /// Total item or row count advertised by a virtualized container.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_total_count: Option<usize>,
    /// Visible item index range `(start_inclusive, end_exclusive)` inside a virtualized
    /// viewport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_visible_range: Option<(usize, usize)>,
}

/// Top-level window metadata included in [`crate::snapshot::UiSnapshot`] and
/// `WindowLifecycle` events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowContext {
    /// Platform-specific native window identifier (`HWND`, `CGWindowID`, or D-Bus path
    /// hash).
    pub window_id: u64,
    /// Owning OS process ID.
    pub pid: u32,
    /// Normalized executable or process name (for example, `"chrome.exe"`, `"Code"`).
    pub process_name: String,
    /// Top-level window title.
    pub title: String,
    /// Virtual-desktop physical and logical bounds of the window.
    pub bounds: BoundingBox,
    /// `true` if this window is the active OS foreground or focused window.
    pub is_focused: bool,
    /// Front-to-back stacking order (`0` = topmost captured window).
    pub z_order: u32,
    /// `true` if subtree extraction was skipped due to `AccessControlPolicy`.
    #[serde(default)]
    pub access_blocked: bool,
}

/// Canonical normalized semantic UI tree node representing a single accessible element
/// after platform extraction and normalization.
///
/// Combines ephemeral per-snapshot addressing (`ref_id`), deterministic cross-snapshot
/// identity (`stable_hash`), semantic classification (`role`, `capabilities`), optional
/// text/value/geometry metadata, and ordered surviving `children`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiNode {
    /// Ephemeral per-snapshot monotonic handle (`1`, `2`, `3`...), rendered as `@1`,
    /// `@2` in `CompactDsl`.
    pub ref_id: u32,
    /// Deterministic 64-bit structural fingerprint surviving re-renders and sibling
    /// shifts.
    pub stable_hash: u64,
    /// Canonical WAI-ARIA-aligned semantic [`Role`].
    pub role: Role,
    /// 32-bit [`Capabilities`] bitmask of interaction patterns, runtime states, and
    /// visibility flags.
    pub capabilities: Capabilities,
    /// Primary accessible label, trimmed of redundant whitespace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Secondary help text, tooltip, or ARIA description.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Input hint text displayed when an editable control is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Keyboard accelerator or mnemonic advertised by the control (for example,
    /// `"Ctrl+S"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    /// Current typed control value (automatically scrubbed to [`REDACTED_VALUE`] when
    /// [`Capabilities::PASSWORD`] is set).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<NodeValue>,
    /// Screen-space bounding box in physical and logical coordinates.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<BoundingBox>,
    /// Optional raw OS diagnostic metadata and virtualization metrics.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_meta: Option<PlatformMeta>,
    /// Ordered semantic child nodes surviving tree pruning.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<UiNode>,
}

impl UiNode {
    /// Creates a new [`UiNode`] with zeroed identifiers (`ref_id: 0`, `stable_hash: 0`),
    /// `None` optional metadata, and an empty `children` list, immediately enforcing
    /// password redaction if [`Capabilities::PASSWORD`] is set.
    ///
    /// # Inputs
    /// - `role`: Canonical [`Role`] of the node.
    /// - `capabilities`: Initial [`Capabilities`] bitmask.
    ///
    /// # Returns
    /// - A newly initialized [`UiNode`] with [`UiNode::enforce_password_redaction`] already
    ///   applied.
    #[must_use]
    pub fn new(role: Role, capabilities: Capabilities) -> Self {
        let mut node = Self {
            ref_id: 0,
            stable_hash: 0,
            role,
            capabilities,
            name: None,
            description: None,
            placeholder: None,
            shortcut: None,
            value: None,
            bounds: None,
            platform_meta: None,
            children: Vec::new(),
        };
        node.enforce_password_redaction();
        node
    }

    /// Scrubs `value` to `Some(NodeValue::text(REDACTED_VALUE))` whenever
    /// [`Capabilities::PASSWORD`] is set so sensitive credentials cannot leak across
    /// serialization, logging, or diff boundaries.
    ///
    /// Leaves `value` untouched for non-password controls.
    ///
    /// # Inputs
    /// - `&mut self`: The [`UiNode`] to inspect and redact in place.
    pub fn enforce_password_redaction(&mut self) {
        if self.capabilities.contains(Capabilities::PASSWORD) {
            self.value = Some(NodeValue::text(REDACTED_VALUE));
        }
    }

    /// Returns the developer `automation_id` stored in `platform_meta`, if present.
    ///
    /// # Inputs
    /// - `&self`: The [`UiNode`] to inspect.
    ///
    /// # Returns
    /// - `Some(&str)` referencing `PlatformMeta::automation_id`, or `None` when
    ///   `platform_meta` or `automation_id` is absent.
    #[must_use]
    pub fn automation_id(&self) -> Option<&str> {
        self.platform_meta
            .as_ref()
            .and_then(|meta| meta.automation_id.as_deref())
    }

    /// Recursively counts the total number of nodes in this subtree, including `self`.
    ///
    /// # Inputs
    /// - `&self`: Root [`UiNode`] of the subtree to count.
    ///
    /// # Returns
    /// - Total node count (`>= 1`).
    #[must_use]
    pub fn subtree_len(&self) -> usize {
        1 + self.children.iter().map(Self::subtree_len).sum::<usize>()
    }
}

/// Unit tests verifying automatic password redaction and recursive subtree counting on
/// [`UiNode`].
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that [`UiNode::enforce_password_redaction`] replaces plaintext credentials
    /// with [`REDACTED_VALUE`] when [`Capabilities::PASSWORD`] is set.
    ///
    /// Creates a `TextField` with `EDITABLE | FOCUSABLE | PASSWORD`, assigns `"hunter2"` to
    /// `value`, calls `enforce_password_redaction`, and asserts `as_text()` returns
    /// `Some(REDACTED_VALUE)`.
    #[test]
    fn password_node_redacts_value_automatically() {
        let mut node = UiNode::new(
            Role::TextField,
            Capabilities::EDITABLE | Capabilities::FOCUSABLE | Capabilities::PASSWORD,
        );
        node.value = Some(NodeValue::text("hunter2"));
        node.enforce_password_redaction();

        assert_eq!(
            node.value.as_ref().and_then(NodeValue::as_text),
            Some(REDACTED_VALUE)
        );
    }

    /// Verifies that [`UiNode::subtree_len`] counts the root node and all nested descendants.
    ///
    /// Builds a 4-node tree (`Window -> Group -> [Button, Label]`) and asserts
    /// `root.subtree_len()` returns `4`.
    #[test]
    fn subtree_len_counts_root_and_descendants() {
        let mut root = UiNode::new(Role::Window, Capabilities::empty());
        let mut group = UiNode::new(Role::Group, Capabilities::empty());
        group
            .children
            .push(UiNode::new(Role::Button, Capabilities::CLICKABLE));
        group
            .children
            .push(UiNode::new(Role::Label, Capabilities::empty()));
        root.children.push(group);

        assert_eq!(root.subtree_len(), 4);
    }
}