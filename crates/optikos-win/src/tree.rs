//! Windows UI Automation (COM/UIA) tree extraction, cache-request construction, and
//! bounded element-handle caching.
//!
//! Defines [`WinHandleCache`] to retain live `IUIAutomationElement` references across
//! recent snapshots, [`build_tree_cache_request`] to prefetch properties, patterns,
//! and direct children in a single cross-process RPC call, and [`RawWinNode`] to carry
//! extracted `UiNode` subtrees alongside their native COM handles before pruning.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

use optikos_core::capabilities::Capabilities;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::node::{
    ContentProvenance, NodeValue, PlatformMeta, UiNode, REDACTED_VALUE,
};
use optikos_core::role::Role;
use optikos_core::snapshot::{CaptureStats, SnapshotOptions};
use windows::core::BSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::SAFEARRAY;
use windows::Win32::System::Ole::SafeArrayDestroy;
use windows::Win32::UI::Accessibility::{
    IUIAutomation, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationLegacyIAccessiblePattern, IUIAutomationTextPattern, TreeScope,
    TreeScope_Children, TreeScope_Element, UIA_AcceleratorKeyPropertyId,
    UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId,
    UIA_ControlTypePropertyId, UIA_CONTROLTYPE_ID,
    UIA_ExpandCollapseExpandCollapseStatePropertyId, UIA_ExpandCollapsePatternId,
    UIA_HasKeyboardFocusPropertyId, UIA_HelpTextPropertyId, UIA_InvokePatternId,
    UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_LegacyIAccessiblePatternId, UIA_NamePropertyId,
    UIA_RangeValueMaximumPropertyId, UIA_RangeValueMinimumPropertyId,
    UIA_RangeValuePatternId, UIA_RangeValueSmallChangePropertyId, UIA_RangeValueValuePropertyId,
    UIA_RuntimeIdPropertyId, UIA_ScrollItemPatternId, UIA_ScrollPatternId,
    UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId, UIA_TextPatternId,
    UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId, UIA_ValueIsReadOnlyPropertyId,
    UIA_ValuePatternId, UIA_ValueValuePropertyId, UIA_VirtualizedItemPatternId,
};

use crate::dpi::{rect_to_bounding_box, scale_factor_for_window};
use crate::uia_map::{
    extract_cached_patterns, map_control_type_to_role, native_control_type_name,
};

/// Bounded ring-buffer cache of live `IUIAutomationElement` COM handles keyed by
/// `(snapshot_id, ref_id)` and `stable_hash`.
///
/// Tracks snapshot insertion order in a `VecDeque` so the oldest snapshot's
/// `by_ref` entries are evicted once `max_snapshots` is reached.
#[derive(Debug)]
pub struct WinHandleCache {
    max_snapshots: usize,
    snapshot_order: VecDeque<u64>,
    by_ref: HashMap<(u64, u32), IUIAutomationElement>,
    by_hash: HashMap<u64, IUIAutomationElement>,
}

/// Creates a [`WinHandleCache`] retaining up to `3` snapshots.
impl Default for WinHandleCache {
    fn default() -> Self {
        Self::new(3)
    }
}

impl WinHandleCache {
    /// Creates a new [`WinHandleCache`] bounded to `max_snapshots` (clamped to `1..=16`).
    ///
    /// # Inputs
    /// - `max_snapshots`: Maximum number of snapshot IDs to keep in the `by_ref` ring
    ///   buffer.
    ///
    /// # Returns
    /// - An empty [`WinHandleCache`] instance.
    #[must_use]
    pub fn new(max_snapshots: usize) -> Self {
        Self {
            max_snapshots: max_snapshots.clamp(1, 16),
            snapshot_order: VecDeque::new(),
            by_ref: HashMap::new(),
            by_hash: HashMap::new(),
        }
    }

