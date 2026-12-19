#![cfg(target_os = "macos")]

use std::collections::{HashMap, HashSet, VecDeque};
use std::ptr;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use optikos_core::capabilities::Capabilities;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::{BoundingBox, DisplayInfo, Point};
use optikos_core::hash::assign_tree_hashes;
use optikos_core::node::{
    ContentProvenance, NodeValue, PlatformMeta, ToggleState, UiNode, WindowContext,
};
use optikos_core::prune::prune_and_number_roots;
use optikos_core::role::Role;
use optikos_core::snapshot::{CaptureScope, CaptureStats, SnapshotOptions, UiSnapshot};

use crate::ax_map::{infer_ax_capabilities, is_sensitive_ax_field, map_ax_role};
use crate::ax_sys::{
    ax_copy_attr, ax_copy_multi_attrs, cf_string, cf_to_bool, cf_to_f64, cf_to_i64, cf_to_string,
    kAXErrorSuccess, kAXValueCGPointType, kAXValueCGSizeType, kCFBooleanTrue,
    kCGNullWindowID, kCGWindowListExcludeDesktopElements, kCGWindowListOptionOnScreenOnly,
    AXUIElementCopyElementAtPosition, AXUIElementCreateApplication, AXUIElementCreateSystemWide,
    AXUIElementGetPid, AXUIElementRef, AXUIElementSetAttributeValue,
    AXUIElementSetMessagingTimeout, CFArrayGetCount, CFArrayGetValueAtIndex, CFDictionaryGetValue,
    CFIndex, CFTypeRef, CGDirectDisplayID, CGDisplayBounds, CGDisplayPixelsWide,
    CGGetActiveDisplayList, CGMainDisplayID, CGPoint, CGSize, CGWindowListCopyWindowInfo, CfRef,
};

const MAX_FIELD_BYTES: usize = 8192;
const MAX_LABEL_BYTES: usize = 1024;
/// Default number of recent snapshots retained in `HandleRegistry` (SPEC §5.4.A).
pub const DEFAULT_HANDLE_REGISTRY_CAPACITY: usize = 4;

/// Thread-safe, reference-counted wrapper around a retained `AXUIElementRef`.
pub struct RetainedAxElement(pub CfRef);

// SAFETY: `AXUIElementRef` objects are immutable Mach IPC proxies safe to share across threads.
unsafe impl Send for RetainedAxElement {}
unsafe impl Sync for RetainedAxElement {}

impl Clone for RetainedAxElement {
    fn clone(&self) -> Self {
        let retained = unsafe { CfRef::retained(self.0.as_ptr()) }
            .expect("RetainedAxElement always holds a non-null AXUIElementRef");
        Self(retained)
    }
}

impl RetainedAxElement {
    /// Returns the underlying raw `AXUIElementRef` pointer.
    #[must_use]
    pub fn as_ptr(&self) -> AXUIElementRef {
        self.0.as_ptr()
    }
}

struct SnapshotHandles {
    snapshot_id: u64,
    by_ref: HashMap<u32, RetainedAxElement>,
}

/// Bounded ring-buffer registry retaining live `AXUIElementRef` handles across the
/// most recent snapshots so `act` can target `@ref_id` or `#stable_hash` directly (SPEC §5.4.A).
pub struct HandleRegistry {
    max_snapshots: usize,
    ring: VecDeque<SnapshotHandles>,
    by_hash: HashMap<u64, RetainedAxElement>,
}

impl Default for HandleRegistry {
    fn default() -> Self {
        Self::new(DEFAULT_HANDLE_REGISTRY_CAPACITY)
    }
}

impl HandleRegistry {
    /// Creates a new `HandleRegistry` retaining at most `max_snapshots` snapshots.
    #[must_use]
    pub fn new(max_snapshots: usize) -> Self {
        Self {
            max_snapshots: max_snapshots.max(1),
            ring: VecDeque::new(),
            by_hash: HashMap::new(),
        }
    }

