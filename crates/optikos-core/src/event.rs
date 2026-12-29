//! Cross-platform accessibility event schemas, filtering, and bounded event stream
//! dispatch primitives for `optikos-core`.
//!
//! Defines [`UiEvent`], lightweight node summaries, live-region politeness levels,
//! [`EventFilter`], and constants governing non-blocking channel capacity and
//! frame-window coalescing for high-frequency structural and property mutations.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::node::{NodeValue, UiNode, WindowContext};
use crate::role::Role;

/// Default bounded capacity of the non-blocking accessibility event ring channel.
pub const DEFAULT_EVENT_CHANNEL_CAPACITY: usize = 512;

/// Default frame-window coalescing duration in milliseconds for burst
/// `StructureChanged` and `PropertyChanged` events.
pub const DEFAULT_COALESCE_WINDOW_MS: u64 = 16;

/// Window lifecycle event kind carried by [`UiEvent::WindowLifecycle`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindowEventKind {
    /// A top-level window was created or became visible.
    Opened,
    /// A top-level window was closed or destroyed.
    Closed,
    /// A top-level window became the active foreground window.
    Activated,
    /// A top-level window was minimized.
    Minimized,
    /// A minimized or maximized window was restored to normal state.
    Restored,
}

/// Structural tree mutation subtype carried by [`UiEvent::StructureChanged`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StructureChangeType {
    /// One or more child nodes were inserted under the parent container.
    ChildrenAdded,
    /// One or more child nodes were removed from the parent container.
    ChildrenRemoved,
    /// The entire descendant subtree should be treated as stale and re-captured.
    SubtreeInvalidated,
}

/// Property mutation payload carried by [`UiEvent::PropertyChanged`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum ChangedProperty {
    /// The node's accessible `name` changed (or was cleared when `None`).
    Name(Option<String>),
    /// The node's semantic [`NodeValue`] changed (or was cleared when `None`).
    Value(Option<NodeValue>),
    /// The node's [`Capabilities`] bitmask changed.
    Capabilities(Capabilities),
}

impl ChangedProperty {
    /// Returns a compact numeric key identifying the [`ChangedProperty`] variant without
    /// inspecting its inner payload.
    ///
    /// Used by the event coalescing buffer to group and overwrite redundant property updates
    /// for the same `(window_id, stable_hash, property_kind)` within a single coalescing
    /// window.
    ///
    /// # Inputs
    /// - `&self`: The [`ChangedProperty`] instance to classify.
    ///
    /// # Returns
    /// - `0` for `Name`, `1` for `Value`, and `2` for `Capabilities`.
    const fn discriminant_key(&self) -> u8 {
        match self {
            Self::Name(_) => 0,
            Self::Value(_) => 1,
            Self::Capabilities(_) => 2,
        }
    }
}

/// Politeness level for ARIA and native live-region announcements.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum LivePoliteness {
    /// Wait for the next idle pause before announcing the update (default).
    #[default]
    Polite,
    /// Interrupt current speech or processing to announce the update immediately.
    Assertive,
}

/// Lightweight snapshot-free summary of a [`UiNode`] embedded inside high-frequency
/// accessibility events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventNodeSummary {
    /// Deterministic 64-bit structural hash identifying the node across snapshots.
    pub stable_hash: u64,
    /// Semantic [`Role`] of the node.
    pub role: Role,
    /// Current [`Capabilities`] bitmask on the node.
    pub capabilities: Capabilities,
    /// Optional accessible name of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Optional current [`NodeValue`] of the node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<NodeValue>,
}

/// Constructs an [`EventNodeSummary`] by copying scalar fields and cloning `name` and
/// `value` from a borrowed [`UiNode`].
///
/// Omits child subtrees, bounding boxes, and platform metadata to keep event payloads
/// small for high-frequency channel dispatch.
///
/// # Inputs
/// - `node`: Borrowed [`UiNode`] to summarize.
///
/// # Returns
/// - A lightweight [`EventNodeSummary`] representing `node`.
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

