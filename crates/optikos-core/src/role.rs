use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Canonical WAI-ARIA-aligned semantic role taxonomy across Windows UIA,
/// Linux AT-SPI2, and macOS Accessibility (`AXRole` / `AXSubrole`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Role {
    // Top-Level & Containers
    Window,
    Dialog,
    Pane,
    Group,
    Region,
    ToolBar,
    StatusBar,
    ScrollArea,
    SplitPane,

    // Command & Navigation
    Button,
    ToggleButton,
    SplitButton,
    Link,
    MenuBar,
    Menu,
    MenuItem,
    MenuItemCheckBox,
    MenuItemRadio,

    // Text & Data Entry
    TextField,
    TextArea,
    SearchBox,
    ComboBox,
    SpinButton,

    // Selection & Toggles
    CheckBox,
    RadioButton,
    Switch,
    List,
    ListItem,
    TabList,
    Tab,
    TabPanel,

    // Hierarchical & Tabular
    Tree,
    TreeItem,
    Table,
    Grid,
    Row,
    ColumnHeader,
    RowHeader,
    Cell,

    // Range & Feedback
    Slider,
    ProgressBar,
    ScrollBar,
    ToolTip,
    Alert,
    Banner,

    // Content & Media
    Document,
    Heading,
    Label,
    Image,
    Canvas,
    Separator,

    // Lossless Fallback
    Unknown,
}

impl Role {
    /// Returns the canonical PascalCase string identifier used in `CompactDsl`
    /// and `SelectorQuery` expressions.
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

    /// Returns `true` if this role represents an anonymous or structural layout
    /// wrapper eligible for Stage 4 wrapper flattening when unnamed and non-interactive.
    #[must_use]
    pub const fn is_structural_wrapper(self) -> bool {
        matches!(self, Self::Pane | Self::Group | Self::Region | Self::Unknown)
    }

    /// Returns `true` if this role serves as a semantic landmark ancestor in
    /// `stable_hash` computation (Section 5.2).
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
    /// user-entered text rather than a static field label, and must therefore be
    /// excluded from `stable_hash` input (Section 5.2).
    #[must_use]
    pub const fn has_volatile_name(self) -> bool {
        matches!(
            self,
            Self::TextField | Self::TextArea | Self::SearchBox | Self::SpinButton
        )
    }

    /// Returns `true` if this role represents a composite control whose redundant
    /// child `Label` text nodes can be collapsed during Stage 3 pruning.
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

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Error returned when parsing an unrecognized role name string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseRoleError(pub String);

impl fmt::Display for ParseRoleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "unknown semantic role: '{}'", self.0)
    }
}

impl std::error::Error for ParseRoleError {}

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

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn parses_case_insensitively_and_aliases() {
        assert_eq!("button".parse::<Role>().unwrap(), Role::Button);
        assert_eq!("  TEXTFIELD ".parse::<Role>().unwrap(), Role::TextField);
        assert_eq!("WebArea".parse::<Role>().unwrap(), Role::Document);
        assert_eq!("StaticText".parse::<Role>().unwrap(), Role::Label);
        assert!("NotARealRole".parse::<Role>().is_err());
    }
}