    /// Inserts `(ref_id, stable_hash, handle)` bindings for `snapshot_id`, evicting
    /// and releasing the oldest snapshot's handles when capacity is exceeded.
    pub fn insert_snapshot(
        &mut self,
        snapshot_id: u64,
        bindings: Vec<(u32, u64, RetainedAxElement)>,
    ) {
        let mut by_ref = HashMap::with_capacity(bindings.len());
        for (ref_id, stable_hash, handle) in bindings {
            self.by_hash.insert(stable_hash, handle.clone());
            by_ref.insert(ref_id, handle);
        }

        self.ring.push_back(SnapshotHandles {
            snapshot_id,
            by_ref,
        });

        while self.ring.len() > self.max_snapshots {
            self.ring.pop_front();
        }
    }

    /// Looks up a retained `AXUIElementRef` by `(snapshot_id, ref_id)`.
    #[must_use]
    pub fn get_by_ref(&self, snapshot_id: u64, ref_id: u32) -> Option<RetainedAxElement> {
        self.ring
            .iter()
            .rev()
            .find(|entry| entry.snapshot_id == snapshot_id)
            .and_then(|entry| entry.by_ref.get(&ref_id).cloned())
    }

    /// Looks up the most recently seen retained `AXUIElementRef` by `stable_hash`.
    #[must_use]
    pub fn get_by_hash(&self, stable_hash: u64) -> Option<RetainedAxElement> {
        self.by_hash.get(&stable_hash).cloned()
    }

    /// Releases all retained `AXUIElementRef` handles immediately.
    pub fn clear(&mut self) {
        self.ring.clear();
        self.by_hash.clear();
    }
}

#[derive(Debug, Clone)]
pub struct MacWindowMeta {
    pub window_id: u64,
    pub pid: i32,
    pub owner_name: String,
    pub title: String,
    pub bounds: BoundingBox,
    pub layer: i64,
    pub z_order: u32,
}

/// Enumerates active Quartz displays and Retina backing scale factors (SPEC §7.4, §10.3).
#[must_use]
pub fn enumerate_displays() -> Vec<DisplayInfo> {
    let mut ids = [0 as CGDirectDisplayID; 32];
    let mut count: u32 = 0;
    let err = unsafe { CGGetActiveDisplayList(32, ids.as_mut_ptr(), &mut count) };
    if err != kAXErrorSuccess || count == 0 {
        return Vec::new();
    }

    let main_id = unsafe { CGMainDisplayID() };
    let mut out = Vec::with_capacity(count as usize);
    for &id in &ids[..(count as usize).min(32)] {
        let rect = unsafe { CGDisplayBounds(id) };
        let px_wide = unsafe { CGDisplayPixelsWide(id) } as f32;
        let scale = if rect.size.width > 0.0 && px_wide > 0.0 {
            (px_wide / (rect.size.width as f32)).max(1.0)
        } else {
            1.0
        };
        let bounds = BoundingBox::from_logical(
            rect.origin.x as f32,
            rect.origin.y as f32,
            rect.size.width.max(0.0) as f32,
            rect.size.height.max(0.0) as f32,
            scale,
        );
        out.push(DisplayInfo {
            id: format!("Display-{id}"),
            bounds,
            scale_factor: scale,
            is_primary: id == main_id,
        });
    }
    out
}

