//! `optikos-win` — Native Windows UI Automation (COM/UIA) and Win32
//! `PlatformDriver` backend for the Optikos deterministic UI perception and actuation
//! engine.
//!
//! On Windows targets, re-exports the real [`WindowsDriver`] and all platform
//! submodules (`dpi`, `driver`, `events`, `input`, `mta_worker`, `tree`, `uia_map`,
//! `window`). On non-Windows targets, exposes a stub [`WindowsDriver`] whose methods
//! return [`optikos_core::error::OptikosError::UnsupportedOnPlatform`] so
//! cross-platform workspaces check and compile cleanly.

/// Per-monitor DPI scaling and physical/logical geometry conversion helpers.
#[cfg(windows)]
pub mod dpi;
/// High-level [`WindowsDriver`] implementation of `optikos_core::driver::PlatformDriver`.
#[cfg(windows)]
pub mod driver;
/// UI Automation event subscription and background event-stream publisher.
#[cfg(windows)]
pub mod events;
/// Win32 hardware input synthesis (`SendInput`) for mouse, scroll, and keyboard actions.
#[cfg(windows)]
pub mod input;
/// Dedicated Multi-Threaded Apartment (MTA) COM worker thread for executing UIA calls safely.
#[cfg(windows)]
pub mod mta_worker;
/// UI Automation tree traversal, snapshot capture, and handle caching.
#[cfg(windows)]
pub mod tree;
/// Mapping of Windows UIA control types and patterns to canonical `optikos_core` roles and capabilities.
#[cfg(windows)]
pub mod uia_map;
/// Win32 window enumeration, display inspection, and window lifecycle helpers.
#[cfg(windows)]
pub mod window;

/// Re-exports the native Windows [`driver::WindowsDriver`] at the crate root.
#[cfg(windows)]
pub use driver::WindowsDriver;

/// Non-Windows placeholder module providing a stub [`WindowsDriver`] that compiles
/// cleanly on Linux and macOS and fails gracefully at runtime with
/// [`OptikosError::UnsupportedOnPlatform`].
#[cfg(not(windows))]
mod stub {
    use optikos_core::action::{Action, ActionOptions, ActionOutcome};
    use optikos_core::driver::{PermissionReport, PlatformDriver};
    use optikos_core::error::{OptikosError, OptikosResult};
    use optikos_core::event::{EventFilter, EventStream};
    use optikos_core::geometry::Point;
    use optikos_core::node::UiNode;
    use optikos_core::query::SelectorQuery;
    use optikos_core::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};

    /// Stub driver compiled on non-Windows targets so cross-platform workspaces check
    /// cleanly without Windows SDK dependencies.
    #[derive(Debug, Default)]
    pub struct WindowsDriver;

    impl WindowsDriver {
        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` naming the current OS and
        ///   `"WindowsDriver::new"`.
        pub fn new() -> OptikosResult<Self> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::new".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }
    }

    /// Non-Windows stub implementation of [`PlatformDriver`].
    ///
    /// Reports `"windows"` from [`Self::platform_name`] and returns
    /// [`OptikosError::UnsupportedOnPlatform`] from every operational method.
    impl PlatformDriver for WindowsDriver {
        /// Returns the static driver identifier `"windows"`.
        ///
        /// # Returns
        /// - `"windows"` regardless of the host OS compiling the stub.
        fn platform_name(&self) -> &'static str {
            "windows"
        }

        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` for
        ///   `"WindowsDriver::check_permissions"`.
        fn check_permissions(&self) -> OptikosResult<PermissionReport> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::check_permissions".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Inputs
        /// - `_scope`: Ignored [`CaptureScope`].
        /// - `_options`: Ignored [`SnapshotOptions`].
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` for
        ///   `"WindowsDriver::capture_snapshot"`.
        fn capture_snapshot(
            &self,
            _scope: &CaptureScope,
            _options: &SnapshotOptions,
        ) -> OptikosResult<UiSnapshot> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::capture_snapshot".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Inputs
        /// - `_scope`: Ignored [`CaptureScope`].
        /// - `_query`: Ignored [`SelectorQuery`].
        /// - `_options`: Ignored [`SnapshotOptions`].
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` for `"WindowsDriver::query_nodes"`.
        fn query_nodes(
            &self,
            _scope: &CaptureScope,
            _query: &SelectorQuery,
            _options: &SnapshotOptions,
        ) -> OptikosResult<Vec<UiNode>> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::query_nodes".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Inputs
        /// - `_action`: Ignored [`Action`].
        /// - `_options`: Ignored [`ActionOptions`].
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` for
        ///   `"WindowsDriver::execute_action"`.
        fn execute_action(
            &self,
            _action: &Action,
            _options: &ActionOptions,
        ) -> OptikosResult<ActionOutcome> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::execute_action".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Inputs
        /// - `_point`: Ignored screen coordinate [`Point`].
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` for `"WindowsDriver::hit_test"`.
        fn hit_test(&self, _point: Point) -> OptikosResult<Option<UiNode>> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::hit_test".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

        /// Always returns [`OptikosError::UnsupportedOnPlatform`] on non-Windows targets.
        ///
        /// # Inputs
        /// - `_filter`: Ignored [`EventFilter`].
        ///
        /// # Returns
        /// - `Err(OptikosError::UnsupportedOnPlatform)` for
        ///   `"WindowsDriver::subscribe_events"`.
        fn subscribe_events(&self, _filter: EventFilter) -> OptikosResult<EventStream> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::subscribe_events".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }
    }
}

