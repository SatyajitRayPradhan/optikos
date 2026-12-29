//! Raw C FFI bindings to macOS CoreFoundation, ApplicationServices (`AXUIElement` /
//! `AXObserver` / `AXValue`), and CoreGraphics (`CGEvent` / display / window) frameworks.
//!
//! Compiled exclusively on `target_os = "macos"`. Higher-level modules (`actions`,
//! `tree`, `events`) wrap these primitives with RAII `CfRef` ownership and Rust error
//! handling.

#![cfg(target_os = "macos")]
#![allow(non_camel_case_types, non_upper_case_globals, dead_code)]

use std::ffi::{c_char, c_double, c_float, c_int, c_void, CStr};
use std::ptr;

/// Opaque CoreFoundation base object pointer.
pub type CFTypeRef = *const c_void;
/// Opaque CoreFoundation allocator pointer (`null` selects the default allocator).
pub type CFAllocatorRef = *const c_void;
/// Opaque CoreFoundation string object pointer.
pub type CFStringRef = *const c_void;
/// Opaque CoreFoundation array object pointer.
pub type CFArrayRef = *const c_void;
/// Opaque CoreFoundation dictionary object pointer.
pub type CFDictionaryRef = *const c_void;
/// Opaque CoreFoundation numeric wrapper pointer.
pub type CFNumberRef = *const c_void;
/// Opaque CoreFoundation boolean singleton pointer.
pub type CFBooleanRef = *const c_void;
/// Opaque CoreFoundation run loop handle.
pub type CFRunLoopRef = *const c_void;
/// Opaque CoreFoundation run loop source handle.
pub type CFRunLoopSourceRef = *const c_void;
/// Signed CoreFoundation index/count integer.
pub type CFIndex = isize;
/// Runtime CoreFoundation type identifier returned by `CFGetTypeID`.
pub type CFTypeID = usize;
/// CoreFoundation string encoding identifier.
pub type CFStringEncoding = u32;
/// CoreFoundation duration in seconds.
pub type CFTimeInterval = c_double;
/// Return code produced by `CFRunLoopRunInMode`.
pub type CFRunLoopRunResult = i32;

/// Opaque macOS Accessibility UI element handle.
pub type AXUIElementRef = *const c_void;
/// Opaque macOS Accessibility typed geometry/value wrapper.
pub type AXValueRef = *const c_void;
/// Opaque macOS Accessibility notification observer handle.
pub type AXObserverRef = *const c_void;
/// Status code returned by Accessibility API functions (`0` = `kAXErrorSuccess`).
pub type AXError = i32;
/// Discriminant identifying the payload wrapped inside an `AXValueRef`.
pub type AXValueType = u32;

/// C callback invoked by an `AXObserver` when a subscribed Accessibility notification
/// fires.
pub type AXObserverCallback = extern "C" fn(
    observer: AXObserverRef,
    element: AXUIElementRef,
    notification: CFStringRef,
    refcon: *mut c_void,
);

/// CoreGraphics display identifier.
pub type CGDirectDisplayID = u32;
/// Status code returned by CoreGraphics API functions.
pub type CGError = i32;
/// CoreGraphics window identifier.
pub type CGWindowID = u32;
/// Bitmask controlling which windows `CGWindowListCopyWindowInfo` returns.
pub type CGWindowListOption = u32;
/// Mutable opaque CoreGraphics event object pointer.
pub type CGEventRef = *mut c_void;
/// Opaque CoreGraphics event source pointer.
pub type CGEventSourceRef = *const c_void;
/// Event tap destination passed to `CGEventPost`.
pub type CGEventTapLocation = u32;
/// CoreGraphics event kind discriminant (mouse down/up, move, scroll, etc.).
pub type CGEventType = u32;
/// CoreGraphics mouse button discriminant.
pub type CGMouseButton = u32;
/// Scroll wheel delta unit discriminant (pixels vs. lines).
pub type CGScrollEventUnit = u32;
/// macOS virtual key code (`u16`).
pub type CGKeyCode = u16;
/// UTF-16 code unit used by `CGEventKeyboardSetUnicodeString`.
pub type UniChar = u16;