    /// Inserts all `(ref_id, stable_hash, IUIAutomationElement)` bindings for a newly
    /// captured snapshot.
    ///
    /// If `snapshot_order.len() >= self.max_snapshots`, evicts the oldest `snapshot_id`
    /// and retains only `by_ref` entries from newer snapshots before recording the new
    /// handles in both `by_ref` and `by_hash`.
    ///
    /// # Inputs
    /// - `snapshot_id`: Monotonic identifier of the captured snapshot.
    /// - `handles`: Handle bindings collected from the pruned snapshot tree.
    pub fn insert_snapshot_handles(
        &mut self,
        snapshot_id: u64,
        handles: Vec<(u32, u64, IUIAutomationElement)>,
    ) {
        if self.snapshot_order.len() >= self.max_snapshots {
            if let Some(evicted_id) = self.snapshot_order.pop_front() {
                self.by_ref.retain(|(sid, _), _| *sid != evicted_id);
            }
        }
        self.snapshot_order.push_back(snapshot_id);

        for (ref_id, stable_hash, elem) in handles {
            self.by_ref.insert((snapshot_id, ref_id), elem.clone());
            self.by_hash.insert(stable_hash, elem);
        }
    }

    /// Looks up a cached `IUIAutomationElement` by `(snapshot_id, ref_id)`.
    ///
    /// # Inputs
    /// - `snapshot_id`: Snapshot ID to query.
    /// - `ref_id`: Snapshot-local `@ref_id` of the target node.
    ///
    /// # Returns
    /// - `Some(IUIAutomationElement)` clone if still cached; `None` otherwise.
    #[must_use]
    pub fn get_by_ref(&self, snapshot_id: u64, ref_id: u32) -> Option<IUIAutomationElement> {
        self.by_ref.get(&(snapshot_id, ref_id)).cloned()
    }

    /// Looks up a cached `IUIAutomationElement` by `ref_id` in the most recently inserted
    /// snapshot.
    ///
    /// # Inputs
    /// - `ref_id`: Snapshot-local `@ref_id` of the target node.
    ///
    /// # Returns
    /// - `Some((snapshot_id, IUIAutomationElement))` if a latest snapshot exists and
    ///   contains `ref_id`; `None` otherwise.
    #[must_use]
    pub fn get_latest_by_ref(&self, ref_id: u32) -> Option<(u64, IUIAutomationElement)> {
        let latest = *self.snapshot_order.back()?;
        self.by_ref
            .get(&(latest, ref_id))
            .cloned()
            .map(|el| (latest, el))
    }

    /// Looks up a cached `IUIAutomationElement` by its deterministic `stable_hash`.
    ///
    /// # Inputs
    /// - `stable_hash`: 64-bit stable node hash.
    ///
    /// # Returns
    /// - `Some(IUIAutomationElement)` clone if present; `None` otherwise.
    #[must_use]
    pub fn get_by_hash(&self, stable_hash: u64) -> Option<IUIAutomationElement> {
        self.by_hash.get(&stable_hash).cloned()
    }

    /// Drops all cached snapshot IDs and retained `IUIAutomationElement` COM references
    /// from `snapshot_order`, `by_ref`, and `by_hash`.
    pub fn clear(&mut self) {
        self.snapshot_order.clear();
        self.by_ref.clear();
        self.by_hash.clear();
    }
}

