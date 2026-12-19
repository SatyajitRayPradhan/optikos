use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::node::{NodeValue, UiNode, WindowContext};
use crate::role::Role;

/// Default bounded capacity of the non-blocking event ring channel (SPEC §7.3.B).
pub const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 512;

/// Default frame-window coalescing duration in milliseconds for burst
/// `StructureChanged` and `PropertyChanged` events (SPEC §7.3.B).
pub const DEFAULT_COALESCE_WINDOW_MS: u64 = 16;

/// Window lifecycle event kind (SPEC §7.3.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindowEventKind {
    Opened,
    Closed,
    Activated,
    Minimized,
    Restored,
}

/// Structural tree mutation subtype (SPEC §7.3.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StructureChangeType {
    ChildrenAdded,
    ChildrenRemoved,
    SubtreeInvalidated,
}

/// Property mutation payload carried by `UiEvent::PropertyChanged` (SPEC §7.3.A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ChangedProperty {
    Name(Option<String>),
    Value(Option<NodeValue>),
    Capabilities(Capabilities),
}

impl ChangedProperty {
    const fn discriminant_key(&self) -> u8 {
        match self {
            Self::Name(_) => 0,
            Self::Value(_) => 1,
            Self::Capabilities(_) => 2,
        }
    }
}

/// Politeness level for ARIA / native live-region announcements (SPEC §7.3.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LivePoliteness {
    #[default]
    Polite,
    Assertive,
}

/// Lightweight node summary embedded inside high-frequency accessibility events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventNodeSummary {
    pub stable_hash: u64,
    pub role: Role,
    pub capabilities: Capabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<NodeValue>,
}

impl From<&UiNode> for EventNodeSummary {
    fn from(node: &UiNode) -> Self {
        Self {
            stable_hash: node.stable_hash,
            role: node.role,
            capabilities: node.capabilities,
            name: node.name.clone(),
            value: node.value.clone(),
        }
    }
}

/// Canonical cross-platform accessibility event stream item (SPEC §7.3.A).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum UiEvent {
    FocusChanged {
        timestamp_ms: u64,
        window_id: u64,
        node: EventNodeSummary,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_hash: Option<u64>,
    },
    WindowLifecycle {
        timestamp_ms: u64,
        kind: WindowEventKind,
        window: WindowContext,
    },
    StructureChanged {
        timestamp_ms: u64,
        window_id: u64,
        parent_hash: u64,
        change_type: StructureChangeType,
    },
    PropertyChanged {
        timestamp_ms: u64,
        window_id: u64,
        stable_hash: u64,
        property: ChangedProperty,
    },
    LiveRegionAlert {
        timestamp_ms: u64,
        window_id: u64,
        node: EventNodeSummary,
        politeness: LivePoliteness,
    },
    /// Backpressure marker emitted when slow consumers fall behind channel capacity (SPEC §7.3.B).
    EventsDropped {
        timestamp_ms: u64,
        dropped_count: u64,
    },
}

/// Subscription filter passed to `PlatformDriver::subscribe_events` (SPEC §2.3, §9.3.A).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFilter {
    /// Optional OS process ID restriction (`None` = all permitted processes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Optional window handle restriction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<u64>,
    pub include_focus: bool,
    pub include_window: bool,
    pub include_structure: bool,
    pub include_property: bool,
    pub include_live_region: bool,
}

impl Default for EventFilter {
    fn default() -> Self {
        Self {
            pid: None,
            window_id: None,
            include_focus: true,
            include_window: true,
            include_structure: true,
            include_property: true,
            include_live_region: true,
        }
    }
}