/// UTF-8 encoding constant for CoreFoundation string APIs.
pub const kCFStringEncodingUTF8: CFStringEncoding = 0x0800_0100;

/// Run loop exited because all sources and timers finished.
pub const kCFRunLoopRunFinished: CFRunLoopRunResult = 1;
/// Run loop was stopped via `CFRunLoopStop`.
pub const kCFRunLoopRunStopped: CFRunLoopRunResult = 2;
/// Run loop timed out before any source fired.
pub const kCFRunLoopRunTimedOut: CFRunLoopRunResult = 3;
/// Run loop returned after handling one source event.
pub const kCFRunLoopRunHandledSource: CFRunLoopRunResult = 4;

/// Accessibility operation succeeded.
pub const kAXErrorSuccess: AXError = 0;
/// Generic Accessibility failure.
pub const kAXErrorFailure: AXError = -25200;
/// One or more arguments were invalid.
pub const kAXErrorIllegalArgument: AXError = -25201;
/// Target `AXUIElementRef` is no longer valid (for example, window closed).
pub const kAXErrorInvalidUIElement: AXError = -25202;
/// Target `AXObserverRef` is invalid.
pub const kAXErrorInvalidUIElementObserver: AXError = -25203;
/// Target application could not complete the request (for example, hung or busy).
pub const kAXErrorCannotComplete: AXError = -25204;
/// Requested Accessibility attribute is not supported by the element.
pub const kAXErrorAttributeUnsupported: AXError = -25205;
/// Requested Accessibility action is not supported by the element.
pub const kAXErrorActionUnsupported: AXError = -25206;
/// Requested notification is not supported by the element.
pub const kAXErrorNotificationUnsupported: AXError = -25207;
/// Accessibility method is not implemented by the target element.
pub const kAXErrorNotImplemented: AXError = -25208;
/// Notification is already registered on this observer/element pair.
pub const kAXErrorNotificationAlreadyRegistered: AXError = -25209;
/// Notification was not registered on this observer/element pair.
pub const kAXErrorNotificationNotRegistered: AXError = -25210;
/// Accessibility API is disabled or process lacks trust permission.
pub const kAXErrorAPIDisabled: AXError = -25211;
/// Requested attribute exists but currently has no value.
pub const kAXErrorNoValue: AXError = -25212;
/// Parameterized attribute is not supported by the element.
pub const kAXErrorParameterizedAttributeUnsupported: AXError = -25213;
/// Not enough precision to represent the requested value.
pub const kAXErrorNotEnoughPrecision: AXError = -25214;

/// `AXValueRef` wraps a [`CGPoint`].
pub const kAXValueCGPointType: AXValueType = 1;
/// `AXValueRef` wraps a [`CGSize`].
pub const kAXValueCGSizeType: AXValueType = 2;
/// `AXValueRef` wraps a [`CGRect`].
pub const kAXValueCGRectType: AXValueType = 3;

/// Include only windows currently on screen.
pub const kCGWindowListOptionOnScreenOnly: CGWindowListOption = 1 << 0;
/// Exclude desktop background/icon elements from window enumeration.
pub const kCGWindowListExcludeDesktopElements: CGWindowListOption = 1 << 4;
/// Sentinel representing no window ID.
pub const kCGNullWindowID: CGWindowID = 0;

/// Event tap at the HID level for posting synthetic hardware events.
pub const kCGHIDEventTap: CGEventTapLocation = 0;
/// Left mouse button pressed event.
pub const kCGEventLeftMouseDown: CGEventType = 1;
/// Left mouse button released event.
pub const kCGEventLeftMouseUp: CGEventType = 2;
/// Right mouse button pressed event.
pub const kCGEventRightMouseDown: CGEventType = 3;
/// Right mouse button released event.
pub const kCGEventRightMouseUp: CGEventType = 4;
/// Pointer moved event.
pub const kCGEventMouseMoved: CGEventType = 5;
/// Scroll wheel event.
pub const kCGEventScrollWheel: CGEventType = 22;

/// Primary (left) mouse button.
pub const kCGMouseButtonLeft: CGMouseButton = 0;
/// Secondary (right) mouse button.
pub const kCGMouseButtonRight: CGMouseButton = 1;
/// Pixel-based scroll wheel delta unit.
pub const kCGScrollEventUnitPixel: CGScrollEventUnit = 0;