/// Builds an `IUIAutomationCacheRequest` that prefetches core element properties,
/// pattern-backed properties, supported control patterns, and direct children in a
/// single cross-process RPC call.
///
/// Configures `TreeScope_Element | TreeScope_Children`, registers `22` properties
/// (identity, geometry, state, and pattern-backed values consumed by `uia_map.rs`),
/// and registers `11` control pattern IDs. Individual `AddProperty`/`AddPattern`
/// errors are ignored so older controls/providers do not abort cache creation.
///
/// # Inputs
/// - `uia`: Active `IUIAutomation` instance.
///
/// # Returns
/// - `Ok(IUIAutomationCacheRequest)` ready for `ElementFromHandleBuildCache` and
///   `GetCachedChildren`.
/// - `Err(OptikosError::Driver)` if `CreateCacheRequest` or `SetTreeScope` fails.
pub fn build_tree_cache_request(
    uia: &IUIAutomation,
) -> OptikosResult<IUIAutomationCacheRequest> {
    let req = unsafe { uia.CreateCacheRequest() }
        .map_err(|e| OptikosError::Driver(format!("CreateCacheRequest failed: {e}")))?;

    unsafe {
        let scope = TreeScope(TreeScope_Element.0 | TreeScope_Children.0);
        req.SetTreeScope(scope)
            .map_err(|e| OptikosError::Driver(format!("SetTreeScope failed: {e}")))?;

        let props = [
            UIA_ControlTypePropertyId,
            UIA_NamePropertyId,
            UIA_AutomationIdPropertyId,
            UIA_ClassNamePropertyId,
            UIA_HelpTextPropertyId,
            UIA_AcceleratorKeyPropertyId,
            UIA_BoundingRectanglePropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsKeyboardFocusablePropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_IsPasswordPropertyId,
            UIA_RuntimeIdPropertyId,
            // Pattern-backed properties required for Cached* calls in `uia_map.rs`
            UIA_ToggleToggleStatePropertyId,
            UIA_SelectionItemIsSelectedPropertyId,
            UIA_ExpandCollapseExpandCollapseStatePropertyId,
            UIA_ValueValuePropertyId,
            UIA_ValueIsReadOnlyPropertyId,
            UIA_RangeValueValuePropertyId,
            UIA_RangeValueMinimumPropertyId,
            UIA_RangeValueMaximumPropertyId,
            UIA_RangeValueSmallChangePropertyId,
        ];
        for prop in props {
            let _ = req.AddProperty(prop);
        }

        let patterns = [
            UIA_InvokePatternId,
            UIA_TogglePatternId,
            UIA_SelectionItemPatternId,
            UIA_ExpandCollapsePatternId,
            UIA_ValuePatternId,
            UIA_RangeValuePatternId,
            UIA_ScrollPatternId,
            UIA_ScrollItemPatternId,
            UIA_VirtualizedItemPatternId,
            UIA_LegacyIAccessiblePatternId,
            UIA_TextPatternId,
        ];
        for pat in patterns {
            let _ = req.AddPattern(pat);
        }
    }

    Ok(req)
}

/// Extracted raw UIA tree node paired with its native COM `IUIAutomationElement`
/// handle and child subtrees.
///
/// Used as an intermediate representation during tree traversal so pure
/// `optikos_core::node::UiNode` trees can be separated from COM handles during
/// pruning and re-numbering.
#[derive(Debug)]
pub struct RawWinNode {
    pub node: UiNode,
    pub element: IUIAutomationElement,
    pub children: Vec<RawWinNode>,
}

impl RawWinNode {
    /// Recursively converts `RawWinNode` into a pure `optikos_core::node::UiNode` tree
    /// while recording `(temp_ref_id, IUIAutomationElement)` pairs into `element_map`
    /// for post-pruning handle binding.
    ///
    /// # Inputs
    /// - `element_map`: Output map populated with each node's COM handle keyed by its
    ///   temporary `ref_id as usize`.
    ///
    /// # Returns
    /// - The pure [`UiNode`] tree with matching recursive `children`.
    pub fn into_ui_node(self, element_map: &mut HashMap<usize, IUIAutomationElement>) -> UiNode {
        let key = self.node.ref_id as usize;
        element_map.insert(key, self.element);

        let mut node = self.node;
        node.children = self
            .children
            .into_iter()
            .map(|c| c.into_ui_node(element_map))
            .collect();
        node
    }
}

/// Mutable per-window traversal state enforcing cycle detection, depth limits, raw
/// node budgets, and wall-clock timeouts while walking a UIA tree.
///
/// Tracks `visited_runtime_ids` to prevent infinite loops on cyclic providers,
/// carries the shared `cache_request` and `scale_factor`, and allocates monotonic
/// temporary `next_temp_id` values used to re-bind COM handles after pruning.
pub struct TraversalContext<'a> {
    pub cache_request: &'a IUIAutomationCacheRequest,
    pub options: &'a SnapshotOptions,
    pub scale_factor: f32,
    pub deadline: Instant,
    pub visited_runtime_ids: HashSet<Vec<i32>>,
    pub stats: &'a mut CaptureStats,
    pub next_temp_id: u32,
}

