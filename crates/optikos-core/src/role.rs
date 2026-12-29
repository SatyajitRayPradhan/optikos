//! Canonical WAI-ARIA-aligned semantic [`Role`] taxonomy across Windows UIA, Linux
//! AT-SPI2, and macOS Accessibility (`AXRole` / `AXSubrole`).
//!
//! Provides stable PascalCase string identifiers, structural classification helpers used
//! by the pruning and hashing pipelines, and case-insensitive parsing from strings.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Canonical WAI-ARIA-aligned semantic role taxonomy across Windows UIA, Linux AT-SPI2,
/// and macOS Accessibility (`AXRole` / `AXSubrole`).
///
/// Marked `#[non_exhaustive]` so new platform-mapped roles can be added without breaking
/// downstream matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Role {
    // Top-Level & Containers
    /// Top-level application window.
    Window,
    /// Modal or modeless dialog window.
    Dialog,
    /// Generic window pane or layout surface.
    Pane,
    /// Logical grouping container for related controls.
    Group,
    /// Significant landmark region within a window or document.
    Region,
    /// Horizontal or vertical bar containing command controls.
    ToolBar,
    /// Bar displaying transient application status or metrics.
    StatusBar,
    /// Scrollable viewport container wrapping overflow content.
    ScrollArea,
    /// Resizable container dividing space between child panes.
    SplitPane,

    // Command & Navigation
    /// Push button invoking a single command.
    Button,
    /// Button maintaining a pressed or unpressed toggle state.
    ToggleButton,
    /// Combined primary action button and dropdown menu trigger.
    SplitButton,
    /// Hyperlink navigating to a resource or view.
    Link,
    /// Horizontal bar containing top-level application menus.
    MenuBar,
    /// Popup or dropdown list of menu items.
    Menu,
    /// Actionable command entry inside a menu.
    MenuItem,
    /// Checkable toggle entry inside a menu.
    MenuItemCheckBox,
    /// Mutually exclusive radio entry inside a menu.
    MenuItemRadio,

    // Text & Data Entry
    /// Single-line editable text input control.
    TextField,
    /// Multi-line editable text input control.
    TextArea,
    /// Editable text field dedicated to search queries.
    SearchBox,
    /// Combined text input or readout with a selectable dropdown list.
    ComboBox,
    /// Numeric input paired with increment/decrement stepper controls.
    SpinButton,

    // Selection & Toggles
    /// Binary or tri-state checkbox control.
    CheckBox,
    /// Mutually exclusive option button within a radio group.
    RadioButton,
    /// On/off toggle switch control.
    Switch,
    /// Container for a flat sequence of selectable items.
    List,
    /// Single entry inside a [`Role::List`].
    ListItem,
    /// Container holding selectable [`Role::Tab`] headers.
    TabList,
    /// Selectable header switching between views in a tab panel.
    Tab,
    /// Content surface associated with an active [`Role::Tab`].
    TabPanel,

    // Hierarchical & Tabular
    /// Container displaying nested hierarchical items.
    Tree,
    /// Expandable or leaf node inside a [`Role::Tree`].
    TreeItem,
    /// Tabular data container organized into rows and columns.
    Table,
    /// Interactive 2D data grid supporting cell-level navigation or editing.
    Grid,
    /// Single horizontal row inside a [`Role::Table`] or [`Role::Grid`].
    Row,
    /// Header cell labeling a column.
    ColumnHeader,
    /// Header cell labeling a row.
    RowHeader,
    /// Individual data cell inside a [`Role::Row`].
    Cell,

    // Range & Feedback
    /// Interactive thumb control selecting a value within a numeric range.
    Slider,
    /// Read-only indicator displaying task completion progress.
    ProgressBar,
    /// Scrollbar controlling the visible offset of a scrollable container.
    ScrollBar,
    /// Transient popup hint describing another control.
    ToolTip,
    /// Urgent notification or live-region alert message.
    Alert,
    /// Prominent informational banner or header bar.
    Banner,

    // Content & Media
    /// Embedded web, Electron, PDF, or rich document root.
    Document,
    /// Section heading introducing subordinate content.
    Heading,
    /// Static text label or caption.
    Label,
    /// Raster or vector image element.
    Image,
    /// Custom-drawn 2D/3D canvas surface.
    Canvas,
    /// Visual divider separating adjacent controls or sections.
    Separator,

    // Lossless Fallback
    /// Fallback role for native widgets without a more specific semantic mapping.
    Unknown,
}

