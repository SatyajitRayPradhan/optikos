//! Tier 2 hardware input synthesis for Linux (`X11` `XTEST` via `x11rb`, EWMH window
//! management, and Wayland session gating).
//!
//! Provides cross-platform entry points for pointer movement, clicks, drag-and-drop,
//! scrolling, keyboard chords, and standalone key transitions. All operations require an
//! active X11 session on Linux and return explicit errors on Wayland, headless, or
//! non-Linux hosts.

use optikos_core::action::{KeyCode, ModifierMask, MouseButton, ScrollAmount, ScrollDirection};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::Point;

use crate::display::SessionKind;

/// Checks whether hardware pointer and keyboard synthesis is available in `session`.
///
/// On Linux X11 sessions, probes the X11 `XTEST` extension via `x11_xtest_probe()`.
/// Returns `false` on Wayland, headless, or non-Linux hosts.
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
///
/// # Returns
/// - `true` if `XTEST` input synthesis is available; `false` otherwise.
#[must_use]
pub fn is_hardware_input_available(session: SessionKind) -> bool {
    #[cfg(target_os = "linux")]
    {
        if session == SessionKind::X11 {
            return x11_xtest_probe();
        }
    }
    let _ = session;
    false
}

/// Queries the current physical pointer coordinates `(x, y)` on X11, if available.
///
/// On Linux X11 sessions, delegates to `x11_query_pointer()`. Returns `None` on Wayland,
/// headless, or non-Linux hosts.
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
///
/// # Returns
/// - `Some(Point)` with current root-window coordinates, or `None` if unavailable.
#[must_use]
pub fn current_cursor_position(session: SessionKind) -> Option<Point> {
    #[cfg(target_os = "linux")]
    {
        if session == SessionKind::X11 {
            return x11_query_pointer();
        }
    }
    let _ = session;
    None
}

/// Moves the physical mouse cursor to virtual-desktop coordinates `point` via X11.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `point`: Destination virtual-desktop [`Point`].
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or X11 motion
///   synthesis fails.
pub fn mouse_move(session: SessionKind, point: Point) -> OptikosResult<()> {
    ensure_x11_session(session, "MouseMove")?;
    #[cfg(target_os = "linux")]
    {
        return x11_motion_notify(point);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = point;
        Err(unsupported_non_linux("MouseMove"))
    }
}

/// Dispatches one or more physical mouse button clicks at `point` via X11 `XTEST`,
/// optionally restoring the prior cursor position afterward.
///
/// When `restore_cursor` is `true`, captures the current root pointer position before
/// moving to `point`. Synthesizes `click_count.max(1)` press/release pairs with `15 ms`
/// pacing delays and flushes after each event.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `point`: Target virtual-desktop [`Point`].
/// - `button`: [`MouseButton`] to click.
/// - `click_count`: Number of consecutive clicks (floored at `1`).
/// - `restore_cursor`: When `true`, restores the cursor to its prior position after
///   clicking.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or an X11/`XTEST`
///   call fails.
pub fn mouse_click_at(
    session: SessionKind,
    point: Point,
    button: MouseButton,
    click_count: u8,
    restore_cursor: bool,
) -> OptikosResult<()> {
    ensure_x11_session(session, "MouseClickAt")?;
    #[cfg(target_os = "linux")]
    {
        use x11rb::connection::Connection;
        use x11rb::protocol::xproto::ConnectionExt as XprotoExt;
        use x11rb::protocol::xtest::ConnectionExt as XtestExt;

        let (conn, screen_num) = x11rb::connect(None)
            .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
        let root = conn
            .setup()
            .roots
            .get(screen_num)
            .ok_or_else(|| OptikosError::Driver("missing X11 root screen".into()))?
            .root;

        let prior = if restore_cursor {
            conn.query_pointer(root)
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| Point::new(i32::from(r.root_x), i32::from(r.root_y)))
        } else {
            None
        };

        x11_motion_notify_on(&conn, root, point)?;
        std::thread::sleep(std::time::Duration::from_millis(15));

        let btn_code = x11_button_code(button);
        let count = click_count.max(1);
        for _ in 0..count {
            conn.xtest_fake_input(4, btn_code, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| OptikosError::Driver(format!("XTEST button press failed: {e}")))?;
            conn.flush()
                .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
            std::thread::sleep(std::time::Duration::from_millis(15));
            conn.xtest_fake_input(5, btn_code, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| OptikosError::Driver(format!("XTEST button release failed: {e}")))?;
            conn.flush()
                .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        if let Some(prev_pt) = prior {
            let _ = x11_motion_notify_on(&conn, root, prev_pt);
        }
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (point, button, click_count, restore_cursor);
        Err(unsupported_non_linux("MouseClickAt"))
    }
}

