use std::mem::size_of;
use std::thread;
use std::time::Duration;

use optikos_core::action::{
    ExecutionStatus, KeyCode, ModifierMask, MouseButton, ScrollAmount, ScrollDirection,
    TextEntryMode,
};
use optikos_core::capabilities::Capabilities;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::Point;
use optikos_core::security::ZeroizingSecret;
use windows::core::BSTR;
use windows::Win32::Foundation::{HANDLE, HGLOBAL, HWND, POINT};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Accessibility::{
    IUIAutomationElement, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
    IUIAutomationLegacyIAccessiblePattern, IUIAutomationRangeValuePattern,
    IUIAutomationScrollItemPattern, IUIAutomationScrollPattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
    ScrollAmount_LargeDecrement, ScrollAmount_LargeIncrement, ScrollAmount_NoAmount,
    ScrollAmount_SmallDecrement, ScrollAmount_SmallIncrement, UIA_ExpandCollapsePatternId,
    UIA_InvokePatternId, UIA_LegacyIAccessiblePatternId, UIA_RangeValuePatternId,
    UIA_ScrollItemPatternId, UIA_ScrollPatternId, UIA_SelectionItemPatternId,
    UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE,
    MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2, VK_F3, VK_F4,
    VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LEFT, VK_LWIN, VK_MENU, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetSystemMetrics, SetCursorPos, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, WHEEL_DELTA,
};

/// `CF_UNICODETEXT` clipboard format constant (`13`).
const CF_UNICODETEXT: u32 = 13;

/// Tier 1 semantic click via `InvokePattern` with `LegacyIAccessible::DoDefaultAction` fallback.
pub fn uia_invoke(elem: &IUIAutomationElement) -> OptikosResult<()> {
    if let Ok(invoke) =
        unsafe { elem.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
    {
        unsafe { invoke.Invoke() }
            .map_err(|e| OptikosError::Driver(format!("InvokePattern::Invoke failed: {e}")))?;
        return Ok(());
    }

    if let Ok(legacy) = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId,
        )
    } {
        unsafe { legacy.DoDefaultAction() }.map_err(|e| {
            OptikosError::Driver(format!("LegacyIAccessible::DoDefaultAction failed: {e}"))
        })?;
        return Ok(());
    }

    Err(OptikosError::Driver(
        "element supports neither InvokePattern nor LegacyIAccessible".into(),
    ))
}

/// Tier 1 semantic toggle via `TogglePattern::Toggle`.
pub fn uia_toggle(elem: &IUIAutomationElement) -> OptikosResult<()> {
    let toggle = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("TogglePattern unavailable: {e}")))?;

    unsafe { toggle.Toggle() }
        .map_err(|e| OptikosError::Driver(format!("TogglePattern::Toggle failed: {e}")))
}

/// Tier 1 semantic selection via `SelectionItemPattern::Select`.
pub fn uia_select(elem: &IUIAutomationElement) -> OptikosResult<()> {
    let sel = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("SelectionItemPattern unavailable: {e}")))?;

    unsafe { sel.Select() }
        .map_err(|e| OptikosError::Driver(format!("SelectionItemPattern::Select failed: {e}")))
}

/// Tier 1 semantic expand or collapse via `ExpandCollapsePattern`.
pub fn uia_set_expanded(elem: &IUIAutomationElement, expand: bool) -> OptikosResult<()> {
    let pat = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("ExpandCollapsePattern unavailable: {e}")))?;

    if expand {
        unsafe { pat.Expand() }
            .map_err(|e| OptikosError::Driver(format!("ExpandCollapsePattern::Expand failed: {e}")))
    } else {
        unsafe { pat.Collapse() }.map_err(|e| {
            OptikosError::Driver(format!("ExpandCollapsePattern::Collapse failed: {e}"))
        })
    }
}

/// Tier 1 semantic numeric range update via `RangeValuePattern::SetValue`.
pub fn uia_set_range_value(elem: &IUIAutomationElement, value: f64) -> OptikosResult<()> {
    let pat = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("RangeValuePattern unavailable: {e}")))?;

    unsafe { pat.SetValue(value) }
        .map_err(|e| OptikosError::Driver(format!("RangeValuePattern::SetValue failed: {e}")))
}

