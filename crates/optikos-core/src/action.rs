use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::geometry::Point;
use crate::node::ToggleState;
use crate::query::{NodeTarget, SelectorQuery};

/// Default ceiling of viewport scroll iterations for bounded `ScrollFind` loops (SPEC §7.1.B).
pub const DEFAULT_MAX_SCROLL_PAGES: u32 = 20;

/// Scroll percentage threshold at which a `ScrollFind` loop halts at the end of a container (SPEC §7.1.B).
pub const SCROLL_END_PERCENT: f64 = 99.9;

/// Mouse button variants for pointer synthesis actions (SPEC §6.1.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

/// Scroll direction variants for `Action::Scroll` (SPEC §6.1.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScrollDirection {
    Up,
    Down,
    Left,
    Right,
}

/// Scroll distance unit variants for `Action::Scroll` (SPEC §6.1.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScrollAmount {
    Page,
    Line,
    Pixels(i32),
}

bitflags! {
    /// Keyboard modifier mask for `KeyPress` and `KeyCombo` actions (SPEC §6.1.A).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct ModifierMask: u8 {
        const CTRL  = 1 << 0;
        const ALT   = 1 << 1;
        const SHIFT = 1 << 2;
        const META  = 1 << 3;
    }
}

/// Platform-normalized keyboard key identifiers for synthetic keystrokes (SPEC §6.1.A).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum KeyCode {
    Enter,
    Tab,
    Escape,
    Backspace,
    Delete,
    Space,
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    Char(char),
    Named(String),
}

/// Three-tier text entry dispatch strategy (SPEC §6.3.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TextEntryMode {
    /// Tier 1 semantic value assignment with automatic fallback to Unicode keystrokes
    /// or clipboard paste (excluding clipboard paste on `PASSWORD` fields).
    #[default]
    Auto,
    /// Direct OS accessibility value assignment (`ValuePattern`, `EditableText`, `kAXValue`).
    SemanticValue,
    /// Focus target and emit OS Unicode keystroke events (`KEYEVENTF_UNICODE`, `CGEvent`).
    UnicodeKeystrokes,
    /// Snapshot clipboard, write payload, paste via `Ctrl/Cmd+V`, and restore clipboard.
    ClipboardPaste,
}

/// Post-action UI mutation settlement strategy (SPEC §6.4.B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum SettlePolicy {
    /// Return immediately after the native OS call or input synthesis completes.
    None,
    /// Sleep for a fixed bounded duration (`10..=2_000 ms`).
    FixedDelay(u64),
    /// Wait until OS accessibility structure/property events go quiet for `quiet_window_ms`,
    /// capped at `max_wait_ms` (default for clicks and navigations).
    UntilTreeQuiet {
        quiet_window_ms: u64,
        max_wait_ms: u64,
    },
    /// Poll or await accessibility events until `condition` matches or `timeout_ms` expires.
    VerifyCondition {
        condition: SelectorQuery,
        timeout_ms: u64,
    },
}

impl Default for SettlePolicy {
    fn default() -> Self {
        Self::UntilTreeQuiet {
            quiet_window_ms: 50,
            max_wait_ms: 500,
        }
    }
}