/// Synthesizes a physical left-button drag from `source` to `destination` via X11
/// `XTEST`.
///
/// Moves the pointer to `source`, presses button `1`, moves to `destination`, and
/// releases button `1`, flushing and pausing `15 ms` between steps.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `source`: Starting [`Point`] where the left button is pressed.
/// - `destination`: Ending [`Point`] where the left button is released.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or an X11/`XTEST`
///   call fails.
pub fn drag_and_drop(
    session: SessionKind,
    source: Point,
    destination: Point,
) -> OptikosResult<()> {
    ensure_x11_session(session, "DragAndDrop")?;
    #[cfg(target_os = "linux")]
    {
        use x11rb::connection::Connection;
        use x11rb::protocol::xtest::ConnectionExt as XtestExt;

        let (conn, screen_num) = x11rb::connect(None)
            .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
        let root = conn
            .setup()
            .roots
            .get(screen_num)
            .ok_or_else(|| OptikosError::Driver("missing X11 root screen".into()))?
            .root;

        x11_motion_notify_on(&conn, root, source)?;
        std::thread::sleep(std::time::Duration::from_millis(15));
        conn.xtest_fake_input(4, 1, 0, x11rb::NONE, 0, 0, 0)
            .map_err(|e| OptikosError::Driver(format!("XTEST button press failed: {e}")))?;
        conn.flush()
            .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
        std::thread::sleep(std::time::Duration::from_millis(15));
        x11_motion_notify_on(&conn, root, destination)?;
        std::thread::sleep(std::time::Duration::from_millis(15));
        conn.xtest_fake_input(5, 1, 0, x11rb::NONE, 0, 0, 0)
            .map_err(|e| OptikosError::Driver(format!("XTEST button release failed: {e}")))?;
        conn.flush()
            .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (source, destination);
        Err(unsupported_non_linux("DragAndDrop"))
    }
}