/// `CFNumber` encoding for signed 32-bit integers.
pub const kCFNumberSInt32Type: CFIndex = 3;
/// `CFNumber` encoding for signed 64-bit integers.
pub const kCFNumberSInt64Type: CFIndex = 4;
/// `CFNumber` encoding for 64-bit IEEE-754 floats.
pub const kCFNumberFloat64Type: CFIndex = 6;

/// 2D point in CoreGraphics global display coordinates (`f64`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGPoint {
    /// Horizontal coordinate.
    pub x: c_double,
    /// Vertical coordinate.
    pub y: c_double,
}

/// 2D dimensions in CoreGraphics points (`f64`).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGSize {
    /// Horizontal extent.
    pub width: c_double,
    /// Vertical extent.
    pub height: c_double,
}

/// Axis-aligned rectangle in CoreGraphics global display coordinates.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGRect {
    /// Top-left origin point.
    pub origin: CGPoint,
    /// Width and height of the rectangle.
    pub size: CGSize,
}

/// External C bindings to Apple's `CoreFoundation` framework for memory management,
/// type inspection, primitive wrappers (`CFString`, `CFBoolean`, `CFNumber`, `CFArray`,
/// `CFDictionary`), and run-loop execution.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    /// Singleton CoreFoundation boolean representing `true`.
    pub static kCFBooleanTrue: CFBooleanRef;
    /// Singleton CoreFoundation boolean representing `false`.
    pub static kCFBooleanFalse: CFBooleanRef;
    /// Default callbacks struct passed to `CFArrayCreate` so the array retains and
    /// releases CoreFoundation elements automatically.
    pub static kCFTypeArrayCallBacks: c_void;
    /// Standard run-loop mode string used when scheduling and running `AXObserver`
    /// sources.
    pub static kCFRunLoopDefaultMode: CFStringRef;

    /// Increments the retain count of a CoreFoundation object and returns it. Every
    /// `CFRetain` must be balanced with a matching `CFRelease`.
    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    /// Decrements the retain count of a CoreFoundation object, freeing it when the
    /// count reaches zero.
    pub fn CFRelease(cf: CFTypeRef);
    /// Returns the runtime type ID of a CoreFoundation object so it can be compared
    /// against `CF*GetTypeID()` before casting.
    pub fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;

    /// Returns the runtime `CFTypeID` for `CFString` objects.
    pub fn CFStringGetTypeID() -> CFTypeID;
    /// Returns the runtime `CFTypeID` for `CFBoolean` objects.
    pub fn CFBooleanGetTypeID() -> CFTypeID;
    /// Returns the runtime `CFTypeID` for `CFNumber` objects.
    pub fn CFNumberGetTypeID() -> CFTypeID;
    /// Returns the runtime `CFTypeID` for `CFArray` objects.
    pub fn CFArrayGetTypeID() -> CFTypeID;

    /// Creates a new `CFString` from a raw byte buffer with the specified encoding
    /// (typically `kCFStringEncodingUTF8`). Caller owns the returned object and must
    /// release it.
    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external_representation: bool,
    ) -> CFStringRef;
    /// Fast path that returns a direct pointer to a `CFString`'s internal C string if
    /// already stored in the requested encoding; otherwise returns null.
    pub fn CFStringGetCStringPtr(
        the_string: CFStringRef,
        encoding: CFStringEncoding,
    ) -> *const c_char;
    /// Returns the length of a `CFString` in UTF-16 code units (not necessarily UTF-8
    /// bytes).
    pub fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    /// Returns the maximum buffer size in bytes needed to store `length` UTF-16 code
    /// units converted to `encoding` (excluding the null terminator).
    pub fn CFStringGetMaximumSizeForEncoding(
        length: CFIndex,
        encoding: CFStringEncoding,
    ) -> CFIndex;
    /// Copies the contents of a `CFString` into a caller-allocated C buffer using
    /// `encoding`. Returns `true` if the entire string fit with a null terminator.
    pub fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> bool;

    /// Extracts the native Rust `bool` value from a `CFBooleanRef`.
    pub fn CFBooleanGetValue(boolean: CFBooleanRef) -> bool;

    /// Wraps a numeric value pointed to by `value_ptr` (of type `the_type`, such as
    /// `kCFNumberFloat64Type`) in a new `CFNumber`. Caller owns the returned object.
    pub fn CFNumberCreate(
        allocator: CFAllocatorRef,
        the_type: CFIndex,
        value_ptr: *const c_void,
    ) -> CFNumberRef;
    /// Reads a numeric value out of a `CFNumberRef` into `value_ptr`, converting to
    /// `the_type` if possible. Returns `true` on lossless conversion.
    pub fn CFNumberGetValue(
        number: CFNumberRef,
        the_type: CFIndex,
        value_ptr: *mut c_void,
    ) -> bool;

    /// Creates an immutable `CFArray` containing `num_values` pointers from `values`.
    /// Caller owns the returned array and must release it.
    pub fn CFArrayCreate(
        allocator: CFAllocatorRef,
        values: *const *const c_void,
        num_values: CFIndex,
        call_backs: *const c_void,
    ) -> CFArrayRef;
    /// Returns the number of elements in a `CFArray`.
    pub fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    /// Returns the borrowed pointer stored at `idx` in a `CFArray`. Do not release it
    /// unless you call `CFRetain` first.
    pub fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;

    /// Looks up `key` in a `CFDictionary` and returns the borrowed value pointer, or
    /// null if absent.
    pub fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;

    /// Returns the `CFRunLoopRef` belonging to the currently executing thread.
    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    /// Attaches an event source (such as an `AXObserver` run-loop source) to a run loop
    /// under `mode`.
    pub fn CFRunLoopAddSource(
        rl: CFRunLoopRef,
        source: CFRunLoopSourceRef,
        mode: CFStringRef,
    );
    /// Detaches a previously added event source from a run loop.
    pub fn CFRunLoopRemoveSource(
        rl: CFRunLoopRef,
        source: CFRunLoopSourceRef,
        mode: CFStringRef,
    );
    /// Pumps the current thread's run loop in `mode` for up to `seconds`, optionally
    /// returning immediately after one source fires.
    pub fn CFRunLoopRunInMode(
        mode: CFStringRef,
        seconds: CFTimeInterval,
        return_after_source_handled: bool,
    ) -> CFRunLoopRunResult;
    /// Signals a running `CFRunLoop` to exit early. Safe to call from another thread.
    pub fn CFRunLoopStop(rl: CFRunLoopRef);
}

