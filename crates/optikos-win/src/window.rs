//! Win32 top-level window enumeration, scope resolution, UIPI integrity checks, and
//! window lifecycle helpers.
//!
//! Enumerates desktop windows in front-to-back Z-order via `EnumWindows`, resolves
//! [`optikos_core::snapshot::CaptureScope`] queries into [`ResolvedWindow`] lists
//! (automatically including same-process popup and modal windows), and builds
//! [`optikos_core::node::WindowContext`] metadata descriptors.

use std::collections::HashSet;
use std::mem::size_of;
use std::path::Path;

use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::node::WindowContext;
use optikos_core::snapshot::CaptureScope;
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Security::{
    GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, TokenIntegrityLevel,
    TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, OpenProcessToken,
    QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetAncestor, GetForegroundWindow, GetWindow,
    GetWindowLongW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PostMessageW,
    SetForegroundWindow, ShowWindow, ASFW_ANY, GA_ROOT, GWL_EXSTYLE, GW_OWNER, SW_MAXIMIZE,
    SW_MINIMIZE, SW_RESTORE, WM_CLOSE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};

use crate::dpi::{ensure_per_monitor_v2_dpi, rect_to_bounding_box, scale_factor_for_window};

/// Minimum integrity-level RID corresponding to `SECURITY_MANDATORY_HIGH_RID` (`0x3000`).
const MANDATORY_HIGH_RID: u32 = 0x3000;

/// Resolved Win32 top-level window handle paired with its [`WindowContext`] metadata.
#[derive(Debug, Clone)]
pub struct ResolvedWindow {
    pub hwnd: HWND,
    pub context: WindowContext,
}

/// Resolves target top-level `HWND`s matching `scope` in front-to-back Z-order,
/// automatically including visible popup and modal windows owned by the same process.
///
/// Ensures Per-Monitor v2 DPI awareness, enumerates top-level windows via
/// [`enumerate_top_level_windows`], and filters according to `scope`:
/// - **`ActiveWindow`**: Matches the root ancestor of the foreground window and any
///   windows sharing its PID, sorting the primary foreground window first.
/// - **`Desktop`**: Returns all enumerated windows.
/// - **`ProcessId(pid)`**: Matches all windows belonging to `pid`.
/// - **`WindowHandle(raw_id)`**: Validates the handle with `IsWindow` (returning
///   [`OptikosError::ElementNotFound`] if invalid), then matches it and same-process
///   windows, synthesizing a context directly if enumeration filtered it out.
/// - **`AppNameOrTitle(pattern)`**: Performs a case-insensitive substring match against
///   `process_name` or `title` and includes all windows from matching PIDs.
/// - **`SubtreeRoot`**: Defaults to the foreground window context when valid.
///
/// # Inputs
/// - `scope`: [`CaptureScope`] selecting which windows to include.
/// - `include_hidden_windows`: Passed through to [`enumerate_top_level_windows`] to
///   retain hidden, minimized, or zero-area windows.
///
/// # Returns
/// - `Ok(Vec<ResolvedWindow>)` ordered front-to-back (with the foreground window
///   first for `ActiveWindow`).
/// - `Err(OptikosError::ElementNotFound)` if `CaptureScope::WindowHandle` refers to an
///   invalid Win32 handle.
pub fn resolve_windows(
    scope: &CaptureScope,
    include_hidden_windows: bool,
) -> OptikosResult<Vec<ResolvedWindow>> {
    ensure_per_monitor_v2_dpi();

    let all = enumerate_top_level_windows(include_hidden_windows);
    let foreground = unsafe { GetForegroundWindow() };

    let mut matched: Vec<ResolvedWindow> = match scope {
        CaptureScope::ActiveWindow => {
            let target_hwnd = if !foreground.is_invalid() {
                unsafe { GetAncestor(foreground, GA_ROOT) }
            } else {
                HWND::default()
            };
            if target_hwnd.is_invalid() {
                return Ok(Vec::new());
            }

            let mut target_pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(target_hwnd, Some(&mut target_pid));
            }

            all.into_iter()
                .filter(|w| w.hwnd == target_hwnd || (target_pid != 0 && w.context.pid == target_pid))
                .collect()
        }

        CaptureScope::Desktop => all,

        CaptureScope::ProcessId(pid) => all
            .into_iter()
            .filter(|w| w.context.pid == *pid)
            .collect(),

        CaptureScope::WindowHandle(raw_id) => {
            let target_hwnd = HWND(*raw_id as usize as *mut std::ffi::c_void);
            if !unsafe { IsWindow(Some(target_hwnd)) }.as_bool() {
                return Err(OptikosError::ElementNotFound {
                    target: format!("WindowHandle(0x{raw_id:x})"),
                });
            }
            let mut target_pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(target_hwnd, Some(&mut target_pid));
            }
            let mut list: Vec<ResolvedWindow> = all
                .into_iter()
                .filter(|w| w.hwnd == target_hwnd || (target_pid != 0 && w.context.pid == target_pid))
                .collect();
            if list.is_empty() {
                if let Some(ctx) = build_window_context(target_hwnd, 0, foreground) {
                    list.push(ResolvedWindow {
                        hwnd: target_hwnd,
                        context: ctx,
                    });
                }
            }
            list
        }

        CaptureScope::AppNameOrTitle(pattern) => {
            let needle = pattern.trim().to_ascii_lowercase();
            let matching_pids: HashSet<u32> = all
                .iter()
                .filter(|w| {
                    w.context.process_name.to_ascii_lowercase().contains(&needle)
                        || w.context.title.to_ascii_lowercase().contains(&needle)
                })
                .map(|w| w.context.pid)
                .collect();

            all.into_iter()
                .filter(|w| matching_pids.contains(&w.context.pid))
                .collect()
        }

        CaptureScope::SubtreeRoot { .. } | _ => {
            // SubtreeRoot targets an already-cached node; default to foreground window context if needed.
            if !foreground.is_invalid() {
                all.into_iter()
                    .filter(|w| w.hwnd == foreground)
                    .collect()
            } else {
                Vec::new()
            }
        }
    };

    // Ensure the primary target window appears first before owned popups/dialogs.
    if let CaptureScope::ActiveWindow = scope {
        matched.sort_by_key(|w| usize::from(w.hwnd != foreground));
    }

    Ok(matched)
}

