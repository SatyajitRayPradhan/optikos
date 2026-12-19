use std::ffi::c_void;

/// Current C-ABI version returned by `optikos_abi_version()` (SPEC §9.2.A).
pub const OPTIKOS_ABI_VERSION: u32 = 1;

/// Capability flags returned by `optikos_capabilities_flags()` (SPEC §9.2.A).
pub const OPTIKOS_CAP_PERCEPTION: u64 = 1 << 0;
pub const OPTIKOS_CAP_ACTUATION: u64 = 1 << 1;
pub const OPTIKOS_CAP_HIT_TEST: u64 = 1 << 2;
pub const OPTIKOS_CAP_EVENTS: u64 = 1 << 3;
pub const OPTIKOS_CAP_CONFIG_JSON: u64 = 1 << 4;
pub const OPTIKOS_CAP_BINARY_OPTK: u64 = 1 << 5;

/// Numeric status code returned by all `optikos-ffi` C-ABI functions (SPEC §9.2.B).
///
/// Mirrors `OptikosError::status_code()` so C/Python/JVM callers share identical exit/error codes.
#[repr(i32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptikosStatus {
    Ok = 0,
    InvalidArgument = 2,
    TargetNotFoundOrAmbiguous = 3,
    InvalidControlStateOrOccluded = 4,
    PolicyOrPermissionDenied = 5,
    Timeout = 6,
    UnsupportedOnPlatform = 7,
    InternalError = 10,
    InternalPanic = 11,
}

impl OptikosStatus {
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

/// Read-only borrowed byte slice passed from host to Optikos across C-ABI (SPEC §9.2.B).
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OptikosSlice {
    pub ptr: *const u8,
    pub len: usize,
}

impl OptikosSlice {
    /// Converts a caller-supplied `OptikosSlice` into a borrowed UTF-8 `&str`.
    ///
    /// # Safety
    /// Caller must ensure `ptr` is valid for reads of `len` bytes for the duration of the call
    /// when `len > 0`.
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

/// Heap-allocated output buffer owned by Rust and handed to host for zero-copy reading (SPEC §9.2.B).
///
/// Must be released by calling `optikos_buffer_free`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct OptikosBuffer {
    pub ptr: *mut u8,
    pub len: usize,
    pub cap: usize,
    /// Wire format tag: `0` = CompactDsl, `1` = Json, `2` = JsonPretty, `3` = Binary (`OPTK`).
    pub format: u32,
}

impl OptikosBuffer {
    #[must_use]
    pub const fn empty(format: u32) -> Self {
        Self {
            ptr: std::ptr::null_mut(),
            len: 0,
            cap: 0,
            format,
        }
    }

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

/// C-ABI callback invoked on a background thread when an `UiEvent` is emitted.
///
/// `event_json` is only valid for the duration of the callback invocation; callers
/// that need to retain the payload must copy it.
pub type OptikosEventCallback =
Option<extern "C" fn(ctx: *mut c_void, event_json: OptikosSlice)>;

/// Opaque engine session handle exposed to C-ABI hosts (`OptikosEngine*`, SPEC §9.2.A).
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