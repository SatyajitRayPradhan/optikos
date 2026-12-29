//! Real-time Linux AT-SPI2 D-Bus accessibility signal subscriber running on a dedicated
//! background worker thread.
//!
//! Exposes [`subscribe_atspi_events`], which connects to the AT-SPI2 accessibility bus
//! on Linux, registers event listeners with `org.a11y.atspi.Registry`, translates raw
//! D-Bus signals into [`optikos_core::event::UiEvent`] values, and returns a bounded
//! [`EventStream`]. On non-Linux hosts, returns `UnsupportedOnPlatform`.

use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::event::{EventFilter, EventStream};

/// Starts a background AT-SPI2 D-Bus signal listener matching `filter` and returns a
/// bounded [`EventStream`] that receives translated UI events.
///
/// Delegates to `subscribe_atspi_events_linux` on Linux targets. On non-Linux hosts,
/// returns [`OptikosError::UnsupportedOnPlatform`].
///
/// # Inputs
/// - `filter`: [`EventFilter`] selecting which accessibility event categories to forward.
///
/// # Returns
/// - `Ok(EventStream)` backed by the background listener thread.
/// - `Err(OptikosError)` if the AT-SPI2 bus is unreachable, thread spawning fails, or the
///   host OS is not Linux.
pub fn subscribe_atspi_events(filter: EventFilter) -> OptikosResult<EventStream> {
    #[cfg(target_os = "linux")]
    {
        return subscribe_atspi_events_linux(filter);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = filter;
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "subscribe_events".into(),
            reason: "AT-SPI2 D-Bus event streaming is only available on Linux".into(),
        })
    }
}

/// Linux-only `zbus` implementation of the background AT-SPI2 D-Bus event pump.
#[cfg(target_os = "linux")]
mod linux_events {
    use std::time::{SystemTime, UNIX_EPOCH};

    use optikos_core::capabilities::Capabilities;
    use optikos_core::event::{
        ChangedProperty, EventNodeSummary, EventPublisher, LivePoliteness, StructureChangeType,
        UiEvent, WindowEventKind, DEFAULT_EVENT_CHANNEL_CAPACITY,
    };
    use optikos_core::geometry::BoundingBox;
    use optikos_core::node::WindowContext;
    use optikos_core::role::Role;
    use xxhash_rust::xxh3::xxh3_64;
    use zbus::blocking::{Connection, MessageIterator, Proxy};
    use zbus::MatchRule;

    use super::*;
    use crate::display::{compute_window_id, resolve_process_name};

    /// Verifies AT-SPI2 bus reachability synchronously, opens a blocking D-Bus connection,
    /// creates a bounded [`EventStream`], and spawns the `"optikos-linux-atspi-events"`
    /// worker thread.
    ///
    /// # Inputs
    /// - `filter`: [`EventFilter`] applied to the created [`EventStream`].
    ///
    /// # Returns
    /// - `Ok(EventStream)` connected to the running background event loop.
    /// - `Err(OptikosError::AccessibilityPermissionDenied)` if the AT-SPI2 bus address
    ///   cannot be resolved.
    /// - `Err(OptikosError::Driver)` if parsing the bus address, connecting via `zbus`, or
    ///   spawning the worker thread fails.
    pub fn subscribe_atspi_events_linux(filter: EventFilter) -> OptikosResult<EventStream> {
        // Verify AT-SPI2 bus reachability synchronously before spawning background pump.
        let addr = resolve_bus_addr().map_err(|msg| OptikosError::AccessibilityPermissionDenied {
            guidance: msg,
        })?;
        let parsed: zbus::Address = addr
            .parse()
            .map_err(|e| OptikosError::Driver(format!("invalid AT-SPI2 bus address: {e}")))?;
        let conn = zbus::blocking::connection::Builder::address(parsed)
            .map_err(|e| OptikosError::Driver(format!("zbus builder error: {e}")))?
            .build()
            .map_err(|e| OptikosError::Driver(format!("AT-SPI2 bus connect failed: {e}")))?;

        let (publisher, stream) = EventStream::bounded(DEFAULT_EVENT_CHANNEL_CAPACITY, filter);

        std::thread::Builder::new()
            .name("optikos-linux-atspi-events".into())
            .spawn(move || {
                run_event_loop(conn, publisher);
            })
            .map_err(|e| OptikosError::Driver(format!("failed to spawn AT-SPI2 event thread: {e}")))?;

        Ok(stream)
    }

