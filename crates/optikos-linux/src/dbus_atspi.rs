//! AT-SPI2 D-Bus discovery, tree traversal, semantic action dispatch, and Z-order
//! hit-testing over pure-Rust `zbus` blocking IPC (SPEC §4.2, §6.2.A, §10.2.A).

use std::collections::HashMap;

use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::{DisplayInfo, Point};
use optikos_core::node::{UiNode, WindowContext};
use optikos_core::security::AccessControlPolicy;
use optikos_core::snapshot::{CaptureScope, SnapshotOptions};

/// Live AT-SPI2 D-Bus object reference retained for direct semantic actuation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AtspiObjectRef {
    pub bus_name: String,
    pub object_path: String,
}

/// Captured window tree paired with a map of live `(bus_name, object_path)` handles
/// indexed by pre-hash structural path or post-hash `stable_hash`.
#[derive(Debug, Default)]
pub struct AtspiCaptureBatch {
    pub windows: Vec<WindowContext>,
    pub roots: Vec<UiNode>,
    pub raw_nodes_visited: usize,
    pub truncated: bool,
    pub live_handles: HashMap<(usize, Vec<usize>), AtspiObjectRef>,
}

/// Probes whether the AT-SPI2 accessibility bus is reachable and ensures screen-reader
/// accessibility bridges are enabled on the session bus.
pub fn probe_and_enable_atspi() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        let addr = resolve_atspi_bus_address()?;
        let _conn = connect_atspi_bus(&addr)?;
        enable_session_a11y_flags();
        return Ok(addr);
    }
    #[cfg(not(target_os = "linux"))]
    {
        Err("AT-SPI2 D-Bus is only available on Linux".into())
    }
}

/// Captures top-level windows and semantic subtrees from the live AT-SPI2 registry.
pub fn capture_atspi_trees(
    scope: &CaptureScope,
    options: &SnapshotOptions,
    displays: &[DisplayInfo],
    policy: &AccessControlPolicy,
    target_window_filter: Option<&AtspiObjectRef>,
) -> OptikosResult<AtspiCaptureBatch> {
    #[cfg(target_os = "linux")]
    {
        return capture_atspi_trees_linux(scope, options, displays, policy, target_window_filter);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (scope, options, displays, policy, target_window_filter);
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "capture_atspi_trees".into(),
            reason: "AT-SPI2 D-Bus perception is only available on Linux".into(),
        })
    }
}

/// Performs Z-order screen-space hit testing across visible top-level windows via
/// `org.a11y.atspi.Component.GetAccessibleAtPoint`.
pub fn atspi_hit_test(point: Point, displays: &[DisplayInfo]) -> OptikosResult<Option<UiNode>> {
    #[cfg(target_os = "linux")]
    {
        return atspi_hit_test_linux(point, displays);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (point, displays);
        Ok(None)
    }
}

/// Invokes a semantic action on a live AT-SPI2 object (`org.a11y.atspi.Action.DoAction`).
pub fn atspi_do_action(obj: &AtspiObjectRef, preferred_verbs: &[&str]) -> OptikosResult<bool> {
    #[cfg(target_os = "linux")]
    {
        return atspi_do_action_linux(obj, preferred_verbs);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (obj, preferred_verbs);
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "atspi_do_action".into(),
            reason: "AT-SPI2 D-Bus actuation is only available on Linux".into(),
        })
    }
}

/// Sets or inserts text via `org.a11y.atspi.EditableText`.
pub fn atspi_set_text(
    obj: &AtspiObjectRef,
    text: &str,
    clear_first: bool,
) -> OptikosResult<bool> {
    #[cfg(target_os = "linux")]
    {
        return atspi_set_text_linux(obj, text, clear_first);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (obj, text, clear_first);
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "atspi_set_text".into(),
            reason: "AT-SPI2 EditableText is only available on Linux".into(),
        })
    }
}

/// Sets a numeric range value via `org.a11y.atspi.Value.CurrentValue`.
pub fn atspi_set_range_value(obj: &AtspiObjectRef, value: f64) -> OptikosResult<bool> {
    #[cfg(target_os = "linux")]
    {
        return atspi_set_range_value_linux(obj, value);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (obj, value);
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "atspi_set_range_value".into(),
            reason: "AT-SPI2 Value interface is only available on Linux".into(),
        })
    }
}

/// Selects a child or invokes selection via `org.a11y.atspi.Selection` / `Action`.
pub fn atspi_select_object(obj: &AtspiObjectRef) -> OptikosResult<bool> {
    #[cfg(target_os = "linux")]
    {
        return atspi_select_object_linux(obj);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = obj;
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "atspi_select_object".into(),
            reason: "AT-SPI2 Selection interface is only available on Linux".into(),
        })
    }
}

