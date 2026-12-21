//! Normalization of Linux AT-SPI2 numeric role IDs (`AtspiRole`) and state-set
//! bitmasks (`AtspiState`) into canonical `optikos_core` types (SPEC §3.1, §3.2, §10.2).

use optikos_core::capabilities::Capabilities;
use optikos_core::role::Role;

/// Maps an AT-SPI2 `AtspiRole` numeric discriminant (`u32`) to a canonical `Role`
/// and any role-implied `Capabilities` flags (such as `PASSWORD` for `ROLE_PASSWORD_TEXT`
/// or `SCROLLABLE` for `ROLE_SCROLL_PANE`).
#[must_use]
pub const fn map_atspi_role(atspi_role: u32) -> (Role, Capabilities) {
    match atspi_role {
        // 1: ROLE_ALERT
        1 => (Role::Alert, Capabilities::empty()),
        // 2: ROLE_ANIMATION
        2 => (Role::Image, Capabilities::empty()),
        // 3: ROLE_ARROW
        3 => (Role::Button, Capabilities::CLICKABLE),
        // 4: ROLE_CALENDAR
        4 => (Role::Grid, Capabilities::empty()),
        // 5: ROLE_CANVAS
        5 => (Role::Canvas, Capabilities::empty()),
        // 6: ROLE_CHECK_BOX
        6 => (Role::CheckBox, Capabilities::TOGGLEABLE),
        // 7: ROLE_CHECK_MENU_ITEM
        7 => (
            Role::MenuItemCheckBox,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        // 8: ROLE_COLOR_CHOOSER
        8 => (Role::Dialog, Capabilities::empty()),
        // 9: ROLE_COLUMN_HEADER
        9 => (Role::ColumnHeader, Capabilities::empty()),
        // 10: ROLE_COMBO_BOX
        10 => (
            Role::ComboBox,
            Capabilities::EXPANDABLE.union(Capabilities::SELECTABLE),
        ),
        // 11: ROLE_DATE_EDITOR
        11 => (Role::TextField, Capabilities::EDITABLE),
        // 12: ROLE_DESKTOP_ICON
        12 => (
            Role::Button,
            Capabilities::CLICKABLE.union(Capabilities::SELECTABLE),
        ),
        // 13: ROLE_DESKTOP_FRAME
        13 => (Role::Window, Capabilities::empty()),
        // 14: ROLE_DIAL
        14 => (Role::Slider, Capabilities::RANGE_VALUE),
        // 15: ROLE_DIALOG
        15 => (Role::Dialog, Capabilities::empty()),
        // 16: ROLE_DIRECTORY_PANE
        16 => (Role::Pane, Capabilities::empty()),
        // 17: ROLE_DRAWING_AREA
        17 => (Role::Canvas, Capabilities::empty()),
        // 18: ROLE_FILE_CHOOSER
        18 => (Role::Dialog, Capabilities::empty()),
        // 19: ROLE_FILLER
        19 => (Role::Group, Capabilities::empty()),
        // 20: ROLE_FONT_CHOOSER
        20 => (Role::Dialog, Capabilities::empty()),
        // 21: ROLE_FRAME (top-level application window)
        21 => (Role::Window, Capabilities::empty()),
        // 22: ROLE_GLASS_PANE | 23: ROLE_HTML_CONTAINER
        22 | 23 => (Role::Pane, Capabilities::empty()),
        // 24: ROLE_ICON
        24 => (Role::Image, Capabilities::empty()),
        // 25: ROLE_IMAGE
        25 => (Role::Image, Capabilities::empty()),
        // 26: ROLE_INTERNAL_FRAME
        26 => (Role::Pane, Capabilities::empty()),
        // 27: ROLE_LABEL
        27 => (Role::Label, Capabilities::empty()),
        // 28: ROLE_LAYERED_PANE
        28 => (Role::Pane, Capabilities::empty()),
        // 29: ROLE_LIST
        29 => (Role::List, Capabilities::empty()),
        // 30: ROLE_LIST_ITEM
        30 => (Role::ListItem, Capabilities::SELECTABLE),
        // 31: ROLE_MENU
        31 => (Role::Menu, Capabilities::empty()),
        // 32: ROLE_MENU_BAR
        32 => (Role::MenuBar, Capabilities::empty()),
        // 33: ROLE_MENU_ITEM
        33 => (Role::MenuItem, Capabilities::CLICKABLE),
        // 34: ROLE_OPTION_PANE
        34 => (Role::Dialog, Capabilities::empty()),
        // 35: ROLE_PAGE_TAB
        35 => (Role::Tab, Capabilities::SELECTABLE),
        // 36: ROLE_PAGE_TAB_LIST
        36 => (Role::TabList, Capabilities::empty()),
        // 37: ROLE_PANEL
        37 => (Role::Pane, Capabilities::empty()),
        // 38: ROLE_PASSWORD_TEXT
        38 => (
            Role::TextField,
            Capabilities::EDITABLE.union(Capabilities::PASSWORD),
        ),
        // 39: ROLE_POPUP_MENU
        39 => (Role::Menu, Capabilities::empty()),
        // 40: ROLE_PROGRESS_BAR
        40 => (Role::ProgressBar, Capabilities::RANGE_VALUE),
        // 41: ROLE_PUSH_BUTTON
        41 => (Role::Button, Capabilities::CLICKABLE),
        // 42: ROLE_RADIO_BUTTON
        42 => (
            Role::RadioButton,
            Capabilities::TOGGLEABLE.union(Capabilities::SELECTABLE),
        ),
        // 43: ROLE_RADIO_MENU_ITEM
        43 => (
            Role::MenuItemRadio,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        // 44: ROLE_ROOT_PANE
        44 => (Role::Pane, Capabilities::empty()),
        // 45: ROLE_ROW_HEADER
        45 => (Role::RowHeader, Capabilities::empty()),
        // 46: ROLE_SCROLL_BAR
        46 => (Role::ScrollBar, Capabilities::RANGE_VALUE),
        // 47: ROLE_SCROLL_PANE
        47 => (Role::ScrollArea, Capabilities::SCROLLABLE),
        // 48: ROLE_SEPARATOR
        48 => (Role::Separator, Capabilities::empty()),
        // 49: ROLE_SLIDER
        49 => (Role::Slider, Capabilities::RANGE_VALUE),
        // 50: ROLE_SPLIT_PANE
        50 => (Role::SplitPane, Capabilities::empty()),
        // 51: ROLE_SPIN_BUTTON
        51 => (
            Role::SpinButton,
            Capabilities::EDITABLE.union(Capabilities::RANGE_VALUE),
        ),
        // 52: ROLE_STATUSBAR
        52 => (Role::StatusBar, Capabilities::empty()),
        // 53: ROLE_TABLE
        53 => (Role::Table, Capabilities::empty()),
        // 54: ROLE_TABLE_CELL
        54 => (Role::Cell, Capabilities::empty()),
        // 55: ROLE_TABLE_COLUMN_HEADER
        55 => (Role::ColumnHeader, Capabilities::empty()),
        // 56: ROLE_TABLE_ROW_HEADER
        56 => (Role::RowHeader, Capabilities::empty()),
        // 57: ROLE_TEAROFF_MENU_ITEM
        57 => (Role::MenuItem, Capabilities::CLICKABLE),
        // 58: ROLE_TERMINAL
        58 => (Role::TextArea, Capabilities::empty()),
        // 59: ROLE_TEXT
        59 => (Role::TextField, Capabilities::empty()),
        // 60: ROLE_TOGGLE_BUTTON
        60 => (
            Role::ToggleButton,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        // 61: ROLE_TOOL_BAR
        61 => (Role::ToolBar, Capabilities::empty()),
        // 62: ROLE_TOOL_TIP
        62 => (Role::ToolTip, Capabilities::empty()),
        // 63: ROLE_TREE
        63 => (Role::Tree, Capabilities::empty()),
        // 64: ROLE_TREE_TABLE
        64 => (Role::Tree, Capabilities::empty()),
        // 65: ROLE_UNKNOWN | 66: ROLE_VIEWPORT
        65 => (Role::Unknown, Capabilities::empty()),
        66 => (Role::ScrollArea, Capabilities::SCROLLABLE),
        // 67: ROLE_WINDOW
        67 => (Role::Window, Capabilities::empty()),
        // 68: ROLE_EXTENDED
        68 => (Role::Unknown, Capabilities::empty()),
        // 69: ROLE_HEADER | 70: ROLE_FOOTER
        69 | 70 => (Role::Region, Capabilities::empty()),
        // 71: ROLE_PARAGRAPH
        71 => (Role::Label, Capabilities::empty()),
        // 72: ROLE_RULER
        72 => (Role::Separator, Capabilities::empty()),
        // 73: ROLE_APPLICATION | 74: ROLE_AUTOCOMPLETE
        73 => (Role::Window, Capabilities::empty()),
        74 => (Role::List, Capabilities::empty()),
        // 75: ROLE_EDITBAR | 76: ROLE_EMBEDDED
        75 => (Role::TextField, Capabilities::EDITABLE),
        76 => (Role::Pane, Capabilities::empty()),
        // 77: ROLE_ENTRY
        77 => (Role::TextField, Capabilities::EDITABLE),
        // 78: ROLE_CHART | 79: ROLE_CAPTION
        78 => (Role::Image, Capabilities::empty()),
        79 => (Role::Label, Capabilities::empty()),
        // 80: ROLE_DOCUMENT_FRAME | 81: ROLE_DOCUMENT_WEB
        80 | 81 => (Role::Document, Capabilities::empty()),
        // 82: ROLE_HEADING
        82 => (Role::Heading, Capabilities::empty()),
        // 83: ROLE_PAGE
        83 => (Role::Document, Capabilities::empty()),
        // 84: ROLE_SECTION
        84 => (Role::Region, Capabilities::empty()),
        // 85: ROLE_REDUNDANT_OBJECT
        85 => (Role::Unknown, Capabilities::empty()),
        // 86: ROLE_FORM
        86 => (Role::Region, Capabilities::empty()),
        // 87: ROLE_LINK
        87 => (Role::Link, Capabilities::CLICKABLE),
        // 88: ROLE_INPUT_METHOD_WINDOW
        88 => (Role::Dialog, Capabilities::empty()),
        // 89: ROLE_TABLE_ROW
        89 => (Role::Row, Capabilities::empty()),
        // 90: ROLE_TREE_ITEM
        90 => (Role::TreeItem, Capabilities::SELECTABLE),
        // 91: ROLE_DOCUMENT_SPREADSHEET | 92: ROLE_DOCUMENT_PRESENTATION | 93: ROLE_DOCUMENT_TEXT | 94: ROLE_DOCUMENT_EMAIL
        91..=94 => (Role::Document, Capabilities::empty()),
        // 95: ROLE_COMMENT | 96: ROLE_LIST_BOX
        95 => (Role::Region, Capabilities::empty()),
        96 => (Role::List, Capabilities::empty()),
        // 97: ROLE_GROUPING
        97 => (Role::Group, Capabilities::empty()),
        // 98: ROLE_IMAGE_MAP
        98 => (Role::Image, Capabilities::empty()),
        // 99: ROLE_NOTIFICATION
        99 => (Role::Alert, Capabilities::empty()),
        // 100: ROLE_INFO_BAR
        100 => (Role::Banner, Capabilities::empty()),
        // 101: ROLE_LEVEL_BAR
        101 => (Role::ProgressBar, Capabilities::RANGE_VALUE),
        // 102: ROLE_TITLE_BAR
        102 => (Role::ToolBar, Capabilities::empty()),
        // 103: ROLE_BLOCK_QUOTE | 104: ROLE_AUDIO | 105: ROLE_VIDEO
        103 => (Role::Region, Capabilities::empty()),
        104 | 105 => (Role::Unknown, Capabilities::empty()),
        // 106: ROLE_DEFINITION | 107: ROLE_ARTICLE | 108: ROLE_LANDMARK
        106..=108 => (Role::Region, Capabilities::empty()),
        // 109: ROLE_LOG | 110: ROLE_MARQUEE
        109 | 110 => (Role::Region, Capabilities::empty()),
        // 111: ROLE_MATH
        111 => (Role::Image, Capabilities::empty()),
        // 112: ROLE_RATING
        112 => (Role::Slider, Capabilities::RANGE_VALUE),
        // 113: ROLE_TIMER
        113 => (Role::StatusBar, Capabilities::empty()),
        // 114: ROLE_STATIC
        114 => (Role::Label, Capabilities::empty()),
        // 115: ROLE_MATH_FRACTION | 116: ROLE_MATH_ROOT | 117: ROLE_SUBSCRIPT | 118: ROLE_SUPERSCRIPT
        115..=118 => (Role::Label, Capabilities::empty()),
        // 119: ROLE_DESCRIPTION_LIST
        119 => (Role::List, Capabilities::empty()),
        // 120: ROLE_DESCRIPTION_TERM | 121: ROLE_DESCRIPTION_VALUE
        120 | 121 => (Role::ListItem, Capabilities::empty()),
        // 122: ROLE_FOOTNOTE
        122 => (Role::Region, Capabilities::empty()),
        // 123: ROLE_CONTENT_DELETION | 124: ROLE_CONTENT_INSERTION | 125: ROLE_MARK | 126: ROLE_SUGGESTION
        123..=126 => (Role::Label, Capabilities::empty()),
        // 127: ROLE_PUSH_BUTTON_MENU
        127 => (
            Role::SplitButton,
            Capabilities::CLICKABLE.union(Capabilities::EXPANDABLE),
        ),
        // 128: ROLE_SWITCH
        128 => (
            Role::Switch,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        _ => (Role::Unknown, Capabilities::empty()),
    }
}

/// AT-SPI2 `AtspiStateType` bit positions in the two-word `[u32; 2]` state bitfield
/// returned by `org.a11y.atspi.Accessible.GetState` (`word = bit / 32`, `mask = 1 << (bit % 32)`).
mod atspi_state {
    pub const CHECKED: u32 = 4;
    pub const EDITABLE: u32 = 7;
    pub const ENABLED: u32 = 8;
    pub const EXPANDABLE: u32 = 9;
    pub const EXPANDED: u32 = 10;
    pub const FOCUSABLE: u32 = 11;
    pub const FOCUSED: u32 = 12;
    pub const INDETERMINATE: u32 = 15;
    pub const MANAGES_DESCENDANTS: u32 = 16;
    pub const MODAL: u32 = 17;
    pub const MULTI_LINE: u32 = 18;
    pub const SENSITIVE: u32 = 24;
    pub const SHOWING: u32 = 25;
    pub const SELECTABLE: u32 = 22;
    pub const SELECTED: u32 = 23;
    pub const VISIBLE: u32 = 29;
    pub const READ_ONLY: u32 = 41;
}

#[inline]
const fn has_state(states: &[u32], bit: u32) -> bool {
    let word_idx = (bit / 32) as usize;
    if word_idx >= states.len() {
        return false;
    }
    (states[word_idx] & (1u32 << (bit % 32))) != 0
}

/// Converts an AT-SPI2 state bitfield (`&[u32]`, typically 2 elements) into `Capabilities`,
/// and refines `Role::TextField` -> `Role::TextArea` when `STATE_MULTI_LINE` is active.
#[must_use]
pub fn map_atspi_states(states: &[u32], role: &mut Role) -> Capabilities {
    let mut caps = Capabilities::empty();

    if has_state(states, atspi_state::EDITABLE) {
        caps.insert(Capabilities::EDITABLE);
    }
    if has_state(states, atspi_state::EXPANDABLE) {
        caps.insert(Capabilities::EXPANDABLE);
    }
    if has_state(states, atspi_state::EXPANDED) {
        caps.insert(Capabilities::EXPANDED);
    }
    if has_state(states, atspi_state::FOCUSABLE) {
        caps.insert(Capabilities::FOCUSABLE);
    }
    if has_state(states, atspi_state::FOCUSED) {
        caps.insert(Capabilities::FOCUSED);
    }
    if has_state(states, atspi_state::SELECTABLE) {
        caps.insert(Capabilities::SELECTABLE);
    }
    if has_state(states, atspi_state::SELECTED) {
        caps.insert(Capabilities::SELECTED);
    }
    if has_state(states, atspi_state::CHECKED) {
        caps.insert(Capabilities::CHECKED);
    }
    if has_state(states, atspi_state::INDETERMINATE) {
        caps.insert(Capabilities::INDETERMINATE);
    }
    if has_state(states, atspi_state::MODAL) {
        caps.insert(Capabilities::MODAL);
    }
    if has_state(states, atspi_state::MANAGES_DESCENDANTS) {
        caps.insert(Capabilities::VIRTUALIZED);
    }
    if has_state(states, atspi_state::READ_ONLY) {
        caps.insert(Capabilities::READONLY);
    }

    // In AT-SPI2, a control is enabled when both STATE_ENABLED and STATE_SENSITIVE are set.
    if !states.is_empty()
        && (!has_state(states, atspi_state::ENABLED) || !has_state(states, atspi_state::SENSITIVE))
    {
        caps.insert(Capabilities::DISABLED);
    }

    // Offscreen when neither VISIBLE nor SHOWING is present in the state set.
    if !states.is_empty()
        && !has_state(states, atspi_state::VISIBLE)
        && !has_state(states, atspi_state::SHOWING)
    {
        caps.insert(Capabilities::OFFSCREEN);
    }

    if *role == Role::TextField && has_state(states, atspi_state::MULTI_LINE) {
        *role = Role::TextArea;
    }

    caps
}

/// Maps AT-SPI2 D-Bus interface names advertised by `Accessible.GetInterfaces`
/// into additional `Capabilities` flags.
#[must_use]
pub fn capabilities_from_interfaces(interfaces: &[String]) -> Capabilities {
    let mut caps = Capabilities::empty();
    for iface in interfaces {
        match iface.as_str() {
            "org.a11y.atspi.Action" => caps.insert(Capabilities::CLICKABLE),
            "org.a11y.atspi.EditableText" => caps.insert(Capabilities::EDITABLE),
            "org.a11y.atspi.Selection" => caps.insert(Capabilities::SELECTABLE),
            "org.a11y.atspi.Value" => caps.insert(Capabilities::RANGE_VALUE),
            _ => {}
        }
    }
    caps
}

/// Returns a human-readable AT-SPI2 role name for `PlatformMeta::native_role`.
#[must_use]
pub fn atspi_role_name(atspi_role: u32) -> String {
    match atspi_role {
        1 => "ROLE_ALERT".into(),
        6 => "ROLE_CHECK_BOX".into(),
        10 => "ROLE_COMBO_BOX".into(),
        15 => "ROLE_DIALOG".into(),
        21 => "ROLE_FRAME".into(),
        27 => "ROLE_LABEL".into(),
        29 => "ROLE_LIST".into(),
        30 => "ROLE_LIST_ITEM".into(),
        31 => "ROLE_MENU".into(),
        32 => "ROLE_MENU_BAR".into(),
        33 => "ROLE_MENU_ITEM".into(),
        35 => "ROLE_PAGE_TAB".into(),
        36 => "ROLE_PAGE_TAB_LIST".into(),
        37 => "ROLE_PANEL".into(),
        38 => "ROLE_PASSWORD_TEXT".into(),
        40 => "ROLE_PROGRESS_BAR".into(),
        41 => "ROLE_PUSH_BUTTON".into(),
        42 => "ROLE_RADIO_BUTTON".into(),
        46 => "ROLE_SCROLL_BAR".into(),
        47 => "ROLE_SCROLL_PANE".into(),
        49 => "ROLE_SLIDER".into(),
        51 => "ROLE_SPIN_BUTTON".into(),
        52 => "ROLE_STATUSBAR".into(),
        53 => "ROLE_TABLE".into(),
        54 => "ROLE_TABLE_CELL".into(),
        59 => "ROLE_TEXT".into(),
        60 => "ROLE_TOGGLE_BUTTON".into(),
        61 => "ROLE_TOOL_BAR".into(),
        63 => "ROLE_TREE".into(),
        67 => "ROLE_WINDOW".into(),
        73 => "ROLE_APPLICATION".into(),
        77 => "ROLE_ENTRY".into(),
        80 => "ROLE_DOCUMENT_FRAME".into(),
        81 => "ROLE_DOCUMENT_WEB".into(),
        82 => "ROLE_HEADING".into(),
        87 => "ROLE_LINK".into(),
        89 => "ROLE_TABLE_ROW".into(),
        90 => "ROLE_TREE_ITEM".into(),
        128 => "ROLE_SWITCH".into(),
        other => format!("ATSPI_ROLE_{other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_words(bits: &[u32]) -> [u32; 2] {
        let mut words = [0u32; 2];
        for &b in bits {
            words[(b / 32) as usize] |= 1u32 << (b % 32);
        }
        words
    }

    #[test]
    fn maps_roles_and_password_capability() {
        let (btn_role, btn_caps) = map_atspi_role(41);
        assert_eq!(btn_role, Role::Button);
        assert!(btn_caps.contains(Capabilities::CLICKABLE));

        let (pwd_role, pwd_caps) = map_atspi_role(38);
        assert_eq!(pwd_role, Role::TextField);
        assert!(pwd_caps.contains(Capabilities::EDITABLE));
        assert!(pwd_caps.contains(Capabilities::PASSWORD));

        let (doc_role, _) = map_atspi_role(81);
        assert_eq!(doc_role, Role::Document);
    }

    #[test]
    fn maps_atspi_state_bits_and_multiline_promotion() {
        let words = state_words(&[
            atspi_state::ENABLED,
            atspi_state::SENSITIVE,
            atspi_state::VISIBLE,
            atspi_state::SHOWING,
            atspi_state::EDITABLE,
            atspi_state::FOCUSED,
            atspi_state::MULTI_LINE,
        ]);
        let mut role = Role::TextField;
        let caps = map_atspi_states(&words, &mut role);

        assert_eq!(role, Role::TextArea);
        assert!(caps.contains(Capabilities::EDITABLE));
        assert!(caps.contains(Capabilities::FOCUSED));
        assert!(!caps.contains(Capabilities::DISABLED));
        assert!(!caps.contains(Capabilities::OFFSCREEN));
    }

    #[test]
    fn detects_disabled_and_offscreen_when_states_absent() {
        let words = state_words(&[atspi_state::FOCUSABLE]);
        let mut role = Role::Button;
        let caps = map_atspi_states(&words, &mut role);

        assert!(caps.contains(Capabilities::DISABLED));
        assert!(caps.contains(Capabilities::OFFSCREEN));
        assert!(caps.contains(Capabilities::FOCUSABLE));
    }
}