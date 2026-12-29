//! AT-SPI2 D-Bus discovery, tree traversal, semantic action dispatch, and Z-order
//! hit-testing over pure-Rust `zbus` blocking IPC.
//!
//! Provides platform-agnostic entry points that delegate to the `target_os = "linux"`
//! `zbus` implementation and return clear `UnsupportedOnPlatform` errors (or `None`
//! for hit-testing) on non-Linux hosts.

use std::collections::HashMap;

use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::{DisplayInfo, Point};
use optikos_core::node::{UiNode, WindowContext};
use optikos_core::security::AccessControlPolicy;
use optikos_core::snapshot::{CaptureScope, SnapshotOptions};

/// Live AT-SPI2 D-Bus object reference retained for direct semantic actuation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AtspiObjectRef {
    /// Unique or well-known D-Bus sender/bus name owning the accessible object.
    pub bus_name: String,
    /// D-Bus object path identifying the accessible element within `bus_name`.
    pub object_path: String,
}

/// Captured window trees paired with telemetry and a map of live [`AtspiObjectRef`]
/// handles indexed by `(root_index, child_index_path)` prior to hashing.
#[derive(Debug, Default)]
pub struct AtspiCaptureBatch {
    /// Metadata for each captured top-level window.
    pub windows: Vec<WindowContext>,
    /// Extracted semantic root [`UiNode`] trees prior to pruning and numbering.
    pub roots: Vec<UiNode>,
    /// Total number of raw AT-SPI2 accessible objects visited during traversal.
    pub raw_nodes_visited: usize,
    /// `true` if traversal stopped early due to depth, node, or timeout budgets.
    pub truncated: bool,
    /// Live D-Bus object references keyed by `(root_index, path)` for post-hash binding.
    pub live_handles: HashMap<(usize, Vec<usize>), AtspiObjectRef>,
}

/// Probes whether the AT-SPI2 accessibility bus is reachable and ensures screen-reader
/// accessibility bridges are enabled on the session bus.
///
/// On Linux, resolves the AT-SPI2 bus address, verifies a blocking D-Bus connection can
/// be opened, and toggles session accessibility flags. On non-Linux hosts, returns an
/// explanatory error string.
///
/// # Returns
/// - `Ok(String)` containing the resolved AT-SPI2 D-Bus address when reachable.
/// - `Err(String)` describing why the AT-SPI2 bus is unavailable or unsupported.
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
///
/// Delegates to `capture_atspi_trees_linux` on Linux targets. On non-Linux hosts,
/// returns [`OptikosError::UnsupportedOnPlatform`].
///
/// # Inputs
/// - `scope`: [`CaptureScope`] restricting which windows or subtree to traverse.
/// - `options`: Clamped [`SnapshotOptions`] governing depth, node, and timeout budgets.
/// - `displays`: Active physical monitor topology used for logical/physical bounds.
/// - `policy`: [`AccessControlPolicy`] filtering denied processes prior to traversal.
/// - `target_window_filter`: Optional live [`AtspiObjectRef`] anchor for subtree capture.
///
/// # Returns
/// - `Ok(AtspiCaptureBatch)` containing captured windows, roots, stats, and live handles.
/// - `Err(OptikosError)` on D-Bus failure or non-Linux platforms.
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
///
/// Delegates to `atspi_hit_test_linux` on Linux targets. On non-Linux hosts, returns
/// `Ok(None)`.
///
/// # Inputs
/// - `point`: Physical screen coordinate [`Point`] to test.
/// - `displays`: Active physical monitor topology used for coordinate scaling.
///
/// # Returns
/// - `Ok(Some(UiNode))` for the deepest accessible element at `point`, or `Ok(None)`.
/// - `Err(OptikosError)` if D-Bus hit-testing fails on Linux.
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

