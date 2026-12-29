//! macOS Accessibility (`AXUIElement`) tree capture, display/window enumeration,
//! hit-testing, and bounded handle caching.
//!
//! Enumerates active Quartz displays and visible windows, traverses `AXUIElement`
//! hierarchies with batched attribute IPC (`ax_copy_multi_attrs`), maps roles and
//! capabilities via `ax_map`, and retains live `AXUIElementRef` handles in
//! [`HandleRegistry`] across recent snapshots. Compiled exclusively on
//! `target_os = "macos"`.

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

/// Maximum byte length retained for general text/value fields during tree capture to
/// bound snapshot memory usage.
const MAX_FIELD_BYTES: usize = 8192;
/// Maximum byte length retained for node labels/titles during tree capture.
const MAX_LABEL_BYTES: usize = 1024;
/// Default number of recent snapshots retained in [`HandleRegistry`].
pub const DEFAULT_HANDLE_REGISTRY_CAPACITY: usize = 4;

/// Thread-safe, reference-counted wrapper around a retained `AXUIElementRef`.
///
/// Wraps [`CfRef`] so the underlying CoreFoundation object is retained on clone and
/// released deterministically on drop.
pub struct RetainedAxElement(pub CfRef);

/// Marks [`RetainedAxElement`] as [`Send`] so retained `AXUIElementRef` handles can be
/// moved across threads.
///
/// # Safety
/// `AXUIElementRef` objects are immutable Mach IPC proxies safe to transfer between
/// threads.
unsafe impl Send for RetainedAxElement {}

/// Marks [`RetainedAxElement`] as [`Sync`] so retained `AXUIElementRef` handles can be
/// shared across threads.
///
/// # Safety
/// `AXUIElementRef` objects are immutable Mach IPC proxies safe to share concurrently.
unsafe impl Sync for RetainedAxElement {}

/// Retains a new independent reference to the underlying `AXUIElementRef` via
/// [`CfRef::retained`].
///
/// # Panics
/// Panics if the wrapped pointer is unexpectedly null.
impl Clone for RetainedAxElement {
    fn clone(&self) -> Self {
        let retained = unsafe { CfRef::retained(self.0.as_ptr()) }
            .expect("RetainedAxElement always holds a non-null AXUIElementRef");
        Self(retained)
    }
}

impl RetainedAxElement {
    /// Returns the underlying raw `AXUIElementRef` pointer without transferring ownership.
    ///
    /// # Inputs
    /// - `&self`: The [`RetainedAxElement`] wrapper.
    ///
    /// # Returns
    /// - Raw `AXUIElementRef` valid for the lifetime of `self`.
    #[must_use]
    pub fn as_ptr(&self) -> AXUIElementRef {
        self.0.as_ptr()
    }
}

/// Per-snapshot map of ephemeral `@ref_id` values to live [`RetainedAxElement`]
/// handles stored inside [`HandleRegistry`].
struct SnapshotHandles {
    /// Monotonic snapshot identifier assigned when the snapshot was captured.
    snapshot_id: u64,
    /// Map from snapshot-local `ref_id` to its retained `AXUIElementRef`.
    by_ref: HashMap<u32, RetainedAxElement>,
}

/// Bounded ring-buffer registry retaining live `AXUIElementRef` handles across the
/// most recent snapshots so actions can target `@ref_id` or `#stable_hash` directly.
pub struct HandleRegistry {
    /// Maximum number of snapshots retained in `ring` (at least `1`).
    max_snapshots: usize,
    /// FIFO ring buffer of per-snapshot `@ref_id` handle maps.
    ring: VecDeque<SnapshotHandles>,
    /// Map of the most recently seen [`RetainedAxElement`] for each `stable_hash`.
    by_hash: HashMap<u64, RetainedAxElement>,
}

/// Initializes a [`HandleRegistry`] with [`DEFAULT_HANDLE_REGISTRY_CAPACITY`].
impl Default for HandleRegistry {
    fn default() -> Self {
        Self::new(DEFAULT_HANDLE_REGISTRY_CAPACITY)
    }
}