/// Enumerates visible on-screen macOS windows in front-to-back Z-order via `CGWindowListCopyWindowInfo`.
#[must_use]
pub fn enumerate_windows() -> Vec<MacWindowMeta> {
    let opts = kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements;
    let Some(arr) = CfRef::new(unsafe { CGWindowListCopyWindowInfo(opts, kCGNullWindowID) }) else {
        return Vec::new();
    };

    let Some(key_num) = cf_string("kCGWindowNumber") else {
        return Vec::new();
    };
    let Some(key_pid) = cf_string("kCGWindowOwnerPID") else {
        return Vec::new();
    };
    let Some(key_owner) = cf_string("kCGWindowOwnerName") else {
        return Vec::new();
    };
    let Some(key_name) = cf_string("kCGWindowName") else {
        return Vec::new();
    };
    let Some(key_layer) = cf_string("kCGWindowLayer") else {
        return Vec::new();
    };
    let Some(key_bounds) = cf_string("kCGWindowBounds") else {
        return Vec::new();
    };
    let Some(key_x) = cf_string("X") else {
        return Vec::new();
    };
    let Some(key_y) = cf_string("Y") else {
        return Vec::new();
    };
    let Some(key_w) = cf_string("Width") else {
        return Vec::new();
    };
    let Some(key_h) = cf_string("Height") else {
        return Vec::new();
    };

    let count = unsafe { CFArrayGetCount(arr.as_ptr()) } as usize;
    let mut windows = Vec::with_capacity(count);
    for idx in 0..count {
        let dict = unsafe { CFArrayGetValueAtIndex(arr.as_ptr(), idx as CFIndex) };
        if dict.is_null() {
            continue;
        }
        let layer = unsafe { cf_to_i64(CFDictionaryGetValue(dict, key_layer.as_ptr())) }.unwrap_or(0);
        if layer != 0 {
            continue;
        }
        let window_id =
            unsafe { cf_to_i64(CFDictionaryGetValue(dict, key_num.as_ptr())) }.unwrap_or(0) as u64;
        let pid =
            unsafe { cf_to_i64(CFDictionaryGetValue(dict, key_pid.as_ptr())) }.unwrap_or(0) as i32;
        if pid <= 0 {
            continue;
        }
        let owner_name = unsafe { cf_to_string(CFDictionaryGetValue(dict, key_owner.as_ptr())) }
            .unwrap_or_default();
        let title =
            unsafe { cf_to_string(CFDictionaryGetValue(dict, key_name.as_ptr())) }.unwrap_or_default();

        let bounds_dict = unsafe { CFDictionaryGetValue(dict, key_bounds.as_ptr()) };
        let (x, y, w, h) = if !bounds_dict.is_null() {
            let x = unsafe { cf_to_f64(CFDictionaryGetValue(bounds_dict, key_x.as_ptr())) }
                .unwrap_or(0.0) as f32;
            let y = unsafe { cf_to_f64(CFDictionaryGetValue(bounds_dict, key_y.as_ptr())) }
                .unwrap_or(0.0) as f32;
            let w = unsafe { cf_to_f64(CFDictionaryGetValue(bounds_dict, key_w.as_ptr())) }
                .unwrap_or(0.0) as f32;
            let h = unsafe { cf_to_f64(CFDictionaryGetValue(bounds_dict, key_h.as_ptr())) }
                .unwrap_or(0.0) as f32;
            (x, y, w, h)
        } else {
            (0.0, 0.0, 0.0, 0.0)
        };

        if w <= 1.0 || h <= 1.0 {
            continue;
        }

        windows.push(MacWindowMeta {
            window_id,
            pid,
            owner_name,
            title,
            bounds: BoundingBox::from_logical(x, y, w, h, 1.0),
            layer,
            z_order: windows.len() as u32,
        });
    }
    windows
}

/// Resolves the PID of the currently focused macOS application via `AXUIElementCreateSystemWide`.
#[must_use]
pub fn frontmost_app_pid() -> Option<i32> {
    let sys = CfRef::new(unsafe { AXUIElementCreateSystemWide() })?;
    let focused_app = unsafe { ax_copy_attr(sys.as_ptr(), "AXFocusedApplication") }?;
    let mut pid: i32 = 0;
    let err = unsafe { AXUIElementGetPid(focused_app.as_ptr(), &mut pid) };
    if err == kAXErrorSuccess && pid > 0 {
        Some(pid)
    } else {
        None
    }
}

/// Returns `true` if `owner_name` matches known Chromium- or Electron-based macOS apps
/// that require `AXManualAccessibility` / `AXEnhancedUserInterface` (SPEC §10.3.A).
#[must_use]
pub fn is_electron_or_chromium_app(owner_name: &str) -> bool {
    let lower = owner_name.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "google chrome"
            | "chromium"
            | "brave browser"
            | "microsoft edge"
            | "arc"
            | "vivaldi"
            | "opera"
            | "electron"
            | "code"
            | "visual studio code"
            | "cursor"
            | "windsurf"
            | "slack"
            | "discord"
            | "notion"
            | "obsidian"
            | "spotify"
            | "figma"
            | "postman"
            | "linear"
            | "teams"
            | "microsoft teams"
    ) || lower.contains("electron")
        || lower.contains("chromium")
        || lower.contains("chrome")
}