/// Canonical cross-platform accessibility event stream item emitted by platform drivers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum UiEvent {
    /// Active keyboard focus moved to `node`.
    FocusChanged {
        /// Event timestamp in Unix epoch milliseconds.
        timestamp_ms: u64,
        /// Identifier of the window containing `node`.
        window_id: u64,
        /// Summary of the newly focused node.
        node: EventNodeSummary,
        /// Deterministic hash of the previously focused node, if known.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        previous_hash: Option<u64>,
    },
    /// A top-level window opened, closed, activated, minimized, or restored.
    WindowLifecycle {
        /// Event timestamp in Unix epoch milliseconds.
        timestamp_ms: u64,
        /// Lifecycle transition kind.
        kind: WindowEventKind,
        /// Metadata describing the affected top-level window.
        window: WindowContext,
    },
    /// Descendant structure under `parent_hash` changed.
    StructureChanged {
        /// Event timestamp in Unix epoch milliseconds.
        timestamp_ms: u64,
        /// Identifier of the window containing the mutated subtree.
        window_id: u64,
        /// Deterministic hash of the parent container whose subtree changed.
        parent_hash: u64,
        /// Subtype describing the structural mutation.
        change_type: StructureChangeType,
    },
    /// A mutable property on node `stable_hash` changed.
    PropertyChanged {
        /// Event timestamp in Unix epoch milliseconds.
        timestamp_ms: u64,
        /// Identifier of the window containing the node.
        window_id: u64,
        /// Deterministic hash of the node whose property changed.
        stable_hash: u64,
        /// Updated property variant and value.
        property: ChangedProperty,
    },
    /// A live region emitted an announcement or alert.
    LiveRegionAlert {
        /// Event timestamp in Unix epoch milliseconds.
        timestamp_ms: u64,
        /// Identifier of the window containing the live region.
        window_id: u64,
        /// Summary of the announcing live-region node.
        node: EventNodeSummary,
        /// Urgency/politeness level of the announcement.
        politeness: LivePoliteness,
    },
    /// Backpressure marker emitted when slow consumers fall behind channel capacity.
    EventsDropped {
        /// Event timestamp in Unix epoch milliseconds when the drop was reported.
        timestamp_ms: u64,
        /// Number of events discarded before this marker was delivered.
        dropped_count: u64,
    },
}

/// Subscription filter passed to [`crate::driver::PlatformDriver::subscribe_events`].
///
/// Restricts which event categories, processes, and windows are forwarded to an
/// [`EventStream`] consumer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventFilter {
    /// Optional OS process ID restriction (`None` = all permitted processes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Optional window handle restriction (`None` = all permitted windows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_id: Option<u64>,
    /// Forward [`UiEvent::FocusChanged`] events when `true`.
    pub include_focus: bool,
    /// Forward [`UiEvent::WindowLifecycle`] events when `true`.
    pub include_window: bool,
    /// Forward [`UiEvent::StructureChanged`] events when `true`.
    pub include_structure: bool,
    /// Forward [`UiEvent::PropertyChanged`] events when `true`.
    pub include_property: bool,
    /// Forward [`UiEvent::LiveRegionAlert`] events when `true`.
    pub include_live_region: bool,
}

/// Returns an [`EventFilter`] that accepts all event categories across all processes and
/// windows.
///
/// Leaves `pid` and `window_id` unset (`None`) and enables `include_focus`,
/// `include_window`, `include_structure`, `include_property`, and `include_live_region`.
///
/// # Returns
/// - An unrestricted [`EventFilter`] subscribing to every [`UiEvent`] category.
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
    /// Returns `true` if `event` satisfies the configured category, process ID, and window ID
    /// filters.
    ///
    /// Matching behavior per variant:
    /// - `FocusChanged`, `StructureChanged`, `PropertyChanged`, and `LiveRegionAlert`:
    ///   Checks the corresponding `include_*` flag and optional `window_id`.
    /// - `WindowLifecycle`: Checks `include_window`, optional `pid`, and optional
    ///   `window_id`.
    /// - `EventsDropped`: Always returns `true` so backpressure notifications are never
    ///   silently suppressed by subscription filters.
    ///
    /// # Inputs
    /// - `&self`: The active [`EventFilter`].
    /// - `event`: Candidate [`UiEvent`] to evaluate.
    ///
    /// # Returns
    /// - `true` if `event` should be delivered to the subscriber; `false` otherwise.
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