/// Re-exports the non-Windows stub [`stub::WindowsDriver`] at the crate root.
#[cfg(not(windows))]
pub use stub::WindowsDriver;

/// Windows-only unit tests verifying UIA role mapping, DPI bounding-box conversion,
/// and COM/UIA driver initialization.
#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use optikos_core::driver::PlatformDriver;
    use optikos_core::role::Role;
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::Accessibility::{
        UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_EditControlTypeId,
        UIA_WindowControlTypeId,
    };

    /// Verifies that `uia_map::map_control_type_to_role` maps core Windows UIA control
    /// type IDs (`Button`, `CheckBox`, single-line and multi-line `Edit`, and `Window`)
    /// to their expected canonical [`Role`] variants.
    #[test]
    fn maps_core_uia_control_types_accurately() {
        assert_eq!(
            uia_map::map_control_type_to_role(UIA_ButtonControlTypeId, false),
            Role::Button
        );
        assert_eq!(
            uia_map::map_control_type_to_role(UIA_CheckBoxControlTypeId, false),
            Role::CheckBox
        );
        assert_eq!(
            uia_map::map_control_type_to_role(UIA_EditControlTypeId, false),
            Role::TextField
        );
        assert_eq!(
            uia_map::map_control_type_to_role(UIA_EditControlTypeId, true),
            Role::TextArea
        );
        assert_eq!(
            uia_map::map_control_type_to_role(UIA_WindowControlTypeId, false),
            Role::Window
        );
    }

    /// Verifies that `dpi::rect_to_bounding_box` preserves physical pixel coordinates and
    /// dimensions while dividing origin coordinates by a `1.5` DPI scale factor to compute
    /// logical coordinates.
    #[test]
    fn converts_physical_rect_to_logical_bounding_box() {
        let rect = RECT {
            left: 150,
            top: 300,
            right: 450,
            bottom: 600,
        };
        let bbox = dpi::rect_to_bounding_box(rect, 1.5);
        assert_eq!(bbox.x, 150);
        assert_eq!(bbox.y, 300);
        assert_eq!(bbox.width, 300);
        assert_eq!(bbox.height, 300);
        assert!((bbox.logical_x - 100.0).abs() < f32::EPSILON);
        assert!((bbox.logical_y - 200.0).abs() < f32::EPSILON);
    }

    /// Verifies that [`WindowsDriver::new`] initializes COM/UIA successfully, reports
    /// `"windows"` as its platform name, and returns a [`PermissionReport`] with both
    /// `accessibility_granted` and `input_injection_available` set to `true`.
    #[test]
    fn initializes_windows_driver_and_checks_permissions() {
        let driver = WindowsDriver::new().expect("WindowsDriver::new should initialize COM/UIA");
        assert_eq!(driver.platform_name(), "windows");
        let report = driver.check_permissions().unwrap();
        assert_eq!(report.platform, "windows");
        assert!(report.accessibility_granted);
        assert!(report.input_injection_available);
    }
}