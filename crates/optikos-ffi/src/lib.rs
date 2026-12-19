#![allow(clippy::missing_safety_doc)]

pub mod error;
pub mod types;

use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use optikos_core::action::{Action, ActionOptions};
use optikos_core::codec::{
    encode_binary_frame, encode_delta, encode_snapshot, FormatOptions, OutputFormat,
};
use optikos_core::diff::{compute_delta, DEFAULT_FULL_SYNC_THRESHOLD};
use optikos_core::driver::PlatformDriver;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::EventFilter;
use optikos_core::geometry::Point;
use optikos_core::query::SelectorQuery;
use optikos_core::snapshot::{CaptureScope, SnapshotOptions, UiSnapshot};

use crate::error::{ffi_guard, get_last_error_slice, invalid_arg};
use crate::types::{
    OptikosBuffer, OptikosEngine, OptikosEventCallback, OptikosEventSubscription, OptikosSlice,
    OptikosStatus, OPTIKOS_ABI_VERSION, OPTIKOS_CAP_ACTUATION, OPTIKOS_CAP_BINARY_OPTK,
    OPTIKOS_CAP_CONFIG_JSON, OPTIKOS_CAP_EVENTS, OPTIKOS_CAP_HIT_TEST, OPTIKOS_CAP_PERCEPTION,
};

/// Internal state stored behind the opaque `OptikosEngine` pointer.
struct EngineHandle {
    driver: Box<dyn PlatformDriver>,
    last_snapshot: Mutex<Option<UiSnapshot>>,
}

/// Internal state stored behind the opaque `OptikosEventSubscription` pointer.
struct SubscriptionHandle {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

/// Thread-safe wrapper for the caller-supplied opaque callback context pointer.
struct SendCtx(*mut c_void);
// SAFETY: C-ABI caller is responsible for ensuring `ctx` remains valid and thread-safe
// until `optikos_unsubscribe_events` returns.
unsafe impl Send for SendCtx {}

fn create_native_driver() -> OptikosResult<Box<dyn PlatformDriver>> {
    #[cfg(windows)]
    {
        let drv = optikos_win::WindowsDriver::new()?;
        return Ok(Box::new(drv));
    }

    #[cfg(target_os = "linux")]
    {
        let drv = optikos_linux::LinuxDriver::new()?;
        return Ok(Box::new(drv));
    }

    #[cfg(target_os = "macos")]
    {
        let drv = optikos_mac::MacDriver::new()?;
        return Ok(Box::new(drv));
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "optikos_engine_new".into(),
            reason: "unsupported operating system".into(),
        })
    }
}

unsafe fn extract_handle<'a>(engine: *const OptikosEngine) -> OptikosResult<&'a EngineHandle> {
    if engine.is_null() {
        return Err(invalid_arg("null OptikosEngine pointer"));
    }
    // SAFETY: Caller guarantees `engine` came from `optikos_engine_new` and has not been freed.
    let inner = unsafe { (*engine).inner.cast::<EngineHandle>() };
    if inner.is_null() {
        return Err(invalid_arg(
            "OptikosEngine handle is uninitialized or already freed",
        ));
    }
    // SAFETY: Validated non-null `EngineHandle` allocated via `Box::into_raw`.
    Ok(unsafe { &*inner })
}

fn parse_scope_and_options(
    scope_json: OptikosSlice,
    options_json: OptikosSlice,
) -> OptikosResult<(CaptureScope, SnapshotOptions)> {
    let scope_str = unsafe { scope_json.as_str().map_err(invalid_arg)? };
    let scope: CaptureScope = if scope_str.trim().is_empty() {
        CaptureScope::ActiveWindow
    } else {
        serde_json::from_str(scope_str)
            .map_err(|e| invalid_arg(format!("invalid scope_json: {e}")))?
    };

    let opts_str = unsafe { options_json.as_str().map_err(invalid_arg)? };
    let snap_opts: SnapshotOptions = if opts_str.trim().is_empty() {
        SnapshotOptions::default()
    } else {
        serde_json::from_str(opts_str)
            .map_err(|e| invalid_arg(format!("invalid options_json: {e}")))?
    };

    Ok((scope, snap_opts))
}

