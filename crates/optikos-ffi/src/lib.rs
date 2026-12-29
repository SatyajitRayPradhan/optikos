//! C-ABI foreign function interface (FFI) for `optikos`.
//!
//! Exposes opaque engine and event-subscription handles, version and capability queries,
//! perception/actuation entry points, and zero-copy buffer management to C, C++, Python,
//! Node, and JVM callers. Every exported function catches Rust panics via
//! [`error::ffi_guard`] and reports failures through [`types::OptikosStatus`] and the
//! thread-local diagnostic message buffer.

#![allow(clippy::missing_safety_doc)]

/// Thread-local error storage and panic-safety boundary for C-ABI calls.
pub mod error;

/// C-ABI compatible constants, status codes, slices, buffers, callbacks, and opaque handles.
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

/// Internal state stored behind the opaque [`OptikosEngine`] pointer.
///
/// # Fields
/// - `driver`: Heap-allocated [`PlatformDriver`] handling live UI perception, actuation,
///   and event subscriptions.
/// - `last_snapshot`: Mutex-guarded cache of the most recent [`UiSnapshot`] used to compute
///   incremental deltas across consecutive calls.
struct EngineHandle {
    driver: Box<dyn PlatformDriver>,
    last_snapshot: Mutex<Option<UiSnapshot>>,
}