/// External C bindings to Apple's `ApplicationServices` Accessibility (`AXUIElement`,
/// `AXObserver`, `AXValue`) APIs for reading UI trees, executing semantic actions, and
/// subscribing to notifications.
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    /// Returns `true` if the current process has been granted Accessibility permission
    /// in System Settings -> Privacy & Security -> Accessibility.
    pub fn AXIsProcessTrusted() -> bool;
    /// Returns the runtime `CFTypeID` for `AXUIElement` objects.
    pub fn AXUIElementGetTypeID() -> CFTypeID;
    /// Returns the runtime `CFTypeID` for `AXValue` geometry/struct wrapper objects.
    pub fn AXValueGetTypeID() -> CFTypeID;

    /// Returns an `AXUIElementRef` representing the entire system (used as the root for
    /// hit-testing via `AXUIElementCopyElementAtPosition`). Caller owns the reference.
    pub fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    /// Creates an `AXUIElementRef` representing the top-level application with the given
    /// POSIX process ID (`pid`). Caller owns the reference.
    pub fn AXUIElementCreateApplication(pid: c_int) -> AXUIElementRef;
    /// Writes the owning process ID (`pid`) of `element` into `*pid`.
    pub fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut c_int) -> AXError;
    /// Sets the IPC timeout (in seconds) for Accessibility requests targeting `element`
    /// so hung apps do not block indefinitely.
    pub fn AXUIElementSetMessagingTimeout(
        element: AXUIElementRef,
        timeout_in_seconds: c_float,
    ) -> AXError;

    /// Fetches a single Accessibility attribute (such as `"AXRole"`, `"AXTitle"`, or
    /// `"AXChildren"`) from `element`, writing an owned `CFTypeRef` into `*value`.
    pub fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    /// Batch-fetches multiple Accessibility attributes in a single IPC round trip,
    /// writing an owned `CFArrayRef` of results into `*values`.
    pub fn AXUIElementCopyMultipleAttributeValues(
        element: AXUIElementRef,
        attributes: CFArrayRef,
        options: u32,
        values: *mut CFArrayRef,
    ) -> AXError;
    /// Mutates a writable Accessibility attribute (such as `"AXValue"`, `"AXFocused"`,
    /// or `"AXExpanded"`) on `element`.
    pub fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    /// Triggers a named Accessibility action (such as `"AXPress"`, `"AXShowMenu"`, or
    /// `"AXRaise"`) on `element`.
    pub fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;
    /// Performs a hit-test at global screen coordinates `(x, y)` relative to
    /// `application` (or the system-wide element), returning the deepest accessible
    /// element in `*element`.
    pub fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: c_float,
        y: c_float,
        element: *mut AXUIElementRef,
    ) -> AXError;

    /// Creates an `AXObserver` that listens for Accessibility notifications from process
    /// `application` (`pid`) and delivers them to `callback`. Caller owns the observer.
    pub fn AXObserverCreate(
        application: c_int,
        callback: AXObserverCallback,
        out_observer: *mut AXObserverRef,
    ) -> AXError;
    /// Subscribes `observer` to receive `notification` (for example,
    /// `"AXFocusedUIElementChanged"`) for `element`, passing `refcon` to the callback.
    pub fn AXObserverAddNotification(
        observer: AXObserverRef,
        element: AXUIElementRef,
        notification: CFStringRef,
        refcon: *mut c_void,
    ) -> AXError;
    /// Unsubscribes `observer` from `notification` on `element`.
    pub fn AXObserverRemoveNotification(
        observer: AXObserverRef,
        element: AXUIElementRef,
        notification: CFStringRef,
    ) -> AXError;
    /// Returns the borrowed `CFRunLoopSourceRef` backing `observer` so it can be
    /// attached to a `CFRunLoop` to receive callbacks.
    pub fn AXObserverGetRunLoopSource(observer: AXObserverRef) -> CFRunLoopSourceRef;

    /// Unpacks the C struct (`CGPoint`, `CGSize`, or `CGRect`) stored inside an
    /// `AXValueRef` into `value_ptr` if its type matches `the_type`.
    pub fn AXValueGetValue(
        value: AXValueRef,
        the_type: AXValueType,
        value_ptr: *mut c_void,
    ) -> bool;
}

