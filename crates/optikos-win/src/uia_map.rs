#![allow(non_upper_case_globals)]

use optikos_core::capabilities::Capabilities;
use optikos_core::node::{NodeValue, REDACTED_VALUE, ToggleState};
use optikos_core::role::Role;
use windows::Win32::UI::Accessibility::{
    ExpandCollapseState_Expanded, ExpandCollapseState_PartiallyExpanded, IUIAutomationElement,
    IUIAutomationExpandCollapsePattern, IUIAutomationRangeValuePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
    ToggleState_Indeterminate, ToggleState_On, UIA_AppBarControlTypeId, UIA_ButtonControlTypeId,
    UIA_CONTROLTYPE_ID, UIA_CalendarControlTypeId, UIA_CheckBoxControlTypeId,
    UIA_ComboBoxControlTypeId, UIA_CustomControlTypeId, UIA_DataGridControlTypeId,
    UIA_DataItemControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
    UIA_ExpandCollapsePatternId, UIA_GroupControlTypeId, UIA_HeaderControlTypeId,
    UIA_HeaderItemControlTypeId, UIA_HyperlinkControlTypeId, UIA_ImageControlTypeId,
    UIA_InvokePatternId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_MenuBarControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
    UIA_PaneControlTypeId, UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId,
    UIA_RangeValuePatternId, UIA_ScrollBarControlTypeId, UIA_ScrollItemPatternId,
    UIA_ScrollPatternId, UIA_SelectionItemPatternId, UIA_SemanticZoomControlTypeId,
    UIA_SeparatorControlTypeId, UIA_SliderControlTypeId, UIA_SpinnerControlTypeId,
    UIA_SplitButtonControlTypeId, UIA_StatusBarControlTypeId, UIA_TabControlTypeId,
    UIA_TabItemControlTypeId, UIA_TableControlTypeId, UIA_TextControlTypeId,
    UIA_ThumbControlTypeId, UIA_TitleBarControlTypeId, UIA_TogglePatternId,
    UIA_ToolBarControlTypeId, UIA_ToolTipControlTypeId, UIA_TreeControlTypeId,
    UIA_TreeItemControlTypeId, UIA_ValuePatternId, UIA_VirtualizedItemPatternId,
    UIA_WindowControlTypeId,
};

/// Maps a native Windows `UIA_CONTROLTYPE_ID` to Optikos's canonical `Role` taxonomy (SPEC §3.1).
#[must_use]
pub fn map_control_type_to_role(control_type: UIA_CONTROLTYPE_ID, is_multiline: bool) -> Role {
    match control_type {
        UIA_WindowControlTypeId => Role::Window,
        UIA_PaneControlTypeId | UIA_TitleBarControlTypeId | UIA_AppBarControlTypeId => Role::Pane,
        UIA_GroupControlTypeId | UIA_SemanticZoomControlTypeId | UIA_CalendarControlTypeId => {
            Role::Group
        }
        UIA_ToolBarControlTypeId => Role::ToolBar,
        UIA_StatusBarControlTypeId => Role::StatusBar,

        UIA_ButtonControlTypeId => Role::Button,
        UIA_SplitButtonControlTypeId => Role::SplitButton,
        UIA_HyperlinkControlTypeId => Role::Link,
        UIA_MenuBarControlTypeId => Role::MenuBar,
        UIA_MenuControlTypeId => Role::Menu,
        UIA_MenuItemControlTypeId => Role::MenuItem,

        UIA_EditControlTypeId => {
            if is_multiline {
                Role::TextArea
            } else {
                Role::TextField
            }
        }
        UIA_ComboBoxControlTypeId => Role::ComboBox,
        UIA_SpinnerControlTypeId => Role::SpinButton,

        UIA_CheckBoxControlTypeId => Role::CheckBox,
        UIA_RadioButtonControlTypeId => Role::RadioButton,
        UIA_ListControlTypeId => Role::List,
        UIA_ListItemControlTypeId => Role::ListItem,
        UIA_TabControlTypeId => Role::TabList,
        UIA_TabItemControlTypeId => Role::Tab,

        UIA_TreeControlTypeId => Role::Tree,
        UIA_TreeItemControlTypeId => Role::TreeItem,
        UIA_TableControlTypeId => Role::Table,
        UIA_DataGridControlTypeId => Role::Grid,
        UIA_DataItemControlTypeId => Role::Row,
        UIA_HeaderControlTypeId | UIA_HeaderItemControlTypeId => Role::ColumnHeader,

        UIA_SliderControlTypeId | UIA_ThumbControlTypeId => Role::Slider,
        UIA_ProgressBarControlTypeId => Role::ProgressBar,
        UIA_ScrollBarControlTypeId => Role::ScrollBar,
        UIA_ToolTipControlTypeId => Role::ToolTip,

        UIA_DocumentControlTypeId => Role::Document,
        UIA_TextControlTypeId => Role::Label,
        UIA_ImageControlTypeId => Role::Image,
        UIA_SeparatorControlTypeId => Role::Separator,
        UIA_CustomControlTypeId => Role::Unknown,
        _ => Role::Unknown,
    }
}

