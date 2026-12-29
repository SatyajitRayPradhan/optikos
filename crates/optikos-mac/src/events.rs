//! Push-based macOS Accessibility event streaming via `AXObserver` and `CFRunLoop`.
//!
//! Spawns a dedicated background thread (`optikos-mac-events`) that tracks the
//! frontmost application PID, attaches an `AXObserver` for accessibility notifications,
//! and publishes normalized [`optikos_core::event::UiEvent`] values into a bounded
//! [`optikos_core::event::EventStream`]. Compiled exclusively on `target_os = "macos"`.

#![cfg(target_os = "macos")]

use std::ffi::c_void;
use std::ptr;
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use optikos_core::capabilities::Capabilities;
use optikos_core::error::OptikosResult;
use optikos_core::event::{
    EventFilter, EventNodeSummary, EventPublisher, EventStream, UiEvent,
    DEFAULT_EVENT_CHANNEL_CAPACITY,
};
use optikos_core::role::Role;

use crate::ax_map::map_ax_role;
use crate::ax_sys::{
    ax_copy_multi_attrs, cf_string, cf_to_string, kAXErrorSuccess, kCFRunLoopDefaultMode,
    AXObserverAddNotification, AXObserverCreate, AXObserverGetRunLoopSource, AXObserverRef,
    AXObserverRemoveNotification, AXUIElementCreateApplication, AXUIElementRef,
    CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRemoveSource, CFRunLoopRunInMode,
    CFStringRef, CfRef,
};
use crate::tree::frontmost_app_pid;

/// macOS Accessibility notification names registered on each attached `AXObserver`.
///
/// Tracks focus changes (`AXFocusedUIElementChanged`), value edits (`AXValueChanged`),
/// title updates (`AXTitleChanged`), and new window creation (`AXWindowCreated`).
const OBSERVED_NOTIFICATIONS: &[&str] = &[
    "AXFocusedUIElementChanged",
    "AXValueChanged",
    "AXTitleChanged",
    "AXWindowCreated",
];

/// Heap-allocated callback context passed as the raw `refcon` pointer to
/// `AXObserverAddNotification` and freed when [`ActiveObserver`] drops.
struct ObserverContext {
    /// Bounded publisher handle used to forward normalized [`UiEvent`] values.
    publisher: EventPublisher,
    /// POSIX process ID of the application currently being observed.
    pid: i32,
    /// Whether `AXFocusedUIElementChanged` notifications should emit
    /// [`UiEvent::FocusChanged`] events.
    include_focus: bool,
}

/// Spawns a background `CFRunLoop` thread hosting an `AXObserver` for push-based
/// macOS accessibility notifications into an [`EventStream`].
///
/// Creates a bounded channel sized to `DEFAULT_EVENT_CHANNEL_CAPACITY`, then starts a
/// thread named `"optikos-mac-events"` that polls `frontmost_app_pid()`, drops and
/// re-attaches [`ActiveObserver`] whenever the frontmost app changes, and pumps
/// `CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.25, true)` in a loop to deliver push
/// callbacks while noticing app switches within ~250 ms.
///
/// # Inputs
/// - `filter`: [`EventFilter`] controlling which event categories are delivered.
///
/// # Returns
/// - `Ok(EventStream)` bound to the background observer thread.
pub fn subscribe_mac_events(filter: EventFilter) -> OptikosResult<EventStream> {
    let include_focus = filter.include_focus;
    let (publisher, stream) = EventStream::bounded(DEFAULT_EVENT_CHANNEL_CAPACITY, filter);

    thread::Builder::new()
        .name("optikos-mac-events".into())
        .spawn(move || {
            let mut active_pid: Option<i32> = None;
            let mut active_observer: Option<ActiveObserver> = None;

            loop {
                let current_pid = frontmost_app_pid();
                if current_pid != active_pid {
                    // Drop the previous observer (detaches from CFRunLoop and releases refs).
                    active_observer.take();
                    active_pid = current_pid;

                    if let Some(pid) = current_pid {
                        active_observer =
                            ActiveObserver::attach(pid, publisher.clone(), include_focus);
                    }
                }

                // Pump the current thread's CFRunLoop for up to 250ms to deliver push callbacks
                // while still noticing frontmost-app PID changes promptly.
                unsafe {
                    let _ = CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.25, true);
                }
            }
        })
        .ok();

    Ok(stream)
}

/// RAII owner of an attached macOS `AXObserver`, its target application element, its
/// registered notification names, and its heap-allocated [`ObserverContext`].
///
/// Ensures notifications are unregistered, the run-loop source is removed, and the raw
/// `context_ptr` allocation is freed cleanly on drop.
struct ActiveObserver {
    /// Owned `AXObserverRef` listening for notifications on `app_elem`.
    observer: CfRef,
    /// Owned `AXUIElementRef` representing the observed application process.
    app_elem: CfRef,
    /// `CFString` notification names that were successfully registered and must be
    /// removed on drop.
    notifications: Vec<CfRef>,
    /// Raw pointer to the boxed [`ObserverContext`] shared with `ax_observer_callback`.
    context_ptr: *mut ObserverContext,
}

