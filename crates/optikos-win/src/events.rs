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

/// Shared monotonic timestamp tracker recording the latest UIA structure/focus/window mutation
/// so `SettlePolicy::UntilTreeQuiet` can return as soon as the UI stabilizes (SPEC §6.4.B).
#[derive(Debug)]
pub struct MutationClock {
    epoch: Instant,
    last_mutation_ms: AtomicU64,
}

impl Default for MutationClock {
    fn default() -> Self {
        Self::new()
    }
}

impl MutationClock {
    #[must_use]
    pub fn new() -> Self {
        Self {
            epoch: Instant::now(),
            last_mutation_ms: AtomicU64::new(0),
        }
    }

    pub fn mark_mutation(&self) {
        let elapsed = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.last_mutation_ms.store(elapsed, Ordering::SeqCst);
    }

    #[must_use]
    pub fn ms_since_last_mutation(&self) -> u64 {
        let now = u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
        let last = self.last_mutation_ms.load(Ordering::SeqCst);
        now.saturating_sub(last)
    }

    /// Waits until no UIA mutations occur for `quiet_window_ms`, bounded by `max_wait_ms`.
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

/// Thread-safe registry of active `EventPublisher` subscribers fed by UIA COM callbacks.
#[derive(Debug, Default)]
pub struct SubscriberHub {
    subscribers: Mutex<Vec<EventPublisher>>,
    last_focus_hash: AtomicU64,
}

impl SubscriberHub {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add_subscriber(&self, publisher: EventPublisher) {
        if let Ok(mut guard) = self.subscribers.lock() {
            guard.push(publisher);
        }
    }

    pub fn broadcast(&self, event: &UiEvent) {
        if let Ok(guard) = self.subscribers.lock() {
            for pub_handle in guard.iter() {
                let _ = pub_handle.publish(event.clone());
            }
        }
    }
}

/// Keeps COM event handler interface references alive for the lifetime of `WindowsDriver`.
pub struct UiaEventRegistration {
    uia: IUIAutomation,
    _focus_handler: IUIAutomationFocusChangedEventHandler,
    _structure_handler: IUIAutomationStructureChangedEventHandler,
    _general_handler: IUIAutomationEventHandler,
}

impl Drop for UiaEventRegistration {
    fn drop(&mut self) {
        unsafe {
            let _ = self.uia.RemoveAllEventHandlers();
        }
    }
}

/// Registers global UIA focus, structure, window, and live-region handlers on `uia`.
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

#[implement(IUIAutomationFocusChangedEventHandler)]
struct FocusHandler {
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
}

#[allow(non_snake_case)]
impl IUIAutomationFocusChangedEventHandler_Impl for FocusHandler_Impl {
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

#[implement(IUIAutomationStructureChangedEventHandler)]
struct StructureHandler {
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
}

#[allow(non_snake_case)]
impl IUIAutomationStructureChangedEventHandler_Impl for StructureHandler_Impl {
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

#[implement(IUIAutomationEventHandler)]
struct GeneralEventHandler {
    clock: Arc<MutationClock>,
    hub: Arc<SubscriberHub>,
}

#[allow(non_snake_case)]
impl IUIAutomationEventHandler_Impl for GeneralEventHandler_Impl {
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

fn resolve_element_window_id(elem: &IUIAutomationElement) -> u64 {
    unsafe { elem.CurrentNativeWindowHandle() }.map_or(0, |hwnd: HWND| hwnd.0 as usize as u64)
}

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