/// Canonical deterministic actuation catalog (SPEC §6.1.A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Action {
    // --- Semantic Control Actions ---
    Click {
        target: NodeTarget,
    },
    DoubleClick {
        target: NodeTarget,
    },
    RightClick {
        target: NodeTarget,
    },
    Toggle {
        target: NodeTarget,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desired_state: Option<ToggleState>,
    },
    Select {
        target: NodeTarget,
    },
    Expand {
        target: NodeTarget,
    },
    Collapse {
        target: NodeTarget,
    },
    ScrollIntoView {
        target: NodeTarget,
    },
    /// Forces a `VIRTUALIZED` placeholder item to materialize its semantic subtree (SPEC §7.1.B).
    RealizeItem {
        target: NodeTarget,
    },

    // --- Text & Range Value Actions ---
    SetText {
        target: NodeTarget,
        text: String,
        #[serde(default = "default_true")]
        clear_first: bool,
        #[serde(default)]
        entry_mode: TextEntryMode,
    },
    AppendText {
        target: NodeTarget,
        text: String,
        #[serde(default)]
        entry_mode: TextEntryMode,
    },
    ClearText {
        target: NodeTarget,
    },
    SetRangeValue {
        target: NodeTarget,
        value: f64,
    },

    // --- Viewport Scrolling ---
    Scroll {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeTarget>,
        direction: ScrollDirection,
        amount: ScrollAmount,
    },

    // --- Keyboard Synthesis ---
    KeyPress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeTarget>,
        key: KeyCode,
    },
    KeyCombo {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeTarget>,
        modifiers: ModifierMask,
        key: KeyCode,
    },
    KeyDown {
        key: KeyCode,
    },
    KeyUp {
        key: KeyCode,
    },

    // --- Raw Physical Pointer Synthesis ---
    MouseMove {
        point: Point,
    },
    MouseClickAt {
        point: Point,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "default_click_count")]
        click_count: u8,
    },
    DragAndDrop {
        source: NodeTarget,
        destination: NodeTarget,
    },

    // --- Window & Focus Lifecycle ---
    Focus {
        target: NodeTarget,
    },
    ActivateWindow {
        window_id: u64,
    },
    MinimizeWindow {
        window_id: u64,
    },
    MaximizeWindow {
        window_id: u64,
    },
    RestoreWindow {
        window_id: u64,
    },
    CloseWindow {
        window_id: u64,
    },
}

const fn default_true() -> bool {
    true
}

const fn default_click_count() -> u8 {
    1
}

const fn default_max_scroll_pages() -> u32 {
    DEFAULT_MAX_SCROLL_PAGES
}

impl Action {
    /// Returns a short canonical verb tag used in rate-limiting, loop detection,
    /// error diagnostics, and JSONL audit logs.
    #[must_use]
    pub const fn verb_tag(&self) -> &'static str {
        match self {
            Self::Click { .. } => "Click",
            Self::DoubleClick { .. } => "DoubleClick",
            Self::RightClick { .. } => "RightClick",
            Self::Toggle { .. } => "Toggle",
            Self::Select { .. } => "Select",
            Self::Expand { .. } => "Expand",
            Self::Collapse { .. } => "Collapse",
            Self::ScrollIntoView { .. } => "ScrollIntoView",
            Self::RealizeItem { .. } => "RealizeItem",
            Self::SetText { .. } => "SetText",
            Self::AppendText { .. } => "AppendText",
            Self::ClearText { .. } => "ClearText",
            Self::SetRangeValue { .. } => "SetRangeValue",
            Self::Scroll { .. } => "Scroll",
            Self::KeyPress { .. } => "KeyPress",
            Self::KeyCombo { .. } => "KeyCombo",
            Self::KeyDown { .. } => "KeyDown",
            Self::KeyUp { .. } => "KeyUp",
            Self::MouseMove { .. } => "MouseMove",
            Self::MouseClickAt { .. } => "MouseClickAt",
            Self::DragAndDrop { .. } => "DragAndDrop",
            Self::Focus { .. } => "Focus",
            Self::ActivateWindow { .. } => "ActivateWindow",
            Self::MinimizeWindow { .. } => "MinimizeWindow",
            Self::MaximizeWindow { .. } => "MaximizeWindow",
            Self::RestoreWindow { .. } => "RestoreWindow",
            Self::CloseWindow { .. } => "CloseWindow",
        }
    }

    /// Returns the primary `NodeTarget` referenced by this action, if any.
    #[must_use]
    pub const fn target(&self) -> Option<&NodeTarget> {
        match self {
            Self::Click { target }
            | Self::DoubleClick { target }
            | Self::RightClick { target }
            | Self::Toggle { target, .. }
            | Self::Select { target }
            | Self::Expand { target }
            | Self::Collapse { target }
            | Self::ScrollIntoView { target }
            | Self::RealizeItem { target }
            | Self::SetText { target, .. }
            | Self::AppendText { target, .. }
            | Self::ClearText { target }
            | Self::SetRangeValue { target, .. }
            | Self::Focus { target } => Some(target),
            Self::Scroll { target, .. }
            | Self::KeyPress { target, .. }
            | Self::KeyCombo { target, .. } => target.as_ref(),
            Self::DragAndDrop { source, .. } => Some(source),
            Self::KeyDown { .. }
            | Self::KeyUp { .. }
            | Self::MouseMove { .. }
            | Self::MouseClickAt { .. }
            | Self::ActivateWindow { .. }
            | Self::MinimizeWindow { .. }
            | Self::MaximizeWindow { .. }
            | Self::RestoreWindow { .. }
            | Self::CloseWindow { .. } => None,
        }
    }
}

