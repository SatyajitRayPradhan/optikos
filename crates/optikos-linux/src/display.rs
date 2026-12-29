//! Linux display server detection (`X11` vs. `Wayland` vs. `Headless`), monitor/DPI
//! topology discovery, deterministic window handle hashing, and `/proc` process name
//! lookup.
//!
//! Uses `x11rb` `XRandR` queries on X11 sessions and falls back to toolkit environment
//! scale variables (`GDK_SCALE`, `QT_SCALE_FACTOR`, `ELM_SCALE`) with a default
//! `1920x1080` primary display on Wayland or headless environments.

use optikos_core::geometry::{BoundingBox, DisplayInfo};
use xxhash_rust::xxh3::xxh3_64;

/// Active Linux graphical display session protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    /// X11 display server session (`XDG_SESSION_TYPE=x11` or `DISPLAY` set).
    X11,
    /// Wayland compositor session (`XDG_SESSION_TYPE=wayland` or `WAYLAND_DISPLAY` set).
    Wayland,
    /// No graphical display server detected in the environment.
    Headless,
}

impl SessionKind {
    /// Detects the active Linux display session kind from environment variables.
    ///
    /// Checks `XDG_SESSION_TYPE` first (ASCII case-insensitive `"wayland"` or `"x11"`), then
    /// falls back to the presence of `WAYLAND_DISPLAY` and `DISPLAY`. Returns
    /// [`SessionKind::Headless`] if none match.
    ///
    /// # Returns
    /// - The detected [`SessionKind`].
    #[must_use]
    pub fn detect() -> Self {
        if let Ok(session_type) = std::env::var("XDG_SESSION_TYPE") {
            match session_type.trim().to_ascii_lowercase().as_str() {
                "wayland" => return Self::Wayland,
                "x11" => return Self::X11,
                _ => {}
            }
        }
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return Self::Wayland;
        }
        if std::env::var_os("DISPLAY").is_some() {
            return Self::X11;
        }
        Self::Headless
    }
}

/// Computes a deterministic 64-bit `window_id` from an AT-SPI2
/// `(bus_name, object_path)` pair using `XXH3_64`.
///
/// Concatenates `bus_name`, `b':'`, and `object_path` into a contiguous buffer before
/// hashing with `xxh3_64`.
///
/// # Inputs
/// - `bus_name`: AT-SPI2 D-Bus connection name owning the window.
/// - `object_path`: AT-SPI2 D-Bus object path of the window.
///
/// # Returns
/// - A deterministic 64-bit window identifier (`u64`).
#[must_use]
pub fn compute_window_id(bus_name: &str, object_path: &str) -> u64 {
    let mut buf = Vec::with_capacity(bus_name.len() + 1 + object_path.len());
    buf.extend_from_slice(bus_name.as_bytes());
    buf.push(b':');
    buf.extend_from_slice(object_path.as_bytes());
    xxh3_64(&buf)
}

/// Resolves the normalized executable name for a Linux `pid` via `/proc/<pid>/comm`.
///
/// Returns `"unknown"` when `pid == 0`. On Linux, reads and trims `/proc/<pid>/comm`; if
/// unavailable, empty, or running on a non-Linux host, falls back to `"pid-<pid>"`.
///
/// # Inputs
/// - `pid`: OS process ID to resolve.
///
/// # Returns
/// - Resolved process name `String`.
#[must_use]
pub fn resolve_process_name(pid: u32) -> String {
    if pid == 0 {
        return "unknown".into();
    }
    #[cfg(target_os = "linux")]
    {
        let comm_path = format!("/proc/{pid}/comm");
        if let Ok(raw) = std::fs::read_to_string(comm_path) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
    }
    format!("pid-{pid}")
}

/// Reads the configured desktop UI scale factor from standard toolkit environment
/// variables (`GDK_SCALE`, `QT_SCALE_FACTOR`, `ELM_SCALE`), falling back to `1.0`.
///
/// Accepts the first variable whose trimmed value parses as a positive, finite `f32`.
///
/// # Returns
/// - Detected UI scale factor (`f32`), or `1.0` if unset or invalid.
#[must_use]
pub fn detect_env_scale_factor() -> f32 {
    for var in ["GDK_SCALE", "QT_SCALE_FACTOR", "ELM_SCALE"] {
        if let Ok(val) = std::env::var(var) {
            if let Ok(parsed) = val.trim().parse::<f32>() {
                if parsed > 0.0 && parsed.is_finite() {
                    return parsed;
                }
            }
        }
    }
    1.0
}

/// Queries active monitor geometry and DPI scaling across X11 (`XRandR`) or
/// Wayland/fallback environments.
///
/// On Linux X11 sessions, invokes `query_x11_randr_displays()` and returns its result if
/// non-empty. Otherwise returns a single primary `1920x1080` fallback display named
/// `"linux-display-0"` scaled by [`detect_env_scale_factor`].
///
/// # Inputs
/// - `session`: Active [`SessionKind`].
///
/// # Returns
/// - Non-empty `Vec<DisplayInfo>` describing the active monitor topology.
#[must_use]
pub fn query_displays(session: SessionKind) -> Vec<DisplayInfo> {
    #[cfg(target_os = "linux")]
    {
        if session == SessionKind::X11 {
            if let Some(x11_displays) = query_x11_randr_displays() {
                if !x11_displays.is_empty() {
                    return x11_displays;
                }
            }
        }
    }

    let _ = session;
    let scale = detect_env_scale_factor();
    vec![DisplayInfo {
        id: "linux-display-0".into(),
        bounds: BoundingBox::from_physical(0, 0, 1920, 1080, scale),
        scale_factor: scale,
        is_primary: true,
    }]
}

