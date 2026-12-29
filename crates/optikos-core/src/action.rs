//! UI interaction commands, input primitives, settlement policies, and execution outcomes
//! for `optikos-core`.
//!
//! Defines the platform-agnostic actuation schema executed by [`crate::driver::PlatformDriver`]
//! implementations, including pointer/keyboard synthesis types, text-entry dispatch tiers,
//! post-action tree-settlement policies, and structured action outcomes.

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::geometry::Point;
use crate::node::ToggleState;
use crate::query::{NodeTarget, SelectorQuery};

/// Default maximum number of viewport scroll iterations for bounded `ScrollFind` loops.
pub const DEFAULT_MAX_SCROLL_PAGES: u32 = 20;

/// Scroll percentage threshold at which a `ScrollFind` loop halts at the end of a container.
pub const SCROLL_END_PERCENT: f64 = 99.9;

/// Mouse button variants for pointer synthesis actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum MouseButton {
    /// Primary (left) mouse button.
    #[default]
    Left,
    /// Secondary (right / context-menu) mouse button.
    Right,
    /// Middle (wheel-click) mouse button.
    Middle,
}

/// Scroll direction variants for `Action::Scroll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScrollDirection {
    /// Scroll upward toward earlier content.
    Up,
    /// Scroll downward toward later content.
    Down,
    /// Scroll left toward earlier horizontal content.
    Left,
    /// Scroll right toward later horizontal content.
    Right,
}

/// Scroll distance unit variants for `Action::Scroll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ScrollAmount {
    /// Scroll by approximately one visible viewport page.
    Page,
    /// Scroll by a single logical line or detent.
    Line,
    /// Scroll by an explicit pixel delta.
    Pixels(i32),
}

bitflags! {
    /// Bitmask of keyboard modifier keys held during `KeyPress` and `KeyCombo` actions.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct ModifierMask: u8 {
        /// Control (`Ctrl`) modifier key.
        const CTRL  = 1 << 0;
        /// Alternate (`Alt` / `Option`) modifier key.
        const ALT   = 1 << 1;
        /// Shift modifier key.
        const SHIFT = 1 << 2;
        /// Meta (`Windows` / `Command` / `Super`) modifier key.
        const META  = 1 << 3;
    }
}

/// Platform-normalized keyboard key identifiers for synthetic keystrokes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum KeyCode {
    /// Enter / Return key.
    Enter,
    /// Horizontal Tab key.
    Tab,
    /// Escape key.
    Escape,
    /// Backspace key.
    Backspace,
    /// Forward Delete key.
    Delete,
    /// Spacebar key.
    Space,
    /// Up arrow navigation key.
    ArrowUp,
    /// Down arrow navigation key.
    ArrowDown,
    /// Left arrow navigation key.
    ArrowLeft,
    /// Right arrow navigation key.
    ArrowRight,
    /// Home navigation key.
    Home,
    /// End navigation key.
    End,
    /// Page Up navigation key.
    PageUp,
    /// Page Down navigation key.
    PageDown,
    /// Function key identified by index (`1..=24`).
    F(u8),
    /// Literal Unicode character key.
    Char(char),
    /// Fallback platform-specific named key identifier.
    Named(String),
}

/// Three-tier text entry dispatch strategy for `Action::SetText`.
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

/// Post-action UI mutation settlement strategy controlling how long drivers wait after
/// executing an interaction.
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
        /// Minimum quiet period (in milliseconds) with no incoming UI events.
        quiet_window_ms: u64,
        /// Hard upper bound (in milliseconds) before returning even if events continue.
        max_wait_ms: u64,
    },
    /// Poll or await accessibility events until `condition` matches or `timeout_ms` expires.
    VerifyCondition {
        /// Selector query that must match after the action settles.
        condition: SelectorQuery,
        /// Maximum time (in milliseconds) to wait for `condition` to match.
        timeout_ms: u64,
    },
}