/// Invokes a semantic action on a live AT-SPI2 object via
/// `org.a11y.atspi.Action.DoAction`, selecting the first action matching
/// `preferred_verbs`.
///
/// # Inputs
/// - `obj`: Target live [`AtspiObjectRef`].
/// - `preferred_verbs`: Ordered slice of preferred lowercase action verb substrings.
///
/// # Returns
/// - `Ok(true)` if a matching AT-SPI2 action was invoked.
/// - `Ok(false)` if the interface or a matching verb was unavailable.
/// - `Err(OptikosError)` on IPC failure or non-Linux platforms.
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

/// Sets or inserts text on a live AT-SPI2 object via `org.a11y.atspi.EditableText`.
///
/// # Inputs
/// - `obj`: Target live [`AtspiObjectRef`].
/// - `text`: Text payload to write or insert.
/// - `clear_first`: When `true`, clears existing text before inserting `text`.
///
/// # Returns
/// - `Ok(true)` if the text update succeeded via `EditableText`.
/// - `Ok(false)` if the interface is unsupported on `obj`.
/// - `Err(OptikosError)` on IPC failure or non-Linux platforms.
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

/// Sets a numeric range value on a live AT-SPI2 object via
/// `org.a11y.atspi.Value.CurrentValue`.
///
/// # Inputs
/// - `obj`: Target live [`AtspiObjectRef`].
/// - `value`: Numeric value to assign.
///
/// # Returns
/// - `Ok(true)` if the value property was updated.
/// - `Ok(false)` if the `Value` interface is unavailable on `obj`.
/// - `Err(OptikosError)` on IPC failure or non-Linux platforms.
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

/// Selects a child or invokes selection on a live AT-SPI2 object via
/// `org.a11y.atspi.Selection` or a fallback `Action`.
///
/// # Inputs
/// - `obj`: Target live [`AtspiObjectRef`].
///
/// # Returns
/// - `Ok(true)` if selection succeeded.
/// - `Ok(false)` if neither `Selection` nor a compatible action is available.
/// - `Err(OptikosError)` on IPC failure or non-Linux platforms.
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

/// Requests keyboard focus or scrolls an element into view via
/// `org.a11y.atspi.Component`.
///
/// # Inputs
/// - `obj`: Target live [`AtspiObjectRef`].
/// - `scroll_only`: When `true`, scrolls the element into view without requesting focus.
///
/// # Returns
/// - `Ok(true)` if the component call succeeded.
/// - `Ok(false)` if the `Component` interface or operation is unavailable.
/// - `Err(OptikosError)` on IPC failure or non-Linux platforms.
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

/// Walks post-pruning [`UiNode`] trees and maps each node's deterministic `stable_hash`
/// to its corresponding [`AtspiObjectRef`] recorded in `raw_handles`.
///
/// # Inputs
/// - `roots`: Slice of pruned, numbered, and hashed root [`UiNode`] trees.
/// - `raw_handles`: Map of `(root_index, path)` keys to live [`AtspiObjectRef`] handles.
///
/// # Returns
/// - A `HashMap<u64, AtspiObjectRef>` keyed by `node.stable_hash`.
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

/// Recursively traverses a single [`UiNode`] subtree, inserting `(node.stable_hash,
/// handle)` into `out` whenever `(root_idx, path)` exists in `raw_handles`.
///
/// # Inputs
/// - `node`: Current [`UiNode`] being visited.
/// - `root_idx`: Index of the owning root tree in `roots`.
/// - `path`: Mutable sibling-index path from the root to `node`.
/// - `raw_handles`: Pre-hash handle map produced during AT-SPI2 traversal.
/// - `out`: Destination map keyed by `node.stable_hash`.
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

