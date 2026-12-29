//! Normalization of macOS Accessibility `AXRole` / `AXSubrole` strings and runtime
//! state flags into canonical `optikos_core` [`Role`] and [`Capabilities`] types.
//!
//! Also provides sensitive-field detection so credential values are redacted at the
//! driver boundary.

use optikos_core::capabilities::Capabilities;
use optikos_core::role::Role;

/// Maps macOS Accessibility `AXRole` and optional `AXSubrole` strings into Optikos's
/// canonical [`Role`] taxonomy.
///
/// Checks `ax_subrole` first for high-specificity overrides (such as
/// `"AXSecureTextField"`, `"AXSearchField"`, `"AXTabButton"`, window buttons, toggles,
/// dialogs, floating windows, lists, and rows) before falling back to `ax_role`.
/// Unrecognized or empty values map to [`Role::Unknown`].
///
/// # Inputs
/// - `ax_role`: Primary macOS Accessibility role string (for example, `"AXButton"`).
/// - `ax_subrole`: Optional subrole string (for example, `Some("AXSecureTextField")`).
///
/// # Returns
/// - Canonical [`Role`] discriminant.
#[must_use]
pub fn map_ax_role(ax_role: &str, ax_subrole: Option<&str>) -> Role {
    if let Some(sub) = ax_subrole {
        match sub {
            "AXSecureTextField" => return Role::TextField,
            "AXSearchField" => return Role::SearchBox,
            "AXTabButton" | "AXTab" => return Role::Tab,
            "AXCloseButton" | "AXMinimizeButton" | "AXZoomButton" | "AXFullScreenButton" => {
                return Role::Button;
            }
            "AXToggle" | "AXSwitch" => return Role::Switch,
            "AXDialog" | "AXSystemDialog" => return Role::Dialog,
            "AXFloatingWindow" | "AXSystemFloatingWindow" => return Role::Pane,
            "AXSectionList" | "AXContentList" => return Role::List,
            "AXOutlineRow" | "AXTableRow" => return Role::Row,
            _ => {}
        }
    }

    match ax_role {
        "AXApplication" | "AXWindow" => Role::Window,
        "AXSheet" | "AXDrawer" => Role::Dialog,
        "AXPane" | "AXPopover" => Role::Pane,
        "AXGroup" | "AXSplitGroup" | "AXLayoutArea" | "AXLayoutItem" => Role::Group,
        "AXSplitter" => Role::Separator,
        "AXToolbar" => Role::ToolBar,
        "AXScrollArea" => Role::ScrollArea,
        "AXTabGroup" => Role::TabList,
        "AXButton" | "AXPopUpButton" | "AXMenuButton" => Role::Button,
        "AXLink" | "AXWebLink" => Role::Link,
        "AXMenuBar" => Role::MenuBar,
        "AXMenu" => Role::Menu,
        "AXMenuItem" => Role::MenuItem,
        "AXTextField" => Role::TextField,
        "AXTextArea" => Role::TextArea,
        "AXComboBox" => Role::ComboBox,
        "AXIncrementor" => Role::SpinButton,
        "AXCheckBox" => Role::CheckBox,
        "AXRadioButton" => Role::RadioButton,
        "AXList" => Role::List,
        "AXOutline" => Role::Tree,
        "AXTable" => Role::Table,
        "AXGrid" => Role::Grid,
        "AXRow" => Role::Row,
        "AXColumn" => Role::ColumnHeader,
        "AXCell" => Role::Cell,
        "AXSlider" => Role::Slider,
        "AXProgressIndicator" | "AXBusyIndicator" => Role::ProgressBar,
        "AXScrollBar" => Role::ScrollBar,
        "AXHelpTag" => Role::ToolTip,
        "AXWebArea" | "AXDocument" => Role::Document,
        "AXHeading" => Role::Heading,
        "AXStaticText" => Role::Label,
        "AXImage" => Role::Image,
        "AXUnknown" | "" => Role::Unknown,
        _ => Role::Unknown,
    }
}

