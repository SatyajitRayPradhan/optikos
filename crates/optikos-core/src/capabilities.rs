//! 32-bit capability and state bitflags describing a [`crate::node::UiNode`].
//!
//! Defines [`Capabilities`] to pack supported interaction patterns, structural markers,
//! runtime control states, security flags, and viewport geometry states into a compact
//! `u32` bitmask serialized transparently via Serde.

use std::fmt;

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

bitflags! {
    /// 32-bit unsigned bitmask packing supported interaction patterns, structural markers,
    /// runtime states, security flags, and viewport geometry states.
    ///
    /// Organizes flags into four bit bands:
    /// - **Bits `0..=7`**: Supported action patterns (`CLICKABLE` through `RANGE_VALUE`).
    /// - **Bit `8`**: Structural virtualization marker (`VIRTUALIZED`).
    /// - **Bits `9..=15`**: Runtime interaction states (`FOCUSED` through `READONLY`).
    /// - **Bits `16..=19`**: Security and geometry states (`PASSWORD` through `MODAL`).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
    #[serde(transparent)]
    pub struct Capabilities: u32 {
        // --- Action Patterns (bits 0..=7) ---
        /// Control supports direct invocation (`InvokePattern`, `AXPress`, AT-SPI2 `click`/`press`).
        const CLICKABLE     = 1 << 0;
        /// Control accepts programmatic text or value assignment (`ValuePattern`, `AXValue` settable).
        const EDITABLE      = 1 << 1;
        /// Control maintains a binary or tri-state toggle (`TogglePattern`, checkbox/switch).
        const TOGGLEABLE    = 1 << 2;
        /// Control can be selected within a container (`SelectionItemPattern`, tab, radio, list row).
        const SELECTABLE    = 1 << 3;
        /// Control can expand or collapse child items (`ExpandCollapsePattern`, dropdown, tree node).
        const EXPANDABLE    = 1 << 4;
        /// Container supports viewport scrolling (`ScrollPattern`, `AXScrollArea`) or `ScrollIntoView`.
        const SCROLLABLE    = 1 << 5;
        /// Control can receive keyboard focus (`IsKeyboardFocusable`, `AXFocused` settable).
        const FOCUSABLE     = 1 << 6;
        /// Control exposes a bounded numeric value (`RangeValuePattern`, slider, spin button, progress bar).
        const RANGE_VALUE   = 1 << 7;

        // --- Structural Markers (bits 8, 19) ---
        /// Control is a virtualized container or unrealized item placeholder (`VirtualizedItemPattern`).
        const VIRTUALIZED   = 1 << 8;

        // --- Runtime States (bits 9..=15) ---
        /// Control currently holds active keyboard focus.
        const FOCUSED       = 1 << 9;
        /// Control is currently marked as selected in its parent group or list.
        const SELECTED      = 1 << 10;
        /// Control is currently toggled on/checked.
        const CHECKED       = 1 << 11;
        /// Tri-state toggle control is in a mixed/indeterminate state.
        const INDETERMINATE = 1 << 12;
        /// Expandable control is currently open/expanded.
        const EXPANDED      = 1 << 13;
        /// Control is greyed out / non-interactive (`!IsEnabled`, `AXEnabled == false`).
        const DISABLED      = 1 << 14;
        /// Editable-shaped control is locked against user modification (`IsReadOnly`).
        const READONLY      = 1 << 15;

        // --- Security & Geometry States (bits 16..=19) ---
        /// Control masks sensitive credential input (`IsPassword`, `AXSecureTextField`, `PASSWORD_TEXT`).
        const PASSWORD      = 1 << 16;
        /// Control bounding box lies outside its parent viewport or screen bounds (`IsOffscreen`).
        const OFFSCREEN     = 1 << 17;
        /// Control lies within screen bounds but is covered by a higher Z-order window or modal dialog.
        const OCCLUDED      = 1 << 18;
        /// Window or dialog blocks input to underlying windows (`IsModal`, `STATE_MODAL`).
        const MODAL         = 1 << 19;
    }
}

impl Capabilities {
    /// Bitmask combining all action-capable flags used during Stage 4 wrapper flattening to
    /// determine whether a structural container is semantically interactive.
    ///
    /// Includes `CLICKABLE`, `EDITABLE`, `TOGGLEABLE`, `SELECTABLE`, `EXPANDABLE`,
    /// `SCROLLABLE`, and `RANGE_VALUE`. Excludes `FOCUSABLE` so focus-only wrapper containers
    /// can still be evaluated for flattening.
    pub const ACTION_MASK: Self = Self::from_bits_retain(
        Self::CLICKABLE.bits()
            | Self::EDITABLE.bits()
            | Self::TOGGLEABLE.bits()
            | Self::SELECTABLE.bits()
            | Self::EXPANDABLE.bits()
            | Self::SCROLLABLE.bits()
            | Self::RANGE_VALUE.bits(),
    );

    /// Returns `true` if this bitmask includes at least one action-capable flag in
    /// [`Capabilities::ACTION_MASK`].
    ///
    /// Used during Stage 4 wrapper flattening to distinguish semantically interactive
    /// controls from passive or focus-only structural containers.
    ///
    /// # Inputs
    /// - `self`: The [`Capabilities`] bitmask to inspect.
    ///
    /// # Returns
    /// - `true` if any bit in [`Capabilities::ACTION_MASK`] is set; `false` otherwise.
    #[must_use]
    pub const fn is_interactive(self) -> bool {
        self.intersects(Self::ACTION_MASK)
    }