impl HandleRegistry {
    /// Creates a new [`HandleRegistry`] retaining at most `max_snapshots` snapshots.
    ///
    /// Clamps `max_snapshots` to a minimum of `1` so at least the latest snapshot is
    /// always retained.
    ///
    /// # Inputs
    /// - `max_snapshots`: Maximum number of recent snapshots kept in the ring buffer.
    ///
    /// # Returns
    /// - Empty [`HandleRegistry`] configured with the bounded capacity.
    #[must_use]
    pub fn new(max_snapshots: usize) -> Self {
        Self {
            max_snapshots: max_snapshots.max(1),
            ring: VecDeque::new(),
            by_hash: HashMap::new(),
        }
    }

    /// Inserts `(ref_id, stable_hash, handle)` bindings for `snapshot_id`, evicting and
    /// releasing the oldest snapshot's `@ref_id` handles when capacity is exceeded.
    ///
    /// Also updates `by_hash` with the latest handle for each `stable_hash`.
    ///
    /// # Inputs
    /// - `&mut self`: The [`HandleRegistry`] instance.
    /// - `snapshot_id`: Identifier of the snapshot being recorded.
    /// - `bindings`: List of `(ref_id, stable_hash, RetainedAxElement)` entries captured
    ///   for this snapshot.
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
    ///
    /// Searches `ring` in reverse (newest-first) for `snapshot_id` and returns a cloned
    /// [`RetainedAxElement`] if `ref_id` is present.
    ///
    /// # Inputs
    /// - `&self`: The [`HandleRegistry`] instance.
    /// - `snapshot_id`: Snapshot ID owning `ref_id`.
    /// - `ref_id`: Ephemeral `@ref` identifier within that snapshot.
    ///
    /// # Returns
    /// - `Some(RetainedAxElement)` if still retained; `None` if evicted or absent.
    #[must_use]
    pub fn get_by_ref(&self, snapshot_id: u64, ref_id: u32) -> Option<RetainedAxElement> {
        self.ring
            .iter()
            .rev()
            .find(|entry| entry.snapshot_id == snapshot_id)
            .and_then(|entry| entry.by_ref.get(&ref_id).cloned())
    }

    /// Looks up the most recently seen retained `AXUIElementRef` by `stable_hash`.
    ///
    /// # Inputs
    /// - `&self`: The [`HandleRegistry`] instance.
    /// - `stable_hash`: Deterministic 64-bit node fingerprint.
    ///
    /// # Returns
    /// - `Some(RetainedAxElement)` if cached; `None` otherwise.
    #[must_use]
    pub fn get_by_hash(&self, stable_hash: u64) -> Option<RetainedAxElement> {
        self.by_hash.get(&stable_hash).cloned()
    }

    /// Releases all retained `AXUIElementRef` handles immediately by clearing both `ring`
    /// and `by_hash`.
    ///
    /// # Inputs
    /// - `&mut self`: The [`HandleRegistry`] instance.
    pub fn clear(&mut self) {
        self.ring.clear();
        self.by_hash.clear();
    }
}

/// Metadata describing a single visible on-screen macOS window returned by
/// [`enumerate_windows`].
#[derive(Debug, Clone)]
pub struct MacWindowMeta {
    /// CoreGraphics window identifier (`kCGWindowNumber`).
    pub window_id: u64,
    /// POSIX process ID of the owning application (`kCGWindowOwnerPID`).
    pub pid: i32,
    /// Display name of the owning application (`kCGWindowOwnerName`).
    pub owner_name: String,
    /// Window title (`kCGWindowName`), empty if unavailable or untitled.
    pub title: String,
    /// Window bounding box in logical global display coordinates.
    pub bounds: BoundingBox,
    /// CoreGraphics window layer (`0` represents standard application windows).
    pub layer: i64,
    /// Front-to-back stacking index (`0` = frontmost enumerated window).
    pub z_order: u32,
}

/// Enumerates active Quartz displays and computes Retina backing scale factors.
///
/// Queries up to `32` active display IDs via `CGGetActiveDisplayList`, compares each
/// display's pixel width (`CGDisplayPixelsWide`) against its logical point width
/// (`CGDisplayBounds`) to compute `scale_factor` (floored at `1.0`), and marks the
/// display matching `CGMainDisplayID()` as primary.
///
/// # Returns
/// - `Vec<DisplayInfo>` describing each active display, or an empty vector if display
///   enumeration fails.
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

