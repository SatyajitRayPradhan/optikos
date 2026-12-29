//! Windows UI Automation (COM/UIA) event handling, mutation tracking, and subscriber
//! broadcasting.
//!
//! Registers global UIA focus-changed, structure-changed, window lifecycle, and
//! live-region handlers on the `IUIAutomation` root element, records mutation
//! timestamps in [`MutationClock`] so `SettlePolicy::UntilTreeQuiet` knows when the UI
//! has stabilized, and forwards normalized [`UiEvent`] payloads to active subscribers
//! via [`SubscriberHub`].

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use optikos_core::capabilities::Capabilities;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{
    EventNodeSummary, EventPublisher, LivePoliteness, StructureChangeType, UiEvent,
    WindowEventKind,
};
use optikos_core::node::{NodeValue, REDACTED_VALUE};
use windows::core::{implement, Ref, Result as WinResult};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationElement, IUIAutomationEventHandler,
    IUIAutomationEventHandler_Impl, IUIAutomationFocusChangedEventHandler,
    IUIAutomationFocusChangedEventHandler_Impl, IUIAutomationStructureChangedEventHandler,
    IUIAutomationStructureChangedEventHandler_Impl, StructureChangeType as UiaStructureChange,
    StructureChangeType_ChildAdded, StructureChangeType_ChildRemoved,
    StructureChangeType_ChildrenBulkAdded, StructureChangeType_ChildrenBulkRemoved,
    StructureChangeType_ChildrenInvalidated, TreeScope_Subtree, UIA_CONTROLTYPE_ID,
    UIA_EVENT_ID, UIA_LiveRegionChangedEventId, UIA_Window_WindowClosedEventId,
    UIA_Window_WindowOpenedEventId,
};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use crate::uia_map::map_control_type_to_role;
use crate::window::build_window_context;

/// Shared monotonic timestamp tracker recording the latest UIA structure, focus, or
/// window mutation so `SettlePolicy::UntilTreeQuiet` can return as soon as the UI
/// stabilizes.
///
/// Stores milliseconds elapsed since `epoch` in an atomic integer so COM callback
/// threads can record mutations without taking a mutex.
#[derive(Debug)]
pub struct MutationClock {
    epoch: Instant,
    last_mutation_ms: AtomicU64,
}

/// Initializes a [`MutationClock`] anchored to the current `Instant::now()`.
impl Default for MutationClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MutationClock {
    /// Creates a new [`MutationClock`] with `epoch` set to `Instant::now()` and
    /// `last_mutation_ms` initialized to `0`.
    ///
    /// # Returns
    /// - A fresh [`MutationClock`] ready to track UIA mutations.
    #[must_use]
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            last_mutation_ms: AtomicU64::new(0),
        }
    }

    /// Records a UIA mutation at the current monotonic offset from `self.epoch`.
    ///
    /// Uses `Ordering::SeqCst` and saturates to `u64::MAX` if elapsed milliseconds ever
    /// overflow `u64`.
    pub fn mark_mutation(&self) {
        let elapsed = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_mutation_ms.store(elapsed, Ordering::SeqCst);
    }

    /// Returns the number of milliseconds elapsed since the most recent
    /// [`Self::mark_mutation`] call.
    ///
    /// Uses `saturating_sub` so it never underflows even under clock skew or concurrent
    /// updates.
    ///
    /// # Returns
    /// - Elapsed quiet duration in milliseconds.
    #[must_use]
    pub fn ms_since_last_mutation(&self) -> u64 {
        let now = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        let last = self.last_mutation_ms.load(Ordering::SeqCst);
        now.saturating_sub(last)
    }

    /// Blocks the calling thread until no UIA mutations occur for `quiet_window_ms`, or
    /// until `max_wait_ms` elapses.
    ///
    /// Clamps `quiet_window_ms` to `10..=1_000` ms and `max_wait_ms` to `quiet..=5_000` ms,
    /// polling [`Self::ms_since_last_mutation`] every `8 ms`.
    ///
    /// # Inputs
    /// - `quiet_window_ms`: Required quiet period with no mutations before returning.
    /// - `max_wait_ms`: Upper bound on total wait time even if mutations keep firing.
    pub fn wait_until_quiet(&self, quiet_window_ms: u64, max_wait_ms: u64) {
        let quiet = quiet_window_ms.clamp(10, 1_000);
        let max_wait = Duration::from_millis(max_wait_ms.clamp(quiet, 5_000));
        let start = Instant::now();

        while start.elapsed() < max_wait {
            if self.ms_since_last_mutation() >= quiet {
                return;
            }
            thread::sleep(Duration::from_millis(8));
        }
    }
}

