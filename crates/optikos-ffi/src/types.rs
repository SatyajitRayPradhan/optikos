//! C-ABI compatible constants, status codes, memory buffers, callbacks, and opaque handles
//! for `optikos-ffi`.
//!
//! Defines the binary layout of types exported to C/C++, Python, Node, and JVM callers via
//! `cbindgen`, ensuring consistent error mapping and zero-copy buffer ownership across the
//! foreign function interface boundary.

use std::ffi::c_void;

/// Current C-ABI version returned by `optikos_abi_version()`.
pub const OPTIKOS_ABI_VERSION: u32 = 1;

/// Capability bitflag indicating UI tree perception/snapshot support.
pub const OPTIKOS_CAP_PERCEPTION: u64 = 1 << 0;

/// Capability bitflag indicating UI control actuation support.
pub const OPTIKOS_CAP_ACTUATION: u64 = 1 << 1;

/// Capability bitflag indicating coordinate hit-testing support.
pub const OPTIKOS_CAP_HIT_TEST: u64 = 1 << 2;

/// Capability bitflag indicating OS accessibility event subscription support.
pub const OPTIKOS_CAP_EVENTS: u64 = 1 << 3;

/// Capability bitflag indicating JSON configuration support.
pub const OPTIKOS_CAP_CONFIG_JSON: u64 = 1 << 4;

/// Capability bitflag indicating binary (`OPTK`) wire-format output support.
pub const OPTIKOS_CAP_BINARY_OPTK: u64 = 1 << 5;

/// Numeric status code returned by `optikos-ffi` C-ABI functions.
///
/// Mirrors `OptikosError::status_code()` so C, Python, and JVM callers share consistent
/// exit and error codes across the FFI boundary.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptikosStatus {
    /// Operation completed successfully.
    Ok = 0,
    /// Caller supplied a null pointer, invalid UTF-8, or malformed argument.
    InvalidArgument = 2,
    /// Target UI element could not be located or matched multiple candidates ambiguously.
    TargetNotFoundOrAmbiguous = 3,
    /// Target control is disabled, read-only, collapsed, or occluded.
    InvalidControlStateOrOccluded = 4,
    /// Action or capture was blocked by OS permissions or security policy.
    PolicyOrPermissionDenied = 5,
    /// Operation exceeded its configured timeout.
    Timeout = 6,
    /// Requested operation is not supported on the current operating system.
    UnsupportedOnPlatform = 7,
    /// Unclassified internal runtime or driver error.
    InternalError = 10,
    /// A Rust panic was caught at the FFI boundary before unwinding into foreign code.
    InternalPanic = 11,
}

impl OptikosStatus {
    /// Maps a numeric error code from `OptikosError::status_code()` to an [`OptikosStatus`].
    ///
    /// Unrecognized codes fall back to [`OptikosStatus::InternalError`].
    ///
    /// # Inputs
    /// - `code`: Raw `i32` status code.
    ///
    /// # Returns
    /// - The matching [`OptikosStatus`] variant.
    #[must_use]
    pub const fn from_error_code(code: i32) -> Self {
        match code {
            0 => Self::Ok,
            2 => Self::InvalidArgument,
            3 => Self::TargetNotFoundOrAmbiguous,
            4 => Self::InvalidControlStateOrOccluded,
            5 => Self::PolicyOrPermissionDenied,
            6 => Self::Timeout,
            7 => Self::UnsupportedOnPlatform,
            _ => Self::InternalError,
        }
    }
}

/// Read-only borrowed byte slice passed from host to `optikos` across the C ABI.
///
/// # Fields
/// - `ptr`: Pointer to the start of the byte buffer (may be null when `len == 0`).
/// - `len`: Number of bytes referenced by `ptr`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OptikosSlice {
    /// Pointer to the start of the borrowed byte buffer.
    pub ptr: *const u8,
    /// Length of the borrowed byte buffer in bytes.
    pub len: usize,
}