/// Enumerates top-level desktop windows in front-to-back Z-order using Win32
/// `EnumWindows`.
///
/// When `include_hidden_windows` is `false`, skips:
/// - Invisible or minimized (`IsIconic`) windows.
/// - Zero-area background helper windows (`width <= 0 || height <= 0`).
/// - Unowned, empty-title non-activating tool windows (`WS_EX_TOOLWINDOW` or
///   `WS_EX_NOACTIVATE`), such as tray/IME ghost frames.
///
/// # Inputs
/// - `include_hidden_windows`: When `true`, bypasses visibility, geometry, and ghost
///   tool-window filtering.
///
/// # Returns
/// - `Vec<ResolvedWindow>` with sequential `z_order` indices assigned front-to-back.
#[must_use]
pub fn enumerate_top_level_windows(include_hidden_windows: bool) -> Vec<ResolvedWindow> {
    struct EnumState {
        include_hidden: bool,
        foreground: HWND,
        z_counter: u32,
        results: Vec<ResolvedWindow>,
    }

    let mut state = EnumState {
        include_hidden: include_hidden_windows,
        foreground: unsafe { GetForegroundWindow() },
        z_counter: 0,
        results: Vec::new(),
    };

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = unsafe { &mut *(lparam.0 as *mut EnumState) };

        let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
        let iconic = unsafe { IsIconic(hwnd) }.as_bool();

        if !state.include_hidden && (!visible || iconic) {
            return BOOL(1);
        }

        // Skip zero-area background helper windows unless explicitly requested.
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            return BOOL(1);
        }
        let width = rect.right.saturating_sub(rect.left);
        let height = rect.bottom.saturating_sub(rect.top);
        if !state.include_hidden && (width <= 0 || height <= 0) {
            return BOOL(1);
        }

        // Skip unowned non-activating tool windows with empty titles (system tray/IME ghost frames).
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        let owner = unsafe { GetWindow(hwnd, GW_OWNER) }.unwrap_or_default();
        let title_len = unsafe { GetWindowTextLengthW(hwnd) };
        if !state.include_hidden
            && title_len == 0
            && owner.is_invalid()
            && (ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0)) != 0
        {
            return BOOL(1);
        }

        if let Some(context) = build_window_context(hwnd, state.z_counter, state.foreground) {
            state.z_counter = state.z_counter.saturating_add(1);
            state.results.push(ResolvedWindow { hwnd, context });
        }

        BOOL(1)
    }

    let ptr = std::ptr::addr_of_mut!(state) as isize;
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(ptr));
    }

    state.results
}