/// Composite key used to coalesce burst accessibility events within a single frame window.
///
/// Groups repeated `StructureChanged` events by `(window_id, parent_hash)` and repeated
/// `PropertyChanged` events by `(window_id, stable_hash, prop_kind)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CoalesceKey {
    /// Coalescing key for [`UiEvent::StructureChanged`] events targeting the same parent.
    Structure {
        /// Identifier of the window containing the mutated container.
        window_id: u64,
        /// Deterministic hash of the parent container node.
        parent_hash: u64,
    },
    /// Coalescing key for [`UiEvent::PropertyChanged`] events targeting the same node
    /// property kind.
    Property {
        /// Identifier of the window containing the modified node.
        window_id: u64,
        /// Deterministic hash of the modified node.
        stable_hash: u64,
        /// Numeric discriminant returned by [`ChangedProperty::discriminant_key`].
        prop_kind: u8,
    },
}

/// Extracts a [`CoalesceKey`] and event timestamp for coalescible [`UiEvent`] variants.
///
/// Only [`UiEvent::StructureChanged`] and [`UiEvent::PropertyChanged`] participate in
/// burst coalescing; focus, window lifecycle, live-region alerts, and drop markers bypass
/// coalescing and return `None`.
///
/// # Inputs
/// - `event`: Candidate [`UiEvent`] to inspect.
///
/// # Returns
/// - `Some((CoalesceKey, u64))` pairing the coalescing key with `timestamp_ms` for
///   coalescible events, or `None` for events that must be emitted immediately.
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

/// Internal mutable state tracking per-key coalescing timestamps and deferred events.
#[derive(Debug, Default)]
struct CoalesceState {
    /// Timestamp (Unix epoch ms) when the last event for each key was emitted.
    last_sent_ms: HashMap<CoalesceKey, u64>,
    /// Most recent suppressed event buffered for each key until the coalescing window
    /// expires or the publisher flushes.
    pending: HashMap<CoalesceKey, UiEvent>,
}

/// Returns the current wall-clock time as milliseconds elapsed since `UNIX_EPOCH`.
///
/// Falls back to `0` if the system clock is earlier than the Unix epoch instead of
/// panicking.
///
/// # Returns
/// - Current timestamp in Unix epoch milliseconds (`u64`).
fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// Non-blocking, bounded event publisher used by OS driver event pump threads.
///
/// Applies an [`EventFilter`], coalesces burst `StructureChanged` and `PropertyChanged`
/// events within `coalesce_window_ms`, and tracks dropped events atomically when slow
/// consumers fill the bounded [`SyncSender`] channel.
#[derive(Debug, Clone)]
pub struct EventPublisher {
    /// Bounded synchronous channel sender feeding the paired [`EventStream`].
    tx: SyncSender<UiEvent>,
    /// Subscription filter evaluated before coalescing or enqueuing events.
    filter: EventFilter,
    /// Shared atomic counter accumulating events dropped due to full channel capacity.
    dropped: Arc<AtomicU64>,
    /// Coalescing window duration in milliseconds for burst events.
    coalesce_window_ms: u64,
    /// Shared mutex-guarded coalescing state tracking last-sent timestamps and pending
    /// updates.
    coalesce: Arc<Mutex<CoalesceState>>,
}

