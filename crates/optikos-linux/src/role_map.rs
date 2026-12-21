//! Normalization of Linux AT-SPI2 numeric role IDs (`AtspiRole`) and state-set
//! bitmasks (`AtspiState`) into canonical `optikos_core` types (SPEC §3.1, §3.2, §10.2).

use optikos_core::capabilities::Capabilities;
use optikos_core::role::Role;

/// Maps an AT-SPI2 `AtspiRole` numeric discriminant (`u32`, aligned with `atspi-common v0.6.0`)
/// to a canonical `Role` and any role-implied `Capabilities` flags (such as `PASSWORD` for
/// `PasswordText` or `SCROLLABLE` for `ScrollPane`).
#[must_use]
pub const fn map_atspi_role(atspi_role: u32) -> (Role, Capabilities) {
    match atspi_role {
        // 0: Invalid | 1: AcceleratorLabel
        0 => (Role::Unknown, Capabilities::empty()),
        1 => (Role::Label, Capabilities::empty()),
        // 2: Alert
        2 => (Role::Alert, Capabilities::empty()),
        // 3: Animation
        3 => (Role::Image, Capabilities::empty()),
        // 4: Arrow
        4 => (Role::Button, Capabilities::CLICKABLE),
        // 5: Calendar
        5 => (Role::Grid, Capabilities::empty()),
        // 6: Canvas
        6 => (Role::Canvas, Capabilities::empty()),
        // 7: CheckBox
        7 => (Role::CheckBox, Capabilities::TOGGLEABLE),
        // 8: CheckMenuItem
        8 => (
            Role::MenuItemCheckBox,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        // 9: ColorChooser
        9 => (Role::Dialog, Capabilities::empty()),
        // 10: ColumnHeader
        10 => (Role::ColumnHeader, Capabilities::empty()),
        // 11: ComboBox
        11 => (
            Role::ComboBox,
            Capabilities::EXPANDABLE.union(Capabilities::SELECTABLE),
        ),
        // 12: DateEditor
        12 => (Role::TextField, Capabilities::EDITABLE),
        // 13: DesktopIcon
        13 => (
            Role::Button,
            Capabilities::CLICKABLE.union(Capabilities::SELECTABLE),
        ),
        // 14: DesktopFrame
        14 => (Role::Window, Capabilities::empty()),
        // 15: Dial
        15 => (Role::Slider, Capabilities::RANGE_VALUE),
        // 16: Dialog
        16 => (Role::Dialog, Capabilities::empty()),
        // 17: DirectoryPane
        17 => (Role::Pane, Capabilities::empty()),
        // 18: DrawingArea
        18 => (Role::Canvas, Capabilities::empty()),
        // 19: FileChooser
        19 => (Role::Dialog, Capabilities::empty()),
        // 20: Filler
        20 => (Role::Group, Capabilities::empty()),
        // 21: FocusTraversable
        21 => (Role::Pane, Capabilities::empty()),
        // 22: FontChooser
        22 => (Role::Dialog, Capabilities::empty()),
        // 23: Frame (top-level application window)
        23 => (Role::Window, Capabilities::empty()),
        // 24: GlassPane | 25: HTMLContainer
        24 | 25 => (Role::Pane, Capabilities::empty()),
        // 26: Icon
        26 => (Role::Image, Capabilities::empty()),
        // 27: Image
        27 => (Role::Image, Capabilities::empty()),
        // 28: InternalFrame
        28 => (Role::Pane, Capabilities::empty()),
        // 29: Label
        29 => (Role::Label, Capabilities::empty()),
        // 30: LayeredPane
        30 => (Role::Pane, Capabilities::empty()),
        // 31: List
        31 => (Role::List, Capabilities::empty()),
        // 32: ListItem
        32 => (Role::ListItem, Capabilities::SELECTABLE),
        // 33: Menu
        33 => (Role::Menu, Capabilities::empty()),
        // 34: MenuBar
        34 => (Role::MenuBar, Capabilities::empty()),
        // 35: MenuItem
        35 => (Role::MenuItem, Capabilities::CLICKABLE),
        // 36: OptionPane
        36 => (Role::Dialog, Capabilities::empty()),
        // 37: PageTab
        37 => (Role::Tab, Capabilities::SELECTABLE),
        // 38: PageTabList
        38 => (Role::TabList, Capabilities::empty()),
        // 39: Panel
        39 => (Role::Pane, Capabilities::empty()),
        // 40: PasswordText
        40 => (
            Role::TextField,
            Capabilities::EDITABLE.union(Capabilities::PASSWORD),
        ),
        // 41: PopupMenu
        41 => (Role::Menu, Capabilities::empty()),
        // 42: ProgressBar
        42 => (Role::ProgressBar, Capabilities::RANGE_VALUE),
        // 43: PushButton
        43 => (Role::Button, Capabilities::CLICKABLE),
        // 44: RadioButton
        44 => (
            Role::RadioButton,
            Capabilities::TOGGLEABLE.union(Capabilities::SELECTABLE),
        ),
        // 45: RadioMenuItem
        45 => (
            Role::MenuItemRadio,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        // 46: RootPane
        46 => (Role::Pane, Capabilities::empty()),
        // 47: RowHeader
        47 => (Role::RowHeader, Capabilities::empty()),
        // 48: ScrollBar
        48 => (Role::ScrollBar, Capabilities::RANGE_VALUE),
        // 49: ScrollPane
        49 => (Role::ScrollArea, Capabilities::SCROLLABLE),
        // 50: Separator
        50 => (Role::Separator, Capabilities::empty()),
        // 51: Slider
        51 => (Role::Slider, Capabilities::RANGE_VALUE),
        // 52: SpinButton
        52 => (
            Role::SpinButton,
            Capabilities::EDITABLE.union(Capabilities::RANGE_VALUE),
        ),
        // 53: SplitPane
        53 => (Role::SplitPane, Capabilities::empty()),
        // 54: StatusBar
        54 => (Role::StatusBar, Capabilities::empty()),
        // 55: Table
        55 => (Role::Table, Capabilities::empty()),
        // 56: TableCell
        56 => (Role::Cell, Capabilities::empty()),
        // 57: TableColumnHeader
        57 => (Role::ColumnHeader, Capabilities::empty()),
        // 58: TableRowHeader
        58 => (Role::RowHeader, Capabilities::empty()),
        // 59: TearoffMenuItem
        59 => (Role::MenuItem, Capabilities::CLICKABLE),
        // 60: Terminal
        60 => (Role::TextArea, Capabilities::empty()),
        // 61: Text
        61 => (Role::TextField, Capabilities::empty()),
        // 62: ToggleButton
        62 => (
            Role::ToggleButton,
            Capabilities::CLICKABLE.union(Capabilities::TOGGLEABLE),
        ),
        // 63: ToolBar
        63 => (Role::ToolBar, Capabilities::empty()),
        // 64: ToolTip
        64 => (Role::ToolTip, Capabilities::empty()),
        // 65: Tree
        65 => (Role::Tree, Capabilities::empty()),
        // 66: TreeTable
        66 => (Role::Tree, Capabilities::empty()),
        // 67: Unknown | 68: Viewport
        67 => (Role::Unknown, Capabilities::empty()),
        68 => (Role::ScrollArea, Capabilities::SCROLLABLE),
        // 69: Window
        69 => (Role::Window, Capabilities::empty()),
        // 70: Extended
        70 => (Role::Unknown, Capabilities::empty()),
        // 71: Header | 72: Footer
        71 | 72 => (Role::Region, Capabilities::empty()),
        // 73: Paragraph
        73 => (Role::Label, Capabilities::empty()),
        // 74: Ruler
        74 => (Role::Separator, Capabilities::empty()),
        // 75: Application | 76: Autocomplete
        75 => (Role::Window, Capabilities::empty()),
        76 => (Role::List, Capabilities::empty()),
        // 77: Editbar | 78: Embedded
        77 => (Role::TextField, Capabilities::EDITABLE),
        78 => (Role::Pane, Capabilities::empty()),
        // 79: Entry
        79 => (Role::TextField, Capabilities::EDITABLE),
        // 80: CHART | 81: Caption
        80 => (Role::Image, Capabilities::empty()),
        81 => (Role::Label, Capabilities::empty()),
        // 82: DocumentFrame
        82 => (Role::Document, Capabilities::empty()),
        // 83: Heading
        83 => (Role::Heading, Capabilities::empty()),
        // 84: Page
        84 => (Role::Document, Capabilities::empty()),
        // 85: Section
        85 => (Role::Region, Capabilities::empty()),
        // 86: RedundantObject
        86 => (Role::Unknown, Capabilities::empty()),
        // 87: Form
        87 => (Role::Region, Capabilities::empty()),
        // 88: Link
        88 => (Role::Link, Capabilities::CLICKABLE),
        // 89: InputMethodWindow
        89 => (Role::Dialog, Capabilities::empty()),
        // 90: TableRow
        90 => (Role::Row, Capabilities::empty()),
        // 91: TreeItem
        91 => (Role::TreeItem, Capabilities::SELECTABLE),
        // 92: DocumentSpreadsheet | 93: DocumentPresentation | 94: DocumentText | 95: DocumentWeb | 96: DocumentEmail
        92..=96 => (Role::Document, Capabilities::empty()),
        // 97: Comment | 98: ListBox
        97 => (Role::Region, Capabilities::empty()),
        98 => (Role::List, Capabilities::empty()),
        // 99: Grouping
        99 => (Role::Group, Capabilities::empty()),
        // 100: ImageMap
        100 => (Role::Image, Capabilities::empty()),
        // 101: Notification
        101 => (Role::Alert, Capabilities::empty()),
        // 102: InfoBar
        102 => (Role::Banner, Capabilities::empty()),
        // 103: LevelBar
        103 => (Role::ProgressBar, Capabilities::RANGE_VALUE),
        // 104: TitleBar
        104 => (Role::ToolBar, Capabilities::empty()),
        // 105: BlockQuote | 106: Audio | 107: Video
        105 => (Role::Region, Capabilities::empty()),
        106 | 107 => (Role::Unknown, Capabilities::empty()),
        // 108: Definition | 109: Article | 110: Landmark
        108..=110 => (Role::Region, Capabilities::empty()),
        // 111: Log | 112: Marquee
        111 | 112 => (Role::Region, Capabilities::empty()),
        // 113: Math
        113 => (Role::Image, Capabilities::empty()),
        // 114: Rating
        114 => (Role::Slider, Capabilities::RANGE_VALUE),
        // 115: Timer
        115 => (Role::StatusBar, Capabilities::empty()),
        // 116: Static
        116 => (Role::Label, Capabilities::empty()),
        // 117: MathFraction | 118: MathRoot | 119: Subscript | 120: Superscript
        117..=120 => (Role::Label, Capabilities::empty()),
        // 121: DescriptionList
        121 => (Role::List, Capabilities::empty()),
        // 122: DescriptionTerm | 123: DescriptionValue
        122 | 123 => (Role::ListItem, Capabilities::empty()),
        // 124: Footnote
        124 => (Role::Region, Capabilities::empty()),
        // 125: ContentDeletion | 126: ContentInsertion | 127: Mark | 128: Suggestion
        125..=128 => (Role::Label, Capabilities::empty()),
        // 129: PushButtonMenu
        129 => (
            Role::SplitButton,
            Capabilities::CLICKABLE.union(Capabilities::EXPANDABLE),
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
    pub const SELECTABLE: u32 = 22;
    pub const SELECTED: u32 = 23;
    pub const SENSITIVE: u32 = 24;
    pub const SHOWING: u32 = 25;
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
        2 => "ROLE_ALERT".into(),
        7 => "ROLE_CHECK_BOX".into(),
        11 => "ROLE_COMBO_BOX".into(),
        16 => "ROLE_DIALOG".into(),
        23 => "ROLE_FRAME".into(),
        29 => "ROLE_LABEL".into(),
        31 => "ROLE_LIST".into(),
        32 => "ROLE_LIST_ITEM".into(),
        33 => "ROLE_MENU".into(),
        34 => "ROLE_MENU_BAR".into(),
        35 => "ROLE_MENU_ITEM".into(),
        37 => "ROLE_PAGE_TAB".into(),
        38 => "ROLE_PAGE_TAB_LIST".into(),
        39 => "ROLE_PANEL".into(),
        40 => "ROLE_PASSWORD_TEXT".into(),
        42 => "ROLE_PROGRESS_BAR".into(),
        43 => "ROLE_PUSH_BUTTON".into(),
        44 => "ROLE_RADIO_BUTTON".into(),
        48 => "ROLE_SCROLL_BAR".into(),
        49 => "ROLE_SCROLL_PANE".into(),
        51 => "ROLE_SLIDER".into(),
        52 => "ROLE_SPIN_BUTTON".into(),
        54 => "ROLE_STATUSBAR".into(),
        55 => "ROLE_TABLE".into(),
        56 => "ROLE_TABLE_CELL".into(),
        61 => "ROLE_TEXT".into(),
        62 => "ROLE_TOGGLE_BUTTON".into(),
        63 => "ROLE_TOOL_BAR".into(),
        65 => "ROLE_TREE".into(),
        69 => "ROLE_WINDOW".into(),
        75 => "ROLE_APPLICATION".into(),
        79 => "ROLE_ENTRY".into(),
        82 => "ROLE_DOCUMENT_FRAME".into(),
        83 => "ROLE_HEADING".into(),
        88 => "ROLE_LINK".into(),
        90 => "ROLE_TABLE_ROW".into(),
        91 => "ROLE_TREE_ITEM".into(),
        95 => "ROLE_DOCUMENT_WEB".into(),
        129 => "ROLE_PUSH_BUTTON_MENU".into(),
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
        let (btn_role, btn_caps) = map_atspi_role(43);
        assert_eq!(btn_role, Role::Button);
        assert!(btn_caps.contains(Capabilities::CLICKABLE));

        let (pwd_role, pwd_caps) = map_atspi_role(40);
        assert_eq!(pwd_role, Role::TextField);
        assert!(pwd_caps.contains(Capabilities::EDITABLE));
        assert!(pwd_caps.contains(Capabilities::PASSWORD));

        let (doc_role, _) = map_atspi_role(95);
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