impl OptikosSlice {
    /// Converts a caller-supplied [`OptikosSlice`] into a borrowed UTF-8 `&str`.
    ///
    /// # Inputs
    /// - `self`: Borrowed slice descriptor passed across the FFI boundary.
    ///
    /// # Returns
    /// - `Ok(&str)` borrowing the validated UTF-8 bytes (or `""` when `len == 0`).
    ///
    /// # Errors
    /// - Returns `Err(&'static str)` if `len > 0` and `ptr` is null, or if the byte range
    ///   does not contain valid UTF-8.
    ///
    /// # Safety
    /// - When `len > 0`, the caller must ensure `ptr` is valid for reads of `len` bytes for
    ///   the entire duration of the returned lifetime `'a`.
    pub unsafe fn as_str<'a>(self) -> Result<&'a str, &'static str> {
        if self.len == 0 {
            return Ok("");
        }
        if self.ptr.is_null() {
            return Err("OptikosSlice has non-zero len with null ptr");
        }
        // SAFETY: Validated non-null and non-zero length; lifetime tied to FFI call frame.
        let bytes = unsafe { std::slice::from_raw_parts(self.ptr, self.len) };
        std::str::from_utf8(bytes).map_err(|_| "OptikosSlice contains invalid UTF-8")
    }
}

/// Heap-allocated output buffer owned by Rust and handed to host callers for zero-copy reading.
///
/// Must be released by calling `optikos_buffer_free` so the underlying `Vec<u8>` allocation
/// is dropped using the same allocator that created it.
///
/// # Fields
/// - `ptr`: Mutable pointer to the allocated byte buffer (null when empty).
/// - `len`: Number of initialized bytes in the buffer.
/// - `cap`: Total allocated capacity of the buffer in bytes.
/// - `format`: Wire format tag (`0` = CompactDsl, `1` = Json, `2` = JsonPretty, `3` = Binary `OPTK`).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OptikosBuffer {
    /// Pointer to the Rust-owned heap allocation.
    pub ptr: *mut u8,
    /// Number of valid bytes stored in the buffer.
    pub len: usize,
    /// Allocated capacity of the underlying `Vec<u8>` in bytes.
    pub cap: usize,
    /// Wire format tag: `0` = CompactDsl, `1` = Json, `2` = JsonPretty, `3` = Binary (`OPTK`).
    pub format: u32,
}

impl OptikosBuffer {
    /// Creates an empty [`OptikosBuffer`] with a null pointer and zero length/capacity.
    ///
    /// # Inputs
    /// - `format`: Wire format tag to associate with the empty buffer.
    ///
    /// # Returns
    /// - An empty [`OptikosBuffer`] that requires no heap allocation.
    #[must_use]
    pub const fn empty(format: u32) -> Self {
        Self {
            ptr: std::ptr::null_mut(),
            len: 0,
            cap: 0,
            format,
        }
    }

    /// Transfers ownership of a `Vec<u8>` into an [`OptikosBuffer`] without copying.
    ///
    /// Calls `std::mem::forget` on `bytes` so Rust does not free the memory when this
    /// function returns; the host must later release it via `optikos_buffer_free`.
    ///
    /// # Inputs
    /// - `bytes`: Owned byte vector whose allocation will be exposed over the C ABI.
    /// - `format`: Wire format tag identifying the encoding of `bytes`.
    ///
    /// # Returns
    /// - An [`OptikosBuffer`] holding the raw pointer, length, capacity, and format tag.
    #[must_use]
    pub fn from_vec(mut bytes: Vec<u8>, format: u32) -> Self {
        let len = bytes.len();
        let cap = bytes.capacity();
        let ptr = bytes.as_mut_ptr();
        std::mem::forget(bytes);
        Self {
            ptr,
            len,
            cap,
            format,
        }
    }
}

/// C-ABI callback invoked on a background thread when a `UiEvent` is emitted.
///
/// The `event_json` slice is only valid for the duration of the callback invocation; callers
/// that need to retain the payload must copy it before returning.
pub type OptikosEventCallback =
Option<extern "C" fn(ctx: *mut c_void, event_json: OptikosSlice)>;

/// Opaque engine session handle exposed to C-ABI hosts (`OptikosEngine*`).
#[repr(C)]
pub struct OptikosEngine {
    pub(crate) inner: *mut c_void,
}

/// Opaque event subscription handle exposed to C-ABI hosts (`OptikosEventSubscription*`).
///
/// Must be released by calling `optikos_unsubscribe_events`.
#[repr(C)]
pub struct OptikosEventSubscription {
    pub(crate) inner: *mut c_void,
}