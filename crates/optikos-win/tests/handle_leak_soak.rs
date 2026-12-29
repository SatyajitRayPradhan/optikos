//! Long-running Windows handle-leak soak test for `optikos-win`.
//!
//! Repeatedly captures `CaptureScope::ActiveWindow` snapshots over `10_000` cycles,
//! periodically clears the driver's retained COM/UIA handle cache, and asserts that
//! the process's open OS handle count stays bounded relative to a warmed-up baseline.
//! Compiled exclusively on Windows (`#![cfg(windows)]`) and marked `#[ignore]` so it
//! only runs when explicitly invoked.

#![cfg(windows)]

use optikos_core::driver::PlatformDriver;
use optikos_core::snapshot::{CaptureScope, SnapshotOptions};
use optikos_win::WindowsDriver;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

/// Queries the number of open OS handles currently held by this test process via
/// Win32 `GetProcessHandleCount(GetCurrentProcess(), ...)`.
///
/// # Returns
/// - Current open handle count for the process (`0` if the Win32 call fails).
fn current_handle_count() -> u32 {
    let mut count: u32 = 0;
    unsafe {
        let _ = GetProcessHandleCount(GetCurrentProcess(), &mut count);
    }
    count
}

/// Soak test verifying that repeated UI Automation snapshot captures do not leak
/// Windows OS/COM handles over `10_000` cycles.
///
/// Execution steps:
/// 1. Initializes [`WindowsDriver`] and configures lightweight [`SnapshotOptions`]
///    (`max_depth = 4`, `max_nodes = 200`, `timeout_ms = 500`).
/// 2. Runs `50` warm-up captures of `CaptureScope::ActiveWindow` and clears the cache
///    so one-time COM/UIA initialization handles do not skew the baseline.
/// 3. Captures `baseline` via [`current_handle_count`].
/// 4. Executes `10_000` capture cycles, calling `driver.clear_cache()` every `500`
///    iterations and once more at the end.
/// 5. Asserts that `after.saturating_sub(baseline) < 50`.
///
/// # Panics
/// Panics if [`WindowsDriver::new`] fails or if the process handle count grows by
/// `50` or more handles above the warmed-up baseline.
#[test]
#[ignore = "long-running 10k-cycle handle leak soak test"]
fn uia_handle_count_stays_bounded_across_10k_cycles() {
    let driver = WindowsDriver::new().expect("WindowsDriver::new");
    let opts = SnapshotOptions {
        max_depth: 4,
        max_nodes: 200,
        timeout_ms: 500,
        ..SnapshotOptions::default()
    };

    // Warm up COM / UIA caches before taking baseline.
    for _ in 0..50 {
        let _ = driver.capture_snapshot(&CaptureScope::ActiveWindow, &opts);
    }
    driver.clear_cache();
    let baseline = current_handle_count();

    for i in 0..10_000 {
        let _ = driver.capture_snapshot(&CaptureScope::ActiveWindow, &opts);
        if i % 500 == 0 {
            driver.clear_cache();
        }
    }
    driver.clear_cache();
    let after = current_handle_count();

    let delta = after.saturating_sub(baseline);
    assert!(
        delta < 50,
        "handle count grew too much over 10k cycles: baseline={baseline}, after={after}, delta={delta}"
    );
}