/// Enables Chromium/Electron accessibility bridge on macOS (`AXManualAccessibility = true`, SPEC §10.3.A).
pub unsafe fn activate_electron_ax(app_elem: AXUIElementRef) {
    if let Some(attr) = cf_string("AXManualAccessibility") {
        unsafe {
            let _ = AXUIElementSetAttributeValue(app_elem, attr.as_ptr(), kCFBooleanTrue);
        }
    }
    if let Some(attr) = cf_string("AXEnhancedUserInterface") {
        unsafe {
            let _ = AXUIElementSetAttributeValue(app_elem, attr.as_ptr(), kCFBooleanTrue);
        }
    }
}

/// Captures a complete `UiSnapshot` on macOS using batched `AXUIElement` traversal (SPEC §4, §10.3).
pub fn capture_mac_snapshot(
    snapshot_id: u64,
    scope: &CaptureScope,
    options: &SnapshotOptions,
) -> OptikosResult<UiSnapshot> {
    capture_mac_snapshot_with_registry(snapshot_id, scope, options, None)
}

/// Captures a `UiSnapshot` and optionally records retained `AXUIElementRef` handles into `registry`.
pub fn capture_mac_snapshot_with_registry(
    snapshot_id: u64,
    scope: &CaptureScope,
    options: &SnapshotOptions,
    mut registry: Option<&mut HandleRegistry>,
) -> OptikosResult<UiSnapshot> {
    let start = Instant::now();
    let displays = enumerate_displays();
    let all_windows = enumerate_windows();
    let front_pid = frontmost_app_pid();

    let target_windows: Vec<&MacWindowMeta> = match scope {
        CaptureScope::ActiveWindow => {
            if let Some(fpid) = front_pid {
                let matched: Vec<&MacWindowMeta> =
                    all_windows.iter().filter(|w| w.pid == fpid).collect();
                if matched.is_empty() {
                    all_windows.iter().take(1).collect()
                } else {
                    matched
                }
            } else {
                all_windows.iter().take(1).collect()
            }
        }
        CaptureScope::Desktop => all_windows.iter().collect(),
        CaptureScope::ProcessId(pid) => all_windows
            .iter()
            .filter(|w| w.pid == (*pid as i32))
            .collect(),
        CaptureScope::WindowHandle(handle) => all_windows
            .iter()
            .filter(|w| w.window_id == *handle)
            .collect(),
        CaptureScope::AppNameOrTitle(pattern) => {
            let needle = pattern.to_ascii_lowercase();
            all_windows
                .iter()
                .filter(|w| {
                    w.owner_name.to_ascii_lowercase().contains(&needle)
                        || w.title.to_ascii_lowercase().contains(&needle)
                })
                .collect()
        }
        CaptureScope::SubtreeRoot { .. } => all_windows.iter().take(1).collect(),
        other => {
            return Err(OptikosError::InvalidArgument(format!(
                "unsupported CaptureScope variant: {other:?}"
            )));
        }
    };

    if target_windows.is_empty() {
        return Err(OptikosError::ElementNotFound {
            target: format!("{scope:?}"),
        });
    }

    let timeout_secs = (options.per_call_ipc_timeout_ms.clamp(25, 2000) as f32) / 1000.0;
    let budget_ms = u128::from(options.timeout_ms.clamp(100, 15_000));
    let max_depth = options.max_depth.clamp(1, 128);
    let max_nodes = options.max_nodes.clamp(1, 25_000);

    let mut raw_visited: usize = 0;
    let mut truncated = false;
    let mut roots: Vec<UiNode> = Vec::new();
    let mut win_contexts: Vec<WindowContext> = Vec::new();
    let mut seen_pids: HashSet<i32> = HashSet::new();
    let mut used_hashes: HashSet<u64> = HashSet::new();
    let mut temp_handles: HashMap<u32, RetainedAxElement> = HashMap::new();
    let mut next_temp_id: u32 = 1;

    for win_meta in &target_windows {
        win_contexts.push(WindowContext {
            window_id: win_meta.window_id,
            pid: win_meta.pid as u32,
            process_name: win_meta.owner_name.clone(),
            title: win_meta.title.clone(),
            bounds: win_meta.bounds,
            is_focused: Some(win_meta.pid) == front_pid,
            z_order: win_meta.z_order,
            access_blocked: false,
        });

        // Traverse each owning application once so multi-window apps don't duplicate trees.
        if !seen_pids.insert(win_meta.pid) {
            continue;
        }

        let Some(app_ref) = CfRef::new(unsafe { AXUIElementCreateApplication(win_meta.pid) }) else {
            continue;
        };
        unsafe {
            AXUIElementSetMessagingTimeout(app_ref.as_ptr(), timeout_secs);
            if is_electron_or_chromium_app(&win_meta.owner_name) {
                activate_electron_ax(app_ref.as_ptr());
            }
        }

        let mut visited_ptrs: HashSet<usize> = HashSet::new();
        if let Some(app_node) = unsafe {
            walk_ax_element(
                app_ref.as_ptr(),
                0,
                max_depth,
                max_nodes,
                &start,
                budget_ms,
                options,
                &mut raw_visited,
                &mut truncated,
                &mut visited_ptrs,
                registry.as_ref().map(|_| &mut temp_handles),
                &mut next_temp_id,
            )
        } {
            let mut app_roots = vec![app_node];
            assign_tree_hashes(&mut app_roots, &win_meta.owner_name, &mut used_hashes);
            roots.extend(app_roots);
        }
    }

    let mut stats = CaptureStats {
        raw_nodes_visited: raw_visited,
        pruned_nodes_dropped: 0,
        total_nodes_emitted: 0,
        capture_duration_ms: 0,
        truncated_by_depth_or_budget: truncated,
    };
    prune_and_number_roots(&mut roots, options, &mut stats);

    if let Some(reg) = registry.as_deref_mut() {
        let mut bindings = Vec::new();
        for root in &roots {
            collect_handle_bindings(root, &temp_handles, &mut bindings);
        }
        reg.insert_snapshot(snapshot_id, bindings);
    }

    stats.capture_duration_ms = start.elapsed().as_millis() as u64;

    let timestamp_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);

    let mut snap = UiSnapshot::new(snapshot_id, timestamp_ms, "macos", scope.clone());
    snap.displays = displays;
    snap.windows = win_contexts;
    snap.roots = roots;
    snap.stats = stats;

    Ok(snap)
}

