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

const USER_DEFAULT_SCREEN_DPI: f32 = 96.0;
const MONITORINFOF_PRIMARY_FLAG: u32 = 1;

static DPI_INIT: Once = Once::new();

/// Ensures the current process runs in `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`
/// so all Win32 and UIA coordinates are reported in physical virtual-desktop pixels (SPEC §7.4.A).
pub fn ensure_per_monitor_v2_dpi() {
    DPI_INIT.call_once(|| unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    });
}

/// Enumerates all active physical monitors and their effective DPI scale factors (SPEC §3.4.A, §7.4).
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

/// Returns the effective DPI scale factor (`1.0` = 96 DPI) for `hwnd`.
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

/// Returns the effective DPI scale factor (`1.0` = 96 DPI) at physical screen `point`.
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

/// Converts a Win32 `RECT` in physical pixels into a DPI-aware `BoundingBox`.
#[must_use]
pub fn rect_to_bounding_box(rect: RECT, scale_factor: f32) -> BoundingBox {
    let width = u32::try_from(rect.right.saturating_sub(rect.left)).unwrap_or(0);
    let height = u32::try_from(rect.bottom.saturating_sub(rect.top)).unwrap_or(0);
    BoundingBox::from_physical(rect.left, rect.top, width, height, scale_factor)
}