//! Thread-local error storage and panic-safety boundary for the `optikos-ffi` C ABI.
//!
//! Ensures Rust panics are caught before crossing into foreign stack frames, maps
//! [`OptikosError`] values to [`OptikosStatus`] codes, and exposes the last diagnostic
//! message on the calling thread via [`OptikosSlice`].

use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};

use optikos_core::error::{OptikosError, OptikosResult};

use crate::types::{OptikosSlice, OptikosStatus};

thread_local! {
    /// Thread-local buffer holding the last UTF-8 diagnostic error message recorded
    /// by an `optikos-ffi` call on the current thread.
    ///
    /// Cleared at the start of each FFI invocation via [`clear_last_error`] and
    /// exposed to C callers as a borrowed slice via [`get_last_error_slice`].
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Clears the calling thread's stored diagnostic error message.
///
/// Called at the start of every FFI entry point (via [`ffi_guard`]) so stale errors from
/// earlier invocations do not persist after a subsequent call succeeds.
pub fn clear_last_error() {
    LAST_ERROR.with(|cell| {
        cell.borrow_mut().clear();
    });
}

/// Replaces the calling thread's stored diagnostic error message with `msg`.
///
/// # Inputs
/// - `msg`: UTF-8 diagnostic message implementing `Into<String>`.
pub fn set_last_error(msg: impl Into<String>) {
    let text = msg.into();
    LAST_ERROR.with(|cell| {
        *cell.borrow_mut() = text;
    });
}

/// Returns a borrowed [`OptikosSlice`] pointing to the calling thread's last error message.
///
/// When no error is currently stored, returns a slice with a null pointer and length `0`.
/// Otherwise, the returned pointer remains valid on the calling thread only until the next
/// `optikos_*` FFI call mutates or clears the thread-local buffer.
///
/// # Returns
/// - An [`OptikosSlice`] borrowing the UTF-8 error bytes, or an empty null slice if no
///   error is recorded.
#[must_use]
pub fn get_last_error_slice() -> OptikosSlice {
    LAST_ERROR.with(|cell| {
        let borrowed = cell.borrow();
        if borrowed.is_empty() {
            OptikosSlice {
                ptr: std::ptr::null(),
                len: 0,
            }
        } else {
            OptikosSlice {
                ptr: borrowed.as_ptr(),
                len: borrowed.len(),
            }
        }
    })
}

/// Executes an FFI closure inside `std::panic::catch_unwind` to prevent Rust panics from
/// unwinding across C stack frames.
///
/// Clears the thread-local error message before running `f`, then maps the outcome to an
/// [`OptikosStatus`]:
/// - `Ok(Ok(()))`: Returns [`OptikosStatus::Ok`].
/// - `Ok(Err(err))`: Records `err.to_string()` in thread-local storage and returns the
///   corresponding status code via [`OptikosStatus::from_error_code`].
/// - `Err(payload)`: Extracts a string message from `&str` or `String` panic payloads
///   (falling back to `"unknown panic inside optikos-ffi"`), stores it prefixed with
///   `"internal panic: "`, and returns [`OptikosStatus::InternalPanic`].
///
/// # Inputs
/// - `f`: Closure encapsulating the FFI operation and returning [`OptikosResult<()>`].
///
/// # Returns
/// - The [`OptikosStatus`] representing success, a mapped domain error, or a caught panic.
pub fn ffi_guard<F>(f: F) -> OptikosStatus
where
    F: FnOnce() -> OptikosResult<()>,
{
    clear_last_error();
    match panic::catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => OptikosStatus::Ok,
        Ok(Err(err)) => {
            let status = OptikosStatus::from_error_code(err.status_code());
            set_last_error(err.to_string());
            status
        }
        Err(payload) => {
            let msg = if let Some(s) = payload.downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = payload.downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic inside optikos-ffi".to_owned()
            };
            set_last_error(format!("internal panic: {msg}"));
            OptikosStatus::InternalPanic
        }
    }
}

/// Constructs an [`OptikosError::InvalidArgument`] from a validation message.
///
/// # Inputs
/// - `msg`: Descriptive validation error message implementing `Into<String>`.
///
/// # Returns
/// - An [`OptikosError::InvalidArgument`] wrapping the converted string.
#[must_use]
pub fn invalid_arg(msg: impl Into<String>) -> OptikosError {
    OptikosError::InvalidArgument(msg.into())
}