/// Enumerates visible on-screen macOS windows in front-to-back Z-order via
/// `CGWindowListCopyWindowInfo`.
///
/// Filters to standard layer-`0` windows with a positive owner PID and bounding box
/// dimensions greater than `1.0 x 1.0`, excluding desktop elements.
///
/// # Returns
/// - `Vec<MacWindowMeta>` ordered front-to-back with sequential `z_order` indices, or
///   an empty vector if window listing or dictionary key allocation fails.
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

/// Resolves the POSIX process ID of the currently focused macOS application via
/// `AXUIElementCreateSystemWide` and the `"AXFocusedApplication"` attribute.
///
/// # Returns
/// - `Some(pid)` when `AXUIElementGetPid` succeeds with a positive process ID.
/// - `None` if creating the system-wide element, copying `"AXFocusedApplication"`, or
///   reading the PID fails.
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

/// Returns `true` if `owner_name` matches a known Chromium- or Electron-based macOS
/// application that requires `AXManualAccessibility` / `AXEnhancedUserInterface` to
/// expose its full Accessibility tree.
///
/// Performs a case-insensitive trimmed exact match against a curated list of browsers
/// and Electron apps (Chrome, Chromium, Brave, Edge, Arc, Vivaldi, Opera, Electron,
/// VS Code, Cursor, Windsurf, Slack, Discord, Notion, Obsidian, Spotify, Figma, Postman,
/// Linear, Microsoft Teams) and substring checks for `"electron"`, `"chromium"`, and
/// `"chrome"`.
///
/// # Inputs
/// - `owner_name`: Owning application name (`kCGWindowOwnerName`).
///
/// # Returns
/// - `true` when the app should have manual/enhanced AX enabled; `false` otherwise.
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

/// Enables the Chromium/Electron accessibility bridge on macOS by setting both
/// `"AXManualAccessibility"` and `"AXEnhancedUserInterface"` to `kCFBooleanTrue` on the
/// target application element.
///
/// Errors are ignored because non-Electron applications or older versions may reject
/// one or both attributes.
///
/// # Inputs
/// - `app_elem`: Raw `AXUIElementRef` representing the target application process.
///
/// # Safety
/// `app_elem` must be a valid, non-null CoreFoundation `AXUIElementRef`.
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

/// Captures a complete [`UiSnapshot`] on macOS using batched `AXUIElement` traversal
/// without retaining handles in a [`HandleRegistry`].
///
/// Thin wrapper delegating to [`capture_mac_snapshot_with_registry`] with
/// `registry = None`.
///
/// # Inputs
/// - `snapshot_id`: Monotonic identifier assigned to the resulting snapshot.
/// - `scope`: [`CaptureScope`] selecting which windows or processes to capture.
/// - `options`: [`SnapshotOptions`] controlling traversal depth, node budget, timeouts,
///   and pruning.
///
/// # Returns
/// - `Ok(UiSnapshot)` containing the pruned, numbered, and hashed snapshot.
/// - `Err(OptikosError)` if `scope` is unsupported or matches no visible windows.
pub fn capture_mac_snapshot(
    snapshot_id: u64,
    scope: &CaptureScope,
    options: &SnapshotOptions,
) -> OptikosResult<UiSnapshot> {
    capture_mac_snapshot_with_registry(snapshot_id, scope, options, None)
}