/// External C bindings to Apple's `CoreGraphics` framework for display enumeration,
/// window listing, and synthetic Quartz mouse/scroll/keyboard event injection.
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    /// Populates `active_displays` with up to `max_displays` currently active display
    /// IDs and writes the total count returned into `*display_count`.
    pub fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    /// Returns the `CGDirectDisplayID` of the primary (main) display.
    pub fn CGMainDisplayID() -> CGDirectDisplayID;
    /// Returns the bounds rectangle of `display` in global display coordinates.
    pub fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    /// Returns the horizontal width of `display` in pixels.
    pub fn CGDisplayPixelsWide(display: CGDirectDisplayID) -> usize;

    /// Returns a newly owned `CFArrayRef` of `CFDictionaryRef` entries describing
    /// windows matching `option` (optionally relative to `relative_to_window`). Caller
    /// must release the returned array.
    pub fn CGWindowListCopyWindowInfo(
        option: CGWindowListOption,
        relative_to_window: CGWindowID,
    ) -> CFArrayRef;

    /// Creates a synthetic Quartz mouse event (move, down, or up) at
    /// `mouse_cursor_position` for `mouse_button`. Caller owns the returned
    /// `CGEventRef` and must release it.
    pub fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: CGEventType,
        mouse_cursor_position: CGPoint,
        mouse_button: CGMouseButton,
    ) -> CGEventRef;
    /// Creates a synthetic Quartz scroll-wheel event using `units` (such as
    /// `kCGScrollEventUnitPixel`) and `wheel_count` axes (`wheel1` = vertical,
    /// `wheel2` = horizontal). Caller owns the returned `CGEventRef`.
    pub fn CGEventCreateScrollWheelEvent(
        source: CGEventSourceRef,
        units: CGScrollEventUnit,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
    ) -> CGEventRef;
    /// Creates a synthetic Quartz keyboard event for virtual key code `virtual_key`
    /// (`key_down = true` for press, `false` for release). Caller owns the returned
    /// `CGEventRef`.
    pub fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    /// Attaches a UTF-16 Unicode string payload (`unicode_string` of length
    /// `string_length` code units) directly to a keyboard `CGEventRef`, enabling
    /// layout-independent character injection.
    pub fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const UniChar,
    );
    /// Replaces the modifier flag bitmask (`CGEventFlags`, such as Shift/Ctrl/Alt/Cmd)
    /// attached to `event`.
    pub fn CGEventSetFlags(event: CGEventRef, flags: u64);
    /// Posts `event` into the macOS event stream at event tap location `tap`
    /// (typically `kCGHIDEventTap`).
    pub fn CGEventPost(tap: CGEventTapLocation, event: CGEventRef);
}

