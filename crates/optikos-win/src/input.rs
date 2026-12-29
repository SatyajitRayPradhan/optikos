//! Windows semantic UI Automation action patterns and Win32 hardware input synthesis.
//!
//! Provides Tier 1 semantic actions (`InvokePattern`, `LegacyIAccessible`,
//! `TogglePattern`, `SelectionItemPattern`, `ExpandCollapsePattern`,
//! `RangeValuePattern`, `ScrollItemPattern`, `ScrollPattern`, and `ValuePattern`),
//! adaptive 3-tier text entry with password clipboard hygiene and zeroization, and
//! Win32 clipboard / `SendInput` fallback helpers.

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

/// Win32 clipboard format identifier for null-terminated UTF-16 Unicode text (`13`).
const CF_UNICODETEXT: u32 = 13;

/// Performs a semantic click via `IUIAutomationInvokePattern::Invoke`, falling back to
/// `IUIAutomationLegacyIAccessiblePattern::DoDefaultAction` when `InvokePattern` is
/// unavailable.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference to invoke.
///
/// # Returns
/// - `Ok(())` if either `Invoke()` or `DoDefaultAction()` succeeds.
/// - `Err(OptikosError::Driver)` if neither pattern is supported or the chosen COM
///   call fails.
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

/// Cycles a toggleable control's state via `IUIAutomationTogglePattern::Toggle`.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference for the toggle control.
///
/// # Returns
/// - `Ok(())` once `Toggle()` succeeds.
/// - `Err(OptikosError::Driver)` if `TogglePattern` is unavailable or `Toggle()` fails.
pub fn uia_toggle(elem: &IUIAutomationElement) -> OptikosResult<()> {
    let toggle = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("TogglePattern unavailable: {e}")))?;

    unsafe { toggle.Toggle() }
        .map_err(|e| OptikosError::Driver(format!("TogglePattern::Toggle failed: {e}")))
}

/// Selects an item control via `IUIAutomationSelectionItemPattern::Select`.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference for the selectable item.
///
/// # Returns
/// - `Ok(())` once `Select()` succeeds.
/// - `Err(OptikosError::Driver)` if `SelectionItemPattern` is unavailable or
///   `Select()` fails.
pub fn uia_select(elem: &IUIAutomationElement) -> OptikosResult<()> {
    let sel = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("SelectionItemPattern unavailable: {e}")))?;

    unsafe { sel.Select() }
        .map_err(|e| OptikosError::Driver(format!("SelectionItemPattern::Select failed: {e}")))
}

/// Expands or collapses a container control via `IUIAutomationExpandCollapsePattern`.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference for the expandable control.
/// - `expand`: `true` to call `Expand()`; `false` to call `Collapse()`.
///
/// # Returns
/// - `Ok(())` once the requested state transition succeeds.
/// - `Err(OptikosError::Driver)` if `ExpandCollapsePattern` is unavailable or the COM
///   call fails.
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

/// Sets the numeric value of a slider, spinner, or progress control via
/// `IUIAutomationRangeValuePattern::SetValue`.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference for the range control.
/// - `value`: Target floating-point value to apply.
///
/// # Returns
/// - `Ok(())` once `SetValue()` succeeds.
/// - `Err(OptikosError::Driver)` if `RangeValuePattern` is unavailable or `SetValue()`
///   fails.
pub fn uia_set_range_value(elem: &IUIAutomationElement, value: f64) -> OptikosResult<()> {
    let pat = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationRangeValuePattern>(UIA_RangeValuePatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("RangeValuePattern unavailable: {e}")))?;

    unsafe { pat.SetValue(value) }
        .map_err(|e| OptikosError::Driver(format!("RangeValuePattern::SetValue failed: {e}")))
}

/// Scrolls an element into its parent container's visible viewport via
/// `IUIAutomationScrollItemPattern::ScrollIntoView`.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference to reveal.
///
/// # Returns
/// - `Ok(())` once `ScrollIntoView()` succeeds.
/// - `Err(OptikosError::Driver)` if `ScrollItemPattern` is unavailable or
///   `ScrollIntoView()` fails.
pub fn uia_scroll_into_view(elem: &IUIAutomationElement) -> OptikosResult<()> {
    let pat = unsafe {
        elem.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
    }
        .map_err(|e| OptikosError::Driver(format!("ScrollItemPattern unavailable: {e}")))?;

    unsafe { pat.ScrollIntoView() }
        .map_err(|e| OptikosError::Driver(format!("ScrollItemPattern::ScrollIntoView failed: {e}")))
}

