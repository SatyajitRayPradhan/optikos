//! Wayland XDG Desktop Portal backend (`org.freedesktop.portal.RemoteDesktop` /
//! `org.freedesktop.portal.InputCapture`) over `zbus` blocking IPC (SPEC §10.2.B).

use optikos_core::error::{OptikosError, OptikosResult};

/// Capability probe result for Wayland portal-backed input synthesis.
#[derive(Debug, Clone, Default)]
pub struct WaylandPortalStatus {
    pub remote_desktop_available: bool,
    pub input_capture_available: bool,
    pub remote_desktop_version: u32,
    pub input_capture_version: u32,
    pub diagnostics: Vec<String>,
}

/// Probes the session D-Bus for `org.freedesktop.portal.RemoteDesktop` and
/// `org.freedesktop.portal.InputCapture` availability and interface versions.
#[must_use]
pub fn probe_wayland_portals() -> WaylandPortalStatus {
    #[cfg(target_os = "linux")]
    {
        return linux_impl::probe();
    }
    #[cfg(not(target_os = "linux"))]
    {
        WaylandPortalStatus {
            diagnostics: vec!["Wayland XDG Desktop Portals are only available on Linux".into()],
            ..WaylandPortalStatus::default()
        }
    }
}

/// Opens a `RemoteDesktop` portal session on Wayland, returning the session object path
/// if the compositor grants one.
pub fn create_remote_desktop_session() -> OptikosResult<String> {
    #[cfg(target_os = "linux")]
    {
        return linux_impl::create_remote_desktop_session();
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "RemoteDesktop.CreateSession".into(),
            reason: "Wayland XDG Desktop Portals are only available on Linux".into(),
        })
    }
}

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    use optikos_core::error::{OptikosError, OptikosResult};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, Value};

    use super::WaylandPortalStatus;

    const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    const IFACE_REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
    const IFACE_INPUT_CAPTURE: &str = "org.freedesktop.portal.InputCapture";

    static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

    pub fn probe() -> WaylandPortalStatus {
        let mut status = WaylandPortalStatus::default();
        let Ok(conn) = Connection::session() else {
            status
                .diagnostics
                .push("failed to connect to D-Bus session bus for Wayland portal probe".into());
            return status;
        };

        if let Ok(rd) = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, IFACE_REMOTE_DESKTOP) {
            if let Ok(ver) = rd.get_property::<u32>("version") {
                status.remote_desktop_available = true;
                status.remote_desktop_version = ver;
            }
        }
        if let Ok(ic) = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, IFACE_INPUT_CAPTURE) {
            if let Ok(ver) = ic.get_property::<u32>("version") {
                status.input_capture_available = true;
                status.input_capture_version = ver;
            }
        }

        if !status.remote_desktop_available && !status.input_capture_available {
            status.diagnostics.push(
                "xdg-desktop-portal RemoteDesktop/InputCapture interfaces not exposed on session bus"
                    .into(),
            );
        }

        status
    }

    pub fn create_remote_desktop_session() -> OptikosResult<String> {
        let conn = Connection::session()
            .map_err(|e| OptikosError::Driver(format!("D-Bus session connect failed: {e}")))?;
        let rd = Proxy::new(&conn, PORTAL_DEST, PORTAL_PATH, IFACE_REMOTE_DESKTOP).map_err(|e| {
            OptikosError::Driver(format!("RemoteDesktop portal proxy failed: {e}"))
        })?;

        let seq = TOKEN_SEQ.fetch_add(1, Ordering::Relaxed);
        let req_token = format!("optikos_req_{seq}");
        let sess_token = format!("optikos_sess_{seq}");

        let mut options: HashMap<&str, Value<'_>> = HashMap::new();
        options.insert("handle_token", Value::from(req_token.as_str()));
        options.insert("session_handle_token", Value::from(sess_token.as_str()));

        let request_path: OwnedObjectPath =
            rd.call("CreateSession", &(options,)).map_err(|e| {
                OptikosError::Driver(format!("RemoteDesktop.CreateSession failed: {e}"))
            })?;

        Ok(request_path.as_str().to_owned())
    }
}