/// Synthesizes mouse wheel scroll events in `direction` via X11 `XTEST` button events
/// (`4 = Up`, `5 = Down`, `6 = Left`, `7 = Right`).
///
/// Optionally moves the cursor to `target_point` first. Converts `amount` into scroll
/// notches: `Page` → `5`, `Line` → `1`, `Pixels(px)` → `(px.unsigned_abs() / 40).max(1)`.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `target_point`: Optional [`Point`] to move the cursor to before scrolling.
/// - `direction`: [`ScrollDirection`] (`Up`, `Down`, `Left`, `Right`).
/// - `amount`: [`ScrollAmount`] determining how many wheel notches to emit.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or an X11/`XTEST`
///   call fails.
pub fn scroll_wheel(
    session: SessionKind,
    target_point: Option<Point>,
    direction: ScrollDirection,
    amount: ScrollAmount,
) -> OptikosResult<()> {
    ensure_x11_session(session, "Scroll")?;
    #[cfg(target_os = "linux")]
    {
        use x11rb::connection::Connection;
        use x11rb::protocol::xtest::ConnectionExt as XtestExt;

        let (conn, screen_num) = x11rb::connect(None)
            .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
        let root = conn
            .setup()
            .roots
            .get(screen_num)
            .ok_or_else(|| OptikosError::Driver("missing X11 root screen".into()))?
            .root;

        if let Some(pt) = target_point {
            x11_motion_notify_on(&conn, root, pt)?;
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        let btn_code = match direction {
            ScrollDirection::Up => 4,
            ScrollDirection::Down => 5,
            ScrollDirection::Left => 6,
            ScrollDirection::Right => 7,
        };
        let notches: u32 = match amount {
            ScrollAmount::Page => 5,
            ScrollAmount::Line => 1,
            ScrollAmount::Pixels(px) => (px.unsigned_abs() / 40).max(1),
        };
        for _ in 0..notches {
            conn.xtest_fake_input(4, btn_code, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| OptikosError::Driver(format!("XTEST button press failed: {e}")))?;
            conn.flush()
                .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
            std::thread::sleep(std::time::Duration::from_millis(15));
            conn.xtest_fake_input(5, btn_code, 0, x11rb::NONE, 0, 0, 0)
                .map_err(|e| OptikosError::Driver(format!("XTEST button release failed: {e}")))?;
            conn.flush()
                .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (target_point, direction, amount);
        Err(unsupported_non_linux("Scroll"))
    }
}

/// Synthesizes a single key press and release with optional modifier keys via X11.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `modifiers`: [`ModifierMask`] held during the key press.
/// - `key`: [`KeyCode`] to press and release.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or key
///   synthesis fails.
pub fn key_combo(
    session: SessionKind,
    modifiers: ModifierMask,
    key: &KeyCode,
) -> OptikosResult<()> {
    ensure_x11_session(session, "KeyCombo")?;
    #[cfg(target_os = "linux")]
    {
        return x11_send_key_combo(modifiers, key);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (modifiers, key);
        Err(unsupported_non_linux("KeyCombo"))
    }
}

/// Synthesizes a standalone key-down or key-up transition via X11.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `key`: [`KeyCode`] to press or release.
/// - `pressed`: `true` for key-down; `false` for key-up.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or key
///   synthesis fails.
pub fn key_transition(session: SessionKind, key: &KeyCode, pressed: bool) -> OptikosResult<()> {
    ensure_x11_session(session, "KeyTransition")?;
    #[cfg(target_os = "linux")]
    {
        return x11_send_single_key(key, pressed);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (key, pressed);
        Err(unsupported_non_linux("KeyTransition"))
    }
}

/// Types UTF-8 text via synthetic X11 keystrokes with optional `key_delay_ms` pacing.
///
/// When `clear_first` is `true`, sends `Ctrl+A` followed by `Backspace` before typing.
/// Maps `'\n'` to `KeyCode::Enter`, `'\t'` to `KeyCode::Tab`, and adds
/// [`ModifierMask::SHIFT`] for ASCII uppercase letters and shifted ASCII symbols.
/// Clamps `key_delay_ms` to `5..=100` ms between characters.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `text`: UTF-8 string to type.
/// - `clear_first`: When `true`, selects all and deletes existing text first.
/// - `key_delay_ms`: Delay between keystrokes in milliseconds (clamped to `5..=100`).
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, or X11 key
///   synthesis fails.
pub fn type_unicode_text(
    session: SessionKind,
    text: &str,
    clear_first: bool,
    key_delay_ms: u64,
) -> OptikosResult<()> {
    ensure_x11_session(session, "UnicodeKeystrokes")?;
    #[cfg(target_os = "linux")]
    {
        let (conn, _) = x11rb::connect(None)
            .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;

        if clear_first {
            x11_send_key_combo_on(&conn, ModifierMask::CTRL, &KeyCode::Char('a'))?;
            x11_send_key_combo_on(&conn, ModifierMask::empty(), &KeyCode::Backspace)?;
        }
        let delay = std::time::Duration::from_millis(key_delay_ms.clamp(5, 100));
        for ch in text.chars() {
            if ch == '\n' {
                x11_send_key_combo_on(&conn, ModifierMask::empty(), &KeyCode::Enter)?;
            } else if ch == '\t' {
                x11_send_key_combo_on(&conn, ModifierMask::empty(), &KeyCode::Tab)?;
            } else {
                let needs_shift = ch.is_ascii_uppercase() || is_shifted_ascii_symbol(ch);
                let mods = if needs_shift {
                    ModifierMask::SHIFT
                } else {
                    ModifierMask::empty()
                };
                x11_send_key_combo_on(&conn, mods, &KeyCode::Char(ch))?;
            }
            std::thread::sleep(delay);
        }
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (text, clear_first, key_delay_ms);
        Err(unsupported_non_linux("UnicodeKeystrokes"))
    }
}

/// Pastes `text` via the system clipboard using a save, write, `Ctrl+V`, and restore
/// sequence.
///
/// Callers must block this operation on `Capabilities::PASSWORD` fields. Sleeps `60 ms`
/// after sending `Ctrl+V` before restoring the previous clipboard contents (if any).
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `text`: Text payload to write to the clipboard and paste.
/// - `clear_first`: When `true`, sends `Ctrl+A` and `Backspace` before pasting.
///
/// # Returns
/// - `Ok(())` if clipboard write and paste keystrokes succeed.
/// - `Err(OptikosError)` if `session` is not X11, the host is not Linux, clipboard write
///   fails, or X11 key synthesis fails.
pub fn clipboard_paste_text(
    session: SessionKind,
    text: &str,
    clear_first: bool,
) -> OptikosResult<()> {
    ensure_x11_session(session, "ClipboardPaste")?;
    #[cfg(target_os = "linux")]
    {
        let saved = read_clipboard_linux(session);
        write_clipboard_linux(session, text)?;

        let (conn, _) = x11rb::connect(None)
            .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;

        if clear_first {
            let _ = x11_send_key_combo_on(&conn, ModifierMask::CTRL, &KeyCode::Char('a'));
            std::thread::sleep(std::time::Duration::from_millis(15));
            let _ = x11_send_key_combo_on(&conn, ModifierMask::empty(), &KeyCode::Backspace);
            std::thread::sleep(std::time::Duration::from_millis(15));
        }

        let paste_res = x11_send_key_combo_on(&conn, ModifierMask::CTRL, &KeyCode::Char('v'));
        std::thread::sleep(std::time::Duration::from_millis(60));

        if let Some(prev) = saved {
            let _ = write_clipboard_linux(session, &prev);
        }
        return paste_res;
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (text, clear_first);
        Err(unsupported_non_linux("ClipboardPaste"))
    }
}

/// Activates (raises and focuses) an X11 window via the `_NET_ACTIVE_WINDOW` EWMH client
/// message (source indication `2`, pager/direct action).
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `window_id`: Target X11 window handle encoded as `u64`.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the handle exceeds `u32`, the host is
///   not Linux, or sending the client message fails.
pub fn window_activate(session: SessionKind, window_id: u64) -> OptikosResult<()> {
    ensure_x11_session(session, "ActivateWindow")?;
    #[cfg(target_os = "linux")]
    {
        let win = x11_window_from_u64(window_id)?;
        return x11_ewmh_send_client_message(win, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window_id;
        Err(unsupported_non_linux("ActivateWindow"))
    }
}

/// Minimizes (iconifies) an X11 window via the `WM_CHANGE_STATE` client message
/// (`IconicState = 3`).
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `window_id`: Target X11 window handle encoded as `u64`.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the handle exceeds `u32`, the host is
///   not Linux, or sending the client message fails.
pub fn window_minimize(session: SessionKind, window_id: u64) -> OptikosResult<()> {
    ensure_x11_session(session, "MinimizeWindow")?;
    #[cfg(target_os = "linux")]
    {
        let win = x11_window_from_u64(window_id)?;
        return x11_ewmh_send_client_message(win, "WM_CHANGE_STATE", [3, 0, 0, 0, 0]);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window_id;
        Err(unsupported_non_linux("MinimizeWindow"))
    }
}

/// Maximizes an X11 window vertically and horizontally via `_NET_WM_STATE`
/// (`_NET_WM_STATE_ADD = 1`).
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `window_id`: Target X11 window handle encoded as `u64`.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the handle exceeds `u32`, the host is
///   not Linux, or sending the client message fails.
pub fn window_maximize(session: SessionKind, window_id: u64) -> OptikosResult<()> {
    ensure_x11_session(session, "MaximizeWindow")?;
    #[cfg(target_os = "linux")]
    {
        let win = x11_window_from_u64(window_id)?;
        return x11_ewmh_set_wm_state(win, 1);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window_id;
        Err(unsupported_non_linux("MaximizeWindow"))
    }
}

/// Restores an X11 window from maximized state via `_NET_WM_STATE`
/// (`_NET_WM_STATE_REMOVE = 0`) and immediately activates it via `_NET_ACTIVE_WINDOW`.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `window_id`: Target X11 window handle encoded as `u64`.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the handle exceeds `u32`, the host is
///   not Linux, or sending either client message fails.
pub fn window_restore(session: SessionKind, window_id: u64) -> OptikosResult<()> {
    ensure_x11_session(session, "RestoreWindow")?;
    #[cfg(target_os = "linux")]
    {
        let win = x11_window_from_u64(window_id)?;
        x11_ewmh_set_wm_state(win, 0)?;
        return x11_ewmh_send_client_message(win, "_NET_ACTIVE_WINDOW", [2, 0, 0, 0, 0]);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window_id;
        Err(unsupported_non_linux("RestoreWindow"))
    }
}

/// Requests closing an X11 window via the `_NET_CLOSE_WINDOW` EWMH client message.
///
/// # Inputs
/// - `session`: Active [`SessionKind`] (must be [`SessionKind::X11`]).
/// - `window_id`: Target X11 window handle encoded as `u64`.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if `session` is not X11, the handle exceeds `u32`, the host is
///   not Linux, or sending the client message fails.
pub fn window_close(session: SessionKind, window_id: u64) -> OptikosResult<()> {
    ensure_x11_session(session, "CloseWindow")?;
    #[cfg(target_os = "linux")]
    {
        let win = x11_window_from_u64(window_id)?;
        return x11_ewmh_send_client_message(win, "_NET_CLOSE_WINDOW", [0, 2, 0, 0, 0]);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = window_id;
        Err(unsupported_non_linux("CloseWindow"))
    }
}

/// Validates that `session` is [`SessionKind::X11`], returning an actionable
/// [`OptikosError::UnsupportedOnPlatform`] error on Wayland or headless sessions.
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
/// - `operation`: Human-readable operation name included in error diagnostics.
///
/// # Returns
/// - `Ok(())` when `session == SessionKind::X11`.
/// - `Err(OptikosError::UnsupportedOnPlatform)` on Wayland or headless sessions.
fn ensure_x11_session(session: SessionKind, operation: &str) -> OptikosResult<()> {
    match session {
        SessionKind::X11 => Ok(()),
        SessionKind::Wayland => Err(OptikosError::UnsupportedOnPlatform {
            platform: "linux",
            operation: operation.into(),
            reason: "Wayland compositors block unconsented XTest pointer/keyboard synthesis; use semantic AT-SPI2 actions or an XWayland/X11 session".into(),
        }),
        SessionKind::Headless => Err(OptikosError::UnsupportedOnPlatform {
            platform: "linux",
            operation: operation.into(),
            reason: "no active X11 or Wayland display server detected (DISPLAY/WAYLAND_DISPLAY unset)".into(),
        }),
    }
}

/// Constructs an [`OptikosError::UnsupportedOnPlatform`] error for hardware input
/// calls compiled on non-Linux hosts.
///
/// # Inputs
/// - `operation`: Name of the unsupported input operation.
///
/// # Returns
/// - [`OptikosError::UnsupportedOnPlatform`] referencing `std::env::consts::OS`.
#[cfg(not(target_os = "linux"))]
fn unsupported_non_linux(operation: &str) -> OptikosError {
    OptikosError::UnsupportedOnPlatform {
        platform: std::env::consts::OS,
        operation: operation.into(),
        reason: "optikos-linux hardware input is only available on Linux".into(),
    }
}

/// Narrows a `u64` window handle into an X11 `u32` window ID, returning
/// [`OptikosError::InvalidArgument`] on overflow.
///
/// # Inputs
/// - `window_id`: Window identifier encoded as `u64`.
///
/// # Returns
/// - `Ok(u32)` for valid X11 window IDs.
/// - `Err(OptikosError::InvalidArgument)` if `window_id > u32::MAX`.
#[cfg(target_os = "linux")]
fn x11_window_from_u64(window_id: u64) -> OptikosResult<u32> {
    u32::try_from(window_id).map_err(|_| {
        OptikosError::InvalidArgument(format!("invalid X11 window handle: {window_id}"))
    })
}

/// Interns `atom_name` and sends a 32-bit EWMH/ICCCM `ClientMessageEvent` targeting
/// `window` to the X11 root window with `SUBSTRUCTURE_REDIRECT | SUBSTRUCTURE_NOTIFY`
/// masks.
///
/// # Inputs
/// - `window`: Target X11 window ID (`u32`).
/// - `atom_name`: EWMH or ICCCM atom name (for example, `"_NET_ACTIVE_WINDOW"`).
/// - `data`: Five 32-bit client message payload words.
///
/// # Returns
/// - `Ok(())` after flushing the event to the X11 server.
/// - `Err(OptikosError::Driver)` if connecting, interning the atom, sending the event,
///   or flushing fails.
#[cfg(target_os = "linux")]
fn x11_ewmh_send_client_message(
    window: u32,
    atom_name: &str,
    data: [u32; 5],
) -> OptikosResult<()> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        ClientMessageData, ClientMessageEvent, ConnectionExt as XprotoExt, EventMask,
        CLIENT_MESSAGE_EVENT,
    };

    let (conn, screen_num) = x11rb::connect(None)
        .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
    let root = conn
        .setup()
        .roots
        .get(screen_num)
        .ok_or_else(|| OptikosError::Driver("missing X11 root screen".into()))?
        .root;
    let atom = conn
        .intern_atom(false, atom_name.as_bytes())
        .map_err(|e| OptikosError::Driver(format!("intern_atom({atom_name}) failed: {e}")))?
        .reply()
        .map_err(|e| OptikosError::Driver(format!("intern_atom({atom_name}) reply failed: {e}")))?
        .atom;

    let event = ClientMessageEvent {
        response_type: CLIENT_MESSAGE_EVENT,
        format: 32,
        sequence: 0,
        window,
        type_: atom,
        data: ClientMessageData::from(data),
    };
    conn.send_event(
        false,
        root,
        EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
        event,
    )
        .map_err(|e| OptikosError::Driver(format!("send_event({atom_name}) failed: {e}")))?;
    conn.flush()
        .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))
}