/// RAII CoreFoundation reference guard ensuring deterministic `CFRelease` on drop.
///
/// Wraps an owned `CFTypeRef` pointer so early returns and panics never leak
/// CoreFoundation objects.
pub struct CfRef(pub CFTypeRef);

impl CfRef {
    /// Takes ownership of an already-retained `CFTypeRef` without calling `CFRetain`.
    ///
    /// Returns `None` if `ptr` is null. Use this for pointers returned by CoreFoundation
    /// `Create` or `Copy` functions.
    ///
    /// # Inputs
    /// - `ptr`: Owned `CFTypeRef` (or null).
    ///
    /// # Returns
    /// - `Some(CfRef)` wrapping `ptr`, or `None` if null.
    #[must_use]
    pub fn new(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

    /// Calls `CFRetain` on a borrowed non-null `CFTypeRef` and wraps it in an owned
    /// [`CfRef`].
    ///
    /// Use this for pointers returned by CoreFoundation `Get` functions (such as
    /// `CFArrayGetValueAtIndex`) that do not transfer ownership to the caller.
    ///
    /// # Inputs
    /// - `ptr`: Borrowed `CFTypeRef` (or null).
    ///
    /// # Returns
    /// - `Some(CfRef)` with an incremented retain count, or `None` if null.
    ///
    /// # Safety
    /// `ptr` must be either null or a valid, live CoreFoundation object pointer.
    #[must_use]
    pub unsafe fn retained(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            // SAFETY: Valid non-null CFTypeRef retained per CoreFoundation Create/Copy rule.
            unsafe {
                CFRetain(ptr);
            }
            Some(Self(ptr))
        }
    }

    /// Returns the underlying raw `CFTypeRef` pointer without releasing ownership.
    ///
    /// # Inputs
    /// - `&self`: The [`CfRef`] wrapper.
    ///
    /// # Returns
    /// - Raw `CFTypeRef` pointer valid for the lifetime of `self`.
    #[must_use]
    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

/// Releases the wrapped CoreFoundation object via `CFRelease` when non-null.
impl Drop for CfRef {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Owned CFTypeRef released once when `CfRef` drops.
            unsafe {
                CFRelease(self.0);
            }
        }
    }
}

/// Creates a newly allocated, owned `CFStringRef` wrapped in [`CfRef`] from a Rust
/// UTF-8 `&str`.
///
/// # Inputs
/// - `s`: Rust UTF-8 string slice to copy into CoreFoundation.
///
/// # Returns
/// - `Some(CfRef)` containing the new `CFString`, or `None` if allocation fails.
#[must_use]
pub fn cf_string(s: &str) -> Option<CfRef> {
    let ptr = unsafe {
        CFStringCreateWithBytes(
            ptr::null(),
            s.as_ptr(),
            s.len() as CFIndex,
            kCFStringEncodingUTF8,
            false,
        )
    };
    CfRef::new(ptr)
}