impl EventPublisher {
    /// Publishes a [`UiEvent`] without blocking the OS event loop.
    ///
    /// First checks [`EventFilter::matches`]; non-matching events are discarded and return
    /// `false`. [`UiEvent::EventsDropped`] markers bypass coalescing and are sent
    /// immediately via [`EventPublisher::try_send_raw`].
    ///
    /// When `coalesce_window_ms > 0` and the event yields a [`CoalesceKey`], consecutive
    /// `StructureChanged` or `PropertyChanged` events arriving within `coalesce_window_ms`
    /// of the last emitted timestamp for that key are stored in `state.pending` (overwriting
    /// any earlier buffered update) and return `true` without sending immediately. Once the
    /// window elapses, the pending entry is cleared, `last_sent_ms` is updated, and the event
    /// is forwarded to the bounded channel.
    ///
    /// # Inputs
    /// - `&self`: The [`EventPublisher`] instance.
    /// - `event`: The [`UiEvent`] to filter, optionally coalesce, and enqueue.
    ///
    /// # Returns
    /// - `true` if the event was enqueued immediately or absorbed into the coalescing buffer;
    ///   `false` if it was filtered out, dropped due to a full channel, or disconnected.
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

    /// Flushes any coalesced events whose `coalesce_window_ms` interval has elapsed relative
    /// to `now_ms`.
    ///
    /// Locks the coalescing state, extracts all pending events whose keys either have no
    /// prior send timestamp or satisfy `now_ms.saturating_sub(last) >= coalesce_window_ms`,
    /// updates `last_sent_ms` to `now_ms`, releases the lock, and attempts to send each ready
    /// event via [`EventPublisher::try_send_raw`].
    ///
    /// # Inputs
    /// - `&self`: The [`EventPublisher`] instance.
    /// - `now_ms`: Current wall-clock timestamp in Unix epoch milliseconds.
    ///
    /// # Returns
    /// - The number of flushed events successfully enqueued into the channel.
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

    /// Returns the total number of events dropped due to full channel capacity that have not
    /// yet been drained and reported as [`UiEvent::EventsDropped`].
    ///
    /// Reads the shared atomic counter with `Ordering::Relaxed`.
    ///
    /// # Inputs
    /// - `&self`: The [`EventPublisher`] instance.
    ///
    /// # Returns
    /// - Count of unreported dropped events currently accumulated.
    #[must_use]
    pub fn pending_dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Attempts a non-blocking send of `event` into the bounded [`SyncSender`] channel.
    ///
    /// If the channel is full (`TrySendError::Full`), increments the shared `dropped` counter
    /// with `Ordering::Relaxed` and returns `false`. If the receiving [`EventStream`] has
    /// been dropped (`TrySendError::Disconnected`), returns `false` without incrementing the
    /// drop counter.
    ///
    /// # Inputs
    /// - `&self`: The [`EventPublisher`] instance.
    /// - `event`: The [`UiEvent`] to enqueue directly.
    ///
    /// # Returns
    /// - `true` if `event` was accepted by the channel; `false` otherwise.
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

/// Consumer handle receiving bounded real-time [`UiEvent`] items from a driver
/// subscription.
///
/// Paired with an [`EventPublisher`] created via [`EventStream::bounded`] or
/// [`EventStream::bounded_with_coalescing`].
#[derive(Debug)]
pub struct EventStream {
    /// Receiving end of the bounded synchronous event channel.
    rx: Receiver<UiEvent>,
    /// Shared atomic counter tracking events dropped by the publisher due to backpressure.
    dropped: Arc<AtomicU64>,
}

impl EventStream {
    /// Creates a connected `(EventPublisher, EventStream)` pair with the specified bounded
    /// channel `capacity` and the default [`DEFAULT_COALESCE_WINDOW_MS`] (`16 ms`) coalescing
    /// window.
    ///
    /// Convenience wrapper delegating to [`EventStream::bounded_with_coalescing`].
    ///
    /// # Inputs
    /// - `capacity`: Maximum number of queued events (values below `1` are raised to `1`).
    /// - `filter`: [`EventFilter`] applied by the returned publisher before coalescing or
    ///   enqueueing.
    ///
    /// # Returns
    /// - A connected `(EventPublisher, EventStream)` pair sharing a bounded channel and
    ///   drop counter.
    #[must_use]
    pub fn bounded(capacity: usize, filter: EventFilter) -> (EventPublisher, Self) {
        Self::bounded_with_coalescing(capacity, filter, DEFAULT_COALESCE_WINDOW_MS)
    }