/// Interns `_NET_WM_STATE_MAXIMIZED_VERT` and `_NET_WM_STATE_MAXIMIZED_HORZ` and sends
/// a `_NET_WM_STATE` client message with the given state `action` (`0` = remove,
/// `1` = add).
///
/// # Inputs
/// - `window`: Target X11 window ID (`u32`).
/// - `action`: EWMH state mutation flag (`0` to remove, `1` to add).
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if X11 connection, atom interning, or message dispatch
///   fails.
#[cfg(target_os = "linux")]
fn x11_ewmh_set_wm_state(window: u32, action: u32) -> OptikosResult<()> {
    use x11rb::protocol::xproto::ConnectionExt as XprotoExt;

    let (conn, _) = x11rb::connect(None)
        .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
    let max_vert = conn
        .intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_VERT")
        .map_err(|e| OptikosError::Driver(format!("intern_atom(MAX_VERT) failed: {e}")))?
        .reply()
        .map_err(|e| OptikosError::Driver(format!("intern_atom(MAX_VERT) reply failed: {e}")))?
        .atom;
    let max_horz = conn
        .intern_atom(false, b"_NET_WM_STATE_MAXIMIZED_HORZ")
        .map_err(|e| OptikosError::Driver(format!("intern_atom(MAX_HORZ) failed: {e}")))?
        .reply()
        .map_err(|e| OptikosError::Driver(format!("intern_atom(MAX_HORZ) reply failed: {e}")))?
        .atom;

    x11_ewmh_send_client_message(window, "_NET_WM_STATE", [action, max_vert, max_horz, 2, 0])
}