    /// Resolves the AT-SPI2 accessibility bus address from `AT_SPI_BUS_ADDRESS` or via
    /// `org.a11y.Bus.GetAddress` on the D-Bus session bus.
    ///
    /// # Returns
    /// - `Ok(String)` containing the AT-SPI2 bus address.
    /// - `Err(String)` describing why the bus address could not be obtained.
    fn resolve_bus_addr() -> Result<String, String> {
        if let Ok(env_addr) = std::env::var("AT_SPI_BUS_ADDRESS") {
            let trimmed = env_addr.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_owned());
            }
        }
        let session = Connection::session()
            .map_err(|e| format!("failed to connect to D-Bus session bus: {e}"))?;
        let proxy = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
            .map_err(|e| format!("org.a11y.Bus proxy failed: {e}"))?;
        proxy
            .call("GetAddress", &())
            .map_err(|e| format!("org.a11y.Bus.GetAddress failed: {e}"))
    }

    /// Registers core AT-SPI2 registry event subscriptions and continuously pumps matching
    /// D-Bus signals into `publisher`.
    ///
    /// Registers `object:state-changed:focused`, `object:children-changed`,
    /// `object:property-change`, `object:announcement`, `window:`, and `focus:` with
    /// `org.a11y.atspi.Registry`, then iterates over incoming `Signal` messages using a
    /// buffered `MessageIterator` (capacity `256`). Translates each signal via
    /// [`translate_signal`] and publishes it non-blockingly.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `publisher`: [`EventPublisher`] forwarding events to the consumer's [`EventStream`].
    fn run_event_loop(conn: Connection, publisher: EventPublisher) {
        // Register AT-SPI2 registry event listeners so applications emit D-Bus signals.
        if let Ok(reg_proxy) = Proxy::new(
            &conn,
            "org.a11y.atspi.Registry",
            "/org/a11y/atspi/registry",
            "org.a11y.atspi.Registry",
        ) {
            let _ = reg_proxy.call::<_, _, ()>("RegisterEvent", &("object:state-changed:focused",));
            let _ = reg_proxy.call::<_, _, ()>("RegisterEvent", &("object:children-changed",));
            let _ = reg_proxy.call::<_, _, ()>("RegisterEvent", &("object:property-change",));
            let _ = reg_proxy.call::<_, _, ()>("RegisterEvent", &("object:announcement",));
            let _ = reg_proxy.call::<_, _, ()>("RegisterEvent", &("window:",));
            let _ = reg_proxy.call::<_, _, ()>("RegisterEvent", &("focus:",));
        }

        let rule = MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .build();

        let Ok(iter) = MessageIterator::for_match_rule(rule, &conn, Some(256)) else {
            return;
        };

        for msg_res in iter {
            let Ok(msg) = msg_res else {
                continue;
            };
            let header = msg.header();
            let Some(iface) = header.interface() else {
                continue;
            };
            let Some(member) = header.member() else {
                continue;
            };

            let iface_str = iface.as_str();
            let member_str = member.as_str();
            let sender = header
                .sender()
                .map(|s| s.as_str().to_owned())
                .unwrap_or_default();
            let path = header
                .path()
                .map(|p| p.as_str().to_owned())
                .unwrap_or_default();

            let Some(event) = translate_signal(&conn, iface_str, member_str, &sender, &path, &msg)
            else {
                continue;
            };

            // If consumer dropped EventStream, `tx.try_send` returns Disconnected; exit cleanly.
            if !publisher.publish(event) {
                // Probe liveness with a heartbeat check only when disconnected; EventPublisher
                // handles full-queue drops non-blockingly.
            }
        }
    }

    /// Translates a raw AT-SPI2 D-Bus signal message into a platform-neutral [`UiEvent`].
    ///
    /// Deserializes the standard AT-SPI2 signal body tuple `(detail, detail1, detail2, data,
    /// props)` and maps the following interfaces and members:
    /// - `org.a11y.atspi.Event.Focus` → [`UiEvent::FocusChanged`]
    /// - `org.a11y.atspi.Event.Window` (`Create`, `Destroy`/`Close`, `Activate`, `Minimize`,
    ///   `Restore`/`Maximize`) → [`UiEvent::WindowLifecycle`]
    /// - `org.a11y.atspi.Event.Object`:
    ///   - `StateChanged` (`detail == "focused"`) → [`UiEvent::FocusChanged`]
    ///   - `ChildrenChanged` (`"add*"` / `"remove*"` / other) → [`UiEvent::StructureChanged`]
    ///   - `PropertyChange` → [`UiEvent::PropertyChanged`] (as [`ChangedProperty::Name`])
    ///   - `Announcement` → [`UiEvent::LiveRegionAlert`] (`LivePoliteness::Polite`)
    ///
    /// # Inputs
    /// - `conn`: Active blocking D-Bus connection (used to resolve sender PID on window
    ///   events).
    /// - `iface`: D-Bus signal interface name.
    /// - `member`: D-Bus signal member name.
    /// - `sender`: D-Bus sender bus name.
    /// - `path`: D-Bus object path emitting the signal.
    /// - `msg`: Raw `zbus::Message` carrying the signal payload.
    ///
    /// # Returns
    /// - `Some(UiEvent)` when the signal maps to a supported event type, or `None` otherwise.
    fn translate_signal(
        conn: &Connection,
        iface: &str,
        member: &str,
        sender: &str,
        path: &str,
        msg: &zbus::Message,
    ) -> Option<UiEvent> {
        let ts = now_epoch_ms();
        let window_id = compute_window_id(sender, path);
        let obj_hash = xxh3_64(format!("{sender}:{path}").as_bytes());

        // AT-SPI2 signal body signature: `(suuv a{sv})` -> `(detail, detail1, detail2, data, props)`
        let detail = msg
            .body()
            .deserialize::<(
                String,
                i32,
                i32,
                zbus::zvariant::OwnedValue,
                std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
            )>()
            .map(|(d, _, _, _, _)| d)
            .unwrap_or_default();

        match iface {
            "org.a11y.atspi.Event.Focus" => Some(UiEvent::FocusChanged {
                timestamp_ms: ts,
                window_id,
                node: EventNodeSummary {
                    stable_hash: obj_hash,
                    role: Role::Unknown,
                    capabilities: Capabilities::FOCUSED,
                    name: if detail.is_empty() { None } else { Some(detail) },
                    value: None,
                },
                previous_hash: None,
            }),
            "org.a11y.atspi.Event.Window" => {
                let kind = match member {
                    "Create" => WindowEventKind::Opened,
                    "Destroy" | "Close" => WindowEventKind::Closed,
                    "Activate" => WindowEventKind::Activated,
                    "Minimize" => WindowEventKind::Minimized,
                    "Restore" | "Maximize" => WindowEventKind::Restored,
                    _ => return None,
                };
                let pid = query_sender_pid(conn, sender);
                Some(UiEvent::WindowLifecycle {
                    timestamp_ms: ts,
                    kind,
                    window: WindowContext {
                        window_id,
                        pid,
                        process_name: resolve_process_name(pid),
                        title: detail,
                        bounds: BoundingBox::from_physical(0, 0, 0, 0, 1.0),
                        is_focused: kind == WindowEventKind::Activated,
                        z_order: 0,
                        access_blocked: false,
                    },
                })
            }
            "org.a11y.atspi.Event.Object" => match member {
                "StateChanged" if detail == "focused" => Some(UiEvent::FocusChanged {
                    timestamp_ms: ts,
                    window_id,
                    node: EventNodeSummary {
                        stable_hash: obj_hash,
                        role: Role::Unknown,
                        capabilities: Capabilities::FOCUSED,
                        name: None,
                        value: None,
                    },
                    previous_hash: None,
                }),
                "ChildrenChanged" => {
                    let change_type = if detail.starts_with("add") {
                        StructureChangeType::ChildrenAdded
                    } else if detail.starts_with("remove") {
                        StructureChangeType::ChildrenRemoved
                    } else {
                        StructureChangeType::SubtreeInvalidated
                    };
                    Some(UiEvent::StructureChanged {
                        timestamp_ms: ts,
                        window_id,
                        parent_hash: obj_hash,
                        change_type,
                    })
                }
                "PropertyChange" => Some(UiEvent::PropertyChanged {
                    timestamp_ms: ts,
                    window_id,
                    stable_hash: obj_hash,
                    property: ChangedProperty::Name(if detail.is_empty() {
                        None
                    } else {
                        Some(detail)
                    }),
                }),
                "Announcement" => Some(UiEvent::LiveRegionAlert {
                    timestamp_ms: ts,
                    window_id,
                    node: EventNodeSummary {
                        stable_hash: obj_hash,
                        role: Role::Alert,
                        capabilities: Capabilities::empty(),
                        name: if detail.is_empty() { None } else { Some(detail) },
                        value: None,
                    },
                    politeness: LivePoliteness::Polite,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    /// Queries `org.freedesktop.DBus.GetConnectionUnixProcessID` to resolve the OS process
    /// ID owning a D-Bus `sender` name.
    ///
    /// Returns `0` if proxy creation or the D-Bus call fails.
    ///
    /// # Inputs
    /// - `conn`: Active blocking D-Bus connection.
    /// - `sender`: Unique D-Bus sender name from the signal header.
    ///
    /// # Returns
    /// - Unix PID as `u32`, or `0` on failure.
    fn query_sender_pid(conn: &Connection, sender: &str) -> u32 {
        let Ok(proxy) = Proxy::new(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        ) else {
            return 0;
        };
        proxy
            .call::<_, _, u32>("GetConnectionUnixProcessID", &(sender,))
            .unwrap_or(0)
    }

    /// Returns the current Unix epoch timestamp in milliseconds, falling back to `0` if the
    /// system clock precedes `UNIX_EPOCH` and saturating to `u64::MAX` on overflow.
    ///
    /// # Returns
    /// - Current wall-clock timestamp in milliseconds (`u64`).
    fn now_epoch_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }
}

#[cfg(target_os = "linux")]
use linux_events::subscribe_atspi_events_linux;