impl Role {
    /// Returns the canonical PascalCase string identifier used in `CompactDsl` output,
    /// `SelectorQuery` expressions, and deterministic hashing.
    ///
    /// # Inputs
    /// - `self`: The [`Role`] variant to convert.
    ///
    /// # Returns
    /// - A static PascalCase string slice uniquely identifying `self`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Window => "Window",
            Self::Dialog => "Dialog",
            Self::Pane => "Pane",
            Self::Group => "Group",
            Self::Region => "Region",
            Self::ToolBar => "ToolBar",
            Self::StatusBar => "StatusBar",
            Self::ScrollArea => "ScrollArea",
            Self::SplitPane => "SplitPane",
            Self::Button => "Button",
            Self::ToggleButton => "ToggleButton",
            Self::SplitButton => "SplitButton",
            Self::Link => "Link",
            Self::MenuBar => "MenuBar",
            Self::Menu => "Menu",
            Self::MenuItem => "MenuItem",
            Self::MenuItemCheckBox => "MenuItemCheckBox",
            Self::MenuItemRadio => "MenuItemRadio",
            Self::TextField => "TextField",
            Self::TextArea => "TextArea",
            Self::SearchBox => "SearchBox",
            Self::ComboBox => "ComboBox",
            Self::SpinButton => "SpinButton",
            Self::CheckBox => "CheckBox",
            Self::RadioButton => "RadioButton",
            Self::Switch => "Switch",
            Self::List => "List",
            Self::ListItem => "ListItem",
            Self::TabList => "TabList",
            Self::Tab => "Tab",
            Self::TabPanel => "TabPanel",
            Self::Tree => "Tree",
            Self::TreeItem => "TreeItem",
            Self::Table => "Table",
            Self::Grid => "Grid",
            Self::Row => "Row",
            Self::ColumnHeader => "ColumnHeader",
            Self::RowHeader => "RowHeader",
            Self::Cell => "Cell",
            Self::Slider => "Slider",
            Self::ProgressBar => "ProgressBar",
            Self::ScrollBar => "ScrollBar",
            Self::ToolTip => "ToolTip",
            Self::Alert => "Alert",
            Self::Banner => "Banner",
            Self::Document => "Document",
            Self::Heading => "Heading",
            Self::Label => "Label",
            Self::Image => "Image",
            Self::Canvas => "Canvas",
            Self::Separator => "Separator",
            Self::Unknown => "Unknown",
        }
    }

    /// Returns `true` if this role represents an anonymous or structural layout wrapper
    /// eligible for wrapper flattening when unnamed and non-interactive.
    ///
    /// Matches `Pane`, `Group`, `Region`, and `Unknown`.
    ///
    /// # Inputs
    /// - `self`: The [`Role`] variant to classify.
    ///
    /// # Returns
    /// - `true` when `self` may be hoisted out of the pruned tree if it lacks semantic
    ///   payload, interactivity, or virtualization flags; `false` otherwise.
    #[must_use]
    pub const fn is_structural_wrapper(self) -> bool {
        matches!(self, Self::Pane | Self::Group | Self::Region | Self::Unknown)
    }

    /// Returns `true` if this role serves as a semantic landmark ancestor during
    /// `stable_hash` computation.
    ///
    /// Landmarks (`Window`, `Dialog`, `ToolBar`, `MenuBar`, `Menu`, `TabPanel`, `Table`,
    /// `Grid`, `Tree`, `Region`, `Document`) are pushed onto the ancestor chain so structural
    /// identity remains anchored to meaningful containers while ignoring anonymous wrappers.
    ///
    /// # Inputs
    /// - `self`: The [`Role`] variant to classify.
    ///
    /// # Returns
    /// - `true` if `self` is recorded as a semantic ancestor in `XXH3_64` hash input; `false`
    ///   otherwise.
    #[must_use]
    pub const fn is_semantic_landmark(self) -> bool {
        matches!(
            self,
            Self::Window
                | Self::Dialog
                | Self::ToolBar
                | Self::MenuBar
                | Self::Menu
                | Self::TabPanel
                | Self::Table
                | Self::Grid
                | Self::Tree
                | Self::Region
                | Self::Document
        )
    }

    /// Returns `true` if the OS `Name` attribute for this role frequently mirrors
    /// user-entered text rather than a static field label, and must therefore be excluded
    /// from `stable_hash` input.
    ///
    /// Matches `TextField`, `TextArea`, `SearchBox`, and `SpinButton`.
    ///
    /// # Inputs
    /// - `self`: The [`Role`] variant to classify.
    ///
    /// # Returns
    /// - `true` when `node.name` should be treated as volatile and omitted from structural
    ///   hashing; `false` otherwise.
    #[must_use]
    pub const fn has_volatile_name(self) -> bool {
        matches!(
            self,
            Self::TextField | Self::TextArea | Self::SearchBox | Self::SpinButton
        )
    }

    /// Returns `true` if this role represents a composite control whose redundant child
    /// [`Role::Label`] text nodes can be collapsed during Stage 3 tree pruning.
    ///
    /// Matches `Button`, `ToggleButton`, `SplitButton`, `Link`, `MenuItem`,
    /// `MenuItemCheckBox`, `MenuItemRadio`, `Tab`, `CheckBox`, `RadioButton`, and `Switch`.
    ///
    /// # Inputs
    /// - `self`: The [`Role`] variant to classify.
    ///
    /// # Returns
    /// - `true` when identical descendant `Label` nodes may be safely deduplicated into the
    ///   parent control; `false` otherwise.
    #[must_use]
    pub const fn can_collapse_child_labels(self) -> bool {
        matches!(
            self,
            Self::Button
                | Self::ToggleButton
                | Self::SplitButton
                | Self::Link
                | Self::MenuItem
                | Self::MenuItemCheckBox
                | Self::MenuItemRadio
                | Self::Tab
                | Self::CheckBox
                | Self::RadioButton
                | Self::Switch
        )
    }
}