    /// Returns `true` if the control is enabled and not marked [`Capabilities::DISABLED`].
    ///
    /// Note that this check only inspects `DISABLED`; callers that need to exclude
    /// read-only controls should also test `!self.contains(Capabilities::READONLY)`.
    ///
    /// # Inputs
    /// - `self`: The [`Capabilities`] bitmask to inspect.
    ///
    /// # Returns
    /// - `true` when `DISABLED` is cleared; `false` when `DISABLED` is set.
    #[must_use]
    pub const fn is_operable(self) -> bool {
        !self.contains(Self::DISABLED)
    }

    /// Returns `true` if the node is clipped offscreen or covered by another window surface.
    ///
    /// Tests the union of [`Capabilities::OFFSCREEN`] and [`Capabilities::OCCLUDED`] to
    /// determine whether pointer synthesis or visual visibility assumptions are unsafe.
    ///
    /// # Inputs
    /// - `self`: The [`Capabilities`] bitmask to inspect.
    ///
    /// # Returns
    /// - `true` if either `OFFSCREEN` or `OCCLUDED` is set; `false` otherwise.
    #[must_use]
    pub const fn is_obscured(self) -> bool {
        self.intersects(Self::OFFSCREEN.union(Self::OCCLUDED))
    }

    /// Writes a compact, deterministic, comma-separated lowercase flag list (for example,
    /// `clickable,focusable,focused`) into `f` without allocating intermediate strings.
    ///
    /// Iterates a fixed ordered table of all 20 known flags so `CompactDsl` output and
    /// snapshot diffs remain stable across platforms and runs. Note that
    /// [`Capabilities::RANGE_VALUE`] formats as `"range"`.
    ///
    /// # Inputs
    /// - `self`: The [`Capabilities`] bitmask to format.
    /// - `f`: Destination [`fmt::Formatter`].
    ///
    /// # Returns
    /// - `fmt::Result` propagated from writing to `f`; writes nothing when `self` is empty.
    pub fn write_dsl_flags(self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const ORDERED_FLAGS: &[(Capabilities, &str)] = &[
            (Capabilities::CLICKABLE, "clickable"),
            (Capabilities::EDITABLE, "editable"),
            (Capabilities::TOGGLEABLE, "toggleable"),
            (Capabilities::SELECTABLE, "selectable"),
            (Capabilities::EXPANDABLE, "expandable"),
            (Capabilities::SCROLLABLE, "scrollable"),
            (Capabilities::FOCUSABLE, "focusable"),
            (Capabilities::RANGE_VALUE, "range"),
            (Capabilities::VIRTUALIZED, "virtualized"),
            (Capabilities::FOCUSED, "focused"),
            (Capabilities::SELECTED, "selected"),
            (Capabilities::CHECKED, "checked"),
            (Capabilities::INDETERMINATE, "indeterminate"),
            (Capabilities::EXPANDED, "expanded"),
            (Capabilities::DISABLED, "disabled"),
            (Capabilities::READONLY, "readonly"),
            (Capabilities::PASSWORD, "password"),
            (Capabilities::OFFSCREEN, "offscreen"),
            (Capabilities::OCCLUDED, "occluded"),
            (Capabilities::MODAL, "modal"),
        ];

        let mut first = true;
        for &(flag, label) in ORDERED_FLAGS {
            if self.contains(flag) {
                if !first {
                    f.write_str(",")?;
                }
                f.write_str(label)?;
                first = false;
            }
        }
        Ok(())
    }
}

/// Formats [`Capabilities`] as a comma-separated lowercase flag list by delegating to
/// [`Capabilities::write_dsl_flags`].
///
/// # Inputs
/// - `&self`: The [`Capabilities`] bitmask to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` from [`Capabilities::write_dsl_flags`].
impl fmt::Display for Capabilities {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_dsl_flags(f)
    }
}

/// Unit tests verifying [`Capabilities`] bitmask helpers and `CompactDsl` string
/// formatting.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies `is_interactive`, `is_operable`, `is_obscured`, and deterministic `Display`
    /// ordering across representative button, passive label, and disabled button masks.
    ///
    /// Confirms that:
    /// - `CLICKABLE | FOCUSABLE | FOCUSED` is interactive, operable, unobscured, and formats
    ///   as `"clickable,focusable,focused"`.
    /// - `FOCUSABLE | OFFSCREEN` is non-interactive, obscured, and formats as
    ///   `"focusable,offscreen"`.
    /// - `CLICKABLE | DISABLED` is not operable.
    #[test]
    fn action_mask_and_state_helpers() {
        let btn = Capabilities::CLICKABLE | Capabilities::FOCUSABLE | Capabilities::FOCUSED;
        assert!(btn.is_interactive());
        assert!(btn.is_operable());
        assert!(!btn.is_obscured());
        assert_eq!(btn.to_string(), "clickable,focusable,focused");

        let passive_label = Capabilities::FOCUSABLE | Capabilities::OFFSCREEN;
        assert!(!passive_label.is_interactive());
        assert!(passive_label.is_obscured());
        assert_eq!(passive_label.to_string(), "focusable,offscreen");

        let disabled_btn = Capabilities::CLICKABLE | Capabilities::DISABLED;
        assert!(!disabled_btn.is_operable());
    }

    /// Verifies that `Capabilities::empty()` formats to an empty string (`""`) with no
    /// leading or trailing commas.
    #[test]
    fn empty_capabilities_formats_empty() {
        assert_eq!(Capabilities::empty().to_string(), "");
    }
}