/// Captures a [`UiSnapshot`] on macOS using batched `AXUIElement` traversal and
/// optionally records retained [`RetainedAxElement`] handles into `registry`.
///
/// Execution steps:
/// 1. Enumerates active displays (`enumerate_displays`), visible layer-`0` windows
///    (`enumerate_windows`), and the frontmost app PID (`frontmost_app_pid`).
/// 2. Filters `all_windows` according to `scope`, returning
///    [`OptikosError::ElementNotFound`] if empty or [`OptikosError::InvalidArgument`]
///    for unsupported variants.
/// 3. Clamps traversal limits (`per_call_ipc_timeout_ms` to `25..=2000`, `timeout_ms`
///    to `100..=15_000`, `max_depth` to `1..=128`, `max_nodes` to `1..=25_000`).
/// 4. Iterates target windows, recording [`WindowContext`] entries and traversing each
///    unique owning PID once (enabling Electron/Chromium AX when matched) via
///    `walk_ax_element`.
/// 5. Assigns deterministic hashes (`assign_tree_hashes`), prunes and numbers the roots
///    (`prune_and_number_roots`), optionally populates `registry` with surviving handle
///    bindings (`collect_handle_bindings`), and fills [`CaptureStats`] and Unix epoch
///    timestamp metadata.
///
/// # Inputs
/// - `snapshot_id`: Monotonic identifier assigned to the resulting snapshot.
/// - `scope`: [`CaptureScope`] restricting which windows/processes to capture.
/// - `options`: [`SnapshotOptions`] governing budgets, timeouts, and pruning.
/// - `registry`: Optional mutable [`HandleRegistry`] to populate with live handles.
///
/// # Returns
/// - `Ok(UiSnapshot)` containing displays, window contexts, pruned roots, and stats.
/// - `Err(OptikosError::InvalidArgument)` for unsupported `CaptureScope` variants.
/// - `Err(OptikosError::ElementNotFound)` when no visible window matches `scope`.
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

/// Recursively collects `(ref_id, stable_hash, RetainedAxElement)` bindings for all
/// nodes in the pruned tree that still have an entry in `temp_handles`.
///
/// Called after `prune_and_number_roots` so only surviving nodes are inserted into
/// [`HandleRegistry`], allowing handles for pruned nodes to drop immediately.
///
/// # Inputs
/// - `node`: Root [`UiNode`] of the pruned subtree to traverse.
/// - `temp_handles`: Map from temporary capture-time `ref_id` to its retained
///   [`RetainedAxElement`].
/// - `out`: Output vector receiving cloned handle bindings in pre-order.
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

/// Recursively traverses a macOS `AXUIElementRef` subtree and builds a [`UiNode`] tree.
///
/// Performs the following steps for each element:
/// 1. Returns `None` if `elem` is null or was already visited (cycle guard via
///    `visited_ptrs`).
/// 2. Sets `*truncated = true` and returns `None` if `depth > max_depth`,
///    `*raw_visited >= max_nodes`, or elapsed time exceeds `budget_ms`.
/// 3. Batch-fetches `14` Accessibility attributes (`AXRole`, `AXSubrole`, `AXTitle`,
///    `AXDescription`, `AXIdentifier`, `AXValue`, `AXEnabled`, `AXFocused`,
///    `AXSelected`, `AXPosition`, `AXSize`, `AXPlaceholderValue`,
///    `AXVisibleChildren`, `AXChildren`) in a single Mach IPC call via
///    `ax_copy_multi_attrs`.
/// 4. Maps role/capabilities via `ax_map`, checks `is_sensitive_ax_field` (scrubbing
///    values to `"[REDACTED]"` and setting [`Capabilities::PASSWORD`]), extracts bounds
///    (marking zero-size nodes `OFFSCREEN`), and assigns a temporary `ref_id` and
///    optional retained handle entry in `temp_handles`.
/// 5. Populates `platform_meta` when `options.include_raw_meta` is `true`, tagging
///    [`Role::Document`] as [`ContentProvenance::UntrustedContent`] and other roles as
///    [`ContentProvenance::TrustedChrome`].
/// 6. Recurses over `AXVisibleChildren` when present (falling back to `AXChildren`)
///    until all children are visited or the node/time budget is exhausted.
///
/// # Inputs
/// - `elem`: Raw `AXUIElementRef` to inspect.
/// - `depth`: Current recursion depth (`0` at the application root).
/// - `max_depth`: Maximum allowed recursion depth.
/// - `max_nodes`: Maximum number of raw elements visited across the capture.
/// - `start`: [`Instant`] recorded when snapshot capture began.
/// - `budget_ms`: Total capture wall-clock time budget in milliseconds.
/// - `options`: [`SnapshotOptions`] controlling metadata inclusion.
/// - `raw_visited`: Mutable counter incremented for every newly visited element.
/// - `truncated`: Set to `true` if depth, node, or time limits stop traversal early.
/// - `visited_ptrs`: Set of raw element addresses used to break reference cycles.
/// - `temp_handles`: Optional map retaining live `AXUIElementRef` handles keyed by
///   temporary `ref_id`.
/// - `next_temp_id`: Monotonic counter assigning temporary `ref_id` values during
///   capture.
///
/// # Returns
/// - `Some(UiNode)` containing the constructed node and its traversed children.
/// - `None` if `elem` is null, already visited, or skipped due to budget/depth limits.
///
/// # Safety
/// `elem` must be either null or a valid CoreFoundation `AXUIElementRef`.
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

