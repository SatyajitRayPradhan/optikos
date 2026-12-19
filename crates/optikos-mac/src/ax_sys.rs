#![cfg(target_os = "macos")]
#![allow(non_camel_case_types, non_upper_case_globals, dead_code)]

use std::ffi::{c_char, c_double, c_float, c_int, c_void, CStr};
use std::ptr;

pub type CFTypeRef = *const c_void;
pub type CFAllocatorRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFArrayRef = *const c_void;
pub type CFDictionaryRef = *const c_void;
pub type CFNumberRef = *const c_void;
pub type CFBooleanRef = *const c_void;
pub type CFRunLoopRef = *const c_void;
pub type CFRunLoopSourceRef = *const c_void;
pub type CFIndex = isize;
pub type CFTypeID = usize;
pub type CFStringEncoding = u32;
pub type CFTimeInterval = c_double;
pub type CFRunLoopRunResult = i32;

pub type AXUIElementRef = *const c_void;
pub type AXValueRef = *const c_void;
pub type AXObserverRef = *const c_void;
pub type AXError = i32;
pub type AXValueType = u32;

pub type AXObserverCallback = extern "C" fn(
    observer: AXObserverRef,
    element: AXUIElementRef,
    notification: CFStringRef,
    refcon: *mut c_void,
);

pub type CGDirectDisplayID = u32;
pub type CGError = i32;
pub type CGWindowID = u32;
pub type CGWindowListOption = u32;
pub type CGEventRef = *mut c_void;
pub type CGEventSourceRef = *const c_void;
pub type CGEventTapLocation = u32;
pub type CGEventType = u32;
pub type CGMouseButton = u32;
pub type CGScrollEventUnit = u32;
pub type CGKeyCode = u16;
pub type UniChar = u16;

pub const kCFStringEncodingUTF8: CFStringEncoding = 0x0800_0100;

pub const kCFRunLoopRunFinished: CFRunLoopRunResult = 1;
pub const kCFRunLoopRunStopped: CFRunLoopRunResult = 2;
pub const kCFRunLoopRunTimedOut: CFRunLoopRunResult = 3;
pub const kCFRunLoopRunHandledSource: CFRunLoopRunResult = 4;

pub const kAXErrorSuccess: AXError = 0;
pub const kAXErrorFailure: AXError = -25200;
pub const kAXErrorIllegalArgument: AXError = -25201;
pub const kAXErrorInvalidUIElement: AXError = -25202;
pub const kAXErrorInvalidUIElementObserver: AXError = -25203;
pub const kAXErrorCannotComplete: AXError = -25204;
pub const kAXErrorAttributeUnsupported: AXError = -25205;
pub const kAXErrorActionUnsupported: AXError = -25206;
pub const kAXErrorNotificationUnsupported: AXError = -25207;
pub const kAXErrorNotImplemented: AXError = -25208;
pub const kAXErrorNotificationAlreadyRegistered: AXError = -25209;
pub const kAXErrorNotificationNotRegistered: AXError = -25210;
pub const kAXErrorAPIDisabled: AXError = -25211;
pub const kAXErrorNoValue: AXError = -25212;
pub const kAXErrorParameterizedAttributeUnsupported: AXError = -25213;
pub const kAXErrorNotEnoughPrecision: AXError = -25214;

pub const kAXValueCGPointType: AXValueType = 1;
pub const kAXValueCGSizeType: AXValueType = 2;
pub const kAXValueCGRectType: AXValueType = 3;

pub const kCGWindowListOptionOnScreenOnly: CGWindowListOption = 1 << 0;
pub const kCGWindowListExcludeDesktopElements: CGWindowListOption = 1 << 4;
pub const kCGNullWindowID: CGWindowID = 0;

pub const kCGHIDEventTap: CGEventTapLocation = 0;
pub const kCGEventLeftMouseDown: CGEventType = 1;
pub const kCGEventLeftMouseUp: CGEventType = 2;
pub const kCGEventRightMouseDown: CGEventType = 3;
pub const kCGEventRightMouseUp: CGEventType = 4;
pub const kCGEventMouseMoved: CGEventType = 5;
pub const kCGEventScrollWheel: CGEventType = 22;

pub const kCGMouseButtonLeft: CGMouseButton = 0;
pub const kCGMouseButtonRight: CGMouseButton = 1;
pub const kCGScrollEventUnitPixel: CGScrollEventUnit = 0;