impl EventFilter {
    /// Returns `true` if `event` matches the configured category and window filters.
    #[must_use]
    pub fn matches(&self, event: &UiEvent) -> bool {
        match event {
            UiEvent::FocusChanged { window_id, .. } => {
                self.include_focus && self.window_id.is_none_or(|id| id == *window_id)
            }
            UiEvent::WindowLifecycle { window, .. } => {
                self.include_window
                    && self.pid.is_none_or(|p| p == window.pid)
                    && self.window_id.is_none_or(|id| id == window.window_id)
            }
            UiEvent::StructureChanged { window_id, .. } => {
                self.include_structure && self.window_id.is_none_or(|id| id == *window_id)
            }
            UiEvent::PropertyChanged { window_id, .. } => {
                self.include_property && self.window_id.is_none_or(|id| id == *window_id)
            }
            UiEvent::LiveRegionAlert { window_id, .. } => {
                self.include_live_region && self.window_id.is_none_or(|id| id == *window_id)
            }
            UiEvent::EventsDropped { .. } => true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CoalesceKey {
    Structure {
        window_id: u64,
        parent_hash: u64,
    },
    Property {
        window_id: u64,
        stable_hash: u64,
        prop_kind: u8,
    },
}

fn coalesce_key(event: &UiEvent) -> Option<(CoalesceKey, u64)> {
    match event {
        UiEvent::StructureChanged {
            timestamp_ms,
            window_id,
            parent_hash,
            ..
        } => Some((
            CoalesceKey::Structure {
                window_id: *window_id,
                parent_hash: *parent_hash,
            },
            *timestamp_ms,
        )),
        UiEvent::PropertyChanged {
            timestamp_ms,
            window_id,
            stable_hash,
            property,
        } => Some((
            CoalesceKey::Property {
                window_id: *window_id,
                stable_hash: *stable_hash,
                prop_kind: property.discriminant_key(),
            },
            *timestamp_ms,
        )),
        _ => None,
    }
}

#[derive(Debug, Default)]
struct CoalesceState {
    last_sent_ms: HashMap<CoalesceKey, u64>,
    pending: HashMap<CoalesceKey, UiEvent>,
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Non-blocking bounded event publisher used by OS driver event pump threads (SPEC §7.3.B).
#[derive(Debug, Clone)]
pub struct EventPublisher {
    tx: SyncSender<UiEvent>,
    filter: EventFilter,
    dropped: Arc<AtomicU64>,
    coalesce_window_ms: u64,
    coalesce: Arc<Mutex<CoalesceState>>,
}

impl EventPublisher {
    /// Publishes an event without blocking the OS event loop.
    ///
    /// Consecutive `StructureChanged` or `PropertyChanged` events targeting the same
    /// node within `coalesce_window_ms` (default `16 ms`) are coalesced to the latest
    /// state. If the bounded channel is full, the event is dropped and counted so the
    /// consumer receives `UiEvent::EventsDropped`.
    pub fn publish(&self, event: UiEvent) -> bool {
        if !self.filter.matches(&event) {
            return false;
        }

        if let UiEvent::EventsDropped { .. } = event {
            return self.try_send_raw(event);
        }

        if self.coalesce_window_ms > 0 {
            if let Some((key, ts_ms)) = coalesce_key(&event) {
                let mut state = match self.coalesce.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };

                if let Some(&last_ts) = state.last_sent_ms.get(&key) {
                    if ts_ms.saturating_sub(last_ts) < self.coalesce_window_ms {
                        state.pending.insert(key, event);
                        return true;
                    }
                }

                state.pending.remove(&key);
                state.last_sent_ms.insert(key, ts_ms);
            }
        }

        self.try_send_raw(event)
    }

    /// Flushes any coalesced events whose `coalesce_window_ms` window has elapsed.
    pub fn flush_coalesced(&self, now_ms: u64) -> usize {
        let ready: Vec<UiEvent> = {
            let mut state = match self.coalesce.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            let keys_ready: Vec<CoalesceKey> = state
                .pending
                .keys()
                .copied()
                .filter(|k| {
                    state
                        .last_sent_ms
                        .get(k)
                        .is_none_or(|&last| now_ms.saturating_sub(last) >= self.coalesce_window_ms)
                })
                .collect();

            let mut out = Vec::with_capacity(keys_ready.len());
            for key in keys_ready {
                if let Some(evt) = state.pending.remove(&key) {
                    state.last_sent_ms.insert(key, now_ms);
                    out.push(evt);
                }
            }
            out
        };

        let mut sent = 0usize;
        for evt in ready {
            if self.try_send_raw(evt) {
                sent += 1;
            }
        }
        sent
    }

    /// Returns the total number of events currently dropped and not yet reported.
    #[must_use]
    pub fn pending_dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    fn try_send_raw(&self, event: UiEvent) -> bool {
        match self.tx.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }
}

/// Consumer handle receiving bounded real-time `UiEvent` items from a driver subscription.
#[derive(Debug)]
pub struct EventStream {
    rx: Receiver<UiEvent>,
    dropped: Arc<AtomicU64>,
}

impl EventStream {
    /// Creates a connected `(EventPublisher, EventStream)` pair with bounded capacity
    /// and the default `16 ms` coalescing window.
    #[must_use]
    pub fn bounded(capacity: usize, filter: EventFilter) -> (EventPublisher, Self) {
        Self::bounded_with_coalescing(capacity, filter, DEFAULT_COALESCE_WINDOW_MS)
    }

    /// Creates a connected `(EventPublisher, EventStream)` pair with explicit coalescing
    /// window in milliseconds (`0` disables coalescing).
    #[must_use]
    pub fn bounded_with_coalescing(
        capacity: usize,
        filter: EventFilter,
        coalesce_window_ms: u64,
    ) -> (EventPublisher, Self) {
        let (tx, rx) = mpsc::sync_channel(capacity.max(1));
        let dropped = Arc::new(AtomicU64::new(0));
        (
            EventPublisher {
                tx,
                filter,
                dropped: Arc::clone(&dropped),
                coalesce_window_ms,
                coalesce: Arc::new(Mutex::new(CoalesceState::default())),
            },
            Self { rx, dropped },
        )
    }

    /// Attempts to receive the next queued event without blocking.
    ///
    /// Emits `UiEvent::EventsDropped` first whenever backpressure drops occurred.
    #[must_use]
    pub fn try_recv(&self) -> Option<UiEvent> {
        let dropped_count = self.dropped.swap(0, Ordering::Relaxed);
        if dropped_count > 0 {
            return Some(UiEvent::EventsDropped {
                timestamp_ms: now_epoch_ms(),
                dropped_count,
            });
        }
        self.rx.try_recv().ok()
    }

    /// Blocks up to `timeout` waiting for the next event.
    ///
    /// Emits `UiEvent::EventsDropped` immediately if backpressure drops occurred.
    #[must_use]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<UiEvent> {
        let dropped_count = self.dropped.swap(0, Ordering::Relaxed);
        if dropped_count > 0 {
            return Some(UiEvent::EventsDropped {
                timestamp_ms: now_epoch_ms(),
                dropped_count,
            });
        }
        self.rx.recv_timeout(timeout).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_stream_filters_and_reports_events_dropped_on_overflow() {
        let filter = EventFilter {
            include_property: false,
            ..EventFilter::default()
        };
        let (publisher, stream) = EventStream::bounded_with_coalescing(2, filter, 0);

        // Filtered out
        assert!(!publisher.publish(UiEvent::PropertyChanged {
            timestamp_ms: 1,
            window_id: 10,
            stable_hash: 0x1234,
            property: ChangedProperty::Name(Some("Updated".into())),
        }));

        // Accepted up to capacity 2
        assert!(publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 2,
            window_id: 10,
            parent_hash: 0x1000,
            change_type: StructureChangeType::ChildrenAdded,
        }));
        assert!(publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 3,
            window_id: 10,
            parent_hash: 0x1000,
            change_type: StructureChangeType::ChildrenRemoved,
        }));