/// Scrolls a container element semantically via `IUIAutomationScrollPattern::Scroll`.
///
/// Maps `ScrollAmount::Page` to `LargeDecrement` / `LargeIncrement` and all other
/// amounts to `SmallDecrement` / `SmallIncrement` along the requested axis.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference for the scrollable container.
/// - `direction`: [`ScrollDirection`] (`Up`, `Down`, `Left`, or `Right`).
/// - `amount`: [`ScrollAmount`] controlling small vs. page scroll steps.
///
/// # Returns
/// - `Ok(true)` if `ScrollPattern` is supported and `Scroll()` succeeds.
/// - `Ok(false)` if the element does not implement `ScrollPattern` (signaling the
///   caller to fall back to mouse-wheel input).
/// - `Err(OptikosError::Driver)` if `Scroll()` fails.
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

/// Performs adaptive 3-tier text entry (`SemanticValue` -> `UnicodeKeystrokes` ->
/// `ClipboardPaste`) while enforcing password clipboard hygiene and zeroization.
///
/// Behavior:
/// 1. Wraps password payloads in [`ZeroizingSecret`] and downgrades
///    `TextEntryMode::ClipboardPaste` to `UnicodeKeystrokes` when
///    [`Capabilities::PASSWORD`] is set so secrets never touch the OS clipboard.
/// 2. For `SemanticValue` or `Auto`, attempts `IUIAutomationValuePattern::SetValue`
///    and verifies readback on non-password fields (so React/Electron inputs that
///    silently ignore `SetValue` fall back cleanly in `Auto` mode).
/// 3. For hardware fallback, focuses `elem` (optionally clicking `fallback_click_pt`),
///    optionally clears existing text with `Ctrl+A` + `Backspace`, and injects via
///    clipboard paste (for `ClipboardPaste` or non-password `Auto` strings longer than
///    `256` chars) or Unicode keystrokes.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reference for the text input.
/// - `capabilities`: Node [`Capabilities`] (checked for `PASSWORD`).
/// - `text`: Text payload to enter.
/// - `clear_first`: Whether to replace existing content rather than appending.
/// - `entry_mode`: Preferred [`TextEntryMode`] strategy.
/// - `key_delay_ms`: Delay between synthesized keystrokes in milliseconds.
/// - `fallback_click_pt`: Optional physical center coordinate clicked before typing if
///   falling back to hardware input.
///
/// # Returns
/// - `Ok(ExecutionStatus::ExecutedSemantic)` when `ValuePattern::SetValue` succeeded.
/// - `Ok(ExecutionStatus::ExecutedHardwareFallback)` when typed or pasted via fallback.
/// - `Err(OptikosError)` if `SemanticValue` fails or hardware input injection errors.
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

/// Injects `payload` by temporarily writing it to the Win32 Unicode clipboard, sending
/// `Ctrl+V`, sleeping `25 ms` for the target app to consume the paste, and restoring
/// the previous clipboard text if one was saved.
///
/// # Inputs
/// - `payload`: UTF-8 string to paste into the currently focused control.
///
/// # Returns
/// - `Ok(())` if writing and sending `Ctrl+V` succeeded.
/// - `Err(OptikosError)` if updating the clipboard or dispatching `Ctrl+V` failed.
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

/// Reads the current `CF_UNICODETEXT` string from the Win32 clipboard, if available.
///
/// Opens the clipboard, locks the `HGLOBAL` handle, scans for the terminating UTF-16
/// null word, converts the slice to an owned `String`, unlocks the memory, and closes
/// the clipboard.
///
/// # Returns
/// - `Some(String)` containing the current Unicode clipboard text.
/// - `None` if opening the clipboard, retrieving `CF_UNICODETEXT`, or locking the
///   global memory handle fails.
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

/// Writes a UTF-8 string to the Win32 clipboard as null-terminated `CF_UNICODETEXT`.
///
/// Encodes `text` as UTF-16 with a trailing null word, opens and empties the
/// clipboard, allocates moveable global memory (`GMEM_MOVEABLE`), copies the UTF-16
/// buffer in, hands ownership to Windows via `SetClipboardData`, and closes the
/// clipboard.
///
/// # Inputs
/// - `text`: UTF-8 string to place on the clipboard.
///
/// # Returns
/// - `Ok(())` once `SetClipboardData` succeeds.
/// - `Err(OptikosError::Driver)` if opening the clipboard, allocating/locking global
///   memory, or setting the clipboard data fails.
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