/// Builds a [`WindowContext`] snapshot descriptor for Win32 window handle `hwnd`.
///
/// Validates `hwnd` with `IsWindow`, resolves its owning PID, reads its bounding
/// rectangle scaled by [`scale_factor_for_window`], reads the caption via
/// [`read_window_title`], and looks up the executable name (falling back to
/// `"pid-<pid>"` if unavailable).
///
/// # Inputs
/// - `hwnd`: Target Win32 window handle.
/// - `z_order`: Front-to-back Z-order index assigned during enumeration.
/// - `foreground`: Current foreground `HWND` used to populate `is_focused`.
///
/// # Returns
/// - `Some(WindowContext)` if `hwnd` is valid and has a non-zero PID.
/// - `None` if `hwnd` is invalid or `GetWindowThreadProcessId` yields `0`.
#[must_use]
pub fn build_window_context(hwnd: HWND, z_order: u32, foreground: HWND) -> Option<WindowContext> {
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return None;
    }

    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return None;
    }

    let mut rect = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
    let scale = scale_factor_for_window(hwnd);
    let bounds = rect_to_bounding_box(rect, scale);

    let title = read_window_title(hwnd);
    let process_name = query_process_name(pid).unwrap_or_else(|| format!("pid-{pid}"));
    let window_id = hwnd.0 as usize as u64;

    Some(WindowContext {
        window_id,
        pid,
        process_name,
        title,
        bounds,
        is_focused: hwnd == foreground,
        z_order,
        access_blocked: false,
    })
}

/// Reads the UTF-16 Win32 window caption for `hwnd` into an owned UTF-8 `String`.
///
/// # Inputs
/// - `hwnd`: Target Win32 window handle.
///
/// # Returns
/// - The decoded window title, or an empty `String` if the title length is zero or
///   `GetWindowTextW` copies no characters.
#[must_use]
pub fn read_window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let cap = usize::try_from(len).unwrap_or(0).saturating_add(1);
    let mut buf = vec![0u16; cap];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    let slice_len = usize::try_from(copied).unwrap_or(0).min(buf.len());
    String::from_utf16_lossy(&buf[..slice_len])
}

/// Queries the executable filename (e.g., `"chrome.exe"`) for the given process ID
/// using `QueryFullProcessImageNameW`.
///
/// Opens the process with `PROCESS_QUERY_LIMITED_INFORMATION`, reads up to `1024`
/// UTF-16 code units of the Win32 image path, closes the handle, and returns only the
/// final path component.
///
/// # Inputs
/// - `pid`: Target Windows process identifier.
///
/// # Returns
/// - `Some(String)` containing the executable filename (UTF-8 lossy if needed).
/// - `None` if opening the process fails, the query fails or returns empty, or no
///   valid UTF-8 filename component exists.
#[must_use]
pub fn query_process_name(pid: u32) -> Option<String> {
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut buf = [0u16; 1024];
    let mut len = u32::try_from(buf.len()).unwrap_or(1024);
    let ok = unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    }
        .is_ok();
    unsafe {
        let _ = CloseHandle(handle);
    }
    if !ok || len == 0 {
        return None;
    }

    let slice_len = usize::try_from(len).unwrap_or(0).min(buf.len());
    let full_path = String::from_utf16_lossy(&buf[..slice_len]);
    Path::new(&full_path)
        .file_name()
        .and_then(|s| s.to_str())
        .map(ToOwned::to_owned)
}

/// Verifies User Interface Privilege Isolation (UIPI) integrity boundaries before
/// perceiving or synthesizing input to `target_pid` / `hwnd`.
///
/// Returns `Ok(())` immediately for `target_pid == 0` or the current process. Otherwise
/// compares the current process integrity RID (defaulting to Medium `0x2000`) against
/// `target_pid`:
/// - If `target_pid`'s integrity level cannot be queried (e.g., `ACCESS_DENIED` on a
///   protected/system process) and the caller is below `MANDATORY_HIGH_RID`, returns
///   [`OptikosError::ElevationBoundaryDenied`].
/// - If `target_il > self_il`, returns [`OptikosError::ElevationBoundaryDenied`].
///
/// # Inputs
/// - `hwnd`: Target window handle (used to format the error label if denied).
/// - `target_pid`: Owning process ID of `hwnd`.
///
/// # Returns
/// - `Ok(())` when UIPI permits access.
/// - `Err(OptikosError::ElevationBoundaryDenied)` when blocked by a higher integrity
///   level or inaccessible elevated process.
pub fn check_uipi_access(hwnd: HWND, target_pid: u32) -> OptikosResult<()> {
    if target_pid == 0 {
        return Ok(());
    }

    let current_pid = unsafe { GetCurrentProcessId() };
    if target_pid == current_pid {
        return Ok(());
    }

    let self_il = process_integrity_rid(current_pid).unwrap_or(0x2000);
    // If OpenProcess fails with ACCESS_DENIED on a system/protected process while we are
    // medium/low integrity, treat as UIPI elevation boundary violation.
    let Some(target_il) = process_integrity_rid(target_pid) else {
        if self_il < MANDATORY_HIGH_RID {
            let label = format_window_label(hwnd, target_pid);
            return Err(OptikosError::ElevationBoundaryDenied {
                window_title: label,
            });
        }
        return Ok(());
    };

    if target_il > self_il {
        let label = format_window_label(hwnd, target_pid);
        return Err(OptikosError::ElevationBoundaryDenied {
            window_title: label,
        });
    }

    Ok(())
}