fn format_options_from_code(format_code: u32) -> OptikosResult<FormatOptions> {
    let format = match format_code {
        0 => OutputFormat::CompactDsl,
        1 => OutputFormat::Json,
        2 | 3 => OutputFormat::JsonPretty,
        _ => {
            return Err(invalid_arg(format!(
                "invalid format_code {format_code} (expected 0=CompactDsl, 1=Json, 2=JsonPretty, 3=Binary)"
            )));
        }
    };
    Ok(FormatOptions {
        format,
        include_bounds: true,
        include_hashes: true,
        max_tokens: None,
    })
}

/// Returns the static null-terminated `optikos-core` version string (`"0.1.0\0"`).
#[unsafe(no_mangle)]
pub extern "C" fn optikos_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0")
        .as_ptr()
        .cast::<c_char>()
}

/// Returns the numeric C-ABI version (`OPTIKOS_ABI_VERSION`, SPEC §9.2.A).
#[unsafe(no_mangle)]
pub extern "C" fn optikos_abi_version() -> u32 {
    OPTIKOS_ABI_VERSION
}

/// Returns the bitmask of supported C-ABI capabilities (`OPTIKOS_CAP_*`, SPEC §9.2.A).
#[unsafe(no_mangle)]
pub extern "C" fn optikos_capabilities_flags() -> u64 {
    OPTIKOS_CAP_PERCEPTION
        | OPTIKOS_CAP_ACTUATION
        | OPTIKOS_CAP_HIT_TEST
        | OPTIKOS_CAP_EVENTS
        | OPTIKOS_CAP_CONFIG_JSON
        | OPTIKOS_CAP_BINARY_OPTK
}

/// Returns the thread-local diagnostic message from the most recent failed FFI call.
#[unsafe(no_mangle)]
pub extern "C" fn optikos_last_error() -> OptikosSlice {
    get_last_error_slice()
}

/// Frees a heap-allocated `OptikosBuffer` returned by Optikos (SPEC §9.2.A).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_buffer_free(buf: *mut OptikosBuffer) {
    if buf.is_null() {
        return;
    }
    // SAFETY: Caller transfers ownership of `OptikosBuffer` back to Rust for deallocation.
    let b = unsafe { &mut *buf };
    if !b.ptr.is_null() && b.cap > 0 {
        // SAFETY: `ptr`, `len`, and `cap` originated from `Vec<u8>` in `OptikosBuffer::from_vec`.
        unsafe {
            let _ = Vec::from_raw_parts(b.ptr, b.len, b.cap);
        }
    }
    b.ptr = std::ptr::null_mut();
    b.len = 0;
    b.cap = 0;
}

/// Creates a new native `OptikosEngine` session handle (SPEC §9.2.A).
///
/// `config_json` may be empty (`len == 0`) to use defaults; when non-empty it must be valid JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_engine_new(
    config_json: OptikosSlice,
    out_engine: *mut *mut OptikosEngine,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_engine.is_null() {
            return Err(invalid_arg("out_engine pointer must not be null"));
        }
        let cfg_str = unsafe { config_json.as_str().map_err(invalid_arg)? };
        if !cfg_str.trim().is_empty() {
            let _: serde_json::Value = serde_json::from_str(cfg_str)
                .map_err(|e| invalid_arg(format!("invalid config_json: {e}")))?;
        }

        let driver = create_native_driver()?;
        let handle = Box::new(EngineHandle {
            driver,
            last_snapshot: Mutex::new(None),
        });
        let wrapper = Box::new(OptikosEngine {
            inner: Box::into_raw(handle).cast(),
        });
        // SAFETY: Validated non-null `out_engine`.
        unsafe {
            *out_engine = Box::into_raw(wrapper);
        }
        Ok(())
    })
}

/// Destroys an `OptikosEngine` session handle and releases all OS driver handles (SPEC §9.2.A).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_engine_free(engine: *mut OptikosEngine) {
    if engine.is_null() {
        return;
    }
    // SAFETY: Caller transfers ownership of `OptikosEngine` back to Rust.
    let mut wrapper = unsafe { Box::from_raw(engine) };
    if !wrapper.inner.is_null() {
        // SAFETY: `inner` was allocated via `Box::into_raw(Box<EngineHandle>)`.
        let handle = unsafe { Box::from_raw(wrapper.inner.cast::<EngineHandle>()) };
        handle.driver.clear_cache();
        wrapper.inner = std::ptr::null_mut();
    }
}