pub const kCFNumberSInt32Type: CFIndex = 3;
pub const kCFNumberSInt64Type: CFIndex = 4;
pub const kCFNumberFloat64Type: CFIndex = 6;

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGPoint {
    pub x: c_double,
    pub y: c_double,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGSize {
    pub width: c_double,
    pub height: c_double,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub static kCFBooleanTrue: CFBooleanRef;
    pub static kCFBooleanFalse: CFBooleanRef;
    pub static kCFTypeArrayCallBacks: c_void;
    pub static kCFRunLoopDefaultMode: CFStringRef;

    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;

    pub fn CFStringGetTypeID() -> CFTypeID;
    pub fn CFBooleanGetTypeID() -> CFTypeID;
    pub fn CFNumberGetTypeID() -> CFTypeID;
    pub fn CFArrayGetTypeID() -> CFTypeID;

    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external_representation: bool,
    ) -> CFStringRef;
    pub fn CFStringGetCStringPtr(
        the_string: CFStringRef,
        encoding: CFStringEncoding,
    ) -> *const c_char;
    pub fn CFStringGetLength(the_string: CFStringRef) -> CFIndex;
    pub fn CFStringGetMaximumSizeForEncoding(
        length: CFIndex,
        encoding: CFStringEncoding,
    ) -> CFIndex;
    pub fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: CFIndex,
        encoding: CFStringEncoding,
    ) -> bool;

    pub fn CFBooleanGetValue(boolean: CFBooleanRef) -> bool;

    pub fn CFNumberCreate(
        allocator: CFAllocatorRef,
        the_type: CFIndex,
        value_ptr: *const c_void,
    ) -> CFNumberRef;
    pub fn CFNumberGetValue(
        number: CFNumberRef,
        the_type: CFIndex,
        value_ptr: *mut c_void,
    ) -> bool;

    pub fn CFArrayCreate(
        allocator: CFAllocatorRef,
        values: *const *const c_void,
        num_values: CFIndex,
        call_backs: *const c_void,
    ) -> CFArrayRef;
    pub fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;

    pub fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;

    pub fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    pub fn CFRunLoopAddSource(
        rl: CFRunLoopRef,
        source: CFRunLoopSourceRef,
        mode: CFStringRef,
    );
    pub fn CFRunLoopRemoveSource(
        rl: CFRunLoopRef,
        source: CFRunLoopSourceRef,
        mode: CFStringRef,
    );
    pub fn CFRunLoopRunInMode(
        mode: CFStringRef,
        seconds: CFTimeInterval,
        return_after_source_handled: bool,
    ) -> CFRunLoopRunResult;
    pub fn CFRunLoopStop(rl: CFRunLoopRef);
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> bool;
    pub fn AXUIElementGetTypeID() -> CFTypeID;
    pub fn AXValueGetTypeID() -> CFTypeID;

    pub fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    pub fn AXUIElementCreateApplication(pid: c_int) -> AXUIElementRef;
    pub fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut c_int) -> AXError;
    pub fn AXUIElementSetMessagingTimeout(
        element: AXUIElementRef,
        timeout_in_seconds: c_float,
    ) -> AXError;

    pub fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> AXError;
    pub fn AXUIElementCopyMultipleAttributeValues(
        element: AXUIElementRef,
        attributes: CFArrayRef,
        options: u32,
        values: *mut CFArrayRef,
    ) -> AXError;
    pub fn AXUIElementSetAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: CFTypeRef,
    ) -> AXError;
    pub fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;
    pub fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: c_float,
        y: c_float,
        element: *mut AXUIElementRef,
    ) -> AXError;

    pub fn AXObserverCreate(
        application: c_int,
        callback: AXObserverCallback,
        out_observer: *mut AXObserverRef,
    ) -> AXError;
    pub fn AXObserverAddNotification(
        observer: AXObserverRef,
        element: AXUIElementRef,
        notification: CFStringRef,
        refcon: *mut c_void,
    ) -> AXError;
    pub fn AXObserverRemoveNotification(
        observer: AXObserverRef,
        element: AXUIElementRef,
        notification: CFStringRef,
    ) -> AXError;
    pub fn AXObserverGetRunLoopSource(observer: AXObserverRef) -> CFRunLoopSourceRef;

    pub fn AXValueGetValue(
        value: AXValueRef,
        the_type: AXValueType,
        value_ptr: *mut c_void,
    ) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGGetActiveDisplayList(
        max_displays: u32,
        active_displays: *mut CGDirectDisplayID,
        display_count: *mut u32,
    ) -> CGError;
    pub fn CGMainDisplayID() -> CGDirectDisplayID;
    pub fn CGDisplayBounds(display: CGDirectDisplayID) -> CGRect;
    pub fn CGDisplayPixelsWide(display: CGDirectDisplayID) -> usize;

    pub fn CGWindowListCopyWindowInfo(
        option: CGWindowListOption,
        relative_to_window: CGWindowID,
    ) -> CFArrayRef;

    pub fn CGEventCreateMouseEvent(
        source: CGEventSourceRef,
        mouse_type: CGEventType,
        mouse_cursor_position: CGPoint,
        mouse_button: CGMouseButton,
    ) -> CGEventRef;
    pub fn CGEventCreateScrollWheelEvent(
        source: CGEventSourceRef,
        units: CGScrollEventUnit,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
    ) -> CGEventRef;
    pub fn CGEventCreateKeyboardEvent(
        source: CGEventSourceRef,
        virtual_key: CGKeyCode,
        key_down: bool,
    ) -> CGEventRef;
    pub fn CGEventKeyboardSetUnicodeString(
        event: CGEventRef,
        string_length: usize,
        unicode_string: *const UniChar,
    );
    pub fn CGEventSetFlags(event: CGEventRef, flags: u64);
    pub fn CGEventPost(tap: CGEventTapLocation, event: CGEventRef);
}

/// RAII CoreFoundation reference guard ensuring deterministic `CFRelease` on drop.
pub struct CfRef(pub CFTypeRef);

impl CfRef {
    #[must_use]
    pub fn new(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() {
            None
        } else {
            Some(Self(ptr))
        }
    }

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

    #[must_use]
    pub fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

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

/// Creates a newly allocated owned `CFStringRef` from a Rust `&str`.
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

/// Converts a borrowed `CFTypeRef` into a Rust `String` if its dynamic `CFTypeID` is `CFString`.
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

/// Queries a single attribute from an `AXUIElementRef`, returning an owned `CfRef`.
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

/// Queries multiple attributes in a single Mach IPC call (`AXUIElementCopyMultipleAttributeValues`).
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