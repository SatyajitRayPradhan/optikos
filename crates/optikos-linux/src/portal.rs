//! Wayland XDG Desktop Portal backend (`org.freedesktop.portal.RemoteDesktop` and
//! `org.freedesktop.portal.InputCapture`) over `zbus` blocking IPC.
//!
//! Provides platform-agnostic entry points for probing Wayland portal availability and
//! requesting a `RemoteDesktop` session. On non-Linux hosts, returns default/diagnostic
//! status or [`OptikosError::UnsupportedOnPlatform`].

use optikos_core::error::{OptikosError, OptikosResult};

/// Capability probe result describing Wayland XDG Desktop Portal availability and
/// interface versions for input synthesis.
#[derive(Debug, Clone, Default)]
pub struct WaylandPortalStatus {
    /// `true` if `org.freedesktop.portal.RemoteDesktop` is exposed on the session bus.
    pub remote_desktop_available: bool,
    /// `true` if `org.freedesktop.portal.InputCapture` is exposed on the session bus.
    pub input_capture_available: bool,
    /// Reported `version` property of `org.freedesktop.portal.RemoteDesktop` (`0` if
    /// unavailable).
    pub remote_desktop_version: u32,
    /// Reported `version` property of `org.freedesktop.portal.InputCapture` (`0` if
    /// unavailable).
    pub input_capture_version: u32,
    /// Human-readable diagnostic messages explaining missing portals or connection
    /// failures.
    pub diagnostics: Vec<String>,
}

/// Probes the session D-Bus for `org.freedesktop.portal.RemoteDesktop` and
/// `org.freedesktop.portal.InputCapture` availability and interface versions.
///
/// Delegates to `linux_impl::probe` on Linux targets. On non-Linux hosts, returns a
/// default [`WaylandPortalStatus`] with a diagnostic noting Linux-only availability.
///
/// # Returns
/// - [`WaylandPortalStatus`] populated with availability flags, versions, and
///   diagnostics.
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

/// Opens a `RemoteDesktop` portal session on Wayland, returning the D-Bus request object
/// path if accepted by the portal.
///
/// Delegates to `linux_impl::create_remote_desktop_session` on Linux targets. On
/// non-Linux hosts, returns [`OptikosError::UnsupportedOnPlatform`].
///
/// # Returns
/// - `Ok(String)` containing the D-Bus request object path returned by
///   `RemoteDesktop.CreateSession`.
/// - `Err(OptikosError)` on D-Bus failure or non-Linux hosts.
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

/// Linux-only blocking `zbus` implementation of XDG Desktop Portal probing and
/// `RemoteDesktop.CreateSession`.
#[cfg(target_os = "linux")]
mod linux_impl {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicU64, Ordering};

    use optikos_core::error::{OptikosError, OptikosResult};
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, Value};

    use super::WaylandPortalStatus;

    /// Well-known D-Bus destination for the XDG Desktop Portal service.
    const PORTAL_DEST: &str = "org.freedesktop.portal.Desktop";
    /// D-Bus object path exposing XDG Desktop Portal interfaces.
    const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
    /// D-Bus interface name for the Wayland `RemoteDesktop` portal.
    const IFACE_REMOTE_DESKTOP: &str = "org.freedesktop.portal.RemoteDesktop";
    /// D-Bus interface name for the Wayland `InputCapture` portal.
    const IFACE_INPUT_CAPTURE: &str = "org.freedesktop.portal.InputCapture";

    /// Monotonic counter used to generate unique `handle_token` and
    /// `session_handle_token` values for portal requests.
    static TOKEN_SEQ: AtomicU64 = AtomicU64::new(1);

    /// Connects to the D-Bus session bus and reads the `version` property on both
    /// `org.freedesktop.portal.RemoteDesktop` and `org.freedesktop.portal.InputCapture`.
    ///
    /// Records diagnostic messages if the session bus cannot be reached or if neither
    /// interface is exposed.
    ///
    /// # Returns
    /// - Populated [`WaylandPortalStatus`].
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

    /// Connects to the D-Bus session bus and invokes
    /// `org.freedesktop.portal.RemoteDesktop.CreateSession` with unique `handle_token` and
    /// `session_handle_token` options derived from `TOKEN_SEQ`.
    ///
    /// # Returns
    /// - `Ok(String)` containing the returned D-Bus request object path.
    /// - `Err(OptikosError::Driver)` if session bus connection, proxy creation, or
    ///   `CreateSession` fails.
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