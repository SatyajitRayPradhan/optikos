use optikos_core::driver::PlatformDriver;
use optikos_core::error::{OptikosError, OptikosResult};

/// Instantiates the active native OS `PlatformDriver` selected at compile time (SPEC §2.2, §2.3).
pub fn create_platform_driver() -> OptikosResult<Box<dyn PlatformDriver>> {
    #[cfg(windows)]
    {
        let driver = optikos_win::WindowsDriver::new()?;
        return Ok(Box::new(driver));
    }

    #[cfg(target_os = "linux")]
    {
        return Err(OptikosError::UnsupportedOnPlatform {
            platform: "linux",
            operation: "create_platform_driver".into(),
            reason: "optikos-linux driver not yet wired into dispatcher".into(),
        });
    }

    #[cfg(target_os = "macos")]
    {
        return Err(OptikosError::UnsupportedOnPlatform {
            platform: "macos",
            operation: "create_platform_driver".into(),
            reason: "optikos-mac driver not yet wired into dispatcher".into(),
        });
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "create_platform_driver".into(),
            reason: "unsupported target operating system".into(),
        })
    }
}