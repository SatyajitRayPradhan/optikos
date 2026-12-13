use optikos_core::driver::PlatformDriver;
use optikos_core::error::OptikosResult;

/// Instantiates the active native OS `PlatformDriver` selected at compile time (SPEC §2.2, §2.3).
pub fn create_platform_driver() -> OptikosResult<Box<dyn PlatformDriver>> {
    #[cfg(windows)]
    {
        let driver = optikos_win::WindowsDriver::new()?;
        return Ok(Box::new(driver));
    }

    #[cfg(target_os = "linux")]
    {
        let driver = optikos_linux::LinuxDriver::new()?;
        return Ok(Box::new(driver));
    }

    #[cfg(target_os = "macos")]
    {
        let driver = optikos_mac::MacDriver::new()?;
        return Ok(Box::new(driver));
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(optikos_core::error::OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "create_platform_driver".into(),
            reason: "unsupported target operating system".into(),
        })
    }
}