/// Internal state stored behind the opaque [`OptikosEventSubscription`] pointer.
///
/// # Fields
/// - `stop`: Shared cancellation flag signaled when `optikos_unsubscribe_events` is called.
/// - `worker`: Join handle for the background event-dispatch thread, taken and joined upon
///   unsubscription.
struct SubscriptionHandle {
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

/// Thread-safe wrapper around a caller-supplied opaque callback context pointer.
///
/// Allows the raw `*mut c_void` context pointer to be moved into the background event
/// worker thread. The C-ABI caller is responsible for ensuring the pointee remains valid
/// and safe to access concurrently until `optikos_unsubscribe_events` returns.
struct SendCtx(*mut c_void);

// SAFETY: C-ABI caller is responsible for ensuring `ctx` remains valid and thread-safe
// until `optikos_unsubscribe_events` returns.
unsafe impl Send for SendCtx {}

/// Instantiates the native OS [`PlatformDriver`] selected at compile time for the FFI layer.
///
/// Dispatches via conditional compilation to `optikos_win::WindowsDriver` on Windows,
/// `optikos_linux::LinuxDriver` on Linux, or `optikos_mac::MacDriver` on macOS.
///
/// # Inputs
/// - None.
///
/// # Returns
/// - `Ok(Box<dyn PlatformDriver>)` containing the initialized native driver instance.
///
/// # Errors
/// - Returns [`OptikosError::UnsupportedOnPlatform`] when compiled for an unsupported OS.
/// - Propagates any initialization error returned by the selected driver's `new()` constructor.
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

/// Validates an opaque [`OptikosEngine`] pointer and returns a shared reference to its
/// internal [`EngineHandle`].
///
/// # Inputs
/// - `engine`: Raw pointer to an [`OptikosEngine`] handle allocated by `optikos_engine_new`.
///
/// # Returns
/// - `Ok(&EngineHandle)` borrowing the inner handle for the lifetime `'a`.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `engine` is null or if its internal
///   `inner` pointer is null (uninitialized or already freed).
///
/// # Safety
/// - The caller must ensure `engine` points to a valid [`OptikosEngine`] created by
///   `optikos_engine_new` that has not been freed and remains alive for `'a`.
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

/// Parses JSON-encoded [`OptikosSlice`] arguments into a [`CaptureScope`] and
/// [`SnapshotOptions`].
///
/// Empty or whitespace-only slices default to [`CaptureScope::ActiveWindow`] and
/// [`SnapshotOptions::default()`], respectively.
///
/// # Inputs
/// - `scope_json`: Borrowed UTF-8 JSON slice specifying the capture scope.
/// - `options_json`: Borrowed UTF-8 JSON slice specifying snapshot capture options.
///
/// # Returns
/// - `Ok((CaptureScope, SnapshotOptions))` containing the deserialized scope and options.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if either slice contains invalid UTF-8,
///   a non-zero length with a null pointer, or malformed JSON for its target type.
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

/// Maps a numeric C-ABI format code to [`FormatOptions`].
///
/// Recognizes `0` ([`OutputFormat::CompactDsl`]), `1` ([`OutputFormat::Json`]), and
/// `2` or `3` ([`OutputFormat::JsonPretty`]), enabling bounds and hashes with no token cap.
///
/// # Inputs
/// - `format_code`: Numeric format tag passed from C-ABI callers.
///
/// # Returns
/// - `Ok(FormatOptions)` configured for the requested output format.
///
/// # Errors
/// - Returns [`OptikosError::InvalidArgument`] if `format_code` is not in `0..=3`.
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

/// Returns a static, null-terminated UTF-8 C string containing the `optikos-ffi` crate
/// version (from `CARGO_PKG_VERSION`).
///
/// # Returns
/// - A non-null `*const c_char` pointing to static storage; callers must not free it.
#[unsafe(no_mangle)]
pub extern "C" fn optikos_version() -> *const c_char {
    concat!(env!("CARGO_PKG_VERSION"), "\0")
        .as_ptr()
        .cast::<c_char>()
}

/// Returns the numeric C-ABI version (`OPTIKOS_ABI_VERSION`).
///
/// # Returns
/// - A `u32` identifying the exported binary interface version.
#[unsafe(no_mangle)]
pub extern "C" fn optikos_abi_version() -> u32 {
    OPTIKOS_ABI_VERSION
}

/// Returns the bitmask of supported C-ABI capabilities (`OPTIKOS_CAP_*`).
///
/// Advertises perception, actuation, hit-testing, event subscriptions, JSON configuration,
/// and binary (`OPTK`) output support.
///
/// # Returns
/// - A `u64` bitmask combining the supported `OPTIKOS_CAP_*` flags.
#[unsafe(no_mangle)]
pub extern "C" fn optikos_capabilities_flags() -> u64 {
    OPTIKOS_CAP_PERCEPTION
        | OPTIKOS_CAP_ACTUATION
        | OPTIKOS_CAP_HIT_TEST
        | OPTIKOS_CAP_EVENTS
        | OPTIKOS_CAP_CONFIG_JSON
        | OPTIKOS_CAP_BINARY_OPTK
}

/// Returns the thread-local diagnostic message from the most recent failed FFI call on the
/// calling thread.
///
/// The returned [`OptikosSlice`] borrows thread-local storage and remains valid only until
/// the next `optikos_*` FFI call on the same thread.
///
/// # Returns
/// - An [`OptikosSlice`] pointing to the UTF-8 error string, or an empty null slice if no
///   error is recorded.
#[unsafe(no_mangle)]
pub extern "C" fn optikos_last_error() -> OptikosSlice {
    get_last_error_slice()
}

/// Frees a heap-allocated [`OptikosBuffer`] returned by `optikos`.
///
/// Reconstructs and drops the underlying `Vec<u8>` allocation when `ptr` is non-null and
/// `cap > 0`, then zeroes `ptr`, `len`, and `cap` on `buf`. Passing a null `buf` pointer is
/// a safe no-op.
///
/// # Inputs
/// - `buf`: Mutable pointer to the [`OptikosBuffer`] to release.
///
/// # Safety
/// - If non-null, `buf` must point to an [`OptikosBuffer`] previously returned by `optikos`
///   that has not already been freed.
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

/// Creates a new native [`OptikosEngine`] session handle and writes it to `out_engine`.
///
/// Accepts an empty `config_json` slice (`len == 0`) or whitespace-only string to use
/// default settings; non-empty input must parse as valid JSON. Initializes the native
/// platform driver via `create_native_driver`.
///
/// # Inputs
/// - `config_json`: Borrowed UTF-8 JSON slice containing optional engine configuration.
/// - `out_engine`: Non-null output pointer receiving the newly allocated `*mut OptikosEngine`.
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `out_engine` must be a valid, writable pointer to a `*mut OptikosEngine`.
/// - When `config_json.len > 0`, `config_json.ptr` must be valid for reads of `len` bytes.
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

/// Destroys an [`OptikosEngine`] session handle and releases its associated OS driver
/// resources.
///
/// Clears the driver's internal cache before dropping the underlying `EngineHandle` and
/// wrapper box. Passing a null pointer is a safe no-op.
///
/// # Inputs
/// - `engine`: Owned pointer to an [`OptikosEngine`] previously created by
///   `optikos_engine_new`.
///
/// # Safety
/// - If non-null, `engine` must have been allocated by `optikos_engine_new` and must not be
///   used again or freed more than once.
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

/// Queries OS accessibility permission and display DPI status and writes the pretty-printed
/// JSON report to `out_buf`.
///
/// The resulting [`OptikosBuffer`] uses format code `2` (`JsonPretty`) and must be freed
/// via `optikos_buffer_free`.
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `out_buf`: Non-null output pointer receiving the Rust-owned [`OptikosBuffer`].
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_buf` must be a valid, writable pointer to an [`OptikosBuffer`].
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

/// Captures a UI snapshot using JSON-encoded `CaptureScope` and `SnapshotOptions` slices.
///
/// Passing an empty slice (`len == 0`) or whitespace-only string for `scope_json` or
/// `options_json` selects defaults (`CaptureScope::ActiveWindow` and
/// `SnapshotOptions::default()`). Updates the engine's cached baseline snapshot upon
/// success and encodes the output as binary (`format_code == 3`) or formatted text
/// (`0` = CompactDsl, `1` = Json, `2` = JsonPretty).
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `scope_json`: Borrowed UTF-8 JSON slice specifying the capture scope.
/// - `options_json`: Borrowed UTF-8 JSON slice specifying snapshot options.
/// - `format_code`: Wire format tag (`0..=3`).
/// - `out_buf`: Non-null output pointer receiving the Rust-owned [`OptikosBuffer`].
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_buf` must be a valid, writable pointer to an [`OptikosBuffer`].
/// - Non-empty `scope_json` and `options_json` slices must be valid for reads of `len` bytes.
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

/// Captures a new UI snapshot and computes an incremental `SnapshotDelta` against the
/// engine's previously cached snapshot.
///
/// Falls back to encoding a full snapshot when no prior baseline exists. Updates the cached
/// baseline snapshot upon success and encodes the output using `format_code`
/// (`3` = binary `OPTK` frame, `0..=2` = text formats).
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `scope_json`: Borrowed UTF-8 JSON slice specifying the capture scope.
/// - `options_json`: Borrowed UTF-8 JSON slice specifying snapshot options.
/// - `format_code`: Wire format tag (`0..=3`).
/// - `out_buf`: Non-null output pointer receiving the Rust-owned [`OptikosBuffer`].
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_buf` must be a valid, writable pointer to an [`OptikosBuffer`].
/// - Non-empty `scope_json` and `options_json` slices must be valid for reads of `len` bytes.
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

/// Evaluates a `SelectorQuery` string against `scope_json` and writes matching `UiNode[]`
/// JSON into `out_buf`.
///
/// Uses default [`SnapshotOptions`] for the query and stores compact JSON in `out_buf`
/// with format code `1` (`Json`).
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `scope_json`: Borrowed UTF-8 JSON slice specifying the capture scope.
/// - `selector`: Borrowed UTF-8 slice containing the selector query string.
/// - `out_buf`: Non-null output pointer receiving the Rust-owned [`OptikosBuffer`].
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_buf` must be a valid, writable pointer to an [`OptikosBuffer`].
/// - Non-empty `scope_json` and `selector` slices must be valid for reads of `len` bytes.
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

/// Resolves the topmost accessible UI element at physical screen coordinate `(x, y)` and
/// writes the serialized `UiNode` JSON into `out_buf`.
///
/// If no element is found at the given coordinate, writes an empty [`OptikosBuffer`] with
/// format code `1` (`Json`). When a node is found, the returned buffer must be freed via
/// `optikos_buffer_free`.
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `x`: Horizontal physical screen coordinate in pixels.
/// - `y`: Vertical physical screen coordinate in pixels.
/// - `out_buf`: Non-null output pointer receiving the Rust-owned [`OptikosBuffer`].
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_buf` must be a valid, writable pointer to an [`OptikosBuffer`].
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
/// background thread (`"optikos-ffi-events"`) with each JSON-encoded `UiEvent`.
///
/// An empty or whitespace-only `filter_json` slice defaults to [`EventFilter::default()`].
/// The [`OptikosSlice`] passed to `callback` is only valid for the duration of that callback
/// invocation; callers that need to retain the JSON payload must copy it before returning.
/// The returned handle must be released via `optikos_unsubscribe_events`.
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `filter_json`: Borrowed UTF-8 JSON slice specifying the [`EventFilter`].
/// - `callback`: Non-null C-ABI callback invoked for each matching event.
/// - `ctx`: Opaque caller-owned context pointer forwarded to `callback`.
/// - `out_sub`: Non-null output pointer receiving the newly allocated
///   `*mut OptikosEventSubscription`.
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_sub` must be a valid, writable pointer to a `*mut OptikosEventSubscription`.
/// - Non-empty `filter_json` must be valid for reads of `len` bytes.
/// - `ctx` must remain valid and safe to access from the background event thread until
///   `optikos_unsubscribe_events` returns.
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

/// Stops an active [`OptikosEventSubscription`], joins its background forwarding thread,
/// and releases its memory.
///
/// Signals the shared cancellation flag, waits for the worker thread to exit, and drops the
/// underlying `SubscriptionHandle` and wrapper box. Passing a null pointer is a safe no-op.
///
/// # Inputs
/// - `sub`: Owned pointer to an [`OptikosEventSubscription`] returned by
///   `optikos_subscribe_events`.
///
/// # Safety
/// - If non-null, `sub` must have been allocated by `optikos_subscribe_events` and must not
///   be used again or freed more than once.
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

/// Executes a JSON-encoded [`Action`] with optional [`ActionOptions`] JSON and writes the
/// serialized `ActionOutcome` JSON into `out_buf`.
///
/// Requires a non-empty `action_json` payload. Passing an empty or whitespace-only
/// `options_json` slice defaults to [`ActionOptions::default()`]. The returned buffer uses
/// format code `1` (`Json`) and must be freed via `optikos_buffer_free`.
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
/// - `action_json`: Borrowed UTF-8 JSON slice encoding the [`Action`] to execute.
/// - `options_json`: Borrowed UTF-8 JSON slice encoding optional [`ActionOptions`].
/// - `out_buf`: Non-null output pointer receiving the Rust-owned [`OptikosBuffer`].
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
/// - `out_buf` must be a valid, writable pointer to an [`OptikosBuffer`].
/// - Non-empty `action_json` and `options_json` slices must be valid for reads of `len`
///   bytes.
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

/// Releases any cached OS UI element handles and clears the cached baseline snapshot
/// retained inside `engine`.
///
/// # Inputs
/// - `engine`: Valid pointer to an active [`OptikosEngine`] handle.
///
/// # Returns
/// - [`OptikosStatus::Ok`] on success; otherwise an error status with details recorded in
///   `optikos_last_error()`.
///
/// # Safety
/// - `engine` must be a valid, unfreed [`OptikosEngine`] handle.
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

/// Returns [`optikos_version()`] wrapped as a verified static Rust `&'static CStr`.
///
/// Primarily intended as a convenience helper for tests and Rust callers verifying the
/// exported C version string.
///
/// # Returns
/// - A `&'static CStr` referencing the null-terminated crate version literal.
#[must_use]
pub fn version_cstr() -> &'static CStr {
    // SAFETY: `optikos_version()` returns a static null-terminated literal.
    unsafe { CStr::from_ptr(optikos_version()) }
}