/// Converts a borrowed `CFTypeRef` into a Rust `String` if its dynamic `CFTypeID`
/// matches `CFString`.
///
/// Uses the zero-copy `CFStringGetCStringPtr` fast path when available, falling back
/// to allocating a temporary buffer and copying with `CFStringGetCString`.
///
/// # Inputs
/// - `cf`: Borrowed `CFTypeRef` (or null).
///
/// # Returns
/// - `Some(String)` containing the UTF-8 contents (lossy-converted if needed), or
///   `None` if `cf` is null, not a `CFString`, or copying fails.
///
/// # Safety
/// `cf` must be either null or a valid CoreFoundation object pointer.
#[must_use]
pub unsafe fn cf_to_string(cf: CFTypeRef) -> Option<String> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) != CFStringGetTypeID() {
            return None;
        }
        let fast_ptr = CFStringGetCStringPtr(cf, kCFStringEncodingUTF8);
        if !fast_ptr.is_null() {
            return Some(CStr::from_ptr(fast_ptr).to_string_lossy().into_owned());
        }
        let len = CFStringGetLength(cf);
        let max_size = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8) + 1;
        if max_size <= 0 {
            return Some(String::new());
        }
        let mut buf = vec![0u8; max_size as usize];
        if CFStringGetCString(
            cf,
            buf.as_mut_ptr().cast::<c_char>(),
            max_size,
            kCFStringEncodingUTF8,
        ) {
            let cstr = CStr::from_ptr(buf.as_ptr().cast::<c_char>());
            Some(cstr.to_string_lossy().into_owned())
        } else {
            None
        }
    }
}

/// Converts a borrowed `CFTypeRef` into a Rust `bool` if its dynamic `CFTypeID` matches
/// `CFBoolean`.
///
/// # Inputs
/// - `cf`: Borrowed `CFTypeRef` (or null).
///
/// # Returns
/// - `Some(bool)` if `cf` is a `CFBoolean`, or `None` otherwise.
///
/// # Safety
/// `cf` must be either null or a valid CoreFoundation object pointer.
#[must_use]
pub unsafe fn cf_to_bool(cf: CFTypeRef) -> Option<bool> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) == CFBooleanGetTypeID() {
            Some(CFBooleanGetValue(cf))
        } else {
            None
        }
    }
}

/// Converts a borrowed `CFTypeRef` into an `f64` if its dynamic `CFTypeID` matches
/// `CFNumber`.
///
/// # Inputs
/// - `cf`: Borrowed `CFTypeRef` (or null).
///
/// # Returns
/// - `Some(f64)` if `cf` is a `CFNumber` and converts to `kCFNumberFloat64Type`, or
///   `None` otherwise.
///
/// # Safety
/// `cf` must be either null or a valid CoreFoundation object pointer.
#[must_use]
pub unsafe fn cf_to_f64(cf: CFTypeRef) -> Option<f64> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) == CFNumberGetTypeID() {
            let mut val: f64 = 0.0;
            if CFNumberGetValue(cf, kCFNumberFloat64Type, (&mut val as *mut f64).cast()) {
                return Some(val);
            }
        }
        None
    }
}

/// Converts a borrowed `CFTypeRef` into an `i64` if its dynamic `CFTypeID` matches
/// `CFNumber`.
///
/// # Inputs
/// - `cf`: Borrowed `CFTypeRef` (or null).
///
/// # Returns
/// - `Some(i64)` if `cf` is a `CFNumber` and converts to `kCFNumberSInt64Type`, or
///   `None` otherwise.
///
/// # Safety
/// `cf` must be either null or a valid CoreFoundation object pointer.
#[must_use]
pub unsafe fn cf_to_i64(cf: CFTypeRef) -> Option<i64> {
    if cf.is_null() {
        return None;
    }
    unsafe {
        if CFGetTypeID(cf) == CFNumberGetTypeID() {
            let mut val: i64 = 0;
            if CFNumberGetValue(cf, kCFNumberSInt64Type, (&mut val as *mut i64).cast()) {
                return Some(val);
            }
        }
        None
    }
}