/// Maps a platform-neutral [`MouseButton`] to its X11 button number (`Left = 1`,
/// `Middle = 2`, `Right = 3`).
///
/// # Inputs
/// - `button`: [`MouseButton`] variant to convert.
///
/// # Returns
/// - X11 button code (`u8`).
#[cfg(target_os = "linux")]
fn x11_button_code(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
    }
}

/// Returns `true` if `ch` is a US-layout ASCII punctuation symbol that requires holding
/// `Shift` when synthesized via raw X11 keycodes.
///
/// # Inputs
/// - `ch`: Character to inspect.
///
/// # Returns
/// - `true` for shifted US-layout ASCII symbols; `false` otherwise.
#[cfg(target_os = "linux")]
fn is_shifted_ascii_symbol(ch: char) -> bool {
    matches!(
        ch,
        '!' | '@' | '#' | '$' | '%' | '^' | '&' | '*' | '(' | ')' | '_' | '+' | '{' | '}' | '|' | ':' | '"' | '<' | '>' | '?' | '~'
    )
}

/// Maps a [`KeyCode`] to its standard X11 evdev-offset keycode (`evdev + 8`, used across
/// Xorg and XWayland).
///
/// Supports navigation/control keys (`Escape`, `Backspace`, `Tab`, `Enter`, `Space`,
/// `Home`, `End`, `PageUp`, `PageDown`, arrows, `Delete`), function keys `F1..=F12`,
/// US-layout ASCII characters (`Char`), and common named aliases (`Named`).
///
/// # Inputs
/// - `key`: [`KeyCode`] to translate.
///
/// # Returns
/// - `Some(u8)` containing the X11 keycode, or `None` if unmapped.
#[cfg(target_os = "linux")]
fn keycode_to_x11(key: &KeyCode) -> Option<u8> {
    match key {
        KeyCode::Escape => Some(9),
        KeyCode::Backspace => Some(22),
        KeyCode::Tab => Some(23),
        KeyCode::Enter => Some(36),
        KeyCode::Space => Some(65),
        KeyCode::Home => Some(110),
        KeyCode::ArrowUp => Some(111),
        KeyCode::PageUp => Some(112),
        KeyCode::ArrowLeft => Some(113),
        KeyCode::ArrowRight => Some(114),
        KeyCode::End => Some(115),
        KeyCode::ArrowDown => Some(116),
        KeyCode::PageDown => Some(117),
        KeyCode::Delete => Some(119),
        KeyCode::F(n) => match n {
            1..=10 => Some(66 + n),
            11 => Some(95),
            12 => Some(96),
            _ => None,
        },
        KeyCode::Char(c) => match c.to_ascii_lowercase() {
            '1' | '!' => Some(10),
            '2' | '@' => Some(11),
            '3' | '#' => Some(12),
            '4' | '$' => Some(13),
            '5' | '%' => Some(14),
            '6' | '^' => Some(15),
            '7' | '&' => Some(16),
            '8' | '*' => Some(17),
            '9' | '(' => Some(18),
            '0' | ')' => Some(19),
            '-' | '_' => Some(20),
            '=' | '+' => Some(21),
            'q' => Some(24),
            'w' => Some(25),
            'e' => Some(26),
            'r' => Some(27),
            't' => Some(28),
            'y' => Some(29),
            'u' => Some(30),
            'i' => Some(31),
            'o' => Some(32),
            'p' => Some(33),
            '[' | '{' => Some(34),
            ']' | '}' => Some(35),
            'a' => Some(38),
            's' => Some(39),
            'd' => Some(40),
            'f' => Some(41),
            'g' => Some(42),
            'h' => Some(43),
            'j' => Some(44),
            'k' => Some(45),
            'l' => Some(46),
            ';' | ':' => Some(47),
            '\'' | '"' => Some(48),
            '`' | '~' => Some(49),
            '\\' | '|' => Some(51),
            'z' => Some(52),
            'x' => Some(53),
            'c' => Some(54),
            'v' => Some(55),
            'b' => Some(56),
            'n' => Some(57),
            'm' => Some(58),
            ',' | '<' => Some(59),
            '.' | '>' => Some(60),
            '/' | '?' => Some(61),
            ' ' => Some(65),
            _ => None,
        },
        KeyCode::Named(name) => match name.trim().to_ascii_lowercase().as_str() {
            "return" | "enter" => Some(36),
            "tab" => Some(23),
            "escape" | "esc" => Some(9),
            "backspace" => Some(22),
            "delete" | "del" => Some(119),
            "space" => Some(65),
            _ => None,
        },
        _ => None,
    }
}

