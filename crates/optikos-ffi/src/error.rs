use std::cell::RefCell;
use std::panic::{self, AssertUnwindSafe};

use optikos_core::error::{OptikosError, OptikosResult};

use crate::types::{OptikosSlice, OptikosStatus};

thread_local! {
    static LAST_ERROR: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Clears the thread-local diagnostic error string at the start of an FFI call.
pub fn clear_last_error() {
    LAST_ERROR.with(|cell| {
        cell.borrow_mut().clear();
    });
}

/// Stores a UTF-8 diagnostic message in thread-local storage for `optikos_last_error`.
pub fn set_last_error(msg: impl Into<String>) {
    let text = msg.into();
    LAST_ERROR.with(|cell| {
        *cell.borrow_mut() = text;
    });
}

/// Returns a borrowed `OptikosSlice` pointing to the thread-local error string.
///
/// Valid on the calling thread until the next `optikos_*` FFI invocation on that thread.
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

/// Executes an FFI closure inside `std::panic::catch_unwind` so Rust panics never unwind
/// across C stack frames (SPEC §1.2.6, §9.2.B).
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

/// Helper converting a static/string validation failure into `OptikosError::InvalidArgument`.
#[must_use]
pub fn invalid_arg(msg: impl Into<String>) -> OptikosError {
    OptikosError::InvalidArgument(msg.into())
}