/// Thread-safe registry of active [`EventPublisher`] subscribers fed by UIA COM
/// event callbacks.
///
/// Also caches `last_focus_hash` atomically to help track focus transitions across
/// callbacks.
#[derive(Debug, Default)]
pub struct SubscriberHub {
    subscribers: Mutex<Vec<EventPublisher>>,
    last_focus_hash: AtomicU64,
}

impl SubscriberHub {
    /// Creates an empty [`SubscriberHub`] with no subscribers and `last_focus_hash` set to
    /// `0`.
    ///
    /// # Returns
    /// - A newly initialized [`SubscriberHub`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers a new [`EventPublisher`] to receive future broadcasted [`UiEvent`] values.
    ///
    /// Silently does nothing if the internal subscriber mutex is poisoned.
    ///
    /// # Inputs
    /// - `publisher`: Bounded [`EventPublisher`] handle returned by `EventStream::bounded`.
    pub fn add_subscriber(&self, publisher: EventPublisher) {
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.push(publisher);
        }
    }

    /// Clones and publishes `event` to every registered [`EventPublisher`] subscriber.
    ///
    /// Individual publish errors (such as a dropped or full subscriber channel) are ignored
    /// so one slow consumer never blocks the rest. Silently does nothing if the internal
    /// mutex is poisoned.
    ///
    /// # Inputs
    /// - `event`: [`UiEvent`] payload to broadcast.
    pub fn broadcast(&self, event: &UiEvent) {
        if let Ok(guard) = self.subscribers.lock() {
            for pub_handle in guard.iter() {
                let _ = pub_handle.publish(event.clone());
            }
        }
    }
}

/// RAII guard that keeps COM event-handler interface references alive for the lifetime
/// of `WindowsDriver` and unregisters them on drop.
pub struct UiaEventRegistration {
    uia: IUIAutomation,
    _focus_handler: IUIAutomationFocusChangedEventHandler,
    _structure_handler: IUIAutomationStructureChangedEventHandler,
    _general_handler: IUIAutomationEventHandler,
}

/// Calls `IUIAutomation::RemoveAllEventHandlers()` to detach all registered UIA
/// callbacks when `UiaEventRegistration` is dropped, ignoring errors during teardown.
impl Drop for UiaEventRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = self.uia.RemoveAllEventHandlers();
        }
    }
}

