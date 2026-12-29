//! Compile-time platform driver factory for the `optikos` CLI.
//!
//! Selects and instantiates the native operating system implementation of
//! [`PlatformDriver`] corresponding to the target platform (`windows`, `linux`, or `macos`).

use optikos_core::driver::PlatformDriver;
use optikos_core::error::OptikosResult;

/// Instantiates the native OS [`PlatformDriver`] selected at compile time.
///
/// Dispatches via conditional compilation to the platform-specific backend crate:
/// - **Windows:** Constructs [`optikos_win::WindowsDriver`].
/// - **Linux:** Constructs [`optikos_linux::LinuxDriver`].
/// - **macOS:** Constructs [`optikos_mac::MacDriver`].
///
/// # Inputs
/// - None.
///
/// # Returns
/// - `Ok(Box<dyn PlatformDriver>)` containing the initialized native driver instance.
///
/// # Errors
/// - Returns [`OptikosError::UnsupportedOnPlatform`](optikos_core::error::OptikosError::UnsupportedOnPlatform)
///   when compiled for an operating system other than Windows, Linux, or macOS.
/// - Propagates any initialization error returned by the selected platform driver's `new()`
///   constructor.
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