/// Normalizes virtual-desktop physical pixel coordinates `(x, y)` into Windows
/// `[0, 65535]` absolute `SendInput` space.
///
/// Queries the virtual-screen origin (`SM_XVIRTUALSCREEN`, `SM_YVIRTUALSCREEN`) and
/// dimensions (`SM_CXVIRTUALSCREEN`, `SM_CYVIRTUALSCREEN`, floored at `1`), scales
/// with half-up integer rounding, and clamps both axes to `0..=65_535`.
///
/// # Inputs
/// - `pt`: Physical virtual-desktop coordinate [`Point`].
///
/// # Returns
/// - `(norm_x, norm_y)` tuple ready for `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`.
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

/// Moves the hardware cursor to physical virtual-desktop coordinate `pt` via
/// `SendInput`.
///
/// # Inputs
/// - `pt`: Target physical screen coordinate [`Point`].
///
/// # Returns
/// - `Ok(())` if the move event is dispatched successfully.
/// - `Err(OptikosError::Driver)` if `SendInput` does not dispatch the event.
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

/// Synthesizes a hardware mouse click (`click_count` = 1 or 2) at `pt`, optionally
/// restoring the prior cursor position afterward.
///
/// Moves the cursor to the normalized virtual-desktop position of `pt`, appends
/// `click_count.max(1)` button down/up pairs for `button`, dispatches them in a single
/// `SendInput` batch, and restores the saved cursor position via `SetCursorPos` when
/// `restore_cursor` is `true`.
///
/// # Inputs
/// - `pt`: Target physical screen coordinate [`Point`].
/// - `button`: [`MouseButton`] (`Left`, `Right`, or `Middle`) to click.
/// - `click_count`: Number of clicks to synthesize (floored at `1`).
/// - `restore_cursor`: If `true`, attempts to restore the cursor to its previous
///   position after the click batch is dispatched.
///
/// # Returns
/// - `Ok(())` once all mouse events are dispatched.
/// - `Err(OptikosError::Driver)` if `SendInput` dispatches fewer events than expected.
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

/// Synthesizes a hardware drag-and-drop gesture from `start` to `end` using `button`.
///
/// Dispatches an absolute move and button-down event at `start`, sleeps `20 ms` so the
/// target application registers the drag grab, then dispatches an absolute move and
/// button-up event at `end`.
///
/// # Inputs
/// - `start`: Starting physical screen coordinate [`Point`].
/// - `end`: Ending physical screen coordinate [`Point`].
/// - `button`: [`MouseButton`] held during the drag.
///
/// # Returns
/// - `Ok(())` once both down and up batches succeed.
/// - `Err(OptikosError::Driver)` if either `SendInput` batch fails.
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

/// Synthesizes a hardware mouse-wheel scroll event, optionally moving the cursor to
/// `pt` first.
///
/// Maps `ScrollAmount::Page` to `3 * WHEEL_DELTA`, `Line` to `WHEEL_DELTA`, and
/// `Pixels(px)` to `px.max(1)`. Uses `MOUSEEVENTF_WHEEL` for vertical scrolling and
/// `MOUSEEVENTF_HWHEEL` for horizontal scrolling.
///
/// # Inputs
/// - `pt`: Optional physical screen coordinate [`Point`] to move the cursor to before
///   scrolling.
/// - `direction`: [`ScrollDirection`] (`Up`, `Down`, `Left`, or `Right`).
/// - `amount`: [`ScrollAmount`] specifying scroll magnitude.
///
/// # Returns
/// - `Ok(())` once the wheel event is dispatched.
/// - `Err(OptikosError::Driver)` if moving or scrolling fails.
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

/// Synthesizes arbitrary UTF-16 text by sending `KEYEVENTF_UNICODE` down/up event
/// pairs for each UTF-16 code unit in `text`.
///
/// Clamps `key_delay_ms` to at most `100 ms` and sleeps between code units when
/// non-zero.
///
/// # Inputs
/// - `text`: UTF-8 string encoded to UTF-16 code units and typed sequentially.
/// - `key_delay_ms`: Inter-keystroke delay in milliseconds (clamped to `0..=100`).
///
/// # Returns
/// - `Ok(())` once every code unit has been dispatched.
/// - `Err(OptikosError::Driver)` if any `SendInput` call fails.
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

/// Dispatches a single key press with optional modifiers by delegating to
/// [`send_key_chord`].
///
/// # Inputs
/// - `key`: [`KeyCode`] to press and release.
/// - `modifiers`: [`ModifierMask`] held during the press.
///
/// # Returns
/// - `Ok(())` once the key chord is dispatched.
/// - `Err(OptikosError)` if `key` is unsupported or `SendInput` fails.
pub fn send_key_press(key: KeyCode, modifiers: ModifierMask) -> OptikosResult<()> {
    send_key_chord(key, modifiers)
}