/// Registers global UIA focus-changed, structure-changed, window opened/closed, and
/// live-region changed handlers on `uia`.
///
/// Fetches the desktop root element via `GetRootElement()`, constructs the COM handler
/// objects (`FocusHandler`, `StructureHandler`, `GeneralEventHandler`), attaches the
/// focus and structure handlers (returning an error if either fails), and registers
/// `UIA_Window_WindowOpenedEventId`, `UIA_Window_WindowClosedEventId`, and
/// `UIA_LiveRegionChangedEventId` on a best-effort basis.
///
/// # Inputs
/// - `uia`: Active `IUIAutomation` instance.
/// - `clock`: Shared [`MutationClock`] updated on every incoming UIA event.
/// - `hub`: Shared [`SubscriberHub`] receiving normalized [`UiEvent`] broadcasts.
///
/// # Returns
/// - `Ok(UiaEventRegistration)` whose lifetime keeps the handlers registered.
/// - `Err(OptikosError::Driver)` if fetching the root element or registering the
///   focus/structure handlers fails.
pub fn register_uia_event_handlers(
    uia: &IUIAutomation,
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
) -> OptikosResult<UiaEventRegistration> {
    let root = unsafe { uia.GetRootElement() }
        .map_err(|e| OptikosError::Driver(format!("GetRootElement failed: {e}")))?;

    let focus_handler: IUIAutomationFocusChangedEventHandler = FocusHandler {
        clock: Arc::clone(&clock),
        hub: Arc::clone(&hub),
    }
        .into();

    let structure_handler: IUIAutomationStructureChangedEventHandler = StructureHandler {
        clock: Arc::clone(&clock),
        hub: Arc::clone(&hub),
    }
        .into();

    let general_handler: IUIAutomationEventHandler = GeneralEventHandler { clock, hub }.into();

    unsafe {
        uia.AddFocusChangedEventHandler(None, &focus_handler)
            .map_err(|e| OptikosError::Driver(format!("AddFocusChangedEventHandler failed: {e}")))?;

        uia.AddStructureChangedEventHandler(&root, TreeScope_Subtree, None, &structure_handler)
            .map_err(|e| {
                OptikosError::Driver(format!("AddStructureChangedEventHandler failed: {e}"))
            })?;

        for event_id in [
            UIA_Window_WindowOpenedEventId,
            UIA_Window_WindowClosedEventId,
            UIA_LiveRegionChangedEventId,
        ] {
            let _ = uia.AddAutomationEventHandler(
                event_id,
                &root,
                TreeScope_Subtree,
                None,
                &general_handler,
            );
        }
    }

    Ok(UiaEventRegistration {
        uia: uia.clone(),
        _focus_handler: focus_handler,
        _structure_handler: structure_handler,
        _general_handler: general_handler,
    })
}

/// COM callback handler implementing `IUIAutomationFocusChangedEventHandler`.
///
/// Marks mutations on the shared [`MutationClock`] and broadcasts normalized
/// [`UiEvent::FocusChanged`] events through [`SubscriberHub`].
#[implement(IUIAutomationFocusChangedEventHandler)]
struct FocusHandler {
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
}

#[allow(non_snake_case)]
impl IUIAutomationFocusChangedEventHandler_Impl for FocusHandler_Impl {
    /// Handles a UIA focus-changed callback by recording the mutation timestamp,
    /// building an [`EventNodeSummary`] for the newly focused element, swapping
    /// `last_focus_hash` in [`SubscriberHub`], and broadcasting
    /// [`UiEvent::FocusChanged`].
    ///
    /// Returns `Ok(())` immediately if `sender` is null.
    ///
    /// # Inputs
    /// - `sender`: Borrowed `IUIAutomationElement` reference that received focus.
    ///
    /// # Returns
    /// - `Ok(())` unconditionally to satisfy the COM callback contract.
    fn HandleFocusChangedEvent(&self, sender: Ref<'_, IUIAutomationElement>) -> WinResult<()> {
        self.clock.mark_mutation();
        let Some(elem) = sender.as_ref() else {
            return Ok(());
        };

        let summary = build_event_node_summary(elem);
        let prev = self
            .hub
            .last_focus_hash
            .swap(summary.stable_hash, Ordering::SeqCst);
        let window_id = resolve_element_window_id(elem);

        self.hub.broadcast(&UiEvent::FocusChanged {
            timestamp_ms: now_epoch_ms(),
            window_id,
            node: summary,
            previous_hash: (prev != 0).then_some(prev),
        });
        Ok(())
    }
}

/// COM callback handler implementing `IUIAutomationStructureChangedEventHandler`.
///
/// Marks mutations on the shared [`MutationClock`] and broadcasts normalized
/// [`UiEvent::StructureChanged`] events whenever child elements are added, removed,
/// or invalidated.
#[implement(IUIAutomationStructureChangedEventHandler)]
struct StructureHandler {
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
}