/// Defaults to [`SettlePolicy::UntilTreeQuiet`] with a `50 ms` quiet window and a
/// `500 ms` maximum wait ceiling.
impl Default for SettlePolicy {
    fn default() -> Self {
        Self::UntilTreeQuiet {
            quiet_window_ms: 50,
            max_wait_ms: 500,
        }
    }
}

/// Canonical deterministic UI actuation catalog executed by platform drivers.
///
/// Groups semantic control actions, text and range mutations, viewport scrolling,
/// keyboard and pointer synthesis, and window lifecycle commands.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Action {
    // --- Semantic Control Actions ---
    /// Performs a primary click or invoke action on `target`.
    Click {
        /// Target element to click.
        target: NodeTarget,
    },
    /// Performs a double-click on `target`.
    DoubleClick {
        /// Target element to double-click.
        target: NodeTarget,
    },
    /// Performs a secondary (context-menu) click on `target`.
    RightClick {
        /// Target element to right-click.
        target: NodeTarget,
    },
    /// Toggles a checkable or switchable control, optionally aiming for `desired_state`.
    Toggle {
        /// Target toggle control.
        target: NodeTarget,
        /// Optional explicit target state; when `None`, flips the current state.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        desired_state: Option<ToggleState>,
    },
    /// Selects `target` within a list, tree, tab bar, or selection container.
    Select {
        /// Target item to select.
        target: NodeTarget,
    },
    /// Expands a collapsible container, tree node, or dropdown `target`.
    Expand {
        /// Target element to expand.
        target: NodeTarget,
    },
    /// Collapses an expandable container, tree node, or dropdown `target`.
    Collapse {
        /// Target element to collapse.
        target: NodeTarget,
    },
    /// Scrolls ancestor containers so `target` becomes visible in the viewport.
    ScrollIntoView {
        /// Target element to bring into view.
        target: NodeTarget,
    },
    /// Forces a `VIRTUALIZED` placeholder item to materialize its semantic subtree.
    RealizeItem {
        /// Target virtualized placeholder node to realize.
        target: NodeTarget,
    },

    // --- Text & Range Value Actions ---
    /// Sets the text content of an editable control using `entry_mode`.
    SetText {
        /// Target text input control.
        target: NodeTarget,
        /// Replacement text payload.
        text: String,
        /// When `true` (default), clears existing text before writing `text`.
        clear_first: bool,
        /// Dispatch strategy for writing `text`.
        entry_mode: TextEntryMode,
    },
    /// Appends `text` to the existing content of an editable control.
    AppendText {
        /// Target text input control.
        target: NodeTarget,
        /// Text payload to append.
        text: String,
        /// Dispatch strategy for writing `text`.
        #[serde(default)]
        entry_mode: TextEntryMode,
    },
    /// Clears all text content from an editable control.
    ClearText {
        /// Target text input control to clear.
        target: NodeTarget,
    },
    /// Assigns a numeric value to a slider, spinner, or other range control.
    SetRangeValue {
        /// Target range control.
        target: NodeTarget,
        /// Numeric value to assign.
        value: f64,
    },

    // --- Viewport Scrolling ---
    /// Scrolls `target` (or the active scrollable viewport when `None`) in `direction`.
    Scroll {
        /// Optional scrollable container; defaults to the focused/active viewport when `None`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeTarget>,
        /// Direction to scroll.
        direction: ScrollDirection,
        /// Distance unit and magnitude to scroll.
        amount: ScrollAmount,
    },

    // --- Keyboard Synthesis ---
    /// Presses and releases a single key, optionally focusing `target` first.
    KeyPress {
        /// Optional target element to focus before sending the key press.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeTarget>,
        /// Key identifier to press and release.
        key: KeyCode,
    },
    /// Presses and releases `key` while holding `modifiers`, optionally focusing `target`.
    KeyCombo {
        /// Optional target element to focus before sending the shortcut.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<NodeTarget>,
        /// Modifier keys held during the chord.
        modifiers: ModifierMask,
        /// Primary key pressed while modifiers are held.
        key: KeyCode,
    },
    /// Sends a raw key-down event without releasing `key`.
    KeyDown {
        /// Key identifier to press down.
        key: KeyCode,
    },
    /// Sends a raw key-up event releasing a previously pressed `key`.
    KeyUp {
        /// Key identifier to release.
        key: KeyCode,
    },

    // --- Raw Physical Pointer Synthesis ---
    /// Moves the pointer cursor to physical screen coordinate `point`.
    MouseMove {
        /// Destination physical screen coordinate.
        point: Point,
    },
    /// Clicks at physical screen coordinate `point` using `button` for `click_count` clicks.
    MouseClickAt {
        /// Target physical screen coordinate.
        point: Point,
        /// Mouse button to click (defaults to [`MouseButton::Left`]).
        #[serde(default)]
        button: MouseButton,
        /// Number of consecutive clicks (defaults to `1`).
        #[serde(default = "default_click_count")]
        click_count: u8,
    },
    /// Drags from `source` and drops onto `destination`.
    DragAndDrop {
        /// Starting element for the drag operation.
        source: NodeTarget,
        /// Target element where the drag is released.
        destination: NodeTarget,
    },

    // --- Window & Focus Lifecycle ---
    /// Moves keyboard focus to `target`.
    Focus {
        /// Target element to focus.
        target: NodeTarget,
    },
    /// Brings the top-level window identified by `window_id` to the foreground.
    ActivateWindow {
        /// Platform window identifier.
        window_id: u64,
    },
    /// Minimizes the top-level window identified by `window_id`.
    MinimizeWindow {
        /// Platform window identifier.
        window_id: u64,
    },
    /// Maximizes the top-level window identified by `window_id`.
    MaximizeWindow {
        /// Platform window identifier.
        window_id: u64,
    },
    /// Restores a minimized or maximized window identified by `window_id`.
    RestoreWindow {
        /// Platform window identifier.
        window_id: u64,
    },
    /// Requests closure of the top-level window identified by `window_id`.
    CloseWindow {
        /// Platform window identifier.
        window_id: u64,
    },
}