impl ActiveObserver {
    /// Creates an `AXObserver` for `pid`, registers [`OBSERVED_NOTIFICATIONS`] on the
    /// application's `AXUIElement`, and attaches its run-loop source to the current
    /// thread's `CFRunLoop`.
    ///
    /// # Inputs
    /// - `pid`: POSIX process ID of the application to observe.
    /// - `publisher`: [`EventPublisher`] cloned into the callback's [`ObserverContext`].
    /// - `include_focus`: Whether focus-change notifications should be published.
    ///
    /// # Returns
    /// - `Some(ActiveObserver)` if the application element and observer were created
    ///   successfully; `None` otherwise.
    fn attach(pid: i32, publisher: EventPublisher, include_focus: bool) -> Option<Self> {
        let app_elem = CfRef::new(unsafe { AXUIElementCreateApplication(pid) })?;

        let mut observer_raw: AXObserverRef = ptr::null();
        let err = unsafe { AXObserverCreate(pid, ax_observer_callback, &mut observer_raw) };
        if err != kAXErrorSuccess || observer_raw.is_null() {
            return None;
        }
        let observer = CfRef::new(observer_raw)?;

        let context = Box::new(ObserverContext {
            publisher,
            pid,
            include_focus,
        });
        let context_ptr = Box::into_raw(context);

        let mut notifications = Vec::with_capacity(OBSERVED_NOTIFICATIONS.len());
        for &notif_name in OBSERVED_NOTIFICATIONS {
            if let Some(cf_name) = cf_string(notif_name) {
                let add_err = unsafe {
                    AXObserverAddNotification(
                        observer.as_ptr(),
                        app_elem.as_ptr(),
                        cf_name.as_ptr(),
                        context_ptr.cast::<c_void>(),
                    )
                };
                if add_err == kAXErrorSuccess {
                    notifications.push(cf_name);
                }
            }
        }

        let source = unsafe { AXObserverGetRunLoopSource(observer.as_ptr()) };
        if !source.is_null() {
            unsafe {
                let rl = CFRunLoopGetCurrent();
                CFRunLoopAddSource(rl, source, kCFRunLoopDefaultMode);
            }
        }

        Some(Self {
            observer,
            app_elem,
            notifications,
            context_ptr,
        })
    }
}

/// Unregisters all subscribed notifications, detaches the observer's run-loop source
/// from the current thread's `CFRunLoop`, and reclaims `context_ptr` via
/// `Box::from_raw`.
impl Drop for ActiveObserver {
    fn drop(&mut self) {
        for notif in &self.notifications {
            unsafe {
                let _ = AXObserverRemoveNotification(
                    self.observer.as_ptr(),
                    self.app_elem.as_ptr(),
                    notif.as_ptr(),
                );
            }
        }

        let source = unsafe { AXObserverGetRunLoopSource(self.observer.as_ptr()) };
        if !source.is_null() {
            unsafe {
                let rl = CFRunLoopGetCurrent();
                CFRunLoopRemoveSource(rl, source, kCFRunLoopDefaultMode);
            }
        }

        if !self.context_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.context_ptr));
            }
            self.context_ptr = ptr::null_mut();
        }
    }
}

/// C-ABI callback invoked by macOS `AXObserver` whenever a subscribed notification
/// fires on the observed application.
///
/// Safely ignores null `refcon` or `element` pointers. Reads the notification name via
/// `cf_to_string`, builds an [`EventNodeSummary`] via `summarize_ax_element`, captures
/// the current Unix epoch timestamp in milliseconds, and publishes
/// [`UiEvent::FocusChanged`] for `"AXFocusedUIElementChanged"` when
/// `ctx.include_focus` is `true`.
///
/// # Inputs
/// - `_observer`: Triggering `AXObserverRef` (unused).
/// - `element`: `AXUIElementRef` associated with the notification.
/// - `notification`: `CFStringRef` naming the fired Accessibility notification.
/// - `refcon`: Raw pointer to the owning [`ObserverContext`].
extern "C" fn ax_observer_callback(
    _observer: AXObserverRef,
    element: AXUIElementRef,
    notification: CFStringRef,
    refcon: *mut c_void,
) {
    if refcon.is_null() || element.is_null() {
        return;
    }

    let ctx = unsafe { &*(refcon.cast::<ObserverContext>()) };
    let notif_name = unsafe { cf_to_string(notification) }.unwrap_or_default();

    let summary = summarize_ax_element(element);
    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    match notif_name.as_str() {
        "AXFocusedUIElementChanged" if ctx.include_focus => {
            let ev = UiEvent::FocusChanged {
                timestamp_ms,
                window_id: ctx.pid as u64,
                node: summary,
                previous_hash: None,
            };
            let _ = ctx.publisher.publish(ev);
        }
        _ => {}
    }
}

/// Queries `AXRole`, `AXSubrole`, and `AXTitle` in a single batched IPC call and builds
/// an [`EventNodeSummary`] for an event payload.
///
/// # Inputs
/// - `elem`: Target `AXUIElementRef` reported by the Accessibility observer.
///
/// # Returns
/// - [`EventNodeSummary`] populated with the mapped [`Role`],
///   [`Capabilities::FOCUSED`], optional title, and `stable_hash: 0`.
fn summarize_ax_element(elem: AXUIElementRef) -> EventNodeSummary {
    let vals = unsafe { ax_copy_multi_attrs(elem, &["AXRole", "AXSubrole", "AXTitle"]) };
    let ax_role = vals[0]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) })
        .unwrap_or_default();
    let ax_subrole = vals[1]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) });
    let title = vals[2]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) });

    let role: Role = map_ax_role(&ax_role, ax_subrole.as_deref());
    EventNodeSummary {
        stable_hash: 0,
        role,
        capabilities: Capabilities::FOCUSED,
        name: title,
        value: None,
    }
}