/// Probes whether the active X11 server supports the `XTEST` extension (version 2.2).
///
/// # Returns
/// - `true` if connecting to X11 succeeds and `xtest_get_version(2, 2)` replies; `false`
///   otherwise.
#[cfg(target_os = "linux")]
fn x11_xtest_probe() -> bool {
    use x11rb::protocol::xtest::ConnectionExt as XtestExt;
    let Ok((conn, _)) = x11rb::connect(None) else {
        return false;
    };
    conn.xtest_get_version(2, 2)
        .ok()
        .and_then(|c| c.reply().ok())
        .is_some()
}

/// Queries the current root-window pointer coordinates `(root_x, root_y)` on the default
/// X11 screen.
///
/// # Returns
/// - `Some(Point)` with the current pointer coordinates, or `None` if connecting or
///   querying the pointer fails.
#[cfg(target_os = "linux")]
fn x11_query_pointer() -> Option<Point> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt as XprotoExt;
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let reply = conn.query_pointer(root).ok()?.reply().ok()?;
    Some(Point::new(i32::from(reply.root_x), i32::from(reply.root_y)))
}

/// Connects to the default X11 display and moves the pointer to `point` via
/// [`x11_motion_notify_on`].
///
/// # Inputs
/// - `point`: Destination virtual-desktop [`Point`].
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if X11 connection, root lookup, or motion synthesis
///   fails.
#[cfg(target_os = "linux")]
fn x11_motion_notify(point: Point) -> OptikosResult<()> {
    use x11rb::connection::Connection;
    let (conn, screen_num) = x11rb::connect(None)
        .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
    let root = conn
        .setup()
        .roots
        .get(screen_num)
        .ok_or_else(|| OptikosError::Driver("missing X11 root screen".into()))?
        .root;
    x11_motion_notify_on(&conn, root, point)
}