/// Serde default provider returning `true` for optional boolean fields that default to enabled.
///
/// Referenced via `#[serde(default = "default_true")]` on `Action::SetText::clear_first`
/// and `ActionOptions::auto_scroll_into_view` so omitted fields in JSON payloads preserve
/// safe default behavior.
///
/// # Returns
/// - Always returns `true`.
const fn default_true() -> bool {
    true
}

/// Serde default provider returning `1` for the `click_count` field on
/// [`Action::MouseClickAt`].
///
/// Referenced via `#[serde(default = "default_click_count")]` so callers issuing a
/// standard single click can omit `click_count` from serialized payloads.
///
/// # Returns
/// - Always returns `1u8`.
const fn default_click_count() -> u8 {
    1
}

/// Serde default provider returning [`DEFAULT_MAX_SCROLL_PAGES`] for
/// [`ActionOptions::max_scroll_pages`].
///
/// Referenced via `#[serde(default = "default_max_scroll_pages")]` to ensure bounded
/// `ScrollFind` loops inherit the crate's default viewport iteration ceiling when omitted.
///
/// # Returns
/// - Always returns [`DEFAULT_MAX_SCROLL_PAGES`] (`20u32`).
const fn default_max_scroll_pages() -> u32 {
    DEFAULT_MAX_SCROLL_PAGES
}

impl Action {
    /// Returns a short, stable canonical verb tag identifying this [`Action`] variant.
    ///
    /// Used across rate-limiting buckets, loop detection, error diagnostics, and JSONL audit
    /// logs so every action variant maps to a predictable `&'static str` without allocating.
    ///
    /// # Inputs
    /// - `&self`: The [`Action`] instance to classify.
    ///
    /// # Returns
    /// - A static string matching the variant name (for example, `"Click"`, `"SetText"`, or
    ///   `"CloseWindow"`).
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