/// Linux-only blocking `zbus` implementation of AT-SPI2 discovery, caching, tree
/// traversal, semantic actions, and screen-space hit-testing.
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

    /// Well-known D-Bus destination for the AT-SPI2 registry daemon.
    const REGISTRY_DEST: &str = "org.a11y.atspi.Registry";
    /// Object path of the desktop root node in the AT-SPI2 accessibility tree.
    const ROOT_PATH: &str = "/org/a11y/atspi/accessible/root";
    /// Object path exposing the per-application `org.a11y.atspi.Cache` interface.
    const CACHE_PATH: &str = "/org/a11y/atspi/cache";
    /// D-Bus interface name for core accessible tree navigation and metadata.
    const IFACE_ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
    /// D-Bus interface name for invokable semantic actions (`DoAction`).
    const IFACE_ACTION: &str = "org.a11y.atspi.Action";
    /// D-Bus interface name for bulk accessibility node caching (`GetItems`).
    const IFACE_CACHE: &str = "org.a11y.atspi.Cache";
    /// D-Bus interface name for geometry, hit-testing, focus, and scroll operations.
    const IFACE_COMPONENT: &str = "org.a11y.atspi.Component";
    /// D-Bus interface name for mutating editable text contents.
    const IFACE_EDITABLE_TEXT: &str = "org.a11y.atspi.EditableText";
    /// D-Bus interface name for selecting items inside selectable containers.
    const IFACE_SELECTION: &str = "org.a11y.atspi.Selection";
    /// D-Bus interface name for reading text content from accessible elements.
    const IFACE_TEXT: &str = "org.a11y.atspi.Text";
    /// D-Bus interface name for reading and updating numeric range values.
    const IFACE_VALUE: &str = "org.a11y.atspi.Value";

    /// AT-SPI2 screen-relative coordinate system identifier (`ATSPI_COORD_TYPE_SCREEN = 0`).
    const COORD_TYPE_SCREEN: u32 = 0;
    /// AT-SPI2 scroll alignment flag requesting minimal movement (`ATSPI_SCROLL_ANYWHERE = 6`).
    const SCROLL_ANYWHERE: u32 = 6;

    /// Raw tuple layout returned by `org.a11y.atspi.Cache.GetItems`
    /// (`a((so)(so)(so)iiassusau)`).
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

    /// Pre-fetched AT-SPI2 node metadata populated from `org.a11y.atspi.Cache.GetItems` to
    /// avoid redundant per-node D-Bus round trips during traversal.
    #[derive(Debug, Clone)]
    struct CachedNodeData {
        /// D-Bus interface names implemented by the accessible object.
        interfaces: Vec<String>,
        /// Trimmed accessible name, or `None` when empty.
        name: Option<String>,
        /// Trimmed accessible description, or `None` when empty.
        description: Option<String>,
        /// Numeric AT-SPI2 role identifier.
        role: u32,
        /// Raw AT-SPI2 state bitfield array (`Vec<u32>`).
        states: Vec<u32>,
    }

    /// Bulk-fetches accessible node metadata for an application bus via
    /// `org.a11y.atspi.Cache.GetItems` and indexes entries by `(bus_name, object_path)`.
    ///
    /// Silently returns an empty map if the cache interface is unavailable or the D-Bus call
    /// fails, allowing traversal to fall back to per-node property calls. Skips null object
    /// paths (`/org/a11y/atspi/null`) and normalizes empty names/descriptions to `None`.
    ///
    /// # Inputs
    /// - `conn`: Active blocking `zbus::blocking::Connection` to the AT-SPI2 bus.
    /// - `bus_name`: Target application's D-Bus bus name.
    ///
    /// # Returns
    /// - A `HashMap<(String, String), CachedNodeData>` keyed by `(resolved_bus, object_path)`.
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

    /// Resolves the D-Bus address of the active AT-SPI2 accessibility bus.
    ///
    /// Checks the `AT_SPI_BUS_ADDRESS` environment variable first. If unset or empty,
    /// connects to the standard D-Bus session bus and calls `org.a11y.Bus.GetAddress`.
    ///
    /// # Returns
    /// - `Ok(String)` containing the non-empty AT-SPI2 bus address.
    /// - `Err(String)` describing why the bus address could not be resolved.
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

    /// Parses `addr` as a `zbus::Address` and opens a blocking D-Bus connection to the
    /// AT-SPI2 accessibility bus.
    ///
    /// # Inputs
    /// - `addr`: AT-SPI2 D-Bus address string returned by [`resolve_atspi_bus_address`].
    ///
    /// # Returns
    /// - `Ok(Connection)` connected to the accessibility bus.
    /// - `Err(String)` if parsing the address or establishing the connection fails.
    pub fn connect_atspi_bus(addr: &str) -> Result<Connection, String> {
        let parsed: zbus::Address = addr
            .parse()
            .map_err(|e| format!("invalid AT-SPI2 bus address '{addr}': {e}"))?;
        zbus::blocking::connection::Builder::address(parsed)
            .map_err(|e| format!("zbus address builder failed: {e}"))?
            .build()
            .map_err(|e| format!("failed to connect to AT-SPI2 accessibility bus: {e}"))
    }

    /// Best-effort helper that sets `ScreenReaderEnabled` and `IsEnabled` to `true` on
    /// `org.a11y.Status` over the D-Bus session bus so toolkits expose their accessibility
    /// trees.
    ///
    /// Silently ignores errors if the session bus or status interface is unavailable.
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

    /// Queries `org.a11y.atspi.Accessible.GetChildren` for the given `(bus_name, path)`
    /// object and returns valid child [`AtspiObjectRef`] handles.
    ///
    /// Resolves empty child bus names to `bus_name` and filters out empty or
    /// `/org/a11y/atspi/null` paths.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Parent object's D-Bus bus name.
    /// - `path`: Parent object's D-Bus object path.
    ///
    /// # Returns
    /// - `Ok(Vec<AtspiObjectRef>)` listing non-null child object references.
    /// - `Err(OptikosError::Driver)` if proxy creation or `GetChildren` fails.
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

    /// Queries `org.freedesktop.DBus.GetConnectionUnixProcessID` to resolve the OS process
    /// ID owning `bus_name`.
    ///
    /// Returns `0` if proxy creation or the D-Bus call fails.
    ///
    /// # Inputs
    /// - `conn`: Active blocking D-Bus connection.
    /// - `bus_name`: Unique or well-known D-Bus connection name.
    ///
    /// # Returns
    /// - Unix PID as `u32`, or `0` on failure.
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

    /// Queries `org.a11y.atspi.Component.GetExtents` in screen coordinates and converts the
    /// result into a DPI-aware [`BoundingBox`].
    ///
    /// Uses `COORD_TYPE_SCREEN`, rejects zero- or negative-sized rectangles, and resolves the
    /// display scale factor at `(x, y)` via `scale_factor_at`.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    /// - `displays`: Active physical monitor topology table.
    ///
    /// # Returns
    /// - `Some(BoundingBox)` for valid positive extents, or `None` if the interface is
    ///   unavailable, the call fails, or `w <= 0 || h <= 0`.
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

    /// Reads a string property from `org.a11y.atspi.Accessible`, returning `None` if the
    /// call fails or the trimmed value is empty.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    /// - `prop`: D-Bus property name (for example, `"Name"`, `"Description"`, or
    ///   `"AccessibleId"`).
    ///
    /// # Returns
    /// - `Some(String)` containing the trimmed non-empty property value, or `None`.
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

    /// Calls `org.a11y.atspi.Accessible.GetRole` and returns the numeric AT-SPI2 role ID.
    ///
    /// Returns `0` (`ATSPI_ROLE_INVALID`) if proxy creation or the D-Bus call fails.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    ///
    /// # Returns
    /// - Numeric AT-SPI2 role identifier (`u32`).
    fn fetch_role(conn: &Connection, bus_name: &str, path: &str) -> u32 {
        let Ok(proxy) = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE) else {
            return 0;
        };
        proxy.call::<_, _, u32>("GetRole", &()).unwrap_or(0)
    }

    /// Calls `org.a11y.atspi.Accessible.GetState` and returns the raw AT-SPI2 state bitfield
    /// array.
    ///
    /// Returns an empty `Vec` if proxy creation or the D-Bus call fails.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    ///
    /// # Returns
    /// - Raw AT-SPI2 state words (`Vec<u32>`).
    fn fetch_states(conn: &Connection, bus_name: &str, path: &str) -> Vec<u32> {
        let Ok(proxy) = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE) else {
            return Vec::new();
        };
        proxy
            .call::<_, _, Vec<u32>>("GetState", &())
            .unwrap_or_default()
    }

    /// Calls `org.a11y.atspi.Accessible.GetInterfaces` and returns the D-Bus interfaces
    /// supported by the object.
    ///
    /// Returns an empty `Vec` if proxy creation or the D-Bus call fails.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    ///
    /// # Returns
    /// - List of supported D-Bus interface names (`Vec<String>`).
    fn fetch_interfaces(conn: &Connection, bus_name: &str, path: &str) -> Vec<String> {
        let Ok(proxy) = Proxy::new(conn, bus_name, path, IFACE_ACCESSIBLE) else {
            return Vec::new();
        };
        proxy
            .call::<_, _, Vec<String>>("GetInterfaces", &())
            .unwrap_or_default()
    }

    /// Fetches the `AccessibleId` string property from `org.a11y.atspi.Accessible` by
    /// delegating to [`fetch_string_prop`].
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    ///
    /// # Returns
    /// - `Some(String)` if a non-empty `AccessibleId` is exposed, or `None`.
    fn fetch_accessible_id(conn: &Connection, bus_name: &str, path: &str) -> Option<String> {
        fetch_string_prop(conn, bus_name, path, "AccessibleId")
    }

    /// Extracts a semantic [`NodeValue`] for toggleable controls, numeric range controls, or
    /// text-entry widgets.
    ///
    /// Checks in order:
    /// 1. **Toggle state**: Maps `INDETERMINATE`, `CHECKED`, or unchecked flags to
    ///    [`NodeValue::Toggle`] when [`Capabilities::TOGGLEABLE`] is set.
    /// 2. **Numeric range**: Queries `org.a11y.atspi.Value` (`CurrentValue`, `MinimumValue`,
    ///    `MaximumValue`, `MinimumIncrement`) into [`NodeValue::Range`].
    /// 3. **Text content**: For `TextField`, `TextArea`, `SearchBox`, `ComboBox`, or
    ///    `SpinButton` supporting `org.a11y.atspi.Text`, fetches up to `8_192` characters via
    ///    `GetText(0, bounded)` plus `CaretOffset` into [`NodeValue::Text`].
    ///
    /// Logs text-node diagnostics to stderr when `OPTIKOS_DEBUG_ATSPI` is set.
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `bus_name`: Target object's D-Bus bus name.
    /// - `path`: Target object's D-Bus object path.
    /// - `role`: Mapped canonical [`Role`].
    /// - `caps`: Derived [`Capabilities`] bitflags.
    /// - `interfaces`: D-Bus interfaces advertised by the object.
    ///
    /// # Returns
    /// - `Some(NodeValue)` when a supported value payload is available, or `None`.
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

    /// Connects to the AT-SPI2 bus, enumerates registered applications and top-level
    /// windows, applies scope/policy filters, and walks each permitted window tree into an
    /// [`AtspiCaptureBatch`].
    ///
    /// Enforces `options.timeout_ms` and `options.max_nodes` budgets across the traversal.
    /// Uses per-application `org.a11y.atspi.Cache.GetItems` snapshots to reduce D-Bus IPC
    /// overhead, and logs diagnostic traces when `OPTIKOS_DEBUG_ATSPI` is set. If
    /// [`CaptureScope::ActiveWindow`] matches no windows (for example, when a window manager
    /// omits `STATE_FOCUSED` on the frame), retries once with [`CaptureScope::Desktop`] and
    /// returns the first visible window.
    ///
    /// # Inputs
    /// - `scope`: [`CaptureScope`] restricting which windows or subtree to capture.
    /// - `options`: Clamped [`SnapshotOptions`] governing budgets and hidden-window filtering.
    /// - `displays`: Active physical monitor topology table.
    /// - `policy`: [`AccessControlPolicy`] tagging denied processes as `access_blocked`.
    /// - `target_window_filter`: Optional live [`AtspiObjectRef`] filter for subtree capture.
    ///
    /// # Returns
    /// - `Ok(AtspiCaptureBatch)` containing window contexts, extracted roots, stats, and
    ///   pre-hash live handle mappings.
    /// - `Err(OptikosError::AccessibilityPermissionDenied)` if the AT-SPI2 bus address
    ///   cannot be resolved.
    /// - `Err(OptikosError::Driver)` on connection or registry traversal failures.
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

    /// Recursively traverses a single AT-SPI2 accessible object and its children into a
    /// [`UiNode`] subtree while recording live D-Bus handle mappings.
    ///
    /// Enforces `options.max_depth`, `options.max_nodes`, and the wall-clock `deadline`,
    /// setting `batch.truncated = true` when any budget is reached. Tracks visited
    /// `(bus_name, object_path)` pairs to avoid cycles. Uses pre-fetched `app_cache` entries
    /// when available and falls back to individual D-Bus property/method calls otherwise.
    /// Maps roles, states, interfaces, values, screen extents, and optional `PlatformMeta`
    /// (`AccessibleId` and native role name when `options.include_raw_meta` is `true`).
    ///
    /// # Inputs
    /// - `conn`: Active blocking AT-SPI2 D-Bus connection.
    /// - `obj`: Current [`AtspiObjectRef`] to inspect.
    /// - `depth`: Zero-based recursion depth from the window root.
    /// - `root_idx`: Index of the owning root window in `batch.roots`.
    /// - `path`: Mutable sibling-index path from the root to `obj`.
    /// - `options`: Clamped [`SnapshotOptions`] governing budgets and metadata retention.
    /// - `displays`: Active physical monitor topology table.
    /// - `deadline`: Wall-clock instant after which traversal halts.
    /// - `visited`: Cycle-detection set of visited `(bus_name, object_path)` keys.
    /// - `app_cache`: Per-application `org.a11y.atspi.Cache.GetItems` map.
    /// - `batch`: Mutable [`AtspiCaptureBatch`] accumulating stats and live handle bindings.
    ///
    /// # Returns
    /// - `Some(UiNode)` for the extracted node and its traversed children, or `None` if a
    ///   budget was exceeded or `obj` was already visited.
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

    /// Connects to the AT-SPI2 bus and scans visible application windows via
    /// `org.a11y.atspi.Component.GetAccessibleAtPoint` in screen coordinates to find the
    /// accessible element under `point`.
    ///
    /// Resolves empty hit bus names to the owning window's bus name, ignores null object
    /// paths (`/org/a11y/atspi/null`), and populates the returned [`UiNode`] with mapped
    /// role, capabilities, `Name`, and screen-space bounds.
    ///
    /// # Inputs
    /// - `point`: Physical screen coordinate [`Point`] to test.
    /// - `displays`: Active physical monitor topology table used for DPI scaling.
    ///
    /// # Returns
    /// - `Ok(Some(UiNode))` for the first matching non-null accessible element at `point`.
    /// - `Ok(None)` if no window reports an accessible element at `point`.
    /// - `Err(OptikosError::Driver)` on AT-SPI2 connection or registry lookup failure.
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

    /// Invokes an action on `obj` via `org.a11y.atspi.Action.DoAction`, preferring the first
    /// action whose name matches any verb in `preferred_verbs`.
    ///
    /// Reads `NActions` and returns `Ok(false)` when no actions are exposed. Compares
    /// trimmed lowercase action names from `GetName(idx)` against `preferred_verbs` using
    /// substring matching, falling back to action index `0` if none matches.
    ///
    /// # Inputs
    /// - `obj`: Target live [`AtspiObjectRef`].
    /// - `preferred_verbs`: Ordered slice of lowercase action verb substrings to prefer.
    ///
    /// # Returns
    /// - `Ok(true)` if `DoAction` reported success.
    /// - `Ok(false)` if `NActions <= 0` or `DoAction` returned `false`.
    /// - `Err(OptikosError::Driver)` on connection, proxy, or `DoAction` IPC failure.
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

    /// Writes or appends text on `obj` via `org.a11y.atspi.EditableText` over the AT-SPI2
    /// bus.
    ///
    /// Queries `org.a11y.atspi.Text.CharacterCount` to determine the existing text length
    /// (defaulting to `0` if unavailable). When `clear_first` is `true`, attempts
    /// `SetTextContents(text)` first; if the interface returns `UnknownInterface`, returns
    /// `Ok(false)` so the caller can fall back to hardware input. If `SetTextContents`
    /// returns `false` or fails for another reason, falls back to `DeleteText(0, char_count)`
    /// followed by `InsertText(0, text, len)`. When `clear_first` is `false`, appends via
    /// `InsertText(char_count, text, len)`. Emits diagnostic logs to stderr when
    /// `OPTIKOS_DEBUG_ATSPI` is set.
    ///
    /// # Inputs
    /// - `obj`: Target live [`AtspiObjectRef`].
    /// - `text`: UTF-8 text payload to set or append.
    /// - `clear_first`: When `true`, replaces existing text; when `false`, appends at
    ///   `CharacterCount`.
    ///
    /// # Returns
    /// - `Ok(true)` if the text update succeeded.
    /// - `Ok(false)` if `EditableText` is unimplemented or the fallback `InsertText`
    ///   returned `false`.
    /// - `Err(OptikosError::Driver)` on connection, proxy creation, or append `InsertText`
    ///   IPC failure.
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

    /// Updates `CurrentValue` on `obj` via the `org.a11y.atspi.Value` D-Bus interface.
    ///
    /// Connects to the AT-SPI2 bus, constructs a `Value` proxy, and assigns
    /// `Value::F64(value)` to the `CurrentValue` property.
    ///
    /// # Inputs
    /// - `obj`: Target live [`AtspiObjectRef`].
    /// - `value`: Numeric range value (`f64`) to assign.
    ///
    /// # Returns
    /// - `Ok(true)` if `CurrentValue` was updated successfully.
    /// - `Err(OptikosError::Driver)` on connection, proxy creation, or property-set failure.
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

    /// Selects `obj` by trying semantic `Action` verbs first, then falling back to the
    /// parent container's `org.a11y.atspi.Selection.SelectChild` method.
    ///
    /// Calls `atspi_do_action_linux` with `["select", "activate", "click"]`. If that does
    /// not succeed, queries `GetIndexInParent` and the `Parent` property on
    /// `org.a11y.atspi.Accessible`, resolves an empty parent bus name to `obj.bus_name`, and
    /// calls `SelectChild(index_in_parent)` on the parent's `Selection` interface.
    ///
    /// # Inputs
    /// - `obj`: Target live [`AtspiObjectRef`].
    ///
    /// # Returns
    /// - `Ok(true)` if either the action verb or `SelectChild` succeeded.
    /// - `Ok(false)` if the child index is negative or `SelectChild` returned `false`.
    /// - `Err(OptikosError::Driver)` on connection, proxy creation, or `Parent` property
    ///   failure.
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

    /// Scrolls `obj` into view or requests keyboard focus via `org.a11y.atspi.Component`.
    ///
    /// When `scroll_only` is `true`, calls `ScrollTo(SCROLL_ANYWHERE)`. Otherwise calls
    /// `GrabFocus()`.
    ///
    /// # Inputs
    /// - `obj`: Target live [`AtspiObjectRef`].
    /// - `scroll_only`: When `true`, scrolls without changing focus; when `false`, requests
    ///   keyboard focus.
    ///
    /// # Returns
    /// - `Ok(true)` if the `ScrollTo` or `GrabFocus` call returned `true`.
    /// - `Ok(false)` if the method returned `false` or failed.
    /// - `Err(OptikosError::Driver)` on connection or `Component` proxy creation failure.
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