#[allow(non_snake_case)]
impl IUIAutomationStructureChangedEventHandler_Impl for StructureHandler_Impl {
    /// Handles a UIA structure-changed callback by recording the mutation timestamp,
    /// mapping the Win32 `StructureChangeType` to [`StructureChangeType`], computing a
    /// lightweight element fingerprint via `quick_element_fingerprint`, and broadcasting
    /// [`UiEvent::StructureChanged`].
    ///
    /// Returns `Ok(())` immediately if `sender` is null. Bulk additions and removals are
    /// folded into `ChildrenAdded` and `ChildrenRemoved` respectively; invalidations and
    /// all other variants map to `SubtreeInvalidated`.
    ///
    /// # Inputs
    /// - `sender`: Borrowed `IUIAutomationElement` whose subtree changed.
    /// - `change_type`: Native UIA `StructureChangeType` flag.
    /// - `_runtime_id`: Native COM `SAFEARRAY` runtime ID (unused).
    ///
    /// # Returns
    /// - `Ok(())` unconditionally to satisfy the COM callback contract.
    fn HandleStructureChangedEvent(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
        change_type: UiaStructureChange,
        _runtime_id: *const windows::Win32::System::Com::SAFEARRAY,
    ) -> WinResult<()> {
        self.clock.mark_mutation();
        let Some(elem) = sender.as_ref() else {
            return Ok(());
        };

        let mapped_change = if change_type == StructureChangeType_ChildAdded
            || change_type == StructureChangeType_ChildrenBulkAdded
        {
            StructureChangeType::ChildrenAdded
        } else if change_type == StructureChangeType_ChildRemoved
            || change_type == StructureChangeType_ChildrenBulkRemoved
        {
            StructureChangeType::ChildrenRemoved
        } else if change_type == StructureChangeType_ChildrenInvalidated {
            StructureChangeType::SubtreeInvalidated
        } else {
            StructureChangeType::SubtreeInvalidated
        };

        let parent_hash = quick_element_fingerprint(elem);
        let window_id = resolve_element_window_id(elem);

        self.hub.broadcast(&UiEvent::StructureChanged {
            timestamp_ms: now_epoch_ms(),
            window_id,
            parent_hash,
            change_type: mapped_change,
        });
        Ok(())
    }
}

/// COM callback handler implementing `IUIAutomationEventHandler` for general UIA
/// automation events (window open/close lifecycle and live-region alerts).
///
/// Marks mutations on the shared [`MutationClock`] and broadcasts corresponding
/// [`UiEvent`] variants through [`SubscriberHub`].
#[implement(IUIAutomationEventHandler)]
struct GeneralEventHandler {
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
}

#[allow(non_snake_case)]
impl IUIAutomationEventHandler_Impl for GeneralEventHandler_Impl {
    /// Handles window lifecycle and live-region UIA events.
    ///
    /// Always records the mutation on `self.clock` and returns `Ok(())` immediately if
    /// `sender` is null.
    /// - **`UIA_Window_WindowOpenedEventId` / `UIA_Window_WindowClosedEventId`**: Builds
    ///   a [`WindowContext`] from the element's native `HWND` and the foreground window,
    ///   then broadcasts [`UiEvent::WindowLifecycle`].
    /// - **`UIA_LiveRegionChangedEventId`**: Builds an [`EventNodeSummary`] and
    ///   broadcasts [`UiEvent::LiveRegionAlert`] with [`LivePoliteness::Polite`].
    ///
    /// # Inputs
    /// - `sender`: Borrowed `IUIAutomationElement` that raised the event.
    /// - `event_id`: Native `UIA_EVENT_ID` identifying the event kind.
    ///
    /// # Returns
    /// - `Ok(())` unconditionally to satisfy the COM callback contract.
    fn HandleAutomationEvent(
        &self,
        sender: Ref<'_, IUIAutomationElement>,
        event_id: UIA_EVENT_ID,
    ) -> WinResult<()> {
        self.clock.mark_mutation();
        let Some(elem) = sender.as_ref() else {
            return Ok(());
        };

        if event_id == UIA_Window_WindowOpenedEventId || event_id == UIA_Window_WindowClosedEventId {
            let kind = if event_id == UIA_Window_WindowOpenedEventId {
                WindowEventKind::Opened
            } else {
                WindowEventKind::Closed
            };
            let hwnd = unsafe { elem.CurrentNativeWindowHandle() }.unwrap_or_default();
            let fg = unsafe { GetForegroundWindow() };
            if let Some(window) = build_window_context(hwnd, 0, fg) {
                self.hub.broadcast(&UiEvent::WindowLifecycle {
                    timestamp_ms: now_epoch_ms(),
                    kind,
                    window,
                });
            }
        } else if event_id == UIA_LiveRegionChangedEventId {
            let summary = build_event_node_summary(elem);
            let window_id = resolve_element_window_id(elem);
            self.hub.broadcast(&UiEvent::LiveRegionAlert {
                timestamp_ms: now_epoch_ms(),
                window_id,
                node: summary,
                politeness: LivePoliteness::Polite,
            });
        }

        Ok(())
    }
}