    /// Returns the primary [`NodeTarget`] referenced by this [`Action`], if one exists.
    ///
    /// Provides uniform access to the target element for pre-flight validation, policy checks,
    /// and logging without matching on every variant at call sites.
    ///
    /// - Semantic control, text, range, and focus variants return `Some(target)`.
    /// - Optional-target variants (`Scroll`, `KeyPress`, `KeyCombo`) return `target.as_ref()`.
    /// - `DragAndDrop` returns `Some(source)` as its primary target.
    /// - Untargeted key, raw pointer, and window lifecycle variants return `None`.
    ///
    /// # Inputs
    /// - `&self`: The [`Action`] instance to inspect.
    ///
    /// # Returns
    /// - `Option<&NodeTarget>` borrowing the primary target node, or `None` for untargeted
    ///   actions.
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

/// Execution guard and dispatch flags controlling how an [`Action`] is validated,
/// dispatched, and settled.
///
/// Governs stale-snapshot checks (`expected_snapshot_id`), semantic vs. hardware dispatch
/// tier selection (`force_hardware`, `semantic_only`), target resolution and bounded
/// scrolling (`allow_first_match`, `auto_scroll_into_view`, `scroll_to_find`,
/// `max_scroll_pages`), pointer restoration (`restore_cursor`), key pacing
/// (`key_delay_ms`), and post-action settlement (`settle`).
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
    /// when a target selector is not yet realized in the current viewport.
    #[serde(default)]
    pub scroll_to_find: bool,
    /// Maximum viewport scroll pages attempted by `ScrollFind` (`default: 20`).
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

/// Returns safe default execution flags for [`ActionOptions`].
///
/// Enables automatic scrolling into view (`auto_scroll_into_view: true`), disables strict
/// snapshot guards and hardware-only overrides, sets `max_scroll_pages` to
/// [`DEFAULT_MAX_SCROLL_PAGES`], sets `key_delay_ms` to `0`, and uses
/// [`SettlePolicy::default()`] (`UntilTreeQuiet { quiet_window_ms: 50, max_wait_ms: 500 }`).
///
/// # Returns
/// - An [`ActionOptions`] instance populated with default guard, scroll, and settlement
///   settings.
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

/// Describes how an actuation request was satisfied by the platform driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ExecutionStatus {
    /// Executed cleanly via native OS accessibility control patterns (Tier 1 semantic
    /// dispatch).
    ExecutedSemantic,
    /// Executed via Tier 2 coordinate pointer or Unicode keystroke synthesis after
    /// semantic dispatch was bypassed or unavailable.
    ExecutedHardwareFallback,
    /// Control was already in the requested target state; no redundant OS mutation was
    /// emitted.
    NoOpAlreadyInTargetState,
}

/// Metadata identifying the concrete UI element resolved and acted upon during execution.
///
/// Returned optionally inside [`ActionOutcome::resolved_target`] so callers can correlate
/// actuation receipts with snapshot references and cross-snapshot node identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ResolvedTargetInfo {
    /// Ephemeral snapshot reference ID (`@ref`) assigned to the resolved node.
    pub ref_id: u32,
    /// Deterministic structural hash identifying the resolved node across snapshots.
    pub stable_hash: u64,
}

/// Structured execution receipt returned by every `execute_action` call.
///
/// Captures which dispatch tier satisfied the request, optional metadata for the resolved
/// target element, and the total elapsed wall-clock execution time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActionOutcome {
    /// Dispatch outcome indicating whether the action ran semantically, fell back to
    /// hardware synthesis, or was a no-op.
    pub status: ExecutionStatus,
    /// Metadata for the target element resolved during execution, omitted when the action
    /// was untargeted or did not resolve a specific node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_target: Option<ResolvedTargetInfo>,
    /// Total elapsed execution time in milliseconds, including settlement waiting.
    pub elapsed_ms: u64,
}