/// Builds a human-readable identifier for `hwnd` / `pid` used in UIPI error messages.
///
/// Prefers the non-empty window title from [`read_window_title`], falls back to
/// [`query_process_name`], and finally formats `"pid-<pid>"`.
///
/// # Inputs
/// - `hwnd`: Target Win32 window handle (may be invalid).
/// - `pid`: Owning process ID.
///
/// # Returns
/// - Best available display label for the window or process.
fn format_window_label(hwnd: HWND, pid: u32) -> String {
    let title = if !hwnd.is_invalid() {
        read_window_title(hwnd)
    } else {
        String::new()
    };
    if !title.is_empty() {
        title
    } else {
        query_process_name(pid).unwrap_or_else(|| format!("pid-{pid}"))
    }
}

/// Reads the mandatory integrity-level RID from the primary access token of `pid`.
///
/// Opens `pid` with `PROCESS_QUERY_LIMITED_INFORMATION`, opens its token with
/// `TOKEN_QUERY`, queries `TokenIntegrityLevel` into a dynamically sized buffer, and
/// returns the final sub-authority RID of `TOKEN_MANDATORY_LABEL.Label.Sid`. Closes
/// both process and token handles before returning.
///
/// # Inputs
/// - `pid`: Target Windows process ID.
///
/// # Returns
/// - `Some(u32)` containing the integrity RID (e.g., `0x2000` Medium, `0x3000` High).
/// - `None` if opening the process/token or querying the SID sub-authority fails.
fn process_integrity_rid(pid: u32) -> Option<u32> {
    let proc_handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let mut token_handle = HANDLE::default();
    let opened = unsafe { OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token_handle) }.is_ok();
    unsafe {
        let _ = CloseHandle(proc_handle);
    }
    if !opened {
        return None;
    }

    let mut needed: u32 = 0;
    let _ = unsafe { GetTokenInformation(token_handle, TokenIntegrityLevel, None, 0, &mut needed) };
    if needed == 0 {
        unsafe {
            let _ = CloseHandle(token_handle);
        }
        return None;
    }

    let mut buffer = vec![0u8; usize::try_from(needed).unwrap_or(size_of::<TOKEN_MANDATORY_LABEL>())];
    let ok = unsafe {
        GetTokenInformation(
            token_handle,
            TokenIntegrityLevel,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
        .is_ok();

    let rid = if ok {
        let label = unsafe { &*(buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>()) };
        let sid = label.Label.Sid;
        let count_ptr = unsafe { GetSidSubAuthorityCount(sid) };
        if !count_ptr.is_null() {
            let count = unsafe { *count_ptr };
            if count > 0 {
                let sub_ptr = unsafe { GetSidSubAuthority(sid, u32::from(count - 1)) };
                if !sub_ptr.is_null() {
                    Some(unsafe { *sub_ptr })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    unsafe {
        let _ = CloseHandle(token_handle);
    }
    rid
}

/// Restores (if minimized) and brings `hwnd` to the foreground, using a brief
/// `AttachThreadInput` fallback when Windows foreground-lock timeouts block
/// `SetForegroundWindow`.
///
/// Validates `hwnd` with `IsWindow`, checks UIPI access via [`check_uipi_access`],
/// calls `ShowWindow(hwnd, SW_RESTORE)` when `IsIconic(hwnd)` is true, calls
/// `AllowSetForegroundWindow(ASFW_ANY)`, and attempts `SetForegroundWindow(hwnd)`. If
/// that returns `false`, temporarily attaches the current thread's input queue to
/// both the foreground and target threads, retries `SetForegroundWindow`, and detaches
/// afterward.
///
/// # Inputs
/// - `hwnd`: Target top-level Win32 window handle.
///
/// # Returns
/// - `Ok(())` once activation attempts complete.
/// - `Err(OptikosError::ElementNotFound)` if `hwnd` is invalid.
/// - `Err(OptikosError::ElevationBoundaryDenied)` if blocked by UIPI.
pub fn activate_window(hwnd: HWND) -> OptikosResult<()> {
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(OptikosError::ElementNotFound {
            target: format!("WindowHandle(0x{:x})", hwnd.0 as usize),
        });
    }

    let mut pid: u32 = 0;
    let target_thread = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    check_uipi_access(hwnd, pid)?;

    if unsafe { IsIconic(hwnd) }.as_bool() {
        let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
    }

    let _ = unsafe { AllowSetForegroundWindow(ASFW_ANY) };
    if unsafe { SetForegroundWindow(hwnd) }.as_bool() {
        return Ok(());
    }

    // Attach thread input briefly to bypass foreground lock timeout cleanly.
    let current_thread = unsafe { GetCurrentThreadId() };
    let fg_hwnd = unsafe { GetForegroundWindow() };
    let fg_thread = if !fg_hwnd.is_invalid() {
        unsafe { GetWindowThreadProcessId(fg_hwnd, None) }
    } else {
        0
    };

    let attached_fg = fg_thread != 0
        && fg_thread != current_thread
        && unsafe { AttachThreadInput(current_thread, fg_thread, true) }.as_bool();
    let attached_target = target_thread != 0
        && target_thread != current_thread
        && unsafe { AttachThreadInput(current_thread, target_thread, true) }.as_bool();

    let _ = unsafe { SetForegroundWindow(hwnd) };

    if attached_target {
        let _ = unsafe { AttachThreadInput(current_thread, target_thread, false) };
    }
    if attached_fg {
        let _ = unsafe { AttachThreadInput(current_thread, fg_thread, false) };
    }

    Ok(())
}

/// Minimizes, maximizes, restores, or requests closing of a top-level `HWND`.
///
/// Validates `hwnd` with `IsWindow` and checks UIPI access via [`check_uipi_access`]
/// before calling `ShowWindow` (`SW_MINIMIZE`, `SW_MAXIMIZE`, `SW_RESTORE`) or posting
/// `WM_CLOSE` via `PostMessageW`.
///
/// # Inputs
/// - `hwnd`: Target top-level Win32 window handle.
/// - `action`: [`WindowVisualOp`] describing the desired window state transition.
///
/// # Returns
/// - `Ok(())` once the Win32 request is issued.
/// - `Err(OptikosError::ElementNotFound)` if `hwnd` is invalid.
/// - `Err(OptikosError::ElevationBoundaryDenied)` if blocked by UIPI.
/// - `Err(OptikosError::Driver)` if `PostMessageW(WM_CLOSE)` fails.
pub fn set_window_visual_state(hwnd: HWND, action: WindowVisualOp) -> OptikosResult<()> {
    if hwnd.is_invalid() || !unsafe { IsWindow(Some(hwnd)) }.as_bool() {
        return Err(OptikosError::ElementNotFound {
            target: format!("WindowHandle(0x{:x})", hwnd.0 as usize),
        });
    }

    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    check_uipi_access(hwnd, pid)?;

    match action {
        WindowVisualOp::Minimize => {
            let _ = unsafe { ShowWindow(hwnd, SW_MINIMIZE) };
        }
        WindowVisualOp::Maximize => {
            let _ = unsafe { ShowWindow(hwnd, SW_MAXIMIZE) };
        }
        WindowVisualOp::Restore => {
            let _ = unsafe { ShowWindow(hwnd, SW_RESTORE) };
        }
        WindowVisualOp::Close => {
            unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }
                .map_err(|e| OptikosError::Driver(format!("PostMessageW(WM_CLOSE) failed: {e}")))?;
        }
    }

    Ok(())
}

/// Supported top-level Win32 window visual-state operations passed to
/// [`set_window_visual_state`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowVisualOp {
    /// Calls `ShowWindow(hwnd, SW_MINIMIZE)`.
    Minimize,
    /// Calls `ShowWindow(hwnd, SW_MAXIMIZE)`.
    Maximize,
    /// Calls `ShowWindow(hwnd, SW_RESTORE)`.
    Restore,
    /// Posts `WM_CLOSE` to `hwnd` via `PostMessageW`.
    Close,
}