/// Computes baseline [`Capabilities`] flags from the mapped [`Role`], raw AX
/// role/subrole strings, and runtime AX state flags.
///
/// Starts from role-implied defaults, then adds:
/// - [`Capabilities::EXPANDABLE`] for `"AXPopUpButton"` and `"AXMenuButton"`.
/// - [`Capabilities::PASSWORD`], [`Capabilities::EDITABLE`], and
///   [`Capabilities::FOCUSABLE`] for `"AXSecureTextField"`.
/// - [`Capabilities::EDITABLE`] when `is_settable_value` is `true` on text/combo roles.
/// - [`Capabilities::DISABLED`], [`Capabilities::FOCUSED`], and
///   [`Capabilities::SELECTED`] from the corresponding boolean flags.
///
/// # Inputs
/// - `role`: Canonical [`Role`] produced by [`map_ax_role`].
/// - `ax_role`: Raw macOS `AXRole` string.
/// - `ax_subrole`: Optional raw macOS `AXSubrole` string.
/// - `enabled`: `true` when the element is enabled; `false` sets `DISABLED`.
/// - `focused`: `true` when the element holds keyboard focus.
/// - `selected`: `true` when the element is selected.
/// - `is_settable_value`: `true` when `AXValue` is writable on the element.
///
/// # Returns
/// - Combined [`Capabilities`] bitflags.
#[must_use]
pub fn infer_ax_capabilities(
    role: Role,
    ax_role: &str,
    ax_subrole: Option<&str>,
    enabled: bool,
    focused: bool,
    selected: bool,
    is_settable_value: bool,
) -> Capabilities {
    let mut caps = Capabilities::empty();

    match role {
        Role::Button | Role::SplitButton | Role::Link | Role::MenuItem => {
            caps |= Capabilities::CLICKABLE | Capabilities::FOCUSABLE;
        }
        Role::ToggleButton | Role::CheckBox | Role::Switch => {
            caps |= Capabilities::CLICKABLE | Capabilities::TOGGLEABLE | Capabilities::FOCUSABLE;
        }
        Role::RadioButton | Role::Tab | Role::ListItem | Role::TreeItem | Role::Row => {
            caps |= Capabilities::SELECTABLE | Capabilities::FOCUSABLE;
        }
        Role::TextField | Role::TextArea | Role::SearchBox => {
            caps |= Capabilities::EDITABLE | Capabilities::FOCUSABLE;
        }
        Role::ComboBox => {
            caps |= Capabilities::EDITABLE
                | Capabilities::EXPANDABLE
                | Capabilities::FOCUSABLE;
        }
        Role::SpinButton | Role::Slider => {
            caps |= Capabilities::RANGE_VALUE | Capabilities::FOCUSABLE;
        }
        Role::ProgressBar | Role::ScrollBar => {
            caps |= Capabilities::RANGE_VALUE;
        }
        Role::ScrollArea => {
            caps |= Capabilities::SCROLLABLE;
        }
        Role::Tree | Role::Table | Role::Grid | Role::List => {
            caps |= Capabilities::SCROLLABLE | Capabilities::FOCUSABLE;
        }
        _ => {}
    }

    if ax_role == "AXPopUpButton" || ax_role == "AXMenuButton" {
        caps |= Capabilities::EXPANDABLE;
    }

    if ax_subrole == Some("AXSecureTextField") {
        caps |= Capabilities::PASSWORD | Capabilities::EDITABLE | Capabilities::FOCUSABLE;
    }

    if is_settable_value && matches!(role, Role::TextField | Role::TextArea | Role::SearchBox | Role::ComboBox) {
        caps |= Capabilities::EDITABLE;
    }

    if !enabled {
        caps |= Capabilities::DISABLED;
    }
    if focused {
        caps |= Capabilities::FOCUSED;
    }
    if selected {
        caps |= Capabilities::SELECTED;
    }

    caps
}

/// Returns `true` when the AX role, subrole, accessible name, or identifier indicates a
/// credential or secret field whose value must be scrubbed to `"[REDACTED]"` at the
/// driver boundary.
///
/// Matches `"AXSecureTextField"` on `ax_role` or `ax_subrole`, or case-insensitive
/// substrings (`"password"`, `"passcode"`, `"secret"`, `"api_key"`, `"apikey"`,
/// `"private_key"`, `"cvv"`, `"ssn"`) in `name` or `identifier`.
///
/// # Inputs
/// - `ax_role`: Raw macOS `AXRole` string.
/// - `ax_subrole`: Optional raw macOS `AXSubrole` string.
/// - `name`: Optional accessible label/title.
/// - `identifier`: Optional developer/accessibility identifier (`AXIdentifier`).
///
/// # Returns
/// - `true` if the field should be treated as sensitive and redacted; `false` otherwise.
#[must_use]
pub fn is_sensitive_ax_field(
    ax_role: &str,
    ax_subrole: Option<&str>,
    name: Option<&str>,
    identifier: Option<&str>,
) -> bool {
    if ax_role == "AXSecureTextField" || ax_subrole == Some("AXSecureTextField") {
        return true;
    }
    for candidate in [name, identifier].into_iter().flatten() {
        let lower = candidate.to_ascii_lowercase();
        if lower.contains("password")
            || lower.contains("passcode")
            || lower.contains("secret")
            || lower.contains("api_key")
            || lower.contains("apikey")
            || lower.contains("private_key")
            || lower.contains("cvv")
            || lower.contains("ssn")
        {
            return true;
        }
    }
    false
}