/// Formats a [`Role`] using its canonical PascalCase identifier from [`Role::as_str`].
///
/// # Inputs
/// - `&self`: The [`Role`] variant to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` propagated from writing to `f`.
impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned by [`Role::from_str`] when parsing an unrecognized semantic role name.
///
/// Wraps the original unparsed input string for diagnostic reporting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseRoleError(pub String);

/// Formats a [`ParseRoleError`] as `"unknown semantic role: '<input>'"`.
///
/// # Inputs
/// - `&self`: The [`ParseRoleError`] to format.
/// - `f`: Destination [`fmt::Formatter`].
///
/// # Returns
/// - `fmt::Result` propagated from writing to `f`.
impl fmt::Display for ParseRoleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown semantic role: '{}'", self.0)
    }
}

/// Implements the standard [`std::error::Error`] trait for [`ParseRoleError`].
impl std::error::Error for ParseRoleError {}

/// Parses a [`Role`] from a string slice, trimming outer whitespace and matching ASCII
/// case-insensitively.
///
/// Accepts canonical PascalCase role names as well as common platform aliases (for
/// example, `"hyperlink"` → `Link`, `"edit"` → `TextField`, `"searchfield"` →
/// `SearchBox`, `"spinner"` → `SpinButton`, `"tabgroup"` → `TabList`, `"tabitem"` →
/// `Tab`, `"outline"` → `Tree`, `"datagrid"` → `Grid`, `"dataitem"` → `Row`,
/// `"headeritem"` → `ColumnHeader`, `"progressindicator"` → `ProgressBar`, `"helptag"` →
/// `ToolTip`, `"webarea"` → `Document`, `"statictext"`/`"text"` → `Label`, `"splitter"` →
/// `Separator`, and `"custom"` → `Unknown`).
///
/// # Inputs
/// - `s`: Raw role name string slice to parse.
///
/// # Returns
/// - `Ok(Role)` when `s` matches a canonical role or supported alias.
/// - `Err(ParseRoleError)` carrying the original input when unrecognized.
impl FromStr for Role {
    type Err = ParseRoleError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "window" => Ok(Self::Window),
            "dialog" => Ok(Self::Dialog),
            "pane" => Ok(Self::Pane),
            "group" => Ok(Self::Group),
            "region" => Ok(Self::Region),
            "toolbar" => Ok(Self::ToolBar),
            "statusbar" => Ok(Self::StatusBar),
            "scrollarea" => Ok(Self::ScrollArea),
            "splitpane" => Ok(Self::SplitPane),
            "button" => Ok(Self::Button),
            "togglebutton" => Ok(Self::ToggleButton),
            "splitbutton" => Ok(Self::SplitButton),
            "link" | "hyperlink" => Ok(Self::Link),
            "menubar" => Ok(Self::MenuBar),
            "menu" => Ok(Self::Menu),
            "menuitem" => Ok(Self::MenuItem),
            "menuitemcheckbox" => Ok(Self::MenuItemCheckBox),
            "menuitemradio" => Ok(Self::MenuItemRadio),
            "textfield" | "edit" => Ok(Self::TextField),
            "textarea" => Ok(Self::TextArea),
            "searchbox" | "searchfield" => Ok(Self::SearchBox),
            "combobox" => Ok(Self::ComboBox),
            "spinbutton" | "spinner" => Ok(Self::SpinButton),
            "checkbox" => Ok(Self::CheckBox),
            "radiobutton" => Ok(Self::RadioButton),
            "switch" => Ok(Self::Switch),
            "list" => Ok(Self::List),
            "listitem" => Ok(Self::ListItem),
            "tablist" | "tabgroup" => Ok(Self::TabList),
            "tab" | "tabitem" => Ok(Self::Tab),
            "tabpanel" => Ok(Self::TabPanel),
            "tree" | "outline" => Ok(Self::Tree),
            "treeitem" => Ok(Self::TreeItem),
            "table" => Ok(Self::Table),
            "grid" | "datagrid" => Ok(Self::Grid),
            "row" | "dataitem" => Ok(Self::Row),
            "columnheader" | "headeritem" => Ok(Self::ColumnHeader),
            "rowheader" => Ok(Self::RowHeader),
            "cell" => Ok(Self::Cell),
            "slider" => Ok(Self::Slider),
            "progressbar" | "progressindicator" => Ok(Self::ProgressBar),
            "scrollbar" => Ok(Self::ScrollBar),
            "tooltip" | "helptag" => Ok(Self::ToolTip),
            "alert" => Ok(Self::Alert),
            "banner" => Ok(Self::Banner),
            "document" | "webarea" => Ok(Self::Document),
            "heading" => Ok(Self::Heading),
            "label" | "statictext" | "text" => Ok(Self::Label),
            "image" => Ok(Self::Image),
            "canvas" => Ok(Self::Canvas),
            "separator" | "splitter" => Ok(Self::Separator),
            "unknown" | "custom" => Ok(Self::Unknown),
            _ => Err(ParseRoleError(s.to_owned())),
        }
    }
}