/// Unit and integration tests verifying the `optikos-ffi` C-ABI surface.
///
/// Covers version/ABI metadata, capability flags, null-handle error reporting through
/// `optikos_last_error`, `OptikosBuffer` allocation/deallocation roundtrips, and (on
/// Windows) a live engine creation and snapshot capture lifecycle.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies version/ABI metadata, required capability flags, and null-handle error
    /// reporting.
    ///
    /// Asserts that `version_cstr()` matches `CARGO_PKG_VERSION`, `optikos_abi_version()`
    /// equals `OPTIKOS_ABI_VERSION`, and `optikos_capabilities_flags()` sets both
    /// `OPTIKOS_CAP_EVENTS` and `OPTIKOS_CAP_HIT_TEST`. Then calls `optikos_check_permissions`
    /// with a null engine pointer and verifies it returns `OptikosStatus::InvalidArgument`
    /// with `"null OptikosEngine"` recorded in `optikos_last_error()`.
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

    /// Verifies `OptikosBuffer` ownership transfer and safe deallocation.
    ///
    /// Wraps a 17-byte `Vec<u8>` via `OptikosBuffer::from_vec`, confirms `len` is `17` and
    /// `ptr` is non-null, releases it with `optikos_buffer_free`, and asserts that `ptr` is
    /// nulled and both `len` and `cap` are zeroed.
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

    /// Smoke-tests the live Windows engine lifecycle and snapshot capture over the C ABI.
    ///
    /// Creates an engine with default (empty) config via `optikos_engine_new`, captures an
    /// active-window snapshot in format `0` (`CompactDsl`) via `optikos_capture_snapshot`,
    /// verifies the output buffer is non-empty and non-null, and releases both the buffer
    /// (`optikos_buffer_free`) and engine handle (`optikos_engine_free`).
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