/// Execution guard and dispatch flags controlling how an `Action` is validated
/// and settled (SPEC §6.1, §6.2, §6.4, §7.1.B).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOptions {
    /// Expected `snapshot_id` when resolving ephemeral `@ref` targets (`None` skips strict guard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_snapshot_id: Option<u64>,
    /// Bypass native semantic control patterns and force Tier 2 hardware input synthesis.
    #[serde(default)]
    pub force_hardware: bool,
    /// Forbid Tier 2 hardware synthesis fallback if native semantic patterns are unsupported.
    #[serde(default)]
    pub semantic_only: bool,
    /// If a `SelectorQuery` matches multiple nodes, act on the first match instead of failing.
    #[serde(default)]
    pub allow_first_match: bool,
    /// Automatically invoke `ScrollIntoView` if target carries `Capabilities::OFFSCREEN` (`default: true`).
    #[serde(default = "default_true")]
    pub auto_scroll_into_view: bool,
    /// Perform bounded page-by-page `ScrollFind` inside `SCROLLABLE`/`VIRTUALIZED` containers
    /// when a target selector is not yet realized in the current viewport (SPEC §7.1.B).
    #[serde(default)]
    pub scroll_to_find: bool,
    /// Maximum viewport scroll pages attempted by `ScrollFind` (`default: 20`, SPEC §7.1.B).
    #[serde(default = "default_max_scroll_pages")]
    pub max_scroll_pages: u32,
    /// Restore prior mouse cursor position after hardware coordinate clicks (`default: false`).
    #[serde(default)]
    pub restore_cursor: bool,
    /// Inter-key pacing delay in milliseconds for `UnicodeKeystrokes` (`0..=100 ms`).
    #[serde(default)]
    pub key_delay_ms: u64,
    /// Post-action UI settlement policy.
    #[serde(default)]
    pub settle: SettlePolicy,
}

impl Default for ActionOptions {
    fn default() -> Self {
        Self {
            expected_snapshot_id: None,
            force_hardware: false,
            semantic_only: false,
            allow_first_match: false,
            auto_scroll_into_view: true,
            scroll_to_find: false,
            max_scroll_pages: DEFAULT_MAX_SCROLL_PAGES,
            restore_cursor: false,
            key_delay_ms: 0,
            settle: SettlePolicy::default(),
        }
    }
}

/// How an actuation request was satisfied by the platform driver (SPEC §6.1.B.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExecutionStatus {
    /// Executed cleanly via native OS accessibility control patterns.
    ExecutedSemantic,
    /// Executed via Tier 2 coordinate pointer or Unicode keystroke synthesis.
    ExecutedHardwareFallback,
    /// Control was already in the requested target state; no redundant OS mutation emitted.
    NoOpAlreadyInTargetState,
}

/// Resolved target metadata returned inside `ActionOutcome`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResolvedTargetInfo {
    pub ref_id: u32,
    pub stable_hash: u64,
}

/// Structured execution receipt returned by every `execute_action` call (SPEC §6.1.B.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOutcome {
    pub status: ExecutionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_target: Option<ResolvedTargetInfo>,
    pub elapsed_ms: u64,
}