/// Synthesizes an absolute pointer motion event (`MotionNotify = 6`) on an existing X11
/// connection, clamping coordinates to `i16::MIN..=i16::MAX`.
///
/// # Inputs
/// - `conn`: Active `x11rb` connection.
/// - `root`: X11 root window ID.
/// - `point`: Destination virtual-desktop [`Point`].
///
/// # Returns
/// - `Ok(())` after flushing the `XTEST` request.
/// - `Err(OptikosError::Driver)` if sending or flushing fails.
#[cfg(target_os = "linux")]
fn x11_motion_notify_on(
    conn: &impl x11rb::connection::Connection,
    root: u32,
    point: Point,
) -> OptikosResult<()> {
    use x11rb::protocol::xtest::ConnectionExt as XtestExt;
    let rx = i16::try_from(point.x.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0);
    let ry = i16::try_from(point.y.clamp(i32::from(i16::MIN), i32::from(i16::MAX))).unwrap_or(0);
    conn.xtest_fake_input(6, 0, 0, root, rx, ry, 0)
        .map_err(|e| OptikosError::Driver(format!("XTEST motion failed: {e}")))?;
    conn.flush()
        .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))
}

/// Connects to the default X11 display and emits a standalone `KeyPress` (`2`) or
/// `KeyRelease` (`3`) event via `XTEST`.
///
/// # Inputs
/// - `key`: [`KeyCode`] to press or release.
/// - `pressed`: `true` for `KeyPress`; `false` for `KeyRelease`.
///
/// # Returns
/// - `Ok(())` after flushing the event.
/// - `Err(OptikosError::InvalidArgument)` if `key` has no X11 keycode mapping.
/// - `Err(OptikosError::Driver)` on connection, `XTEST`, or flush failure.
#[cfg(target_os = "linux")]
fn x11_send_single_key(key: &KeyCode, pressed: bool) -> OptikosResult<()> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xtest::ConnectionExt as XtestExt;
    let code = keycode_to_x11(key)
        .ok_or_else(|| OptikosError::InvalidArgument(format!("unsupported X11 key: {key:?}")))?;
    let (conn, _) = x11rb::connect(None)
        .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
    let event_type = if pressed { 2 } else { 3 }; // KeyPress = 2, KeyRelease = 3
    conn.xtest_fake_input(event_type, code, 0, x11rb::NONE, 0, 0, 0)
        .map_err(|e| OptikosError::Driver(format!("XTEST key event failed: {e}")))?;
    conn.flush()
        .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))
}

/// Connects to the default X11 display and sends a modifier+key chord via
/// [`x11_send_key_combo_on`].
///
/// # Inputs
/// - `modifiers`: [`ModifierMask`] held during the keystroke.
/// - `key`: Primary [`KeyCode`] to tap.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` on connection failure, unsupported key, or `XTEST` error.
#[cfg(target_os = "linux")]
fn x11_send_key_combo(modifiers: ModifierMask, key: &KeyCode) -> OptikosResult<()> {
    let (conn, _) = x11rb::connect(None)
        .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
    x11_send_key_combo_on(&conn, modifiers, key)
}