/// Unit tests verifying [`Role`] string round-tripping, case-insensitive parsing, and
/// platform alias resolution.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that canonical [`Role`] values round-trip cleanly through both
    /// [`Role::as_str`] and `Display` back into `FromStr`.
    ///
    /// Iterates across representative roles (`Window`, `Dialog`, `Button`, `TextField`,
    /// `CheckBox`, `MenuItemRadio`, `Document`, `Unknown`) and asserts exact equality after
    /// parsing.
    #[test]
    fn roundtrip_display_and_from_str() {
        let roles = [
            Role::Window,
            Role::Dialog,
            Role::Button,
            Role::TextField,
            Role::CheckBox,
            Role::MenuItemRadio,
            Role::Document,
            Role::Unknown,
        ];
        for role in roles {
            let parsed: Role = role.as_str().parse().expect("canonical role must parse");
            assert_eq!(parsed, role);
            assert_eq!(role.to_string().parse::<Role>().unwrap(), role);
        }
    }

    /// Verifies that [`Role::from_str`] trims whitespace, ignores ASCII case, resolves
    /// platform aliases (`"WebArea"` → `Document`, `"StaticText"` → `Label`), and rejects
    /// unrecognized role names.
    #[test]
    fn parses_case_insensitively_and_aliases() {
        assert_eq!("button".parse::<Role>().unwrap(), Role::Button);
        assert_eq!("  TEXTFIELD ".parse::<Role>().unwrap(), Role::TextField);
        assert_eq!("WebArea".parse::<Role>().unwrap(), Role::Document);
        assert_eq!("StaticText".parse::<Role>().unwrap(), Role::Label);
        assert!("NotARealRole".parse::<Role>().is_err());
    }
}