        // Channel full -> non-blocking drop counted
        assert!(!publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 4,
            window_id: 10,
            parent_hash: 0x1000,
            change_type: StructureChangeType::SubtreeInvalidated,
        }));

        match stream.try_recv() {
            Some(UiEvent::EventsDropped { dropped_count, .. }) => assert_eq!(dropped_count, 1),
            other => panic!("expected EventsDropped, got {other:?}"),
        }
        assert!(stream.try_recv().is_some());
        assert!(stream.try_recv().is_some());
        assert!(stream.try_recv().is_none());
    }

    #[test]
    fn event_publisher_coalesces_burst_within_16ms_window() {
        let (publisher, stream) = EventStream::bounded(16, EventFilter::default());

        // First event sent immediately
        assert!(publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 100,
            window_id: 1,
            parent_hash: 0xabc,
            change_type: StructureChangeType::ChildrenAdded,
        }));

        // Burst within 16ms window -> coalesced into latest state
        assert!(publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 105,
            window_id: 1,
            parent_hash: 0xabc,
            change_type: StructureChangeType::ChildrenRemoved,
        }));
        assert!(publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 112,
            window_id: 1,
            parent_hash: 0xabc,
            change_type: StructureChangeType::SubtreeInvalidated,
        }));

        // Only the initial event is queued so far
        match stream.try_recv() {
            Some(UiEvent::StructureChanged {
                     change_type: StructureChangeType::ChildrenAdded,
                     ..
                 }) => {}
            other => panic!("expected initial ChildrenAdded, got {other:?}"),
        }
        assert!(stream.try_recv().is_none());

        // After 16ms window elapses, flush emits the latest coalesced state
        assert_eq!(publisher.flush_coalesced(116), 1);
        match stream.try_recv() {
            Some(UiEvent::StructureChanged {
                     change_type: StructureChangeType::SubtreeInvalidated,
                     ..
                 }) => {}
            other => panic!("expected coalesced SubtreeInvalidated, got {other:?}"),
        }
        assert!(stream.try_recv().is_none());
    }
}