/// Tier 1 `ScrollItemPattern::ScrollIntoView`.
pub fn uia_scroll_into_view(elem: &IUIAutomationElement) -> OptikosResult<()> {
    let pat = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("ScrollItemPattern unavailable: {e}")))?;

    unsafe { pat.ScrollIntoView() }
        .map_err(|e| OptikosError::Driver(format!("ScrollItemPattern::ScrollIntoView failed: {e}")))
}

/// Tier 1 container scroll via `ScrollPattern::Scroll`.
pub fn uia_scroll_container(
    elem: &IUIAutomationElement,
    direction: ScrollDirection,
    amount: ScrollAmount,
) -> OptikosResult<bool> {
    let Ok(pat) =
        (unsafe { elem.GetCurrentPatternAs::<IUIAutomationScrollPattern>(UIA_ScrollPatternId) })
    else {
        return Ok(false);
    };

    let (h_amt, v_amt) = match (direction, amount) {
        (ScrollDirection::Up, ScrollAmount::Page) => {
            (ScrollAmount_NoAmount, ScrollAmount_LargeDecrement)
        }
        (ScrollDirection::Up, _) => (ScrollAmount_NoAmount, ScrollAmount_SmallDecrement),
        (ScrollDirection::Down, ScrollAmount::Page) => {
            (ScrollAmount_NoAmount, ScrollAmount_LargeIncrement)
        }
        (ScrollDirection::Down, _) => (ScrollAmount_NoAmount, ScrollAmount_SmallIncrement),
        (ScrollDirection::Left, ScrollAmount::Page) => {
            (ScrollAmount_LargeDecrement, ScrollAmount_NoAmount)
        }
        (ScrollDirection::Left, _) => (ScrollAmount_SmallDecrement, ScrollAmount_NoAmount),
        (ScrollDirection::Right, ScrollAmount::Page) => {
            (ScrollAmount_LargeIncrement, ScrollAmount_NoAmount)
        }
        (ScrollDirection::Right, _) => (ScrollAmount_SmallIncrement, ScrollAmount_NoAmount),
    };

    unsafe { pat.Scroll(h_amt, v_amt) }
        .map_err(|e| OptikosError::Driver(format!("ScrollPattern::Scroll failed: {e}")))?;
    Ok(true)
}