/// Dispatches a full `modifiers down -> key down -> key up -> modifiers up` keyboard
/// chord in a single `SendInput` batch.
///
/// Releases modifier keys in reverse order of press.
///
/// # Inputs
/// - `key`: Primary [`KeyCode`] to tap while modifiers are held.
/// - `modifiers`: [`ModifierMask`] specifying modifier keys to hold.
///
/// # Returns
/// - `Ok(())` once the chord is dispatched.
/// - `Err(OptikosError::InvalidArgument)` if `key` cannot be mapped to a virtual key.
/// - `Err(OptikosError::Driver)` if `SendInput` fails.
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

/// Holds down or releases a single keyboard key (`KeyDown` / `KeyUp`).
///
/// # Inputs
/// - `key`: [`KeyCode`] to press or release.
/// - `key_up`: `false` for key-down; `true` for key-up.
///
/// # Returns
/// - `Ok(())` once the event is dispatched.
/// - `Err(OptikosError::InvalidArgument)` if `key` cannot be mapped to a virtual key.
/// - `Err(OptikosError::Driver)` if `SendInput` fails.
pub fn send_key_edge(key: KeyCode, key_up: bool) -> OptikosResult<()> {
    let (vk, extended) = map_key_code_to_vk(&key)?;
    dispatch_inputs(&[make_vk_input(vk, key_up, extended)])
}

/// Converts a [`ModifierMask`] into the corresponding ordered list of Win32 virtual
/// key codes (`VK_CONTROL`, `VK_MENU`, `VK_SHIFT`, `VK_LWIN`).
///
/// # Inputs
/// - `modifiers`: [`ModifierMask`] bitflags.
///
/// # Returns
/// - `Vec<VIRTUAL_KEY>` containing the active modifier virtual keys.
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

/// Maps a canonical [`KeyCode`] to its Win32 `VIRTUAL_KEY` code and extended-key flag.
///
/// Handles navigation/editing keys, `F1`–`F12`, ASCII alphanumeric characters
/// (uppercased), and named `"insert"`. Returns [`OptikosError::InvalidArgument`] for
/// unsupported characters or variants.
///
/// # Inputs
/// - `key`: [`KeyCode`] reference to translate.
///
/// # Returns
/// - `Ok((vk, is_extended))` where `is_extended` indicates whether
///   `KEYEVENTF_EXTENDEDKEY` should be set.
/// - `Err(OptikosError::InvalidArgument)` if `key` has no virtual-key mapping.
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

/// Constructs a Win32 `INPUT` struct wrapping a `MOUSEINPUT` payload with `time = 0`
/// and `dwExtraInfo = 0`.
///
/// # Inputs
/// - `dx`: Absolute normalized X coordinate or relative delta.
/// - `dy`: Absolute normalized Y coordinate or relative delta.
/// - `mouse_data`: Wheel delta or X-button identifier depending on `flags`.
/// - `flags`: `MOUSE_EVENT_FLAGS` describing the mouse action.
///
/// # Returns
/// - Populated `INPUT` struct ready for `SendInput`.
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

/// Constructs a Win32 `INPUT` struct wrapping a virtual-key `KEYBDINPUT` payload.
///
/// Sets `KEYEVENTF_KEYUP` when `key_up` is `true` and `KEYEVENTF_EXTENDEDKEY` when
/// `extended` is `true`.
///
/// # Inputs
/// - `vk`: Win32 `VIRTUAL_KEY` code.
/// - `key_up`: `true` to emit a key-release event; `false` for key-press.
/// - `extended`: `true` for extended navigation/editing keys.
///
/// # Returns
/// - Populated `INPUT` struct ready for `SendInput`.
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

/// Constructs a Win32 `INPUT` struct wrapping a `KEYEVENTF_UNICODE` scan-code event
/// for a single UTF-16 code unit.
///
/// # Inputs
/// - `scan_unit`: UTF-16 code unit placed in `wScan`.
/// - `key_up`: `true` to emit a key-release event; `false` for key-press.
///
/// # Returns
/// - Populated `INPUT` struct ready for `SendInput`.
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

/// Dispatches a slice of Win32 `INPUT` events via `SendInput` and verifies that all
/// events were accepted by the OS.
///
/// Returns `Ok(())` immediately for an empty slice.
///
/// # Inputs
/// - `inputs`: Slice of `INPUT` structs to inject atomically.
///
/// # Returns
/// - `Ok(())` if `SendInput` dispatched every event in `inputs`.
/// - `Err(OptikosError::Driver)` if fewer events were dispatched (typically due to UIPI
///   blocking injection into a higher-integrity window).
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