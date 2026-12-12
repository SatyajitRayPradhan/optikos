use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::geometry::BoundingBox;
use crate::role::Role;

/// Sentinel value replacing password/credential contents at extraction (SPEC §1.2, §3.3, §8.1).
pub const REDACTED_VALUE: &str = "[REDACTED]";

/// Tri-state toggle value exposed by checkboxes, switches, and toggle buttons (SPEC §3.3.B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ToggleState {
    Off,
    On,
    Indeterminate,
}

/// Typed control value union carried by stateful UI controls (SPEC §3.3.B).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum NodeValue {
    /// Text string contents with optional caret offset and active selection range `(start, end)`.
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        caret_offset: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selection: Option<(usize, usize)>,
    },
    /// Bounded numeric range value for sliders, spin buttons, scrollbars, and progress indicators.
    Range {
        current: f64,
        min: f64,
        max: f64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<f64>,
    },
    /// Binary or tri-state toggle state.
    Toggle(ToggleState),
}

impl NodeValue {
    /// Convenience constructor for a plain text value without caret/selection metadata.
    #[must_use]
    pub fn text(value: impl Into<String>) -> Self {
        Self::Text {
            text: value.into(),
            caret_offset: None,
            selection: None,
        }
    }

    /// Returns the underlying string slice if this value is `NodeValue::Text`.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }
    }
}

/// Trust boundary classification distinguishing native OS controls from embedded
/// web document content (SPEC §8.4.B).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ContentProvenance {
    /// Native operating system control or desktop application chrome.
    #[default]
    TrustedChrome,
    /// Content originating inside a `Role::Document` web/Electron/iframe subtree.
    UntrustedContent,
}

/// Optional raw OS diagnostic attributes and virtualization metadata attached
/// when `include_raw_meta` is enabled or on virtualized containers (SPEC §3.3.A, §7.1).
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
    /// Native subrole string (e.g., macOS `AXSubrole`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ax_subrole: Option<String>,
    /// Trust provenance marker for prompt-injection isolation (SPEC §8.4.B).
    #[serde(default)]
    pub provenance: ContentProvenance,
    /// Total item/row count advertised by a virtualized container (SPEC §7.1.A).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_total_count: Option<usize>,
    /// Visible item index range `(start_inclusive, end_exclusive)` inside a virtualized viewport.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_visible_range: Option<(usize, usize)>,
}

/// Top-level window metadata included in `UiSnapshot` and `WindowLifecycle` events (SPEC §3.4.A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowContext {
    /// Platform-specific native window identifier (`HWND`, `CGWindowID`, or D-Bus path hash).
    pub window_id: u64,
    /// Owning OS process ID.
    pub pid: u32,
    /// Normalized executable/process name (e.g., `"chrome.exe"`, `"Code"`).
    pub process_name: String,
    /// Top-level window title.
    pub title: String,
    /// Virtual-desktop physical and logical bounds of the window.
    pub bounds: BoundingBox,
    /// `true` if this window is the active OS foreground/focused window.
    pub is_focused: bool,
    /// Front-to-back stacking order (`0` = topmost captured window).
    pub z_order: u32,
    /// `true` if subtree extraction was skipped due to `AccessControlPolicy` (SPEC §8.2.A).
    #[serde(default)]
    pub access_blocked: bool,
}

/// Canonical normalized semantic UI tree node (SPEC §3.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UiNode {
    /// Ephemeral per-snapshot monotonic handle (`1`, `2`, `3`...), rendered as `@1`, `@2` in DSL.
    pub ref_id: u32,
    /// Deterministic 64-bit structural fingerprint surviving re-renders and sibling shifts.
    pub stable_hash: u64,
    /// Canonical WAI-ARIA-aligned semantic role.
    pub role: Role,
    /// 32-bit bitmask of interaction patterns, runtime states, and visibility flags.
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
    /// Keyboard accelerator or mnemonic advertised by the control (e.g., `"Ctrl+S"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    /// Current typed control value (automatically scrubbed to `"[REDACTED]"` if `PASSWORD` is set).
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
    /// Creates a new `UiNode` with default `None` optional metadata and empty `children`,
    /// immediately enforcing password redaction if `Capabilities::PASSWORD` is set.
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

    /// Scrubs `value` to `"[REDACTED]"` whenever `Capabilities::PASSWORD` is set
    /// so sensitive credentials never leak across serialization or diff boundaries (SPEC §3.2, §8.1).
    pub fn enforce_password_redaction(&mut self) {
        if self.capabilities.contains(Capabilities::PASSWORD) {
            self.value = Some(NodeValue::text(REDACTED_VALUE));
        }
    }

    /// Returns the developer `automation_id` if present in `platform_meta`.
    #[must_use]
    pub fn automation_id(&self) -> Option<&str> {
        self.platform_meta
            .as_ref()
            .and_then(|meta| meta.automation_id.as_deref())
    }

    /// Counts total nodes in this subtree including `self`.
    #[must_use]
    pub fn subtree_len(&self) -> usize {
        1 + self.children.iter().map(Self::subtree_len).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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