/// Human-readable diagnostic name for a native `UIA_CONTROLTYPE_ID` stored in `PlatformMeta`.
#[must_use]
pub fn native_control_type_name(control_type: UIA_CONTROLTYPE_ID) -> &'static str {
    match control_type {
        UIA_ButtonControlTypeId => "UIA_Button",
        UIA_CalendarControlTypeId => "UIA_Calendar",
        UIA_CheckBoxControlTypeId => "UIA_CheckBox",
        UIA_ComboBoxControlTypeId => "UIA_ComboBox",
        UIA_EditControlTypeId => "UIA_Edit",
        UIA_HyperlinkControlTypeId => "UIA_Hyperlink",
        UIA_ImageControlTypeId => "UIA_Image",
        UIA_ListItemControlTypeId => "UIA_ListItem",
        UIA_ListControlTypeId => "UIA_List",
        UIA_MenuControlTypeId => "UIA_Menu",
        UIA_MenuBarControlTypeId => "UIA_MenuBar",
        UIA_MenuItemControlTypeId => "UIA_MenuItem",
        UIA_ProgressBarControlTypeId => "UIA_ProgressBar",
        UIA_RadioButtonControlTypeId => "UIA_RadioButton",
        UIA_ScrollBarControlTypeId => "UIA_ScrollBar",
        UIA_SliderControlTypeId => "UIA_Slider",
        UIA_SpinnerControlTypeId => "UIA_Spinner",
        UIA_StatusBarControlTypeId => "UIA_StatusBar",
        UIA_TabControlTypeId => "UIA_Tab",
        UIA_TabItemControlTypeId => "UIA_TabItem",
        UIA_TextControlTypeId => "UIA_Text",
        UIA_ToolBarControlTypeId => "UIA_ToolBar",
        UIA_ToolTipControlTypeId => "UIA_ToolTip",
        UIA_TreeControlTypeId => "UIA_Tree",
        UIA_TreeItemControlTypeId => "UIA_TreeItem",
        UIA_CustomControlTypeId => "UIA_Custom",
        UIA_GroupControlTypeId => "UIA_Group",
        UIA_ThumbControlTypeId => "UIA_Thumb",
        UIA_DataGridControlTypeId => "UIA_DataGrid",
        UIA_DataItemControlTypeId => "UIA_DataItem",
        UIA_DocumentControlTypeId => "UIA_Document",
        UIA_SplitButtonControlTypeId => "UIA_SplitButton",
        UIA_WindowControlTypeId => "UIA_Window",
        UIA_PaneControlTypeId => "UIA_Pane",
        UIA_HeaderControlTypeId => "UIA_Header",
        UIA_HeaderItemControlTypeId => "UIA_HeaderItem",
        UIA_TableControlTypeId => "UIA_Table",
        UIA_TitleBarControlTypeId => "UIA_TitleBar",
        UIA_SeparatorControlTypeId => "UIA_Separator",
        UIA_SemanticZoomControlTypeId => "UIA_SemanticZoom",
        UIA_AppBarControlTypeId => "UIA_AppBar",
        _ => "UIA_Unknown",
    }
}

/// Extracted capabilities and typed value produced from a cached `IUIAutomationElement`.
#[derive(Debug, Clone)]
pub struct ExtractedPatterns {
    pub capabilities: Capabilities,
    pub value: Option<NodeValue>,
}

