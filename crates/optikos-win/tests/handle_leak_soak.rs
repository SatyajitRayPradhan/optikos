#![cfg(windows)]

use optikos_core::driver::PlatformDriver;
use optikos_core::snapshot::{CaptureScope, SnapshotOptions};
use optikos_win::WindowsDriver;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

fn current_handle_count() -> u32 {
    let mut count: u32 = 0;
    unsafe {
        let _ = GetProcessHandleCount(GetCurrentProcess(), &mut count);
    }
    count
}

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