/// 3-tier adaptive text entry (`SemanticValue` -> `UnicodeKeystrokes` -> `ClipboardPaste`),
/// enforcing password clipboard hygiene and zeroization (SPEC §6.3, §8.4.A).
pub fn enter_text(
    elem: &IUIAutomationElement,
    capabilities: Capabilities,
    text: &str,
    clear_first: bool,
    entry_mode: TextEntryMode,
    key_delay_ms: u64,
    fallback_click_pt: Option<Point>,
) -> OptikosResult<ExecutionStatus> {
    let is_password = capabilities.contains(Capabilities::PASSWORD);
    let secret_guard = is_password.then(|| ZeroizingSecret::new(text.to_owned()));
    let payload: &str = secret_guard.as_ref().map_or(text, ZeroizingSecret::as_str);

    // Password fields must never touch the shared OS clipboard (SPEC §6.3.B).
    let effective_mode = match entry_mode {
        TextEntryMode::ClipboardPaste if is_password => TextEntryMode::UnicodeKeystrokes,
        other => other,
    };

    if matches!(
        effective_mode,
        TextEntryMode::SemanticValue | TextEntryMode::Auto
    ) {
        if let Ok(val_pat) =
            unsafe { elem.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
        {
            let next_text = if clear_first {
                payload.to_owned()
            } else {
                let existing = unsafe { val_pat.CurrentValue() }
                    .ok()
                    .and_then(|b| String::try_from(&b).ok())
                    .unwrap_or_default();
                format!("{existing}{payload}")
            };

            let bstr = BSTR::from(next_text.as_str());
            if unsafe { val_pat.SetValue(&bstr) }.is_ok() {
                // Verify readback so React/Electron inputs that ignore ValuePattern fall back cleanly.
                let accepted = is_password
                    || unsafe { val_pat.CurrentValue() }
                    .ok()
                    .and_then(|b| String::try_from(&b).ok())
                    .is_some_and(|actual| actual == next_text);

                if accepted || effective_mode == TextEntryMode::SemanticValue {
                    return Ok(ExecutionStatus::ExecutedSemantic);
                }
            } else if effective_mode == TextEntryMode::SemanticValue {
                return Err(OptikosError::Driver(
                    "ValuePattern::SetValue failed in SemanticValue mode".into(),
                ));
            }
        } else if effective_mode == TextEntryMode::SemanticValue {
            return Err(OptikosError::Driver(
                "ValuePattern not supported on target element".into(),
            ));
        }
    }

    // Focus element (and optionally click center if SetFocus alone doesn't activate web input)
    let _ = unsafe { elem.SetFocus() };
    if let Some(pt) = fallback_click_pt {
        send_mouse_click(pt, MouseButton::Left, 1, false)?;
    }

    if clear_first {
        send_key_chord(KeyCode::Char('a'), ModifierMask::CTRL)?;
        send_key_press(KeyCode::Backspace, ModifierMask::empty())?;
    }

    let use_clipboard = match effective_mode {
        TextEntryMode::ClipboardPaste => true,
        TextEntryMode::Auto => !is_password && payload.chars().count() > 256,
        _ => false,
    };

    if use_clipboard {
        inject_via_clipboard(payload)?;
    } else {
        send_unicode_string(payload, key_delay_ms)?;
    }

    Ok(ExecutionStatus::ExecutedHardwareFallback)
}

fn inject_via_clipboard(payload: &str) -> OptikosResult<()> {
    let previous = read_clipboard_unicode();
    write_clipboard_unicode(payload)?;
    let paste_res = send_key_chord(KeyCode::Char('v'), ModifierMask::CTRL);
    thread::sleep(Duration::from_millis(25));
    if let Some(prev) = previous {
        let _ = write_clipboard_unicode(&prev);
    }
    paste_res
}

fn read_clipboard_unicode() -> Option<String> {
    unsafe {
        if OpenClipboard(Some(HWND::default())).is_err() {
            return None;
        }
        let result = GetClipboardData(CF_UNICODETEXT).ok().and_then(|handle| {
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal).cast::<u16>();
            if ptr.is_null() {
                None
            } else {
                let mut len = 0usize;
                while *ptr.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                let s = String::from_utf16_lossy(slice);
                let _ = GlobalUnlock(hglobal);
                Some(s)
            }
        });
        let _ = CloseClipboard();
        result
    }
}

fn write_clipboard_unicode(text: &str) -> OptikosResult<()> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * size_of::<u16>();

    unsafe {
        OpenClipboard(Some(HWND::default()))
            .map_err(|e| OptikosError::Driver(format!("OpenClipboard failed: {e}")))?;
        let _ = EmptyClipboard();

        let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return Err(OptikosError::Driver("GlobalAlloc failed for clipboard".into()));
        };

        let dst = GlobalLock(hglobal).cast::<u16>();
        if dst.is_null() {
            let _ = CloseClipboard();
            return Err(OptikosError::Driver("GlobalLock failed for clipboard".into()));
        }

        std::ptr::copy_nonoverlapping(utf16.as_ptr(), dst, utf16.len());
        let _ = GlobalUnlock(hglobal);

        let set_res = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(hglobal.0)));
        let _ = CloseClipboard();
        set_res.map_err(|e| OptikosError::Driver(format!("SetClipboardData failed: {e}")))?;
    }

    Ok(())
}

/// Normalizes virtual-desktop physical pixel coordinates `(x, y)` into Windows `[0, 65535]`
/// absolute `SendInput` space (SPEC §10.1.B).
#[must_use]
pub fn to_normalized_virtual_desktop(pt: Point) -> (i32, i32) {
    let vx = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
    let vy = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);

    let norm_x = (((i64::from(pt.x - vx) * 65_535) + (i64::from(vw) / 2)) / i64::from(vw))
        .clamp(0, 65_535) as i32;
    let norm_y = (((i64::from(pt.y - vy) * 65_535) + (i64::from(vh) / 2)) / i64::from(vh))
        .clamp(0, 65_535) as i32;
    (norm_x, norm_y)
}

/// Moves the hardware cursor to physical screen point `pt`.
pub fn send_mouse_move(pt: Point) -> OptikosResult<()> {
    let (nx, ny) = to_normalized_virtual_desktop(pt);
    let input = make_mouse_input(
        nx,
        ny,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    );
    dispatch_inputs(&[input])
}