/// Resolves the effective display `scale_factor` covering physical point `(x, y)`.
///
/// Returns the `scale_factor` of the first [`DisplayInfo`] whose bounds contain `(x, y)`.
/// If no display contains the point, falls back to the primary display's `scale_factor`,
/// or [`detect_env_scale_factor`] if no primary display is present.
///
/// # Inputs
/// - `displays`: Slice of active [`DisplayInfo`] entries.
/// - `x`: Physical horizontal coordinate.
/// - `y`: Physical vertical coordinate.
///
/// # Returns
/// - Effective DPI scale factor (`f32`).
#[must_use]
pub fn scale_factor_at(displays: &[DisplayInfo], x: i32, y: i32) -> f32 {
    for disp in displays {
        if disp.bounds.contains_point(x, y) {
            return disp.scale_factor;
        }
    }
    displays
        .iter()
        .find(|d| d.is_primary)
        .map_or_else(detect_env_scale_factor, |d| d.scale_factor)
}

/// Enumerates connected X11 outputs and CRTC geometries via `x11rb`'s `XRandR`
/// extension.
///
/// Connects to the default X11 display, fetches current screen resources and the primary
/// output, and skips disconnected outputs or zero-sized CRTCs. When
/// `detect_env_scale_factor()` is `1.0` and physical width (`mm_width`) is reported,
/// computes approximate DPI and promotes `scale` to `2.0` (`>= 168 DPI`) or `1.5`
/// (`>= 132 DPI`). Uses the output name as `id`, falling back to `"x11-output-<id>"`.
///
/// # Returns
/// - `Some(Vec<DisplayInfo>)` on a successful X11 `XRandR` query, or `None` if connecting
///   to X11 or fetching screen resources fails.
#[cfg(target_os = "linux")]
fn query_x11_randr_displays() -> Option<Vec<DisplayInfo>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::ConnectionExt as RandrExt;

    let (conn, screen_num) = x11rb::connect(None).ok()?;
    let screen = conn.setup().roots.get(screen_num)?;
    let root = screen.root;
    let env_scale = detect_env_scale_factor();

    let res = conn.randr_get_screen_resources_current(root).ok()?.reply().ok()?;
    let primary_output = conn
        .randr_get_output_primary(root)
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.output)
        .unwrap_or(0);

    let mut displays = Vec::new();
    for &output in &res.outputs {
        let Ok(out_cookie) = conn.randr_get_output_info(output, res.config_timestamp) else {
            continue;
        };
        let Ok(out_info) = out_cookie.reply() else {
            continue;
        };
        if out_info.crtc == 0 || out_info.connection != x11rb::protocol::randr::Connection::CONNECTED {
            continue;
        }
        let Ok(crtc_cookie) = conn.randr_get_crtc_info(out_info.crtc, res.config_timestamp) else {
            continue;
        };
        let Ok(crtc) = crtc_cookie.reply() else {
            continue;
        };
        if crtc.width == 0 || crtc.height == 0 {
            continue;
        }

        // Compute physical DPI scale if mm reported.
        let mut scale = env_scale;
        if (env_scale - 1.0).abs() < f32::EPSILON && out_info.mm_width > 0 {
            let dpi = (f32::from(crtc.width) * 25.4) / (out_info.mm_width as f32);
            if dpi >= 168.0 {
                scale = 2.0;
            } else if dpi >= 132.0 {
                scale = 1.5;
            }
        }

        let name = String::from_utf8_lossy(&out_info.name).into_owned();
        let id = if name.is_empty() {
            format!("x11-output-{output}")
        } else {
            name
        };

        displays.push(DisplayInfo {
            id,
            bounds: BoundingBox::from_physical(
                i32::from(crtc.x),
                i32::from(crtc.y),
                u32::from(crtc.width),
                u32::from(crtc.height),
                scale,
            ),
            scale_factor: scale,
            is_primary: output == primary_output || displays.is_empty(),
        });
    }

    Some(displays)
}

/// Unit tests verifying deterministic `window_id` hashing and multi-monitor
/// `scale_factor_at` resolution.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies [`compute_window_id`] returns identical hashes for the same
    /// `(bus_name, object_path)` pair and distinct hashes when the object path differs.
    #[test]
    fn compute_window_id_is_deterministic_and_distinct() {
        let id1 = compute_window_id(":1.42", "/org/a11y/atspi/accessible/10");
        let id2 = compute_window_id(":1.42", "/org/a11y/atspi/accessible/10");
        let id3 = compute_window_id(":1.42", "/org/a11y/atspi/accessible/11");
        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }

    /// Verifies [`scale_factor_at`] selects the matching monitor's scale factor (`1.0` on
    /// primary, `2.0` on HiDPI) and falls back to the primary display for out-of-bounds
    /// coordinates `(-100, -100)`.
    #[test]
    fn scale_factor_at_matches_monitor_bounds() {
        let displays = vec![
            DisplayInfo {
                id: "primary".into(),
                bounds: BoundingBox::from_physical(0, 0, 1920, 1080, 1.0),
                scale_factor: 1.0,
                is_primary: true,
            },
            DisplayInfo {
                id: "hidpi".into(),
                bounds: BoundingBox::from_physical(1920, 0, 3840, 2160, 2.0),
                scale_factor: 2.0,
                is_primary: false,
            },
        ];

        assert_eq!(scale_factor_at(&displays, 500, 500), 1.0);
        assert_eq!(scale_factor_at(&displays, 2500, 400), 2.0);
        assert_eq!(scale_factor_at(&displays, -100, -100), 1.0);
    }
}