/// Unpacks `AXPosition` (`CGPoint`) and `AXSize` (`CGSize`) `AXValue` wrappers into a
/// logical-coordinate [`BoundingBox`].
///
/// Validates that both `AXValueGetValue` calls succeed and that width and height are
/// non-negative (`>= 0.0`). Constructs the resulting box with a scale factor of `1.0`.
///
/// # Inputs
/// - `pos_ref`: Optional [`CfRef`] wrapping an `AXValue` of type `kAXValueCGPointType`.
/// - `size_ref`: Optional [`CfRef`] wrapping an `AXValue` of type `kAXValueCGSizeType`.
///
/// # Returns
/// - `Some(BoundingBox)` on success with non-negative dimensions.
/// - `None` if either reference is absent, unpacking fails, or dimensions are negative.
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

/// Converts a raw CoreFoundation `AXValue` payload into a normalized [`NodeValue`] and
/// updates `caps` for toggle states.
///
/// Conversion priority:
/// 1. **`CFString`**: Truncates to `MAX_FIELD_BYTES` via `truncate_utf8` and returns
///    [`NodeValue::text`].
/// 2. **`CFBoolean`**: Sets [`Capabilities::CHECKED`] when `true` and returns
///    [`NodeValue::Toggle`] (`On` / `Off`).
/// 3. **`CFNumber` (`f64`)**: For `CheckBox`, `Switch`, and `ToggleButton` roles, maps
///    `0` to `Off`, `1` to `On` (adding `CHECKED`), and any other value to
///    `Indeterminate` (adding `INDETERMINATE`). For all other roles, returns
///    [`NodeValue::Range`] with default bounds `0.0..=100.0` and `step: None`.
///
/// # Inputs
/// - `cf`: Raw borrowed `CFTypeRef` returned for the `"AXValue"` attribute.
/// - `role`: Mapped canonical [`Role`] of the owning element.
/// - `caps`: Mutable [`Capabilities`] bitflags updated when toggle state is detected.
///
/// # Returns
/// - `Some(NodeValue)` if `cf` matches `CFString`, `CFBoolean`, or `CFNumber`.
/// - `None` for any other CoreFoundation type or null pointer.
///
/// # Safety
/// `cf` must be either null or a valid CoreFoundation object pointer.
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

/// Resolves the topmost accessible element at physical screen coordinate `point`.
///
/// Creates a system-wide `AXUIElementRef`, calls `AXUIElementCopyElementAtPosition`
/// at `(point.x, point.y)`, and batch-fetches `AXRole`, `AXSubrole`, and `AXTitle` on
/// the hit element to build a minimal [`UiNode`].
///
/// # Inputs
/// - `point`: Physical screen coordinate [`Point`] to test.
///
/// # Returns
/// - `Ok(Some(UiNode))` containing the mapped [`Role`], empty capabilities, and
///   optional title when an accessible element is found at `point`.
/// - `Ok(None)` if creating the system-wide element fails, no element occupies `point`,
///   or the hit-test returns a non-success `AXError`.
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

/// Truncates `s` to at most `max_bytes` bytes without splitting a multi-byte UTF-8
/// character.
///
/// Walks backward from `max_bytes` until `s.is_char_boundary(end)` holds before
/// slicing.
///
/// # Inputs
/// - `s`: Input UTF-8 string slice.
/// - `max_bytes`: Maximum allowed byte length of the returned `String`.
///
/// # Returns
/// - Owned `String` containing the full string if `s.len() <= max_bytes`, or the
///   longest valid UTF-8 prefix fitting within `max_bytes`.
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