/// Queries OS accessibility permission and display DPI status as JSON into `out_buf` (SPEC §9.2.A).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_check_permissions(
    engine: *const OptikosEngine,
    out_buf: *mut OptikosBuffer,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_buf.is_null() {
            return Err(invalid_arg("out_buf pointer must not be null"));
        }
        let handle = unsafe { extract_handle(engine)? };
        let report = handle.driver.check_permissions()?;
        let json = serde_json::to_vec_pretty(&report)
            .map_err(|e| OptikosError::Codec(e.to_string()))?;
        // SAFETY: Validated non-null `out_buf`.
        unsafe {
            *out_buf = OptikosBuffer::from_vec(json, 2);
        }
        Ok(())
    })
}

/// Captures a UI snapshot using JSON-encoded `CaptureScope` and `SnapshotOptions` slices (SPEC §9.2.A).
///
/// Passing an empty slice (`len == 0`) for `scope_json` or `options_json` selects defaults
/// (`CaptureScope::ActiveWindow` and `SnapshotOptions::default()`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_capture_snapshot(
    engine: *const OptikosEngine,
    scope_json: OptikosSlice,
    options_json: OptikosSlice,
    format_code: u32,
    out_buf: *mut OptikosBuffer,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_buf.is_null() {
            return Err(invalid_arg("out_buf pointer must not be null"));
        }
        let handle = unsafe { extract_handle(engine)? };
        let (scope, snap_opts) = parse_scope_and_options(scope_json, options_json)?;
        let snapshot = handle.driver.capture_snapshot(&scope, &snap_opts)?;

        let payload = if format_code == 3 {
            encode_binary_frame(&snapshot)?
        } else {
            let fmt_opts = format_options_from_code(format_code)?;
            encode_snapshot(&snapshot, fmt_opts)?.into_bytes()
        };

        if let Ok(mut guard) = handle.last_snapshot.lock() {
            *guard = Some(snapshot);
        }

        // SAFETY: Validated non-null `out_buf`.
        unsafe {
            *out_buf = OptikosBuffer::from_vec(payload, format_code);
        }
        Ok(())
    })
}

/// Captures a new snapshot and computes an incremental `SnapshotDelta` against the engine's
/// previously cached snapshot (falling back to a full snapshot if no baseline exists).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_capture_delta(
    engine: *const OptikosEngine,
    scope_json: OptikosSlice,
    options_json: OptikosSlice,
    format_code: u32,
    out_buf: *mut OptikosBuffer,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_buf.is_null() {
            return Err(invalid_arg("out_buf pointer must not be null"));
        }
        let handle = unsafe { extract_handle(engine)? };
        let (scope, snap_opts) = parse_scope_and_options(scope_json, options_json)?;
        let next_snapshot = handle.driver.capture_snapshot(&scope, &snap_opts)?;

        let prev_opt = handle
            .last_snapshot
            .lock()
            .ok()
            .and_then(|g| g.clone());

        let payload = if let Some(prev) = prev_opt {
            let delta = compute_delta(&prev, &next_snapshot, DEFAULT_FULL_SYNC_THRESHOLD);
            if format_code == 3 {
                encode_binary_frame(&delta)?
            } else {
                let fmt_opts = format_options_from_code(format_code)?;
                encode_delta(&delta, fmt_opts)?.into_bytes()
            }
        } else if format_code == 3 {
            encode_binary_frame(&next_snapshot)?
        } else {
            let fmt_opts = format_options_from_code(format_code)?;
            encode_snapshot(&next_snapshot, fmt_opts)?.into_bytes()
        };

        if let Ok(mut guard) = handle.last_snapshot.lock() {
            *guard = Some(next_snapshot);
        }

        // SAFETY: Validated non-null `out_buf`.
        unsafe {
            *out_buf = OptikosBuffer::from_vec(payload, format_code);
        }
        Ok(())
    })
}

/// Evaluates a `SelectorQuery` string against `scope_json` and writes matching `UiNode[]` JSON
/// into `out_buf` (SPEC §9.2.A).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_query_nodes(
    engine: *const OptikosEngine,
    scope_json: OptikosSlice,
    selector: OptikosSlice,
    out_buf: *mut OptikosBuffer,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_buf.is_null() {
            return Err(invalid_arg("out_buf pointer must not be null"));
        }
        let handle = unsafe { extract_handle(engine)? };
        let (scope, snap_opts) = parse_scope_and_options(
            scope_json,
            OptikosSlice {
                ptr: std::ptr::null(),
                len: 0,
            },
        )?;

        let sel_str = unsafe { selector.as_str().map_err(invalid_arg)? };
        let query = SelectorQuery::parse(sel_str)?;
        let matches = handle.driver.query_nodes(&scope, &query, &snap_opts)?;

        let json = serde_json::to_vec(&matches).map_err(|e| OptikosError::Codec(e.to_string()))?;

        // SAFETY: Validated non-null `out_buf`.
        unsafe {
            *out_buf = OptikosBuffer::from_vec(json, 1);
        }
        Ok(())
    })
}