/// Requests keyboard focus or scrolls an element into view via `org.a11y.atspi.Component`.
pub fn atspi_component_focus_or_scroll(
    obj: &AtspiObjectRef,
    scroll_only: bool,
) -> OptikosResult<bool> {
    #[cfg(target_os = "linux")]
    {
        return atspi_component_focus_or_scroll_linux(obj, scroll_only);
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (obj, scroll_only);
        Err(OptikosError::UnsupportedOnPlatform {
            platform: std::env::consts::OS,
            operation: "atspi_component_focus_or_scroll".into(),
            reason: "AT-SPI2 Component interface is only available on Linux".into(),
        })
    }
}

/// Helper that walks post-pruning `UiNode` trees and matches each node's `stable_hash`
/// to the closest recorded `AtspiObjectRef`.
pub fn bind_hashes_to_handles(
    roots: &[UiNode],
    raw_handles: &HashMap<(usize, Vec<usize>), AtspiObjectRef>,
) -> HashMap<u64, AtspiObjectRef> {
    let mut out = HashMap::new();
    for (root_idx, root) in roots.iter().enumerate() {
        let mut path = Vec::new();
        bind_recursive(root, root_idx, &mut path, raw_handles, &mut out);
    }
    out
}

fn bind_recursive(
    node: &UiNode,
    root_idx: usize,
    path: &mut Vec<usize>,
    raw_handles: &HashMap<(usize, Vec<usize>), AtspiObjectRef>,
    out: &mut HashMap<u64, AtspiObjectRef>,
) {
    if let Some(handle) = raw_handles.get(&(root_idx, path.clone())) {
        out.insert(node.stable_hash, handle.clone());
    }
    for (idx, child) in node.children.iter().enumerate() {
        path.push(idx);
        bind_recursive(child, root_idx, path, raw_handles, out);
        path.pop();
    }
}

// ============================================================================
// Linux-only `zbus` D-Bus AT-SPI2 implementation
// ============================================================================

#[cfg(target_os = "linux")]
mod linux_impl {
    use std::collections::HashSet;
    use std::time::{Duration, Instant};

    use optikos_core::capabilities::Capabilities;
    use optikos_core::geometry::BoundingBox;
    use optikos_core::node::{NodeValue, PlatformMeta, ToggleState};
    use optikos_core::role::Role;
    use zbus::blocking::{Connection, Proxy};
    use zbus::zvariant::{OwnedObjectPath, Value};

    use super::*;
    use crate::display::{compute_window_id, resolve_process_name, scale_factor_at};
    use crate::role_map::{
        atspi_role_name, capabilities_from_interfaces, map_atspi_role, map_atspi_states,
    };

    const REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
    const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
    const CACHE_PATH: &str = "/org/a11y/atspi/cache";
    const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
    const IFACE_ACTION: &str = "org.a11y.atspi.Action";
    const IFACE_CACHE: &str = "org.a11y.atspi.Cache";
    const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";
    const IFACE_EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
    const IFACE_SELECTION: &str = "org.a11y.atspi.Selection";
    const IFACE_TEXT: &str = "org.a11y.atspi.Text";
    const IFACE_VALUE: &str = "org.a11y.atspi.Value";

    /// `ATSPI_COORD_TYPE_SCREEN = 0`
    const COORD_TYPE_SCREEN: u32 = 0;
    /// `ATSPI_SCROLL_ANYWHERE = 6`
    const SCROLL_ANYWHERE: u32 = 6;

    /// Raw tuple layout returned by `org.a11y.atspi.Cache.GetItems`:
    /// `a((so)(so)(so)iiassusau)`
    type AtspiCacheItem = (
        (String, OwnedObjectPath),
        (String, OwnedObjectPath),
        (String, OwnedObjectPath),
        i32,
        i32,
        Vec<String>,
        String,
        u32,
        String,
        Vec<u32>,
    );

    #[derive(Debug, Clone)]
    struct CachedNodeData {
        interfaces: Vec<String>,
        name: Option<String>,
        description: Option<String>,
        role: u32,
        states: Vec<u32>,
    }