fn collect_handle_bindings(
    node: &UiNode,
    temp_handles: &HashMap<u32, RetainedAxElement>,
    out: &mut Vec<(u32, u64, RetainedAxElement)>,
) {
    if let Some(handle) = temp_handles.get(&node.ref_id) {
        out.push((node.ref_id, node.stable_hash, handle.clone()));
    }
    for child in &node.children {
        collect_handle_bindings(child, temp_handles, out);
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn walk_ax_element(
    elem: AXUIElementRef,
    depth: u32,
    max_depth: u32,
    max_nodes: usize,
    start: &Instant,
    budget_ms: u128,
    options: &SnapshotOptions,
    raw_visited: &mut usize,
    truncated: &mut bool,
    visited_ptrs: &mut HashSet<usize>,
    mut temp_handles: Option<&mut HashMap<u32, RetainedAxElement>>,
    next_temp_id: &mut u32,
) -> Option<UiNode> {
    if elem.is_null() {
        return None;
    }
    if depth > max_depth || *raw_visited >= max_nodes || start.elapsed().as_millis() > budget_ms {
        *truncated = true;
        return None;
    }
    if !visited_ptrs.insert(elem as usize) {
        return None;
    }

    *raw_visited += 1;

    const ATTRS: &[&str] = &[
        "AXRole",
        "AXSubrole",
        "AXTitle",
        "AXDescription",
        "AXIdentifier",
        "AXValue",
        "AXEnabled",
        "AXFocused",
        "AXSelected",
        "AXPosition",
        "AXSize",
        "AXPlaceholderValue",
        "AXVisibleChildren",
        "AXChildren",
    ];

    let vals = unsafe { ax_copy_multi_attrs(elem, ATTRS) };
    let ax_role = vals[0]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) })
        .unwrap_or_default();
    let ax_subrole = vals[1]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) });
    let title = vals[2]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) })
        .map(|s| truncate_utf8(s.trim(), MAX_LABEL_BYTES));
    let description = vals[3]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) })
        .map(|s| truncate_utf8(s.trim(), MAX_LABEL_BYTES));
    let identifier = vals[4]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) })
        .map(|s| truncate_utf8(s.trim(), MAX_LABEL_BYTES));

    let enabled = vals[6]
        .as_ref()
        .and_then(|v| unsafe { cf_to_bool(v.as_ptr()) })
        .unwrap_or(true);
    let focused = vals[7]
        .as_ref()
        .and_then(|v| unsafe { cf_to_bool(v.as_ptr()) })
        .unwrap_or(false);
    let selected = vals[8]
        .as_ref()
        .and_then(|v| unsafe { cf_to_bool(v.as_ptr()) })
        .unwrap_or(false);
    let placeholder = vals[11]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) })
        .map(|s| truncate_utf8(s.trim(), MAX_LABEL_BYTES));

    let role = map_ax_role(&ax_role, ax_subrole.as_deref());
    let mut caps = infer_ax_capabilities(
        role,
        &ax_role,
        ax_subrole.as_deref(),
        enabled,
        focused,
        selected,
        false,
    );

    let sensitive = is_sensitive_ax_field(
        &ax_role,
        ax_subrole.as_deref(),
        title.as_deref(),
        identifier.as_deref(),
    );
    if sensitive {
        caps |= Capabilities::PASSWORD;
    }

    let bounds = extract_ax_bounds(vals[9].as_ref(), vals[10].as_ref());
    if let Some(b) = bounds {
        if b.width == 0 || b.height == 0 {
            caps |= Capabilities::OFFSCREEN;
        }
    }

    let value = if sensitive {
        Some(NodeValue::text("[REDACTED]"))
    } else {
        vals[5]
            .as_ref()
            .and_then(|v| unsafe { extract_ax_value(v.as_ptr(), role, &mut caps) })
    };

    let mut node = UiNode::new(role, caps);
    node.ref_id = *next_temp_id;
    *next_temp_id = next_temp_id.saturating_add(1);
    if let Some(map) = temp_handles.as_deref_mut() {
        if let Some(retained) = unsafe { CfRef::retained(elem) } {
            map.insert(node.ref_id, RetainedAxElement(retained));
        }
    }

    node.name = title.filter(|s| !s.is_empty());
    node.description = description.filter(|s| !s.is_empty());
    node.placeholder = placeholder.filter(|s| !s.is_empty());
    node.value = value;
    node.bounds = bounds;

    if options.include_raw_meta {
        node.platform_meta = Some(PlatformMeta {
            automation_id: identifier,
            class_name: None,
            native_role: Some(ax_role),
            ax_subrole,
            provenance: if matches!(role, Role::Document) {
                ContentProvenance::UntrustedContent
            } else {
                ContentProvenance::TrustedChrome
            },
            virtual_total_count: None,
            virtual_visible_range: None,
        });
    }

    // Prefer `AXVisibleChildren` on large containers when available (SPEC §10.3.A).
    let child_array = vals[12].as_ref().or(vals[13].as_ref());
    if let Some(arr_ref) = child_array {
        let count = unsafe { CFArrayGetCount(arr_ref.as_ptr()) } as usize;
        for idx in 0..count {
            if *raw_visited >= max_nodes || start.elapsed().as_millis() > budget_ms {
                *truncated = true;
                break;
            }
            let child_ptr = unsafe { CFArrayGetValueAtIndex(arr_ref.as_ptr(), idx as CFIndex) };
            if child_ptr.is_null() {
                continue;
            }
            if let Some(child_node) = unsafe {
                walk_ax_element(
                    child_ptr,
                    depth + 1,
                    max_depth,
                    max_nodes,
                    start,
                    budget_ms,
                    options,
                    raw_visited,
                    truncated,
                    visited_ptrs,
                    temp_handles.as_deref_mut(),
                    next_temp_id,
                )
            } {
                node.children.push(child_node);
            }
        }
    }

    Some(node)
}