/// Emits a modifier+key chord on an existing X11 connection using `XTEST`.
///
/// Presses modifiers in order (`Control_L = 37`, `Shift_L = 50`, `Alt_L = 64`,
/// `Super_L = 133`), presses `main_code`, flushes, sleeps `5 ms`, releases `main_code`,
/// releases modifiers in reverse order, and flushes again.
///
/// # Inputs
/// - `conn`: Active `x11rb` connection.
/// - `modifiers`: [`ModifierMask`] bitflags specifying held modifiers.
/// - `key`: Primary [`KeyCode`] to press and release.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::InvalidArgument)` if `key` has no X11 keycode mapping.
/// - `Err(OptikosError::Driver)` if any `XTEST` call or flush fails.
#[cfg(target_os = "linux")]
fn x11_send_key_combo_on(
    conn: &impl x11rb::connection::Connection,
    modifiers: ModifierMask,
    key: &KeyCode,
) -> OptikosResult<()> {
    use x11rb::protocol::xtest::ConnectionExt as XtestExt;

    let main_code = keycode_to_x11(key)
        .ok_or_else(|| OptikosError::InvalidArgument(format!("unsupported X11 key: {key:?}")))?;

    let mut mod_codes = Vec::with_capacity(4);
    if modifiers.contains(ModifierMask::CTRL) {
        mod_codes.push(37u8); // Control_L
    }
    if modifiers.contains(ModifierMask::SHIFT) {
        mod_codes.push(50u8); // Shift_L
    }
    if modifiers.contains(ModifierMask::ALT) {
        mod_codes.push(64u8); // Alt_L
    }
    if modifiers.contains(ModifierMask::META) {
        mod_codes.push(133u8); // Super_L
    }

    for &mc in &mod_codes {
        conn.xtest_fake_input(2, mc, 0, x11rb::NONE, 0, 0, 0)
            .map_err(|e| OptikosError::Driver(format!("XTEST modifier press failed: {e}")))?;
    }
    conn.xtest_fake_input(2, main_code, 0, x11rb::NONE, 0, 0, 0)
        .map_err(|e| OptikosError::Driver(format!("XTEST key press failed: {e}")))?;
    conn.flush()
        .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))?;
    std::thread::sleep(std::time::Duration::from_millis(5));
    conn.xtest_fake_input(3, main_code, 0, x11rb::NONE, 0, 0, 0)
        .map_err(|e| OptikosError::Driver(format!("XTEST key release failed: {e}")))?;
    for &mc in mod_codes.iter().rev() {
        conn.xtest_fake_input(3, mc, 0, x11rb::NONE, 0, 0, 0)
            .map_err(|e| OptikosError::Driver(format!("XTEST modifier release failed: {e}")))?;
    }
    conn.flush()
        .map_err(|e| OptikosError::Driver(format!("X11 flush failed: {e}")))
}

/// Reads UTF-8 text from the Linux system clipboard using external CLI helpers.
///
/// Tries `wl-paste --no-newline` on Wayland, or `xclip -selection clipboard -o` followed
/// by `xsel --clipboard --output` on X11.
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
///
/// # Returns
/// - `Some(String)` if a helper exits successfully with valid UTF-8 stdout, or `None`.
#[cfg(target_os = "linux")]
fn read_clipboard_linux(session: SessionKind) -> Option<String> {
    use std::process::Command;

    let candidates: &[(&str, &[&str])] = if session == SessionKind::Wayland {
        &[("wl-paste", &["--no-newline"])]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-o"]),
            ("xsel", &["--clipboard", "--output"]),
        ]
    };

    for (cmd, args) in candidates {
        if let Ok(out) = Command::new(cmd).args(*args).output() {
            if out.status.success() {
                return String::from_utf8(out.stdout).ok();
            }
        }
    }
    None
}

/// Writes UTF-8 `text` to the Linux system clipboard via external CLI helpers.
///
/// Tries `wl-copy` on Wayland, or `xclip -selection clipboard -i` followed by
/// `xsel --clipboard --input` on X11, piping `text` to the helper's stdin.
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
/// - `text`: UTF-8 string to place on the clipboard.
///
/// # Returns
/// - `Ok(())` when a helper exits with success.
/// - `Err(OptikosError::Driver)` if no usable clipboard helper is installed or all
///   attempts fail.
#[cfg(target_os = "linux")]
fn write_clipboard_linux(session: SessionKind, text: &str) -> OptikosResult<()> {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let candidates: &[(&str, &[&str])] = if session == SessionKind::Wayland {
        &[("wl-copy", &[])]
    } else {
        &[
            ("xclip", &["-selection", "clipboard", "-i"]),
            ("xsel", &["--clipboard", "--input"]),
        ]
    };

    let mut last_err = String::new();
    for (cmd, args) in candidates {
        match Command::new(cmd).args(*args).stdin(Stdio::piped()).spawn() {
            Ok(mut child) => {
                if let Some(mut stdin) = child.stdin.take() {
                    if let Err(e) = stdin.write_all(text.as_bytes()) {
                        last_err = format!("{cmd} stdin write failed: {e}");
                        continue;
                    }
                }
                match child.wait() {
                    Ok(status) if status.success() => return Ok(()),
                    Ok(status) => last_err = format!("{cmd} exited with status {status}"),
                    Err(e) => last_err = format!("failed waiting for {cmd}: {e}"),
                }
            }
            Err(e) => last_err = format!("{cmd} unavailable: {e}"),
        }
    }

    Err(OptikosError::Driver(format!(
        "no usable clipboard helper found ({last_err}); install xclip, xsel, or wl-clipboard"
    )))
}