    fn fetch_cache_items(
        conn: &Connection,
        bus_name: &str,
    ) -> HashMap<(String, String), CachedNodeData> {
        let mut map = HashMap::new();
        let Ok(proxy) = Proxy::new(conn, bus_name, CACHE_PATH, IFACE_CACHE) else {
            return map;
        };
        let Ok(items) = proxy.call::<_, _, Vec<AtspiCacheItem>>("GetItems", &()) else {
            return map;
        };

        for (
            (obj_bus, obj_path),
            _app,
            _parent,
            _index,
            _child_count,
            interfaces,
            name,
            role,
            description,
            states,
        ) in items
        {
            let resolved_bus = if obj_bus.is_empty() {
                bus_name.to_owned()
            } else {
                obj_bus
            };
            let p_str = obj_path.as_str();
            if p_str.is_empty() || p_str == "/org/a11y/atspi/null" {
                continue;
            }
            let norm_name = {
                let t = name.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_owned())
                }
            };
            let norm_desc = {
                let t = description.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_owned())
                }
            };
            map.insert(
                (resolved_bus, p_str.to_owned()),
                CachedNodeData {
                    interfaces,
                    name: norm_name,
                    description: norm_desc,
                    role,
                    states,
                },
            );
        }
        map
    }

    pub fn resolve_atspi_bus_address() -> Result<String, String> {
        if let Ok(env_addr) = std::env::var("AT_SPI_BUS_ADDRESS") {
            let trimmed = env_addr.trim();
            if !trimmed.is_empty() {
                return Ok(trimmed.to_owned());
            }
        }

        let session = Connection::session()
            .map_err(|e| format!("failed to connect to D-Bus session bus: {e}"))?;
        let proxy = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")
            .map_err(|e| format!("failed to create org.a1y.Bus proxy: {e}"))?;
        let addr: String = proxy.call("GetAddress", &()).map_err(|e| {
            format!("org.a11y.Bus.GetAddress failed (is at-spi2-bus-launcher running?): {e}")
        })?;

        if addr.trim().is_empty() {
            Err("org.a11y.Bus.GetAddress returned an empty bus address".into())
        } else {
            Ok(addr)
        }
    }

    pub fn connect_atspi_bus(addr: &str) -> Result<Connection, String> {
        let parsed: zbus::Address = addr
            .parse()
            .map_err(|e| format!("invalid AT-SPI2 bus address '{addr}': {e}"))?;
        zbus::blocking::connection::Builder::address(parsed)
            .map_err(|e| format!("zbus address builder failed: {e}"))?
            .build()
            .map_err(|e| format!("failed to connect to AT-SPI2 accessibility bus: {e}"))
    }

    pub fn enable_session_a11y_flags() {
        let Ok(session) = Connection::session() else {
            return;
        };
        let Ok(status_proxy) =
            Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status")
        else {
            return;
        };
        let _ = status_proxy.set_property("ScreenReaderEnabled", true);
        let _ = status_proxy.set_property("IsEnabled", true);
    }

    fn fetch_children(
        conn: &Connection,
        bus_name: &str,
        path: &str,
    ) -> OptikosResult<Vec<AtspiObjectRef>> {
        let proxy = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE)
            .map_err(|e| OptikosError::Driver(format!("D-Bus proxy error: {e}")))?;
        let raw_children: Vec<(String, OwnedObjectPath)> = proxy
            .call("GetChildren", &())
            .map_err(|e| OptikosError::Driver(format!("GetChildren failed on {path}: {e}")))?;

        let mut out = Vec::with_capacity(raw_children.len());
        for (child_bus, child_path) in raw_children {
            let resolved_bus = if child_bus.is_empty() {
                bus_name.to_owned()
            } else {
                child_bus
            };
            let p_str = child_path.as_str();
            if !p_str.is_empty() && p_str != "/org/a11y/atspi/null" {
                out.push(AtspiObjectRef {
                    bus_name: resolved_bus,
                    object_path: p_str.to_owned(),
                });
            }
        }
        Ok(out)
    }

    fn fetch_pid(conn: &Connection, bus_name: &str) -> u32 {
        let Ok(dbus_proxy) = Proxy::new(
            conn,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        ) else {
            return 0;
        };
        dbus_proxy
            .call::<_, _, u32>("GetConnectionUnixProcessID", &(bus_name,))
            .unwrap_or(0)
    }

    fn fetch_extents(
        conn: &Connection,
        bus_name: &str,
        path: &str,
        displays: &[DisplayInfo],
    ) -> Option<BoundingBox> {
        let proxy = Proxy::new(conn, bus_name, path, IFACE_COMPONENT).ok()?;
        let (x, y, w, h): (i32, i32, i32, i32) =
            proxy.call("GetExtents", &(COORD_TYPE_SCREEN,)).ok()?;
        if w <= 0 || h <= 0 {
            return None;
        }
        let scale = scale_factor_at(displays, x, y);
        Some(BoundingBox::from_physical(
            x,
            y,
            u32::try_from(w).unwrap_or(0),
            u32::try_from(h).unwrap_or(0),
            scale,
        ))
    }

    fn fetch_string_prop(
        conn: &Connection,
        bus_name: &str,
        path: &str,
        prop: &str,
    ) -> Option<String> {
        let proxy = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE).ok()?;
        let val: String = proxy.get_property(prop).ok()?;
        let trimmed = val.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_owned())
        }
    }

    fn fetch_role(conn: &Connection, bus_name: &str, path: &str) -> u32 {
        let Ok(proxy) = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE) else {
            return 0;
        };
        proxy.call::<_, _, u32>("GetRole", &()).unwrap_or(0)
    }

    fn fetch_states(conn: &Connection, bus_name: &str, path: &str) -> Vec<u32> {
        let Ok(proxy) = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE) else {
            return Vec::new();
        };
        proxy
            .call::<_, _, Vec<u32>>("GetState", &())
            .unwrap_or_default()
    }

    fn fetch_interfaces(conn: &Connection, bus_name: &str, path: &str) -> Vec<String> {
        let Ok(proxy) = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE) else {
            return Vec::new();
        };
        proxy
            .call::<_, _, Vec<String>>("GetInterfaces", &())
            .unwrap_or_default()
    }

    fn fetch_accessible_id(conn: &Connection, bus_name: &str, path: &str) -> Option<String> {
        fetch_string_prop(conn, bus_name, path, "AccessibleId")
    }

    fn fetch_node_value(
        conn: &Connection,
        bus_name: &str,
        path: &str,
        role: Role,
        caps: Capabilities,
        interfaces: &[String],
    ) -> Option<NodeValue> {
        if caps.contains(Capabilities::TOGGLEABLE) {
            if caps.contains(Capabilities::INDETERMINATE) {
                return Some(NodeValue::Toggle(ToggleState::Indeterminate));
            }
            return Some(NodeValue::Toggle(if caps.contains(Capabilities::CHECKED) {
                ToggleState::On
            } else {
                ToggleState::Off
            }));
        }

        if interfaces.iter().any(|i| i == IFACE_VALUE) {
            if let Ok(val_proxy) = Proxy::new(conn, bus_name, path, IFACE_VALUE) {
                if let Ok(current) = val_proxy.get_property::<f64>("CurrentValue") {
                    let min = val_proxy.get_property::<f64>("MinimumValue").unwrap_or(0.0);
                    let max = val_proxy.get_property::<f64>("MaximumValue").unwrap_or(100.0);
                    let step = val_proxy.get_property::<f64>("MinimumIncrement").ok();
                    return Some(NodeValue::Range {
                        current,
                        min,
                        max,
                        step,
                    });
                }
            }
        }

        if matches!(
            role,
            Role::TextField | Role::TextArea | Role::SearchBox | Role::ComboBox | Role::SpinButton
        ) && interfaces.iter().any(|i| i == IFACE_TEXT)
        {
            if let Ok(text_proxy) = Proxy::new(conn, bus_name, path, IFACE_TEXT) {
                let char_count = text_proxy.get_property::<i32>("CharacterCount").unwrap_or(0);
                if std::env::var_os("OPTIKOS_DEBUG_ATSPI").is_some() {
                    eprintln!(
                        "[optikos-linux] text node {path} role={role:?} char_count={char_count}"
                    );
                }
                if char_count > 0 {
                    let bounded = char_count.min(8_192);
                    if let Ok(txt) = text_proxy.call::<_, _, String>("GetText", &(0i32, bounded))
                    {
                        let caret = text_proxy
                            .get_property::<i32>("CaretOffset")
                            .ok()
                            .and_then(|c| usize::try_from(c).ok());
                        return Some(NodeValue::Text {
                            text: txt,
                            caret_offset: caret,
                            selection: None,
                        });
                    }
                }
            }
        }

        None
    }

    pub fn capture_atspi_trees_linux(
        scope: &CaptureScope,
        options: &SnapshotOptions,
        displays: &[DisplayInfo],
        policy: &AccessControlPolicy,
        target_window_filter: Option<&AtspiObjectRef>,
    ) -> OptikosResult<AtspiCaptureBatch> {
        let start = Instant::now();
        let deadline = start + Duration::from_millis(options.timeout_ms);
        let debug_atspi = std::env::var_os("OPTIKOS_DEBUG_ATSPI").is_some();

        let addr = resolve_atspi_bus_address()
            .map_err(|msg| OptikosError::AccessibilityPermissionDenied { guidance: msg })?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        enable_session_a11y_flags();

        let apps = fetch_children(&conn, REGISTRY_DEST, ROOT_PATH)?;
        if debug_atspi {
            eprintln!("[optikos-linux] AT-SPI root apps count = {}", apps.len());
        }

        let mut batch = AtspiCaptureBatch::default();
        let mut visited: HashSet<(String, String)> = HashSet::new();
        let mut z_order: u32 = 0;

        for app in apps {
            if Instant::now() >= deadline || batch.raw_nodes_visited >= options.max_nodes {
                batch.truncated = true;
                break;
            }

            let pid = fetch_pid(&conn, &app.bus_name);
            let process_name = resolve_process_name(pid);

            if debug_atspi {
                eprintln!(
                    "[optikos-linux] app bus={} path={} pid={} proc={}",
                    app.bus_name, app.object_path, pid, process_name
                );
            }

            if let CaptureScope::ProcessId(target_pid) = scope {
                if pid != *target_pid {
                    continue;
                }
            }

            let app_cache = fetch_cache_items(&conn, &app.bus_name);

            let top_windows = match fetch_children(&conn, &app.bus_name, &app.object_path) {
                Ok(w) => w,
                Err(err) => {
                    if debug_atspi {
                        eprintln!(
                            "[optikos-linux] failed to fetch windows for {}: {err}",
                            app.bus_name
                        );
                    }
                    continue;
                }
            };

            if debug_atspi {
                eprintln!(
                    "[optikos-linux] app {} top_windows count = {}",
                    process_name,
                    top_windows.len()
                );
            }

            for win_ref in top_windows {
                if Instant::now() >= deadline || batch.raw_nodes_visited >= options.max_nodes {
                    batch.truncated = true;
                    break;
                }

                if let Some(filter_ref) = target_window_filter {
                    if filter_ref != &win_ref {
                        continue;
                    }
                }

                let win_id = compute_window_id(&win_ref.bus_name, &win_ref.object_path);
                if let CaptureScope::WindowHandle(target_id) = scope {
                    if win_id != *target_id {
                        continue;
                    }
                }

                let win_cached = app_cache.get(&(win_ref.bus_name.clone(), win_ref.object_path.clone()));
                let title = win_cached
                    .and_then(|c| c.name.clone())
                    .or_else(|| {
                        fetch_string_prop(&conn, &win_ref.bus_name, &win_ref.object_path, "Name")
                    })
                    .unwrap_or_default();

                if let CaptureScope::AppNameOrTitle(pattern) = scope {
                    let pat = pattern.trim().to_ascii_lowercase();
                    if !process_name.to_ascii_lowercase().contains(&pat)
                        && !title.to_ascii_lowercase().contains(&pat)
                    {
                        continue;
                    }
                }

                let win_states = win_cached
                    .map(|c| c.states.clone())
                    .unwrap_or_else(|| fetch_states(&conn, &win_ref.bus_name, &win_ref.object_path));
                let mut dummy_role = Role::Window;
                let win_caps = map_atspi_states(&win_states, &mut dummy_role);
                let is_focused = win_caps.contains(Capabilities::FOCUSED);
                let is_offscreen = win_caps.contains(Capabilities::OFFSCREEN);

                if debug_atspi {
                    eprintln!(
                        "[optikos-linux] win path={} title={:?} states={:?} focused={} offscreen={}",
                        win_ref.object_path, title, win_states, is_focused, is_offscreen
                    );
                }

                if !options.include_hidden_windows && is_offscreen {
                    continue;
                }

                if matches!(scope, CaptureScope::ActiveWindow) && !is_focused {
                    continue;
                }

                let bounds =
                    fetch_extents(&conn, &win_ref.bus_name, &win_ref.object_path, displays)
                        .unwrap_or_else(|| BoundingBox::from_physical(0, 0, 1280, 720, 1.0));

                let blocked = !policy.can_perceive(&process_name);
                let win_ctx = WindowContext {
                    window_id: win_id,
                    pid,
                    process_name: process_name.clone(),
                    title,
                    bounds,
                    is_focused,
                    z_order,
                    access_blocked: blocked,
                };
                z_order = z_order.saturating_add(1);
                batch.windows.push(win_ctx);

                if blocked {
                    continue;
                }

                let root_idx = batch.roots.len();
                let mut path = Vec::new();
                if let Some(root_node) = walk_node(
                    &conn,
                    &win_ref,
                    0,
                    root_idx,
                    &mut path,
                    options,
                    displays,
                    deadline,
                    &mut visited,
                    &app_cache,
                    &mut batch,
                ) {
                    batch.roots.push(root_node);
                }
            }
        }

        // Fallback if ActiveWindow matched nothing because WM didn't set STATE_FOCUSED on frame:
        // retry with Desktop scope for the first visible window.
        if matches!(scope, CaptureScope::ActiveWindow) && batch.roots.is_empty() && !batch.truncated
        {
            let desktop_batch = capture_atspi_trees_linux(
                &CaptureScope::Desktop,
                options,
                displays,
                policy,
                target_window_filter,
            )?;
            if let (Some(first_win), Some(first_root)) = (
                desktop_batch.windows.into_iter().next(),
                desktop_batch.roots.into_iter().next(),
            ) {
                batch.windows.push(first_win);
                batch.roots.push(first_root);
                batch.raw_nodes_visited = desktop_batch.raw_nodes_visited;
                batch.truncated = desktop_batch.truncated;
                for ((_, p), h) in desktop_batch.live_handles {
                    batch.live_handles.insert((0, p), h);
                }
            }
        }

        Ok(batch)
    }

    #[allow(clippy::too_many_arguments)]
    fn walk_node(
        conn: &Connection,
        obj: &AtspiObjectRef,
        depth: u32,
        root_idx: usize,
        path: &mut Vec<usize>,
        options: &SnapshotOptions,
        displays: &[DisplayInfo],
        deadline: Instant,
        visited: &mut HashSet<(String, String)>,
        app_cache: &HashMap<(String, String), CachedNodeData>,
        batch: &mut AtspiCaptureBatch,
    ) -> Option<UiNode> {
        if depth > options.max_depth
            || batch.raw_nodes_visited >= options.max_nodes
            || Instant::now() >= deadline
        {
            batch.truncated = true;
            return None;
        }

        let key = (obj.bus_name.clone(), obj.object_path.clone());
        if !visited.insert(key.clone()) {
            return None;
        }

        batch.raw_nodes_visited = batch.raw_nodes_visited.saturating_add(1);
        batch
            .live_handles
            .insert((root_idx, path.clone()), obj.clone());

        let (atspi_role, states, interfaces, name, description) =
            if let Some(cached) = app_cache.get(&key) {
                (
                    cached.role,
                    cached.states.clone(),
                    cached.interfaces.clone(),
                    cached.name.clone(),
                    cached.description.clone(),
                )
            } else {
                (
                    fetch_role(conn, &obj.bus_name, &obj.object_path),
                    fetch_states(conn, &obj.bus_name, &obj.object_path),
                    fetch_interfaces(conn, &obj.bus_name, &obj.object_path),
                    fetch_string_prop(conn, &obj.bus_name, &obj.object_path, "Name"),
                    fetch_string_prop(conn, &obj.bus_name, &obj.object_path, "Description"),
                )
            };

        let (mut role, role_caps) = map_atspi_role(atspi_role);
        let state_caps = map_atspi_states(&states, &mut role);
        let iface_caps = capabilities_from_interfaces(&interfaces);

        let caps = role_caps | state_caps | iface_caps;
        let value =
            fetch_node_value(conn, &obj.bus_name, &obj.object_path, role, caps, &interfaces);
        let bounds = fetch_extents(conn, &obj.bus_name, &obj.object_path, displays);

        let mut node = UiNode::new(role, caps);
        node.name = name;
        node.description = description;
        node.value = value;
        node.bounds = bounds;

        let acc_id = fetch_accessible_id(conn, &obj.bus_name, &obj.object_path);
        if options.include_raw_meta || acc_id.is_some() {
            node.platform_meta = Some(PlatformMeta {
                automation_id: acc_id,
                native_role: if options.include_raw_meta {
                    Some(atspi_role_name(atspi_role))
                } else {
                    None
                },
                ..PlatformMeta::default()
            });
        }

        if depth < options.max_depth {
            if let Ok(children) = fetch_children(conn, &obj.bus_name, &obj.object_path) {
                for (idx, child_ref) in children.into_iter().enumerate() {
                    if batch.raw_nodes_visited >= options.max_nodes || Instant::now() >= deadline {
                        batch.truncated = true;
                        break;
                    }
                    path.push(idx);
                    if let Some(child_node) = walk_node(
                        conn,
                        &child_ref,
                        depth + 1,
                        root_idx,
                        path,
                        options,
                        displays,
                        deadline,
                        visited,
                        app_cache,
                        batch,
                    ) {
                        node.children.push(child_node);
                    }
                    path.pop();
                }
            }
        }

        Some(node)
    }

    pub fn atspi_hit_test_linux(
        point: Point,
        displays: &[DisplayInfo],
    ) -> OptikosResult<Option<UiNode>> {
        let addr = resolve_atspi_bus_address().map_err(OptikosError::Driver)?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        let apps = fetch_children(&conn, REGISTRY_DEST, ROOT_PATH)?;

        for app in apps {
            let Ok(windows) = fetch_children(&conn, &app.bus_name, &app.object_path) else {
                continue;
            };
            for win in windows {
                let Ok(comp_proxy) = Proxy::new(
                    &conn,
                    win.bus_name.as_str(),
                    win.object_path.as_str(),
                    IFACE_COMPONENT,
                ) else {
                    continue;
                };
                if let Ok((hit_bus, hit_path)) = comp_proxy.call::<_, _, (String, OwnedObjectPath)>(
                    "GetAccessibleAtPoint",
                    &(point.x, point.y, COORD_TYPE_SCREEN),
                ) {
                    let p_str = hit_path.as_str();
                    if !p_str.is_empty() && p_str != "/org/a11y/atspi/null" {
                        let resolved_bus = if hit_bus.is_empty() {
                            win.bus_name.clone()
                        } else {
                            hit_bus
                        };
                        let atspi_role = fetch_role(&conn, &resolved_bus, p_str);
                        let (mut role, role_caps) = map_atspi_role(atspi_role);
                        let states = fetch_states(&conn, &resolved_bus, p_str);
                        let state_caps = map_atspi_states(&states, &mut role);
                        let mut node = UiNode::new(role, role_caps | state_caps);
                        node.name = fetch_string_prop(&conn, &resolved_bus, p_str, "Name");
                        node.bounds = fetch_extents(&conn, &resolved_bus, p_str, displays);
                        return Ok(Some(node));
                    }
                }
            }
        }
        Ok(None)
    }

    pub fn atspi_do_action_linux(
        obj: &AtspiObjectRef,
        preferred_verbs: &[&str],
    ) -> OptikosResult<bool> {
        let addr = resolve_atspi_bus_address().map_err(OptikosError::Driver)?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        let proxy = Proxy::new(
            &conn,
            obj.bus_name.as_str(),
            obj.object_path.as_str(),
            IFACE_ACTION,
        )
            .map_err(|e| OptikosError::Driver(format!("Action proxy failed: {e}")))?;

        let n_actions: i32 = proxy.get_property("NActions").unwrap_or(0);
        if n_actions <= 0 {
            return Ok(false);
        }

        let mut chosen_index: Option<i32> = None;
        for idx in 0..n_actions {
            if let Ok(action_name) = proxy.call::<_, _, String>("GetName", &(idx,)) {
                let lower = action_name.trim().to_ascii_lowercase();
                if preferred_verbs.iter().any(|v| lower.contains(v)) {
                    chosen_index = Some(idx);
                    break;
                }
            }
        }

        let target_idx = chosen_index.unwrap_or(0);
        let ok: bool = proxy
            .call("DoAction", &(target_idx,))
            .map_err(|e| OptikosError::Driver(format!("DoAction({target_idx}) failed: {e}")))?;
        Ok(ok)
    }

    pub fn atspi_set_text_linux(
        obj: &AtspiObjectRef,
        text: &str,
        clear_first: bool,
    ) -> OptikosResult<bool> {
        let debug_atspi = std::env::var_os("OPTIKOS_DEBUG_ATSPI").is_some();
        let addr = resolve_atspi_bus_address().map_err(OptikosError::Driver)?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        let proxy = Proxy::new(
            &conn,
            obj.bus_name.as_str(),
            obj.object_path.as_str(),
            IFACE_EDITABLE_TEXT,
        )
            .map_err(|e| OptikosError::Driver(format!("EditableText proxy failed: {e}")))?;

        let char_count = Proxy::new(
            &conn,
            obj.bus_name.as_str(),
            obj.object_path.as_str(),
            IFACE_TEXT,
        )
            .ok()
            .and_then(|tp| tp.get_property::<i32>("CharacterCount").ok())
            .unwrap_or(0);
        let len = i32::try_from(text.chars().count()).unwrap_or(i32::MAX);

        if clear_first {
            match proxy.call::<_, _, bool>("SetTextContents", &(text,)) {
                Ok(true) => {
                    if debug_atspi {
                        eprintln!("[optikos-linux] SetTextContents succeeded on {}", obj.object_path);
                    }
                    return Ok(true);
                }
                Err(err) => {
                    let msg = err.to_string();
                    if msg.contains("UnknownInterface") {
                        if debug_atspi {
                            eprintln!(
                                "[optikos-linux] EditableText not implemented on {}; falling back to hardware input",
                                obj.object_path
                            );
                        }
                        return Ok(false);
                    }
                    if debug_atspi {
                        eprintln!(
                            "[optikos-linux] SetTextContents on {} failed ({msg}); trying DeleteText+InsertText",
                            obj.object_path
                        );
                    }
                    if char_count > 0 {
                        let _ = proxy.call::<_, _, bool>("DeleteText", &(0i32, char_count));
                    }
                    let ok = proxy
                        .call::<_, _, bool>("InsertText", &(0i32, text, len))
                        .unwrap_or(false);
                    if debug_atspi {
                        eprintln!("[optikos-linux] InsertText on {} returned {}", obj.object_path, ok);
                    }
                    return Ok(ok);
                }
                Ok(false) => {
                    if debug_atspi {
                        eprintln!(
                            "[optikos-linux] SetTextContents on {} returned false; trying DeleteText+InsertText",
                            obj.object_path
                        );
                    }
                    if char_count > 0 {
                        let _ = proxy.call::<_, _, bool>("DeleteText", &(0i32, char_count));
                    }
                    let ok = proxy
                        .call::<_, _, bool>("InsertText", &(0i32, text, len))
                        .unwrap_or(false);
                    if debug_atspi {
                        eprintln!("[optikos-linux] InsertText on {} returned {}", obj.object_path, ok);
                    }
                    return Ok(ok);
                }
            }
        }

        let ok: bool = proxy
            .call("InsertText", &(char_count, text, len))
            .map_err(|e| OptikosError::Driver(format!("InsertText failed: {e}")))?;
        if debug_atspi {
            eprintln!("[optikos-linux] InsertText(append) on {} returned {}", obj.object_path, ok);
        }
        Ok(ok)
    }

    pub fn atspi_set_range_value_linux(obj: &AtspiObjectRef, value: f64) -> OptikosResult<bool> {
        let addr = resolve_atspi_bus_address().map_err(OptikosError::Driver)?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        let proxy = Proxy::new(
            &conn,
            obj.bus_name.as_str(),
            obj.object_path.as_str(),
            IFACE_VALUE,
        )
            .map_err(|e| OptikosError::Driver(format!("Value proxy failed: {e}")))?;
        proxy
            .set_property("CurrentValue", Value::F64(value))
            .map_err(|e| OptikosError::Driver(format!("Value.CurrentValue set failed: {e}")))?;
        Ok(true)
    }

    pub fn atspi_select_object_linux(obj: &AtspiObjectRef) -> OptikosResult<bool> {
        // Try Action("select" / "activate" / "click") first, then parent Selection.SelectChild
        if atspi_do_action_linux(obj, &["select", "activate", "click"]).unwrap_or(false) {
            return Ok(true);
        }
        let addr = resolve_atspi_bus_address().map_err(OptikosError::Driver)?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        let acc_proxy = Proxy::new(
            &conn,
            obj.bus_name.as_str(),
            obj.object_path.as_str(),
            IFACE_ACCESSIBLE,
        )
            .map_err(|e| OptikosError::Driver(format!("Accessible proxy failed: {e}")))?;

        let index_in_parent: i32 = acc_proxy.call("GetIndexInParent", &()).unwrap_or(-1);
        if index_in_parent < 0 {
            return Ok(false);
        }
        let (parent_bus, parent_path): (String, OwnedObjectPath) = acc_proxy
            .get_property("Parent")
            .map_err(|e| OptikosError::Driver(format!("Parent property failed: {e}")))?;
        let resolved_parent_bus = if parent_bus.is_empty() {
            obj.bus_name.clone()
        } else {
            parent_bus
        };
        let sel_proxy = Proxy::new(
            &conn,
            resolved_parent_bus.as_str(),
            parent_path.as_str(),
            IFACE_SELECTION,
        )
            .map_err(|e| OptikosError::Driver(format!("Selection proxy failed: {e}")))?;
        let ok: bool = sel_proxy
            .call("SelectChild", &(index_in_parent,))
            .unwrap_or(false);
        Ok(ok)
    }

    pub fn atspi_component_focus_or_scroll_linux(
        obj: &AtspiObjectRef,
        scroll_only: bool,
    ) -> OptikosResult<bool> {
        let addr = resolve_atspi_bus_address().map_err(OptikosError::Driver)?;
        let conn = connect_atspi_bus(&addr).map_err(OptikosError::Driver)?;
        let proxy = Proxy::new(
            &conn,
            obj.bus_name.as_str(),
            obj.object_path.as_str(),
            IFACE_COMPONENT,
        )
            .map_err(|e| OptikosError::Driver(format!("Component proxy failed: {e}")))?;

        if scroll_only {
            let ok: bool = proxy
                .call("ScrollTo", &(SCROLL_ANYWHERE,))
                .unwrap_or(false);
            return Ok(ok);
        }

        let ok: bool = proxy.call("GrabFocus", &()).unwrap_or(false);
        Ok(ok)
    }
}

#[cfg(target_os = "linux")]
use linux_impl::*;