fn extract_ax_bounds(pos_ref: Option<&CfRef>, size_ref: Option<&CfRef>) -> Option<BoundingBox> {
    let pos_cf = pos_ref?;
    let size_cf = size_ref?;
    let mut pt = CGPoint::default();
    let mut sz = CGSize::default();
    let ok_pt = unsafe {
        crate::ax_sys::AXValueGetValue(
            pos_cf.as_ptr(),
            kAXValueCGPointType,
            (&mut pt as *mut CGPoint).cast(),
        )
    };
    let ok_sz = unsafe {
        crate::ax_sys::AXValueGetValue(
            size_cf.as_ptr(),
            kAXValueCGSizeType,
            (&mut sz as *mut CGSize).cast(),
        )
    };
    if ok_pt && ok_sz && sz.width >= 0.0 && sz.height >= 0.0 {
        Some(BoundingBox::from_logical(
            pt.x as f32,
            pt.y as f32,
            sz.width as f32,
            sz.height as f32,
            1.0,
        ))
    } else {
        None
    }
}

unsafe fn extract_ax_value(
    cf: CFTypeRef,
    role: Role,
    caps: &mut Capabilities,
) -> Option<NodeValue> {
    if let Some(s) = unsafe { cf_to_string(cf) } {
        return Some(NodeValue::text(truncate_utf8(&s, MAX_FIELD_BYTES)));
    }
    if let Some(b) = unsafe { cf_to_bool(cf) } {
        if b {
            *caps |= Capabilities::CHECKED;
        }
        return Some(NodeValue::Toggle(if b {
            ToggleState::On
        } else {
            ToggleState::Off
        }));
    }
    if let Some(num) = unsafe { cf_to_f64(cf) } {
        if matches!(role, Role::CheckBox | Role::Switch | Role::ToggleButton) {
            let state = match num as i64 {
                0 => ToggleState::Off,
                1 => {
                    *caps |= Capabilities::CHECKED;
                    ToggleState::On
                }
                _ => {
                    *caps |= Capabilities::INDETERMINATE;
                    ToggleState::Indeterminate
                }
            };
            return Some(NodeValue::Toggle(state));
        }
        return Some(NodeValue::Range {
            current: num,
            min: 0.0,
            max: 100.0,
            step: None,
        });
    }
    None
}

/// Resolves the topmost accessible element at physical screen coordinate `point` (SPEC §2.3).
pub fn mac_hit_test(point: Point) -> OptikosResult<Option<UiNode>> {
    let Some(sys) = CfRef::new(unsafe { AXUIElementCreateSystemWide() }) else {
        return Ok(None);
    };
    let mut hit_ptr: AXUIElementRef = ptr::null();
    let err = unsafe {
        AXUIElementCopyElementAtPosition(
            sys.as_ptr(),
            point.x as f32,
            point.y as f32,
            &mut hit_ptr,
        )
    };
    if err != kAXErrorSuccess || hit_ptr.is_null() {
        return Ok(None);
    }
    let Some(hit_ref) = CfRef::new(hit_ptr) else {
        return Ok(None);
    };

    let vals = unsafe { ax_copy_multi_attrs(hit_ref.as_ptr(), &["AXRole", "AXSubrole", "AXTitle"]) };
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

    let role = map_ax_role(&ax_role, ax_subrole.as_deref());
    let mut node = UiNode::new(role, Capabilities::empty());
    node.name = title;
    Ok(Some(node))
}

fn truncate_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}