/// Constructs a compact [`EventNodeSummary`] from a live `IUIAutomationElement`
/// inside a COM event callback.
///
/// Maps the control type to a canonical `Role`, populates `DISABLED` and `PASSWORD`
/// capability flags, trims and filters empty names, and omits `name` while setting
/// `value` to [`REDACTED_VALUE`] for password fields.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` reported by UIA.
///
/// # Returns
/// - Populated [`EventNodeSummary`] containing the element's `quick_element_fingerprint`
///   hash, role, capabilities, optional name, and optional redacted value.
fn build_event_node_summary(elem: &IUIAutomationElement) -> EventNodeSummary {
    let ct = unsafe { elem.CurrentControlType() }.unwrap_or(UIA_CONTROLTYPE_ID(0));
    let role = map_control_type_to_role(ct, false);
    let is_password = unsafe { elem.CurrentIsPassword() }.is_ok_and(|b| b.as_bool());

    let mut caps = Capabilities::empty();
    if !unsafe { elem.CurrentIsEnabled() }.is_ok_and(|b| b.as_bool()) {
        caps.insert(Capabilities::DISABLED);
    }
    if is_password {
        caps.insert(Capabilities::PASSWORD);
    }

    let name = if is_password {
        None
    } else {
        unsafe { elem.CurrentName() }
            .ok()
            .and_then(|b| String::try_from(&b).ok())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
    };

    EventNodeSummary {
        stable_hash: quick_element_fingerprint(elem),
        role,
        capabilities: caps,
        name,
        value: is_password.then(|| NodeValue::text(REDACTED_VALUE)),
    }
}

/// Computes a fast 64-bit `xxh3_64` fingerprint for `elem` from its process ID,
/// control type ID, `AutomationId`, and `Name` separated by `0x1f` (Unit Separator).
///
/// Used inside event callbacks where full tree-path hashing would be too expensive.
/// Missing COM properties default to `0` or empty strings.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` to fingerprint.
///
/// # Returns
/// - 64-bit `xxh3_64` hash value.
fn quick_element_fingerprint(elem: &IUIAutomationElement) -> u64 {
    let ct = unsafe { elem.CurrentControlType() }.map_or(0, |c| c.0);
    let auto_id = unsafe { elem.CurrentAutomationId() }
        .ok()
        .and_then(|b| String::try_from(&b).ok())
        .unwrap_or_default();
    let name = unsafe { elem.CurrentName() }
        .ok()
        .and_then(|b| String::try_from(&b).ok())
        .unwrap_or_default();
    let pid = unsafe { elem.CurrentProcessId() }.unwrap_or(0);

    let mut buf = Vec::with_capacity(auto_id.len() + name.len() + 16);
    buf.extend_from_slice(&pid.to_le_bytes());
    buf.extend_from_slice(&ct.to_le_bytes());
    buf.extend_from_slice(auto_id.as_bytes());
    buf.push(0x1f);
    buf.extend_from_slice(name.as_bytes());
    xxhash_rust::xxh3::xxh3_64(&buf)
}

/// Reads the native Win32 window handle (`HWND`) associated with `elem` and returns
/// it as a `u64` identifier.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` to query.
///
/// # Returns
/// - The element's `HWND` cast to `u64`, or `0` if unavailable.
fn resolve_element_window_id(elem: &IUIAutomationElement) -> u64 {
    unsafe { elem.CurrentNativeWindowHandle() }.map_or(0, |hwnd: HWND| hwnd.0 as usize as u64)
}

/// Returns the current wall-clock time as milliseconds elapsed since `UNIX_EPOCH`.
///
/// Saturates to `u64::MAX` on overflow and returns `0` if the system clock precedes
/// the Unix epoch.
///
/// # Returns
/// - Current Unix epoch timestamp in milliseconds.
#[must_use]
pub fn now_epoch_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
        .unwrap_or(u64::MAX)
}