/// Resolves the topmost accessible element at physical screen coordinate `(x, y)` and writes
/// the serialized `UiNode` JSON into `out_buf` (or an empty buffer if no element is hit).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_hit_test(
    engine: *const OptikosEngine,
    x: i32,
    y: i32,
    out_buf: *mut OptikosBuffer,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_buf.is_null() {
            return Err(invalid_arg("out_buf pointer must not be null"));
        }
        let handle = unsafe { extract_handle(engine)? };
        let hit = handle.driver.hit_test(Point { x, y })?;
        let buf = match hit {
            Some(node) => {
                let json =
                    serde_json::to_vec(&node).map_err(|e| OptikosError::Codec(e.to_string()))?;
                OptikosBuffer::from_vec(json, 1)
            }
            None => OptikosBuffer::empty(1),
        };
        // SAFETY: Validated non-null `out_buf`.
        unsafe {
            *out_buf = buf;
        }
        Ok(())
    })
}

/// Subscribes to OS accessibility events matching `filter_json` and invokes `callback` on a
/// background thread with each JSON-encoded `UiEvent`.
///
/// The returned `OptikosEventSubscription*` must be released with `optikos_unsubscribe_events`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_subscribe_events(
    engine: *const OptikosEngine,
    filter_json: OptikosSlice,
    callback: OptikosEventCallback,
    ctx: *mut c_void,
    out_sub: *mut *mut OptikosEventSubscription,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_sub.is_null() {
            return Err(invalid_arg("out_sub pointer must not be null"));
        }
        let Some(cb) = callback else {
            return Err(invalid_arg("event callback must not be null"));
        };
        let handle = unsafe { extract_handle(engine)? };
        let filter_str = unsafe { filter_json.as_str().map_err(invalid_arg)? };
        let filter: EventFilter = if filter_str.trim().is_empty() {
            EventFilter::default()
        } else {
            serde_json::from_str(filter_str)
                .map_err(|e| invalid_arg(format!("invalid filter_json: {e}")))?
        };

        let stream = handle.driver.subscribe_events(filter)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let send_ctx = SendCtx(ctx);

        let worker = std::thread::Builder::new()
            .name("optikos-ffi-events".into())
            .spawn(move || {
                let send_ctx = send_ctx;
                while !stop_flag.load(Ordering::Relaxed) {
                    if let Some(ev) = stream.recv_timeout(Duration::from_millis(50)) {
                        if let Ok(json) = serde_json::to_vec(&ev) {
                            let slice = OptikosSlice {
                                ptr: json.as_ptr(),
                                len: json.len(),
                            };
                            cb(send_ctx.0, slice);
                        }
                    }
                }
            })
            .map_err(|e| OptikosError::Driver(format!("failed to spawn event thread: {e}")))?;

        let sub = Box::new(SubscriptionHandle {
            stop,
            worker: Some(worker),
        });
        let wrapper = Box::new(OptikosEventSubscription {
            inner: Box::into_raw(sub).cast(),
        });
        // SAFETY: Validated non-null `out_sub`.
        unsafe {
            *out_sub = Box::into_raw(wrapper);
        }
        Ok(())
    })
}

/// Stops an active `OptikosEventSubscription`, joins its forwarding thread, and frees it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_unsubscribe_events(sub: *mut OptikosEventSubscription) {
    if sub.is_null() {
        return;
    }
    // SAFETY: Caller transfers ownership of `OptikosEventSubscription` back to Rust.
    let mut wrapper = unsafe { Box::from_raw(sub) };
    if !wrapper.inner.is_null() {
        // SAFETY: `inner` was allocated via `Box::into_raw(Box<SubscriptionHandle>)`.
        let mut handle = unsafe { Box::from_raw(wrapper.inner.cast::<SubscriptionHandle>()) };
        handle.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = handle.worker.take() {
            let _ = worker.join();
        }
        wrapper.inner = std::ptr::null_mut();
    }
}