/// Walks a top-level Win32 `HWND` root using batched `IUIAutomationCacheRequest`
/// hydration (`ElementFromHandleBuildCache` followed by `BuildUpdatedCache` per
/// child).
///
/// Builds the cache request via [`build_tree_cache_request`], resolves the window's
/// effective DPI scale factor via [`scale_factor_for_window`], initializes a
/// [`TraversalContext`] bounded by `options.timeout_ms`, and descends from depth `0`
/// via [`walk_cached_element`].
///
/// # Inputs
/// - `uia`: Active `IUIAutomation` instance.
/// - `hwnd`: Top-level window handle to capture.
/// - `options`: [`SnapshotOptions`] controlling depth, node budget, timeout, and
///   offscreen/metadata inclusion.
/// - `stats`: Mutable [`CaptureStats`] updated with visited counts and truncation flags.
///
/// # Returns
/// - `Ok(Some(RawWinNode))` containing the extracted raw subtree and COM handles.
/// - `Ok(None)` if the root exceeded the budget/deadline or was skipped by cycle
///   detection.
/// - `Err(OptikosError::Driver)` if creating the cache request or calling
///   `ElementFromHandleBuildCache` fails.
pub fn extract_window_tree(
    uia: &IUIAutomation,
    hwnd: HWND,
    options: &SnapshotOptions,
    stats: &mut CaptureStats,
) -> OptikosResult<Option<RawWinNode>> {
    let cache_request = build_tree_cache_request(uia)?;
    let root_elem = unsafe { uia.ElementFromHandleBuildCache(hwnd, &cache_request) }
        .map_err(|e| OptikosError::Driver(format!("ElementFromHandleBuildCache failed: {e}")))?;

    let scale_factor = scale_factor_for_window(hwnd);
    let mut ctx = TraversalContext {
        cache_request: &cache_request,
        options,
        scale_factor,
        deadline: Instant::now() + Duration::from_millis(options.timeout_ms),
        visited_runtime_ids: HashSet::new(),
        stats,
        next_temp_id: 1,
    };

    Ok(walk_cached_element(&root_elem, 0, false, &mut ctx))
}

