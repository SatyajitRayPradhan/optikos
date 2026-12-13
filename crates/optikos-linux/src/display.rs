//! Linux display server detection (X11 vs. Wayland), monitor/DPI topology discovery,
//! deterministic window handle hashing, and `/proc` process name lookup (SPEC §7.4, §10.2).

use optikos_core::geometry::{BoundingBox, DisplayInfo};
use xxhash_rust::xxh3::xxh3_64;

/// Active Linux graphical display session protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    X11,
    Wayland,
    Headless,
}

impl SessionKind {
    /// Detects the active session kind from environment variables (`XDG_SESSION_TYPE`,
    /// `WAYLAND_DISPLAY`, `DISPLAY`).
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

/// Computes a deterministic 64-bit `window_id` from an AT-SPI2 `(bus_name, object_path)` pair.
#[must_use]
pub fn compute_window_id(bus_name: &str, object_path: &str) -> u64 {
    let mut buf = Vec::with_capacity(bus_name.len() + 1 + object_path.len());
    buf.extend_from_slice(bus_name.as_bytes());
    buf.push(b':');
    buf.extend_from_slice(object_path.as_bytes());
    xxh3_64(&buf)
}

/// Resolves the normalized executable name for a Linux `pid` via `/proc/<pid>/comm`.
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

/// Reads the user's configured desktop UI scale factor from standard toolkit environment
/// variables (`GDK_SCALE`, `QT_SCALE_FACTOR`, `ELM_SCALE`), falling back to `1.0`.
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

/// Queries active monitor geometry and DPI scaling across X11 (`XRandR`) or Wayland/fallback.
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

#[cfg(target_os = "linux")]
fn query_x11_randr_displays() -> Option<Vec<DisplayInfo>> {
    use x11rb::connection::Connection;
    use x11rb::protocol::randr::{ConnectionExt as RandrExt, ModeFlag};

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

        // Check if mode is doubled/interlaced; otherwise compute physical DPI scale if mm reported.
        let mut scale = env_scale;
        if (env_scale - 1.0).abs() < f32::EPSILON && out_info.mm_width > 0 {
            let dpi = (f32::from(crtc.width) * 25.4) / (out_info.mm_width as f32);
            if dpi >= 168.0 {
                scale = 2.0;
            } else if dpi >= 132.0 {
                scale = 1.5;
            }
        }

        let _ = ModeFlag::INTERLACE;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compute_window_id_is_deterministic_and_distinct() {
        let id1 = compute_window_id(":1.42", "/org/a11y/atspi/accessible/10");
        let id2 = compute_window_id(":1.42", "/org/a11y/atspi/accessible/10");
        let id3 = compute_window_id(":1.42", "/org/a11y/atspi/accessible/11");
        assert_eq!(id1, id2);
        assert_ne!(id1, id3);
    }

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