/// Executes a JSON-encoded `Action` with optional `ActionOptions` JSON and writes the
/// serialized `ActionOutcome` JSON into `out_buf` (SPEC §9.2.A).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_execute_action(
    engine: *const OptikosEngine,
    action_json: OptikosSlice,
    options_json: OptikosSlice,
    out_buf: *mut OptikosBuffer,
) -> OptikosStatus {
    ffi_guard(|| {
        if out_buf.is_null() {
            return Err(invalid_arg("out_buf pointer must not be null"));
        }
        let handle = unsafe { extract_handle(engine)? };

        let act_str = unsafe { action_json.as_str().map_err(invalid_arg)? };
        if act_str.trim().is_empty() {
            return Err(invalid_arg("action_json must not be empty"));
        }
        let action: Action = serde_json::from_str(act_str)
            .map_err(|e| invalid_arg(format!("invalid action_json: {e}")))?;

        let opts_str = unsafe { options_json.as_str().map_err(invalid_arg)? };
        let act_opts: ActionOptions = if opts_str.trim().is_empty() {
            ActionOptions::default()
        } else {
            serde_json::from_str(opts_str)
                .map_err(|e| invalid_arg(format!("invalid options_json: {e}")))?
        };

        let outcome = handle.driver.execute_action(&action, &act_opts)?;
        let json = serde_json::to_vec(&outcome).map_err(|e| OptikosError::Codec(e.to_string()))?;

        // SAFETY: Validated non-null `out_buf`.
        unsafe {
            *out_buf = OptikosBuffer::from_vec(json, 1);
        }
        Ok(())
    })
}

/// Releases any cached OS UI element handles retained inside `engine`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn optikos_clear_cache(engine: *const OptikosEngine) -> OptikosStatus {
    ffi_guard(|| {
        let handle = unsafe { extract_handle(engine)? };
        handle.driver.clear_cache();
        if let Ok(mut guard) = handle.last_snapshot.lock() {
            *guard = None;
        }
        Ok(())
    })
}

/// Convenience helper returning `optikos_version()` as a verified Rust `&CStr` in tests.
#[must_use]
pub fn version_cstr() -> &'static CStr {
    // SAFETY: `optikos_version()` returns a static null-terminated literal.
    unsafe { CStr::from_ptr(optikos_version()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffi_version_and_null_handle_error_reporting() {
        assert_eq!(version_cstr().to_str().unwrap(), env!("CARGO_PKG_VERSION"));
        assert_eq!(optikos_abi_version(), OPTIKOS_ABI_VERSION);
        assert_ne!(optikos_capabilities_flags() & OPTIKOS_CAP_EVENTS, 0);
        assert_ne!(optikos_capabilities_flags() & OPTIKOS_CAP_HIT_TEST, 0);

        let mut buf = OptikosBuffer::empty(1);
        let status = unsafe { optikos_check_permissions(std::ptr::null(), &mut buf) };
        assert_eq!(status, OptikosStatus::InvalidArgument);

        let err_slice = optikos_last_error();
        let err_msg = unsafe { err_slice.as_str().unwrap() };
        assert!(err_msg.contains("null OptikosEngine"));
    }

    #[test]
    fn ffi_buffer_allocation_and_free_roundtrip() {
        let data = b"hello optikos ffi".to_vec();
        let mut buf = OptikosBuffer::from_vec(data, 0);
        assert_eq!(buf.len, 17);
        assert!(!buf.ptr.is_null());

        unsafe {
            optikos_buffer_free(&mut buf);
        }
        assert!(buf.ptr.is_null());
        assert_eq!(buf.len, 0);
        assert_eq!(buf.cap, 0);
    }

    #[cfg(windows)]
    #[test]
    fn ffi_live_windows_engine_lifecycle_and_snapshot() {
        let empty_slice = OptikosSlice {
            ptr: std::ptr::null(),
            len: 0,
        };
        let mut engine: *mut OptikosEngine = std::ptr::null_mut();
        let init_status = unsafe { optikos_engine_new(empty_slice, &mut engine) };
        assert_eq!(init_status, OptikosStatus::Ok);
        assert!(!engine.is_null());

        let mut snap_buf = OptikosBuffer::empty(0);
        let snap_status = unsafe {
            optikos_capture_snapshot(engine, empty_slice, empty_slice, 0, &mut snap_buf)
        };
        assert_eq!(snap_status, OptikosStatus::Ok);
        assert!(snap_buf.len > 0);
        assert!(!snap_buf.ptr.is_null());

        unsafe {
            optikos_buffer_free(&mut snap_buf);
            optikos_engine_free(engine);
        }
    }
}