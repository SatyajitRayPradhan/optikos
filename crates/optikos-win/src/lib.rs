//! `optikos-win` — Native Windows UI Automation (COM/UIA) and Win32 `PlatformDriver`
//! backend for the Optikos deterministic UI perception and actuation engine (SPEC §10.1).

#[cfg(windows)]
pub mod dpi;
#[cfg(windows)]
pub mod driver;
#[cfg(windows)]
pub mod events;
#[cfg(windows)]
pub mod input;
#[cfg(windows)]
pub mod mta_worker;
#[cfg(windows)]
pub mod tree;
#[cfg(windows)]
pub mod uia_map;
#[cfg(windows)]
pub mod window;

#[cfg(windows)]
pub use driver::WindowsDriver;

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

    /// Stub driver compiled on non-Windows targets so cross-platform workspaces check cleanly.
    #[derive(Debug, Default)]
    pub struct WindowsDriver;

    impl WindowsDriver {
        pub fn new() -> OptikosResult<Self> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::new".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }
    }

    impl PlatformDriver for WindowsDriver {
        fn platform_name(&self) -> &'static str {
            "windows"
        }

        fn check_permissions(&self) -> OptikosResult<PermissionReport> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::check_permissions".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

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

        fn hit_test(&self, _point: Point) -> OptikosResult<Option<UiNode>> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::hit_test".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }

        fn subscribe_events(&self, _filter: EventFilter) -> OptikosResult<EventStream> {
            Err(OptikosError::UnsupportedOnPlatform {
                platform: std::env::consts::OS,
                operation: "WindowsDriver::subscribe_events".into(),
                reason: "Windows UI Automation (optikos-win) requires Windows".into(),
            })
        }
    }
}

#[cfg(not(windows))]
pub use stub::WindowsDriver;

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