/// Synthesizes a hardware mouse click (`click_count` = 1 or 2) at `pt`, optionally restoring
/// the prior cursor position afterward (SPEC §6.2.B).
pub fn send_mouse_click(
    pt: Point,
    button: MouseButton,
    click_count: u8,
    restore_cursor: bool,
) -> OptikosResult<()> {
    let mut prev_pos = POINT::default();
    let saved = restore_cursor && unsafe { GetCursorPos(&mut prev_pos) }.is_ok();

    let (nx, ny) = to_normalized_virtual_desktop(pt);
    let (down_flag, up_flag) = match button {
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
    };

    let mut inputs = Vec::with_capacity(1 + usize::from(click_count) * 2);
    inputs.push(make_mouse_input(
        nx,
        ny,
        0,
        MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
    ));

    for _ in 0..click_count.max(1) {
        inputs.push(make_mouse_input(nx, ny, 0, down_flag));
        inputs.push(make_mouse_input(nx, ny, 0, up_flag));
    }

    dispatch_inputs(&inputs)?;

    if saved {
        let _ = unsafe { SetCursorPos(prev_pos.x, prev_pos.y) };
    }

    Ok(())
}

/// Synthesizes a drag-and-drop gesture from `start` to `end`.
pub fn send_mouse_drag(start: Point, end: Point, button: MouseButton) -> OptikosResult<()> {
    let (sx, sy) = to_normalized_virtual_desktop(start);
    let (ex, ey) = to_normalized_virtual_desktop(end);
    let (down_flag, up_flag) = match button {
        MouseButton::Right => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP),
        MouseButton::Middle => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP),
        MouseButton::Left => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP),
    };

    let move_abs = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
    dispatch_inputs(&[
        make_mouse_input(sx, sy, 0, move_abs),
        make_mouse_input(sx, sy, 0, down_flag),
    ])?;
    thread::sleep(Duration::from_millis(20));
    dispatch_inputs(&[
        make_mouse_input(ex, ey, 0, move_abs),
        make_mouse_input(ex, ey, 0, up_flag),
    ])
}

/// Synthesizes a hardware mouse wheel scroll at `pt`.
pub fn send_mouse_wheel(
    pt: Option<Point>,
    direction: ScrollDirection,
    amount: ScrollAmount,
) -> OptikosResult<()> {
    if let Some(target_pt) = pt {
        send_mouse_move(target_pt)?;
    }

    let ticks = match amount {
        ScrollAmount::Page => 3 * WHEEL_DELTA as i32,
        ScrollAmount::Line => WHEEL_DELTA as i32,
        ScrollAmount::Pixels(px) => px.max(1),
    };

    let (flag, delta) = match direction {
        ScrollDirection::Up => (MOUSEEVENTF_WHEEL, ticks as u32),
        ScrollDirection::Down => (MOUSEEVENTF_WHEEL, (-ticks) as u32),
        ScrollDirection::Right => (MOUSEEVENTF_HWHEEL, ticks as u32),
        ScrollDirection::Left => (MOUSEEVENTF_HWHEEL, (-ticks) as u32),
    };

    dispatch_inputs(&[make_mouse_input(0, 0, delta, flag)])
}

/// Synthesizes arbitrary UTF-16 text via `KEYEVENTF_UNICODE` events.
pub fn send_unicode_string(text: &str, key_delay_ms: u64) -> OptikosResult<()> {
    let delay = key_delay_ms.min(100);
    for unit in text.encode_utf16() {
        let down = make_unicode_key_input(unit, false);
        let up = make_unicode_key_input(unit, true);
        dispatch_inputs(&[down, up])?;
        if delay > 0 {
            thread::sleep(Duration::from_millis(delay));
        }
    }
    Ok(())
}

/// Dispatches a single key press with optional modifiers.
pub fn send_key_press(key: KeyCode, modifiers: ModifierMask) -> OptikosResult<()> {
    send_key_chord(key, modifiers)
}

/// Dispatches a full `modifiers down -> key down -> key up -> modifiers up` chord.
pub fn send_key_chord(key: KeyCode, modifiers: ModifierMask) -> OptikosResult<()> {
    let mod_vks = modifier_virtual_keys(modifiers);
    let (vk, extended) = map_key_code_to_vk(&key)?;

    let mut inputs = Vec::with_capacity(mod_vks.len() * 2 + 2);
    for &m in &mod_vks {
        inputs.push(make_vk_input(m, false, false));
    }
    inputs.push(make_vk_input(vk, false, extended));
    inputs.push(make_vk_input(vk, true, extended));
    for &m in mod_vks.iter().rev() {
        inputs.push(make_vk_input(m, true, false));
    }

    dispatch_inputs(&inputs)
}

