//! Per-monitor DPI awareness initialization, display enumeration, and Win32
//! physical-to-logical coordinate conversion helpers for Windows.
//!
//! Ensures the process opts into `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2` so Win32
//! and UI Automation APIs report coordinates in physical virtual-desktop pixels rather
//! than DPI-virtualized units.

use std::mem::size_of;
use std::sync::Once;

use optikos_core::geometry::{BoundingBox, DisplayInfo, Point};
use windows::core::BOOL;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, HDC, HMONITOR,
    MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};

/// Baseline Windows screen DPI corresponding to a `1.0` (100%) scaling factor.
const USER_DEFAULT_SCREEN_DPI: f32 = 96.0;
/// Bit flag in `MONITORINFOEXW::monitorInfo.dwFlags` indicating the primary display.
const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

/// One-time initialization guard ensuring `SetProcessDpiAwarenessContext` is invoked
/// at most once per process lifetime.
static DPI_INIT: Once = Once::new();

/// Ensures the current process runs in `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`
/// so Win32 and UIA coordinates are reported in physical virtual-desktop pixels.
///
/// Uses [`DPI_INIT`] (`std::sync::Once`) so `SetProcessDpiAwarenessContext` is only
/// attempted once. Any error is ignored (for example, if a host application already
/// locked in a different DPI awareness context earlier in process startup).
pub fn ensure_per_monitor_v2_dpi() {
    DPI_INIT.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

/// Enumerates all active physical monitors along with their virtual-desktop bounds and
/// effective DPI scale factors.
///
/// Calls [`ensure_per_monitor_v2_dpi`] first, then invokes Win32 `EnumDisplayMonitors`
/// with [`enum_monitor_proc`] to populate a `Vec<DisplayInfo>`.
///
/// # Returns
/// - `Vec<DisplayInfo>` describing each active monitor (device ID, physical/logical
///   [`BoundingBox`], `scale_factor`, and `is_primary` flag).
#[must_use]
pub fn enumerate_displays() -> Vec<DisplayInfo> {
    ensure_per_monitor_v2_dpi();

    let mut displays: Vec<DisplayInfo> = Vec::new();
    let ptr = std::ptr::addr_of_mut!(displays) as isize;

    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitor_proc), LPARAM(ptr));
    }

    displays
}

/// Win32 `EnumDisplayMonitors` callback invoked once per active physical monitor.
///
/// Reads `MONITORINFOEXW` via `GetMonitorInfoW`, computes the effective horizontal DPI
/// scale factor via `GetDpiForMonitor(..., MDT_EFFECTIVE_DPI, ...)` (defaulting to
/// `1.0` on failure), decodes the null-terminated UTF-16 `szDevice` name (falling back
/// to `"display-<n>"` when empty), and appends a [`DisplayInfo`] entry to the
/// `Vec<DisplayInfo>` passed through `lparam`.
///
/// # Inputs
/// - `hmonitor`: Handle to the monitor currently being enumerated.
/// - `_hdc`: Device context handle (unused).
/// - `_lprc`: Clipping rectangle pointer (unused).
/// - `lparam`: Raw pointer (`isize`) to the caller's `&mut Vec<DisplayInfo>`.
///
/// # Returns
/// - `BOOL(1)` (`TRUE`) to continue enumerating remaining monitors.
///
/// # Safety
/// `lparam` must point to a valid, uniquely borrowed `Vec<DisplayInfo>` that outlives
/// the `EnumDisplayMonitors` call.
unsafe extern "system" fn enum_monitor_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let displays = unsafe { &mut *(lparam.0 as *mut Vec<DisplayInfo>) };

    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>()).unwrap_or(0);

    if unsafe { GetMonitorInfoW(hmonitor, std::ptr::addr_of_mut!(info).cast()) }.as_bool() {
        let rc = info.monitorInfo.rcMonitor;
        let width = u32::try_from(rc.right.saturating_sub(rc.left)).unwrap_or(0);
        let height = u32::try_from(rc.bottom.saturating_sub(rc.top)).unwrap_or(0);

        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        let scale_factor = if unsafe {
            GetDpiForMonitor(hmonitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y)
        }
            .is_ok()
            && dpi_x > 0
        {
            (dpi_x as f32) / USER_DEFAULT_SCREEN_DPI
        } else {
            1.0
        };

        let end = info
            .szDevice
            .iter()
            .position(|&ch| ch == 0)
            .unwrap_or(info.szDevice.len());
        let id = String::from_utf16_lossy(&info.szDevice[..end]);
        let is_primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY_FLAG) != 0;

        displays.push(DisplayInfo {
            id: if id.is_empty() {
                format!("display-{}", displays.len() + 1)
            } else {
                id
            },
            bounds: BoundingBox::from_physical(rc.left, rc.top, width, height, scale_factor),
            scale_factor,
            is_primary,
        });
    }

    BOOL(1)
}