    /// Creates a connected `(EventPublisher, EventStream)` pair with bounded channel
    /// `capacity` and an explicit coalescing window in milliseconds.
    ///
    /// Clamps `capacity` to at least `1` before calling `mpsc::sync_channel`. Passing
    /// `coalesce_window_ms = 0` disables burst coalescing so every matching event is sent
    /// immediately.
    ///
    /// # Inputs
    /// - `capacity`: Maximum number of queued events (floored at `1`).
    /// - `filter`: [`EventFilter`] applied by the returned publisher.
    /// - `coalesce_window_ms`: Coalescing window duration in milliseconds (`0` disables
    ///   coalescing).
    ///
    /// # Returns
    /// - A connected `(EventPublisher, EventStream)` pair sharing the bounded channel,
    ///   drop counter, and coalescing state.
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

    /// Attempts to receive the next queued [`UiEvent`] without blocking.
    ///
    /// Atomically swaps the shared `dropped` counter to `0` using `Ordering::Relaxed` before
    /// polling the underlying channel. If one or more events were dropped due to backpressure
    /// since the previous receive call, returns `Some(UiEvent::EventsDropped { .. })` first
    /// with the current epoch timestamp from [`now_epoch_ms`].
    ///
    /// # Inputs
    /// - `&self`: The [`EventStream`] handle to poll.
    ///
    /// # Returns
    /// - `Some(UiEvent::EventsDropped { .. })` when backpressure drops have accumulated.
    /// - `Some(UiEvent)` if a queued event is immediately available.
    /// - `None` if no drops are pending and the channel is empty or disconnected.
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

    /// Blocks up to `timeout` waiting for the next queued [`UiEvent`].
    ///
    /// Atomically swaps the shared `dropped` counter to `0` using `Ordering::Relaxed` before
    /// waiting on the underlying channel. If backpressure drops occurred prior to this call,
    /// returns `Some(UiEvent::EventsDropped { .. })` immediately without sleeping for
    /// `timeout`.
    ///
    /// # Inputs
    /// - `&self`: The [`EventStream`] handle to receive from.
    /// - `timeout`: Maximum [`Duration`] to block waiting for an event.
    ///
    /// # Returns
    /// - `Some(UiEvent::EventsDropped { .. })` when backpressure drops have accumulated.
    /// - `Some(UiEvent)` if an event arrives before `timeout` elapses.
    /// - `None` if `timeout` expires or the paired [`EventPublisher`] has disconnected.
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

/// Unit tests verifying [`EventStream`] filtering, overflow drop reporting, and
/// frame-window burst coalescing in [`EventPublisher`].
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that [`EventFilter`] drops excluded event categories and that channel
    /// overflow emits [`UiEvent::EventsDropped`] before queued items.
    ///
    /// Configures an [`EventStream`] with capacity `2`, `coalesce_window_ms = 0`, and
    /// `include_property = false`, then confirms:
    /// 1. A `PropertyChanged` event is rejected (`publish` returns `false`).
    /// 2. Two `StructureChanged` events fill the channel (`publish` returns `true`).
    /// 3. A third `StructureChanged` event is dropped non-blockingly (`publish` returns
    ///    `false`) and increments the drop counter.
    /// 4. The first `try_recv` yields `UiEvent::EventsDropped { dropped_count: 1, .. }`,
    ///    followed by the two queued events and then `None`.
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

    /// Verifies that [`EventPublisher`] coalesces burst `StructureChanged` events targeting
    /// the same `(window_id, parent_hash)` within the default `16 ms` window.
    ///
    /// Sends an initial `ChildrenAdded` event at `t = 100`, followed by `ChildrenRemoved` at
    /// `t = 105` and `SubtreeInvalidated` at `t = 112`, asserting that only `ChildrenAdded`
    /// is immediately queued. Calling `flush_coalesced(116)` then emits a single
    /// `SubtreeInvalidated` event representing the latest coalesced state.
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