/// Holds or releases a single key (`KeyDown` / `KeyUp`).
pub fn send_key_edge(key: KeyCode, key_up: bool) -> OptikosResult<()> {
    let (vk, extended) = map_key_code_to_vk(&key)?;
    dispatch_inputs(&[make_vk_input(vk, key_up, extended)])
}

fn modifier_virtual_keys(modifiers: ModifierMask) -> Vec<VIRTUAL_KEY> {
    let mut vks = Vec::with_capacity(4);
    if modifiers.contains(ModifierMask::CTRL) {
        vks.push(VK_CONTROL);
    }
    if modifiers.contains(ModifierMask::ALT) {
        vks.push(VK_MENU);
    }
    if modifiers.contains(ModifierMask::SHIFT) {
        vks.push(VK_SHIFT);
    }
    if modifiers.contains(ModifierMask::META) {
        vks.push(VK_LWIN);
    }
    vks
}

fn map_key_code_to_vk(key: &KeyCode) -> OptikosResult<(VIRTUAL_KEY, bool)> {
    let pair = match key {
        KeyCode::Enter => (VK_RETURN, false),
        KeyCode::Tab => (VK_TAB, false),
        KeyCode::Escape => (VK_ESCAPE, false),
        KeyCode::Backspace => (VK_BACK, false),
        KeyCode::Delete => (VK_DELETE, true),
        KeyCode::Space => (VK_SPACE, false),
        KeyCode::Home => (VK_HOME, true),
        KeyCode::End => (VK_END, true),
        KeyCode::PageUp => (VK_PRIOR, true),
        KeyCode::PageDown => (VK_NEXT, true),
        KeyCode::ArrowUp => (VK_UP, true),
        KeyCode::ArrowDown => (VK_DOWN, true),
        KeyCode::ArrowLeft => (VK_LEFT, true),
        KeyCode::ArrowRight => (VK_RIGHT, true),
        KeyCode::F(1) => (VK_F1, false),
        KeyCode::F(2) => (VK_F2, false),
        KeyCode::F(3) => (VK_F3, false),
        KeyCode::F(4) => (VK_F4, false),
        KeyCode::F(5) => (VK_F5, false),
        KeyCode::F(6) => (VK_F6, false),
        KeyCode::F(7) => (VK_F7, false),
        KeyCode::F(8) => (VK_F8, false),
        KeyCode::F(9) => (VK_F9, false),
        KeyCode::F(10) => (VK_F10, false),
        KeyCode::F(11) => (VK_F11, false),
        KeyCode::F(12) => (VK_F12, false),
        KeyCode::Char(c) => {
            let upper = c.to_ascii_uppercase();
            if upper.is_ascii_alphanumeric() {
                (VIRTUAL_KEY(upper as u16), false)
            } else {
                return Err(OptikosError::InvalidArgument(format!(
                    "unsupported virtual key character '{c}'"
                )));
            }
        }
        KeyCode::Named(name) if name.eq_ignore_ascii_case("insert") => (VK_INSERT, true),
        _ => {
            return Err(OptikosError::InvalidArgument(format!(
                "unsupported KeyCode variant: {key:?}"
            )));
        }
    };
    Ok(pair)
}

fn make_mouse_input(
    dx: i32,
    dy: i32,
    mouse_data: u32,
    flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn make_vk_input(vk: VIRTUAL_KEY, key_up: bool, extended: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn make_unicode_key_input(scan_unit: u16, key_up: bool) -> INPUT {
    let mut flags = KEYEVENTF_UNICODE;
    if key_up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: scan_unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn dispatch_inputs(inputs: &[INPUT]) -> OptikosResult<()> {
    if inputs.is_empty() {
        return Ok(());
    }
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if usize::try_from(sent).unwrap_or(0) != inputs.len() {
        return Err(OptikosError::Driver(format!(
            "SendInput dispatched {sent} of {} events (likely blocked by UIPI)",
            inputs.len()
        )));
    }
    Ok(())
}