/// Queries a single Accessibility attribute from `elem`, returning an owned [`CfRef`].
///
/// # Inputs
/// - `elem`: Target `AXUIElementRef`.
/// - `attr_name`: Accessibility attribute name (for example, `"AXRole"` or `"AXTitle"`).
///
/// # Returns
/// - `Some(CfRef)` when `AXUIElementCopyAttributeValue` succeeds with a non-null
///   value, or `None` on failure/missing attribute.
///
/// # Safety
/// `elem` must be a valid, non-null `AXUIElementRef`.
#[must_use]
pub unsafe fn ax_copy_attr(elem: AXUIElementRef, attr_name: &str) -> Option<CfRef> {
    let key = cf_string(attr_name)?;
    let mut out: CFTypeRef = ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(elem, key.as_ptr(), &mut out) };
    if err == kAXErrorSuccess {
        CfRef::new(out)
    } else {
        None
    }
}

/// Queries multiple Accessibility attributes in a single Mach IPC round trip using
/// `AXUIElementCopyMultipleAttributeValues`.
///
/// Preserves the input ordering in the returned `Vec<Option<CfRef>>`. For `AXValue`
/// items, filters out non-geometry values by checking whether they unpack as a
/// `CGPoint`, `CGSize`, or `CGRect`.
///
/// # Inputs
/// - `elem`: Target `AXUIElementRef`.
/// - `attr_names`: Slice of Accessibility attribute names to fetch together.
///
/// # Returns
/// - `Vec<Option<CfRef>>` aligned 1:1 with `attr_names`; missing, failed, or
///   non-geometry `AXValue` entries are `None`.
///
/// # Safety
/// `elem` must be a valid, non-null `AXUIElementRef`.
#[must_use]
pub unsafe fn ax_copy_multi_attrs(elem: AXUIElementRef, attr_names: &[&str]) -> Vec<Option<CfRef>> {
    let mut keys: Vec<CfRef> = Vec::with_capacity(attr_names.len());
    for name in attr_names {
        let Some(k) = cf_string(name) else {
            return (0..attr_names.len()).map(|_| None).collect();
        };
        keys.push(k);
    }
    let raw_keys: Vec<*const c_void> = keys.iter().map(CfRef::as_ptr).collect();
    let Some(key_array) = CfRef::new(unsafe {
        CFArrayCreate(
            ptr::null(),
            raw_keys.as_ptr(),
            raw_keys.len() as CFIndex,
            &kCFTypeArrayCallBacks,
        )
    }) else {
        return (0..attr_names.len()).map(|_| None).collect();
    };

    let mut values_array: CFArrayRef = ptr::null();
    let err = unsafe {
        AXUIElementCopyMultipleAttributeValues(elem, key_array.as_ptr(), 0, &mut values_array)
    };
    if err != kAXErrorSuccess || values_array.is_null() {
        return (0..attr_names.len()).map(|_| None).collect();
    }
    let Some(owned_values) = CfRef::new(values_array) else {
        return (0..attr_names.len()).map(|_| None).collect();
    };

    let count = unsafe { CFArrayGetCount(owned_values.as_ptr()) } as usize;
    let mut result = Vec::with_capacity(attr_names.len());
    let ax_val_tid = unsafe { AXValueGetTypeID() };
    for idx in 0..attr_names.len() {
        if idx >= count {
            result.push(None);
            continue;
        }
        let item = unsafe { CFArrayGetValueAtIndex(owned_values.as_ptr(), idx as CFIndex) };
        if item.is_null() {
            result.push(None);
            continue;
        }
        let tid = unsafe { CFGetTypeID(item) };
        if tid == ax_val_tid {
            let mut dummy = CGRect::default();
            let is_geom = unsafe {
                AXValueGetValue(
                    item,
                    kAXValueCGPointType,
                    (&mut dummy.origin as *mut CGPoint).cast(),
                ) || AXValueGetValue(
                    item,
                    kAXValueCGSizeType,
                    (&mut dummy.size as *mut CGSize).cast(),
                ) || AXValueGetValue(item, kAXValueCGRectType, (&mut dummy as *mut CGRect).cast())
            };
            if is_geom {
                result.push(unsafe { CfRef::retained(item) });
            } else {
                result.push(None);
            }
        } else {
            result.push(unsafe { CfRef::retained(item) });
        }
    }
    result
}