/// Recursively converts a cache-hydrated `IUIAutomationElement` and its children into
/// a [`RawWinNode`] subtree.
///
/// Execution steps:
/// 1. Enforces the wall-clock `deadline`, raw node visit cap (`max_nodes * 4`), and
///    `RuntimeId`-based cycle detection; marks `truncated_by_depth_or_budget` when a
///    limit stops traversal.
/// 2. Reads cached core properties and patterns (`extract_cached_patterns`), marks
///    descendants of `Role::Document` as untrusted, and detects multi-line `Edit`
///    controls (`50004` with `TextPattern`).
/// 3. Falls back to cached `LegacyIAccessible` properties for older Win32 controls
///    missing `name` or capabilities, and reads up to `4096` characters from
///    `TextPattern::DocumentRange` when no value is populated on non-password fields.
/// 4. Converts non-empty bounding rectangles to DPI-aware [`BoundingBox`] values,
///    assigns a temporary `ref_id`, enforces password redaction, and attaches
///    [`PlatformMeta`] when `include_raw_meta` is set or the node is untrusted.
/// 5. Descends into cached children (unless offscreen without `include_offscreen` or
///    `VIRTUALIZED`, or at `max_depth`), calling `BuildUpdatedCache` on each child
///    before recursing.
///
/// # Inputs
/// - `elem`: Cache-hydrated `IUIAutomationElement` for the current node.
/// - `depth`: Zero-based recursion depth from the window root.
/// - `in_untrusted_doc`: `true` if any ancestor was a `Role::Document`.
/// - `ctx`: Mutable [`TraversalContext`] holding budgets, cache request, and stats.
///
/// # Returns
/// - `Some(RawWinNode)` for the visited element and its collected children.
/// - `None` if stopped by deadline, raw node limit, or duplicate `RuntimeId`.
fn walk_cached_element(
    elem: &IUIAutomationElement,
    depth: u32,
    in_untrusted_doc: bool,
    ctx: &mut TraversalContext<'_>,
) -> Option<RawWinNode> {
    if Instant::now() >= ctx.deadline {
        ctx.stats.truncated_by_depth_or_budget = true;
        return None;
    }
    if ctx.stats.raw_nodes_visited >= ctx.options.max_nodes.saturating_mul(4) {
        ctx.stats.truncated_by_depth_or_budget = true;
        return None;
    }

    // Cycle detection via UIA RuntimeId
    if let Some(rt_id) = read_runtime_id(elem) {
        if !rt_id.is_empty() && !ctx.visited_runtime_ids.insert(rt_id) {
            return None;
        }
    }

    ctx.stats.raw_nodes_visited = ctx.stats.raw_nodes_visited.saturating_add(1);

    let control_type = unsafe { elem.CachedControlType() }.unwrap_or(UIA_CONTROLTYPE_ID(0));
    let is_multiline = unsafe { elem.GetCachedPattern(UIA_TextPatternId) }.is_ok()
        && control_type.0 == 50004; // UIA_EditControlTypeId

    let role = map_control_type_to_role(control_type, is_multiline);
    let is_untrusted = in_untrusted_doc || role == Role::Document;

    let is_enabled = unsafe { elem.CachedIsEnabled() }.is_ok_and(|b| b.as_bool());
    let is_offscreen = unsafe { elem.CachedIsOffscreen() }.is_ok_and(|b| b.as_bool());
    let is_focusable = unsafe { elem.CachedIsKeyboardFocusable() }.is_ok_and(|b| b.as_bool());
    let has_focus = unsafe { elem.CachedHasKeyboardFocus() }.is_ok_and(|b| b.as_bool());
    let is_password = unsafe { elem.CachedIsPassword() }.is_ok_and(|b| b.as_bool());

    let mut extracted = extract_cached_patterns(
        elem,
        role,
        is_enabled,
        is_offscreen,
        is_focusable,
        has_focus,
        is_password,
    );

    let mut name = read_cached_bstr(|| unsafe { elem.CachedName() });
    let mut description = read_cached_bstr(|| unsafe { elem.CachedHelpText() });
    let shortcut = read_cached_bstr(|| unsafe { elem.CachedAcceleratorKey() });
    let automation_id = read_cached_bstr(|| unsafe { elem.CachedAutomationId() });
    let class_name = read_cached_bstr(|| unsafe { elem.CachedClassName() });

    // Legacy MSAA fallback for older Win32 controls lacking native UIA properties (SPEC §10.1.A)
    if name.is_none() || extracted.capabilities.is_empty() {
        if let Ok(legacy) = unsafe {
            elem.GetCachedPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
                UIA_LegacyIAccessiblePatternId,
            )
        } {
            if name.is_none() {
                name = read_cached_bstr(|| unsafe { legacy.CachedName() });
            }
            if description.is_none() {
                description = read_cached_bstr(|| unsafe { legacy.CachedDescription() });
            }
            if let Ok(def_action) = unsafe { legacy.CachedDefaultAction() } {
                let act_str = String::try_from(&def_action).unwrap_or_default();
                if !act_str.is_empty() {
                    extracted.capabilities.insert(Capabilities::CLICKABLE);
                }
            }
            if extracted.value.is_none() {
                if is_password {
                    extracted.value = Some(NodeValue::text(REDACTED_VALUE));
                } else if let Some(legacy_val) = read_cached_bstr(|| unsafe { legacy.CachedValue() })
                {
                    if !legacy_val.is_empty() {
                        extracted.value = Some(NodeValue::text(legacy_val));
                    }
                }
            }
        }
    }

    // Read multiline TextPattern content if ValuePattern wasn't populated
    if extracted.value.is_none() && !is_password {
        if let Ok(text_pat) =
            unsafe { elem.GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) }
        {
            if let Ok(doc_range) = unsafe { text_pat.DocumentRange() } {
                if let Ok(bstr) = unsafe { doc_range.GetText(4096) } {
                    let txt = String::try_from(&bstr).unwrap_or_default();
                    if !txt.is_empty() {
                        extracted.value = Some(NodeValue::text(txt));
                    }
                }
            }
        }
    }

    let bounds = unsafe { elem.CachedBoundingRectangle() }.ok().and_then(|r| {
        if r.right <= r.left || r.bottom <= r.top {
            None
        } else {
            let rect = RECT {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            };
            Some(rect_to_bounding_box(rect, ctx.scale_factor))
        }
    });

    let mut node = UiNode::new(role, extracted.capabilities);
    // Temporary correlation tag; overwritten by post-pruning `prune_and_number_roots`.
    node.ref_id = ctx.next_temp_id;
    ctx.next_temp_id = ctx.next_temp_id.saturating_add(1);

    node.name = name;
    node.description = description;
    node.shortcut = shortcut;
    node.value = extracted.value;
    node.bounds = bounds;
    node.enforce_password_redaction();

    if ctx.options.include_raw_meta || is_untrusted {
        node.platform_meta = Some(PlatformMeta {
            automation_id,
            class_name,
            native_role: Some(native_control_type_name(control_type).into()),
            ax_subrole: None,
            provenance: if is_untrusted {
                ContentProvenance::UntrustedContent
            } else {
                ContentProvenance::TrustedChrome
            },
            virtual_total_count: None,
            virtual_visible_range: None,
        });
    }

    // Descend into cached children if within depth and offscreen rules
    let skip_children = is_offscreen
        && !ctx.options.include_offscreen
        && !node.capabilities.contains(Capabilities::VIRTUALIZED);

    let mut children = Vec::new();
    if !skip_children {
        if depth >= ctx.options.max_depth {
            ctx.stats.truncated_by_depth_or_budget = true;
        } else if let Ok(child_array) = unsafe { elem.GetCachedChildren() } {
            let count = unsafe { child_array.Length() }.unwrap_or(0);
            for i in 0..count {
                if Instant::now() >= ctx.deadline {
                    ctx.stats.truncated_by_depth_or_budget = true;
                    break;
                }
                if let Ok(raw_child) = unsafe { child_array.GetElement(i) } {
                    // Refresh child's own cached properties + grandchildren in one RPC call
                    let hydrated_child = unsafe { raw_child.BuildUpdatedCache(ctx.cache_request) }
                        .unwrap_or(raw_child);
                    if let Some(child_node) =
                        walk_cached_element(&hydrated_child, depth + 1, is_untrusted, ctx)
                    {
                        children.push(child_node);
                    }
                }
            }
        }
    }

    Some(RawWinNode {
        node,
        element: elem.clone(),
        children,
    })
}