/// Returns the effective DPI scale factor (`1.0` = 96 DPI) for the window `hwnd`.
///
/// Ensures Per-Monitor v2 DPI awareness, then queries `GetDpiForWindow(hwnd)`. If that
/// returns `0`, falls back to resolving the monitor containing `hwnd` via
/// `MonitorFromWindow(..., MONITOR_DEFAULTTOPRIMARY)` and calling
/// [`scale_factor_for_monitor`]. Returns `1.0` when `hwnd` is invalid.
///
/// # Inputs
/// - `hwnd`: Target Win32 window handle.
///
/// # Returns
/// - Effective DPI scale factor (`dpi / 96.0`), or `1.0` on invalid handle or failure.
#[must_use]
pub fn scale_factor_for_window(hwnd: HWND) -> f32 {
    ensure_per_monitor_v2_dpi();

    if !hwnd.is_invalid() {
        let dpi = unsafe { GetDpiForWindow(hwnd) };
        if dpi > 0 {
            return (dpi as f32) / USER_DEFAULT_SCREEN_DPI;
        }
        let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY) };
        return scale_factor_for_monitor(hmon);
    }

    1.0
}

/// Returns the effective DPI scale factor (`1.0` = 96 DPI) for the monitor containing
/// the physical screen coordinate `point`.
///
/// Ensures Per-Monitor v2 DPI awareness, resolves the monitor via
/// `MonitorFromPoint(..., MONITOR_DEFAULTTOPRIMARY)`, and delegates to
/// [`scale_factor_for_monitor`].
///
/// # Inputs
/// - `point`: Physical screen coordinate [`Point`].
///
/// # Returns
/// - Effective DPI scale factor (`dpi / 96.0`), or `1.0` if querying DPI fails.
#[must_use]
pub fn scale_factor_at_point(point: Point) -> f32 {
    ensure_per_monitor_v2_dpi();

    let pt = POINT {
        x: point.x,
        y: point.y,
    };
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY) };
    scale_factor_for_monitor(hmon)
}

/// Queries the effective horizontal DPI scale factor (`1.0` = 96 DPI) for monitor
/// handle `hmon` via `GetDpiForMonitor(..., MDT_EFFECTIVE_DPI, ...)`.
///
/// # Inputs
/// - `hmon`: Win32 `HMONITOR` handle.
///
/// # Returns
/// - `(dpi_x as f32) / 96.0` on success with a positive `dpi_x`; `1.0` otherwise.
pub fn scale_factor_for_monitor(hmon: HMONITOR) -> f32 {
    let mut dpi_x: u32 = 96;
    let mut dpi_y: u32 = 96;
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_x > 0
    {
        (dpi_x as f32) / USER_DEFAULT_SCREEN_DPI
    } else {
        1.0
    }
}

/// Converts a Win32 `RECT` in physical pixels into a DPI-aware [`BoundingBox`].
///
/// Computes non-negative `width` and `height` using saturating subtraction (clamped to
/// `0` if inverted) and delegates to [`BoundingBox::from_physical`].
///
/// # Inputs
/// - `rect`: Win32 rectangle in physical virtual-desktop pixels.
/// - `scale_factor`: Effective DPI scale factor (`1.0` = 96 DPI) for the monitor
///   hosting `rect`.
///
/// # Returns
/// - DPI-aware [`BoundingBox`] with both physical and logical coordinates populated.
#[must_use]
pub fn rect_to_bounding_box(rect: RECT, scale_factor: f32) -> BoundingBox {
    let width = u32::try_from(rect.right.saturating_sub(rect.left)).unwrap_or(0);
    let height = u32::try_from(rect.bottom.saturating_sub(rect.top)).unwrap_or(0);
    BoundingBox::from_physical(rect.left, rect.top, width, height, scale_factor)
}