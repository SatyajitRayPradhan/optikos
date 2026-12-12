use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::node::{NodeValue, UiNode, WindowContext};
use crate::role::Role;

/// Default bounded capacity of the non-blocking event ring channel (SPEC §7.3.B).
pub const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 512;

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

/// Non-blocking bounded event publisher used by OS driver event pump threads (SPEC §7.3.B).
#[derive(Debug, Clone)]
pub struct EventPublisher {
    tx: SyncSender<UiEvent>,
    filter: EventFilter,
}

impl EventPublisher {
    /// Publishes an event without blocking the OS event loop; if the bounded channel
    /// is full, drops the incoming event cleanly rather than stalling native hooks.
    pub fn publish(&self, event: UiEvent) -> bool {
        if !self.filter.matches(&event) {
            return false;
        }
        match self.tx.try_send(event) {
            Ok(()) => true,
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
        }
    }
}

/// Consumer handle receiving bounded real-time `UiEvent` items from a driver subscription.
#[derive(Debug)]
pub struct EventStream {
    rx: Receiver<UiEvent>,
}

impl EventStream {
    /// Creates a connected `(EventPublisher, EventStream)` pair with bounded capacity.
    #[must_use]
    pub fn bounded(capacity: usize, filter: EventFilter) -> (EventPublisher, Self) {
        let (tx, rx) = mpsc::sync_channel(capacity.max(1));
        (EventPublisher { tx, filter }, Self { rx })
    }

    /// Attempts to receive the next queued event without blocking.
    #[must_use]
    pub fn try_recv(&self) -> Option<UiEvent> {
        self.rx.try_recv().ok()
    }

    /// Blocks up to `timeout` waiting for the next event.
    #[must_use]
    pub fn recv_timeout(&self, timeout: Duration) -> Option<UiEvent> {
        self.rx.recv_timeout(timeout).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_stream_filters_and_enforces_bounded_nonblocking_backpressure() {
        let filter = EventFilter {
            include_property: false,
            ..EventFilter::default()
        };
        let (publisher, stream) = EventStream::bounded(2, filter);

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

        // Channel full -> non-blocking drop
        assert!(!publisher.publish(UiEvent::StructureChanged {
            timestamp_ms: 4,
            window_id: 10,
            parent_hash: 0x1000,
            change_type: StructureChangeType::SubtreeInvalidated,
        }));

        assert!(stream.try_recv().is_some());
        assert!(stream.try_recv().is_some());
        assert!(stream.try_recv().is_none());
    }
}