/// Invokes a cached `BSTR` property getter, converts it to UTF-8, trims surrounding
/// whitespace, and collapses empty strings to `None`.
///
/// # Inputs
/// - `f`: Closure calling a cached UIA getter returning `windows::core::Result<BSTR>`.
///
/// # Returns
/// - `Some(String)` containing the trimmed non-empty string.
/// - `None` if the getter fails, UTF-8 conversion fails, or the trimmed string is
///   empty.
fn read_cached_bstr<F>(f: F) -> Option<String>
where
    F: FnOnce() -> windows::core::Result<BSTR>,
{
    let bstr = f().ok()?;
    let s = String::try_from(&bstr).ok()?;
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Reads a UIA element's native `SAFEARRAY` `RuntimeId` into an owned `Vec<i32>` for
/// cycle detection, always destroying the COM `SAFEARRAY` before returning.
///
/// Treats arrays with `len == 0` or `len > 64` as empty (`Some(Vec::new())`) to avoid
/// unbounded allocations on malformed providers.
///
/// # Inputs
/// - `elem`: Live `IUIAutomationElement` to query.
///
/// # Returns
/// - `Some(Vec<i32>)` containing the runtime ID elements (or empty if out of range).
/// - `None` if `GetRuntimeId` fails, returns null, or has zero dimensions / null data.
fn read_runtime_id(elem: &IUIAutomationElement) -> Option<Vec<i32>> {
    let sa_ptr: *mut SAFEARRAY = unsafe { elem.GetRuntimeId() }.ok()?;
    if sa_ptr.is_null() {
        return None;
    }
    let result = unsafe {
        let sa = &*sa_ptr;
        if sa.cDims == 0 || sa.pvData.is_null() {
            None
        } else {
            let len = usize::try_from(sa.rgsabound[0].cElements).unwrap_or(0);
            if len == 0 || len > 64 {
                Some(Vec::new())
            } else {
                let slice = std::slice::from_raw_parts(sa.pvData.cast::<i32>(), len);
                Some(slice.to_vec())
            }
        }
    };
    unsafe {
        let _ = SafeArrayDestroy(sa_ptr);
    }
    result
}