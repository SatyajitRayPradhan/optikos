//! Tier 2 hardware input synthesis for Linux (X11 `XTEST` via `x11rb`, EWMH window
//! management, and Wayland portal diagnostic gating, SPEC §6.2.B, §6.3, §10.2.B).

use optikos_core::action::{KeyCode, ModifierMask, MouseButton, ScrollAmount, ScrollDirection};
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::Point;

use crate::display::SessionKind;

/// Checks whether hardware pointer/keyboard synthesis is available in `session`.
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

/// Moves the physical mouse cursor to virtual-desktop coordinates `point`.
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

/// Dispatches physical mouse button click(s) at `point`, optionally restoring the prior cursor.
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

/// Synthesizes a physical left-button drag from `source` to `destination`.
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

/// Synthesizes mouse wheel scroll events in `direction` (`button 4=Up, 5=Down, 6=Left, 7=Right`).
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

/// Synthesizes a single key press and release with optional modifiers.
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

/// Synthesizes a standalone key-down or key-up transition.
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

/// Types UTF-8 text via synthetic keystrokes with optional `key_delay_ms` pacing.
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

/// Pastes `text` via the system clipboard (save -> write -> `Ctrl+V` -> restore).
/// Callers must block this on `Capabilities::PASSWORD` fields (SPEC §6.3).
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

/// Activates (raises and focuses) an X11 window via `_NET_ACTIVE_WINDOW`.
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

/// Minimizes (iconifies) an X11 window via `WM_CHANGE_STATE` (`IconicState = 3`).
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

/// Maximizes an X11 window via `_NET_WM_STATE` (`_NET_WM_STATE_ADD = 1`).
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

/// Restores an X11 window from maximized state via `_NET_WM_STATE` (`_NET_WM_STATE_REMOVE = 0`)
/// and activates it.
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

/// Requests closing an X11 window via `_NET_CLOSE_WINDOW`.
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

#[cfg(not(target_os = "linux"))]
fn unsupported_non_linux(operation: &str) -> OptikosError {
    OptikosError::UnsupportedOnPlatform {
        platform: std::env::consts::OS,
        operation: operation.into(),
        reason: "optikos-linux hardware input is only available on Linux".into(),
    }
}

#[cfg(target_os = "linux")]
fn x11_window_from_u64(window_id: u64) -> OptikosResult<u32> {
    u32::try_from(window_id).map_err(|_| {
        OptikosError::InvalidArgument(format!("invalid X11 window handle: {window_id}"))
    })
}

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

#[cfg(target_os = "linux")]
fn x11_button_code(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 3,
    }
}

#[cfg(target_os = "linux")]
fn is_shifted_ascii_symbol(ch: char) -> bool {
    matches!(
        ch,
        '!' | '@' | '#' | '$' | '%' | '^' | '&' | '*' | '(' | ')' | '_' | '+' | '{' | '}' | '|' | ':' | '"' | '<' | '>' | '?' | '~'
    )
}

/// Maps a `KeyCode` to an X11 evdev-offset keycode (`evdev + 8`, standard across Xorg/XWayland).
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

#[cfg(target_os = "linux")]
fn x11_query_pointer() -> Option<Point> {
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::ConnectionExt as XprotoExt;
    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let root = conn.setup().roots.get(screen_num)?.root;
    let reply = conn.query_pointer(root).ok()?.reply().ok()?;
    Some(Point::new(i32::from(reply.root_x), i32::from(reply.root_y)))
}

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

#[cfg(target_os = "linux")]
fn x11_send_key_combo(modifiers: ModifierMask, key: &KeyCode) -> OptikosResult<()> {
    let (conn, _) = x11rb::connect(None)
        .map_err(|e| OptikosError::Driver(format!("X11 connect failed: {e}")))?;
    x11_send_key_combo_on(&conn, modifiers, key)
}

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