/// Inspects cached UIA patterns on `elem` to populate `Capabilities` and typed `NodeValue`,
/// enforcing immediate password redaction when `is_password` is true (SPEC §1.2.4, §3.2, §3.3.B).
#[must_use]
pub fn extract_cached_patterns(
    elem: &IUIAutomationElement,
    role: Role,
    is_enabled: bool,
    is_offscreen: bool,
    is_focusable: bool,
    has_focus: bool,
    is_password: bool,
) -> ExtractedPatterns {
    let mut caps = Capabilities::empty();
    let mut value: Option<NodeValue> = None;

    if !is_enabled {
        caps.insert(Capabilities::DISABLED);
    }
    if is_offscreen {
        caps.insert(Capabilities::OFFSCREEN);
    }
    if is_focusable {
        caps.insert(Capabilities::FOCUSABLE);
    }
    if has_focus {
        caps.insert(Capabilities::FOCUSED);
    }
    if is_password {
        caps.insert(Capabilities::PASSWORD);
    }

    // InvokePattern -> CLICKABLE
    if unsafe { elem.GetCachedPattern(UIA_InvokePatternId) }.is_ok() {
        caps.insert(Capabilities::CLICKABLE);
    }

    // TogglePattern -> TOGGLEABLE + CHECKED / INDETERMINATE + Toggle NodeValue
    if let Ok(unk) =
        unsafe { elem.GetCachedPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) }
    {
        caps.insert(Capabilities::TOGGLEABLE);
        if let Ok(state) = unsafe { unk.CachedToggleState() } {
            let toggle = if state == ToggleState_On {
                caps.insert(Capabilities::CHECKED);
                ToggleState::On
            } else if state == ToggleState_Indeterminate {
                caps.insert(Capabilities::INDETERMINATE);
                ToggleState::Indeterminate
            } else {
                ToggleState::Off
            };
            value = Some(NodeValue::Toggle(toggle));
        }
    }

    // SelectionItemPattern -> SELECTABLE + SELECTED
    if let Ok(sel) = unsafe {
        elem.GetCachedPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
    } {
        caps.insert(Capabilities::SELECTABLE);
        if unsafe { sel.CachedIsSelected() }.is_ok_and(|b| b.as_bool()) {
            caps.insert(Capabilities::SELECTED);
        }
    }

    // ExpandCollapsePattern -> EXPANDABLE + EXPANDED
    if let Ok(exp) = unsafe {
        elem.GetCachedPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
    } {
        caps.insert(Capabilities::EXPANDABLE);
        if let Ok(state) = unsafe { exp.CachedExpandCollapseState() } {
            if state == ExpandCollapseState_Expanded
                || state == ExpandCollapseState_PartiallyExpanded
            {
                caps.insert(Capabilities::EXPANDED);
            }
        }
    }

    // ValuePattern -> EDITABLE / READONLY + Text NodeValue (scrubbed immediately if is_password)
    if let Ok(val_pat) =
        unsafe { elem.GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
    {
        let read_only = unsafe { val_pat.CachedIsReadOnly() }.is_ok_and(|b| b.as_bool());
        if read_only {
            caps.insert(Capabilities::READONLY);
        } else {
            caps.insert(Capabilities::EDITABLE);
        }

        if is_password {
            value = Some(NodeValue::text(REDACTED_VALUE));
        } else if let Ok(bstr) = unsafe { val_pat.CachedValue() } {
            let text = String::try_from(&bstr).unwrap_or_default();
            if !text.is_empty()
                || matches!(
                    role,
                    Role::TextField | Role::TextArea | Role::SearchBox | Role::ComboBox
                )
            {
                value = Some(NodeValue::text(text));
            }
        }
    }

    // RangeValuePattern -> RANGE_VALUE + Numeric Range NodeValue
    if let Ok(range_pat) = unsafe {
        elem.GetCachedPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
    } {
        caps.insert(Capabilities::RANGE_VALUE);
        if let (Ok(current), Ok(min), Ok(max)) = unsafe {
            (
                range_pat.CachedValue(),
                range_pat.CachedMinimum(),
                range_pat.CachedMaximum(),
            )
        } {
            let step = unsafe { range_pat.CachedSmallChange() }.ok();
            value = Some(NodeValue::Range {
                current,
                min,
                max,
                step,
            });
        }
    }

    // ScrollPattern / ScrollItemPattern -> SCROLLABLE
    if unsafe { elem.GetCachedPattern(UIA_ScrollPatternId) }.is_ok()
        || unsafe { elem.GetCachedPattern(UIA_ScrollItemPatternId) }.is_ok()
    {
        caps.insert(Capabilities::SCROLLABLE);
    }

    // VirtualizedItemPattern -> VIRTUALIZED
    if unsafe { elem.GetCachedPattern(UIA_VirtualizedItemPatternId) }.is_ok() {
        caps.insert(Capabilities::VIRTUALIZED);
    }

    // Role-based interaction hints when custom controls omit explicit InvokePattern
    if matches!(
        role,
        Role::Button | Role::SplitButton | Role::Link | Role::MenuItem | Role::Tab
    ) {
        caps.insert(Capabilities::CLICKABLE);
    }

    ExtractedPatterns {
        capabilities: caps,
        value,
    }
}
