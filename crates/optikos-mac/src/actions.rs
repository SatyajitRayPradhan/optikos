//! Semantic (`AXUIElement`) and hardware (`CGEvent`) action execution for macOS.
//!
//! Provides a thread-safe global [`MacHandleCache`] for retaining live `AXUIElementRef`
//! handles across repeated actions, plus macOS action dispatch, clipboard pasting, and
//! window management helpers. Compiled exclusively on `target_os = "macos"`.

#![cfg(target_os = "macos")]

use std::collections::HashMap;
use std::ffi::c_void;
use std::io::Write;
use std::process::{Command, Stdio};
use std::ptr;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use optikos_core::action::{
    Action, ActionOutcome, ExecutionStatus, KeyCode, ModifierMask, MouseButton,
    ResolvedTargetInfo, ScrollAmount, ScrollDirection, TextEntryMode,
};
use optikos_core::capabilities::Capabilities;
use optikos_core::error::{OptikosError, OptikosResult};
use optikos_core::geometry::Point;
use optikos_core::node::UiNode;
use optikos_core::query::NodeTarget;

use crate::ax_sys::{
    ax_copy_attr, cf_string, kAXErrorSuccess, kCFBooleanFalse, kCFBooleanTrue,
    kCFNumberFloat64Type, kCGEventLeftMouseDown, kCGEventLeftMouseUp, kCGEventMouseMoved,
    kCGEventRightMouseDown, kCGEventRightMouseUp, kCGHIDEventTap, kCGMouseButtonLeft,
    kCGMouseButtonRight, kCGScrollEventUnitPixel, AXUIElementCreateApplication,
    AXUIElementPerformAction, AXUIElementRef, AXUIElementSetAttributeValue,
    AXUIElementSetMessagingTimeout, CFNumberCreate, CFRetain, CGEventCreateKeyboardEvent,
    CGEventCreateMouseEvent, CGEventCreateScrollWheelEvent, CGEventKeyboardSetUnicodeString,
    CGEventPost, CGEventSetFlags, CGKeyCode, CGPoint, CfRef, UniChar,
};
use crate::tree::{
    activate_electron_ax, enumerate_windows, frontmost_app_pid, is_electron_or_chromium_app,
};

/// Thread-safe cache of retained `AXUIElementRef` handles keyed by
/// [`UiNode::stable_hash`] so repeated semantic actions reuse live references instead
/// of re-hit-testing.
#[derive(Default)]
pub struct MacHandleCache {
    /// Map of deterministic `stable_hash` fingerprints to CoreFoundation-retained
    /// `AXUIElementRef` wrappers.
    handles: HashMap<u64, CfRef>,
}

/// Marks [`MacHandleCache`] as [`Send`] so retained handles can be transferred across
/// threads.
///
/// # Safety
/// `AXUIElementRef` is CoreFoundation-retained via `CFRetain`/`CFRelease`, and macOS
/// Accessibility (`AXUIElement`) IPC calls are safe to invoke from any thread.
unsafe impl Send for MacHandleCache {}

impl MacHandleCache {
    /// Returns a newly retained [`CfRef`] handle for `stable_hash`, if present in the cache.
    ///
    /// Calls `CFRetain` on the stored pointer so the caller owns an independent reference
    /// count.
    ///
    /// # Inputs
    /// - `&self`: The [`MacHandleCache`] instance.
    /// - `stable_hash`: Deterministic 64-bit node fingerprint to look up.
    ///
    /// # Returns
    /// - `Some(CfRef)` with an incremented retain count, or `None` if not cached.
    #[must_use]
    pub fn get(&self, stable_hash: u64) -> Option<CfRef> {
        let existing = self.handles.get(&stable_hash)?;
        let retained = unsafe { CFRetain(existing.as_ptr()) };
        CfRef::new(retained)
    }

    /// Inserts a retained `AXUIElementRef` handle keyed by `stable_hash`.
    ///
    /// No-ops when `elem` is null. Otherwise calls `CFRetain` and stores the wrapped
    /// [`CfRef`], replacing any prior entry for `stable_hash`.
    ///
    /// # Inputs
    /// - `&mut self`: The [`MacHandleCache`] instance.
    /// - `stable_hash`: Deterministic 64-bit node fingerprint.
    /// - `elem`: Raw `AXUIElementRef` to retain and cache.
    ///
    /// # Safety
    /// `elem` must be either null or a valid CoreFoundation `AXUIElementRef`.
    pub unsafe fn insert(&mut self, stable_hash: u64, elem: AXUIElementRef) {
        if elem.is_null() {
            return;
        }
        let retained = unsafe { CFRetain(elem) };
        if let Some(cf) = CfRef::new(retained) {
            self.handles.insert(stable_hash, cf);
        }
    }

    /// Removes and drops the cached `AXUIElementRef` handle for `stable_hash`, if present.
    ///
    /// # Inputs
    /// - `&mut self`: The [`MacHandleCache`] instance.
    /// - `stable_hash`: Deterministic 64-bit node fingerprint to evict.
    pub fn remove(&mut self, stable_hash: u64) {
        self.handles.remove(&stable_hash);
    }

    /// Evicts and releases all cached `AXUIElementRef` handles.
    ///
    /// # Inputs
    /// - `&mut self`: The [`MacHandleCache`] instance.
    pub fn clear(&mut self) {
        self.handles.clear();
    }
}

/// Returns a reference to the process-wide `Mutex<MacHandleCache>`, lazily initialized
/// via [`OnceLock`].
///
/// # Returns
/// - Static reference to the global synchronized [`MacHandleCache`].
fn global_handle_cache() -> &'static Mutex<MacHandleCache> {
    static CACHE: OnceLock<Mutex<MacHandleCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(MacHandleCache::default()))
}

/// Inserts a retained `AXUIElementRef` into the global [`MacHandleCache`].
///
/// Silently ignores a poisoned mutex.
///
/// # Inputs
/// - `stable_hash`: Deterministic 64-bit node fingerprint.
/// - `elem`: Raw `AXUIElementRef` to retain and cache.
///
/// # Safety
/// `elem` must be either null or a valid CoreFoundation `AXUIElementRef`.
pub unsafe fn cache_mac_handle(stable_hash: u64, elem: AXUIElementRef) {
    if let Ok(mut cache) = global_handle_cache().lock() {
        unsafe { cache.insert(stable_hash, elem) };
    }
}

/// Clears all cached `AXUIElementRef` handles from the global [`MacHandleCache`].
///
/// Typically called alongside snapshot cache invalidation. Silently ignores a poisoned
/// mutex.
pub fn clear_mac_handle_cache() {
    if let Ok(mut cache) = global_handle_cache().lock() {
        cache.clear();
    }
}

/// Dispatches an [`Action`] against the macOS Accessibility (`AXUIElement`) or Quartz
/// (`CGEvent`) layer, preferring semantic accessibility actions before falling back to
/// hardware input unless `force_hardware` is set.
///
/// Resolves target nodes through `resolve_node`, enforces enabled and read-only state
/// checks, and returns early with [`ExecutionStatus::NoOpAlreadyInTargetState`] when
/// `Toggle`, `Select`, `Expand`, or `Collapse` targets already match the desired state.
///
/// Key behavior by action group:
/// - **Pointer / selection**: `Click`, `Toggle`, `RightClick`, `Select`, `Expand`, and
///   `Collapse` attempt semantic `AXUIElement` actions/attributes (`AXPress`, `AXShowMenu`,
///   `AXSelected`, `AXExpanded`) and fall back to Quartz `CGEvent` clicks; `DoubleClick`,
///   `MouseMove`, `MouseClickAt`, and `DragAndDrop` always use `CGEvent`.
/// - **Text / range**: `SetText`, `AppendText`, and `ClearText` delegate to
///   `dispatch_set_text` (rejecting `Capabilities::READONLY`); `SetRangeValue` writes
///   `AXValue` directly as `f64`.
/// - **Scroll / focus / keyboard**: `ScrollIntoView` invokes `AXScrollToVisible`; `Focus`
///   calls `focus_node`; `Scroll` posts pixel wheel events (`Line = 36`, `Page = 320`);
///   `KeyPress`, `KeyCombo`, `KeyDown`, and `KeyUp` post `CGEvent` keyboard events.
/// - **Window lifecycle**: `ActivateWindow`, `MinimizeWindow`, `MaximizeWindow`,
///   `RestoreWindow`, and `CloseWindow` locate the matching window PID, apply a `0.25 s`
///   messaging timeout, activate AX on Electron/Chromium apps when needed, and manipulate
///   `AXFocusedWindow` (`AXRaise`, `AXMain`, `AXMinimized`, `AXFullScreen`, or
///   `AXCloseButton`).
///
/// # Inputs
/// - `action`: The [`Action`] variant to execute.
/// - `force_hardware`: When `true`, skips semantic `AXUIElement` paths for actions that
///   support hardware fallback.
/// - `resolve_node`: Closure resolving a [`NodeTarget`] into a live [`UiNode`].
///
/// # Returns
/// - `Ok(ActionOutcome)` reporting execution status, optional resolved target info, and
///   elapsed time in milliseconds.
/// - `Err(OptikosError)` on target resolution failure, invalid control state, missing
///   bounds, unsupported action variant, or underlying `AXUIElement`/`CGEvent` error.
pub fn execute_mac_action(
    action: &Action,
    force_hardware: bool,
    mut resolve_node: impl FnMut(&NodeTarget) -> OptikosResult<UiNode>,
) -> OptikosResult<ActionOutcome> {
    let start = Instant::now();

    match action {
        Action::Click { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "Click")?;
            let used_hw = dispatch_press_or_click(&node, force_hardware, MouseButton::Left, 1)?;
            Ok(build_outcome(
                &node,
                if used_hw {
                    ExecutionStatus::ExecutedHardwareFallback
                } else {
                    ExecutionStatus::ExecutedSemantic
                },
                start,
            ))
        }
        Action::DoubleClick { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "DoubleClick")?;
            let center = require_center(&node, "DoubleClick")?;
            post_mouse_click(center, MouseButton::Left, 2)?;
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedHardwareFallback,
                start,
            ))
        }
        Action::RightClick { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "RightClick")?;
            if !force_hardware {
                if let Some(ax_elem) = find_ax_element_for_node(&node) {
                    if unsafe { perform_ax_action(ax_elem.as_ptr(), "AXShowMenu") }.is_ok() {
                        return Ok(build_outcome(
                            &node,
                            ExecutionStatus::ExecutedSemantic,
                            start,
                        ));
                    }
                }
            }
            let center = require_center(&node, "RightClick")?;
            post_mouse_click(center, MouseButton::Right, 1)?;
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedHardwareFallback,
                start,
            ))
        }
        Action::Toggle {
            target,
            desired_state,
        } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "Toggle")?;
            if let Some(desired) = desired_state {
                let is_checked = node.capabilities.contains(Capabilities::CHECKED);
                let already = match desired {
                    optikos_core::node::ToggleState::On => is_checked,
                    optikos_core::node::ToggleState::Off => !is_checked,
                    optikos_core::node::ToggleState::Indeterminate => {
                        node.capabilities.contains(Capabilities::INDETERMINATE)
                    }
                };
                if already {
                    return Ok(build_outcome(
                        &node,
                        ExecutionStatus::NoOpAlreadyInTargetState,
                        start,
                    ));
                }
            }
            let used_hw = dispatch_press_or_click(&node, force_hardware, MouseButton::Left, 1)?;
            Ok(build_outcome(
                &node,
                if used_hw {
                    ExecutionStatus::ExecutedHardwareFallback
                } else {
                    ExecutionStatus::ExecutedSemantic
                },
                start,
            ))
        }
        Action::Select { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "Select")?;
            if node.capabilities.contains(Capabilities::SELECTED) {
                return Ok(build_outcome(
                    &node,
                    ExecutionStatus::NoOpAlreadyInTargetState,
                    start,
                ));
            }
            if !force_hardware {
                if let Some(ax_elem) = find_ax_element_for_node(&node) {
                    if unsafe { set_ax_bool(ax_elem.as_ptr(), "AXSelected", true) }.is_ok()
                        || unsafe { perform_ax_action(ax_elem.as_ptr(), "AXPress") }.is_ok()
                    {
                        return Ok(build_outcome(
                            &node,
                            ExecutionStatus::ExecutedSemantic,
                            start,
                        ));
                    }
                }
            }
            let center = require_center(&node, "Select")?;
            post_mouse_click(center, MouseButton::Left, 1)?;
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedHardwareFallback,
                start,
            ))
        }
        Action::Expand { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "Expand")?;
            if node.capabilities.contains(Capabilities::EXPANDED) {
                return Ok(build_outcome(
                    &node,
                    ExecutionStatus::NoOpAlreadyInTargetState,
                    start,
                ));
            }
            if let Some(ax_elem) = find_ax_element_for_node(&node) {
                if unsafe { set_ax_bool(ax_elem.as_ptr(), "AXExpanded", true) }.is_ok()
                    || unsafe { perform_ax_action(ax_elem.as_ptr(), "AXPress") }.is_ok()
                {
                    return Ok(build_outcome(
                        &node,
                        ExecutionStatus::ExecutedSemantic,
                        start,
                    ));
                }
            }
            let center = require_center(&node, "Expand")?;
            post_mouse_click(center, MouseButton::Left, 1)?;
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedHardwareFallback,
                start,
            ))
        }
        Action::Collapse { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "Collapse")?;
            if !node.capabilities.contains(Capabilities::EXPANDED) {
                return Ok(build_outcome(
                    &node,
                    ExecutionStatus::NoOpAlreadyInTargetState,
                    start,
                ));
            }
            if let Some(ax_elem) = find_ax_element_for_node(&node) {
                if unsafe { set_ax_bool(ax_elem.as_ptr(), "AXExpanded", false) }.is_ok()
                    || unsafe { perform_ax_action(ax_elem.as_ptr(), "AXPress") }.is_ok()
                {
                    return Ok(build_outcome(
                        &node,
                        ExecutionStatus::ExecutedSemantic,
                        start,
                    ));
                }
            }
            let center = require_center(&node, "Collapse")?;
            post_mouse_click(center, MouseButton::Left, 1)?;
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedHardwareFallback,
                start,
            ))
        }
        Action::ScrollIntoView { target } => {
            let node = resolve_node(target)?;
            if let Some(ax_elem) = find_ax_element_for_node(&node) {
                let _ = unsafe { perform_ax_action(ax_elem.as_ptr(), "AXScrollToVisible") };
            }
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedSemantic,
                start,
            ))
        }
        Action::SetText {
            target,
            text,
            clear_first,
            entry_mode,
        } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "SetText")?;
            if node.capabilities.contains(Capabilities::READONLY) {
                return Err(OptikosError::InvalidControlState {
                    ref_id: node.ref_id,
                    role: format!("{:?}", node.role),
                    action: "SetText".into(),
                    reason: "target control is read-only".into(),
                });
            }
            let used_hw = dispatch_set_text(&node, text, *clear_first, *entry_mode, force_hardware)?;
            Ok(build_outcome(
                &node,
                if used_hw {
                    ExecutionStatus::ExecutedHardwareFallback
                } else {
                    ExecutionStatus::ExecutedSemantic
                },
                start,
            ))
        }
        Action::AppendText {
            target,
            text,
            entry_mode,
        } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "AppendText")?;
            if node.capabilities.contains(Capabilities::READONLY) {
                return Err(OptikosError::InvalidControlState {
                    ref_id: node.ref_id,
                    role: format!("{:?}", node.role),
                    action: "AppendText".into(),
                    reason: "target control is read-only".into(),
                });
            }
            let mode = if matches!(entry_mode, TextEntryMode::Auto) {
                TextEntryMode::UnicodeKeystrokes
            } else {
                *entry_mode
            };
            let used_hw = dispatch_set_text(&node, text, false, mode, true)?;
            Ok(build_outcome(
                &node,
                if used_hw {
                    ExecutionStatus::ExecutedHardwareFallback
                } else {
                    ExecutionStatus::ExecutedSemantic
                },
                start,
            ))
        }
        Action::ClearText { target } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "ClearText")?;
            if node.capabilities.contains(Capabilities::READONLY) {
                return Err(OptikosError::InvalidControlState {
                    ref_id: node.ref_id,
                    role: format!("{:?}", node.role),
                    action: "ClearText".into(),
                    reason: "target control is read-only".into(),
                });
            }
            let used_hw = dispatch_set_text(&node, "", true, TextEntryMode::Auto, force_hardware)?;
            Ok(build_outcome(
                &node,
                if used_hw {
                    ExecutionStatus::ExecutedHardwareFallback
                } else {
                    ExecutionStatus::ExecutedSemantic
                },
                start,
            ))
        }
        Action::SetRangeValue { target, value } => {
            let node = resolve_node(target)?;
            ensure_enabled(&node, "SetRangeValue")?;
            let ax_elem = find_ax_element_for_node(&node).ok_or_else(|| {
                OptikosError::ElementNotFound {
                    target: format!("@{}", node.ref_id),
                }
            })?;
            unsafe { set_ax_f64(ax_elem.as_ptr(), "AXValue", *value)? };
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedSemantic,
                start,
            ))
        }
        Action::Scroll {
            target,
            direction,
            amount,
        } => {
            let point = if let Some(tgt) = target {
                let node = resolve_node(tgt)?;
                require_center(&node, "Scroll")?
            } else {
                Point { x: 400, y: 400 }
            };
            let delta = match amount {
                ScrollAmount::Line => 36,
                ScrollAmount::Page => 320,
                ScrollAmount::Pixels(px) => *px,
            };
            let (dy, dx) = match direction {
                ScrollDirection::Up => (delta, 0),
                ScrollDirection::Down => (-delta, 0),
                ScrollDirection::Left => (0, delta),
                ScrollDirection::Right => (0, -delta),
            };
            post_scroll_wheel(point, dy, dx)?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::KeyPress { target, key } => {
            if let Some(tgt) = target {
                let node = resolve_node(tgt)?;
                focus_node(&node, "KeyPress")?;
            }
            post_key_chord(key, ModifierMask::empty())?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::KeyCombo {
            target,
            key,
            modifiers,
        } => {
            if let Some(tgt) = target {
                let node = resolve_node(tgt)?;
                focus_node(&node, "KeyCombo")?;
            }
            post_key_chord(key, *modifiers)?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::KeyDown { key } => {
            let vk = key_to_cg_vk(key);
            post_cg_key(vk, true, 0)?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::KeyUp { key } => {
            let vk = key_to_cg_vk(key);
            post_cg_key(vk, false, 0)?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::Focus { target } => {
            let node = resolve_node(target)?;
            focus_node(&node, "Focus")?;
            Ok(build_outcome(
                &node,
                ExecutionStatus::ExecutedSemantic,
                start,
            ))
        }
        Action::MouseMove { point } => {
            post_mouse_move(*point)?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::MouseClickAt {
            point,
            button,
            click_count,
        } => {
            post_mouse_click(*point, *button, u32::from(*click_count))?;
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedHardwareFallback,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        Action::DragAndDrop {
            source,
            destination,
        } => {
            let src = resolve_node(source)?;
            let dst = resolve_node(destination)?;
            let p1 = require_center(&src, "DragAndDrop")?;
            let p2 = require_center(&dst, "DragAndDrop")?;
            post_drag_and_drop(p1, p2)?;
            Ok(build_outcome(
                &src,
                ExecutionStatus::ExecutedHardwareFallback,
                start,
            ))
        }
        Action::ActivateWindow { window_id }
        | Action::MinimizeWindow { window_id }
        | Action::MaximizeWindow { window_id }
        | Action::RestoreWindow { window_id }
        | Action::CloseWindow { window_id } => {
            if let Some(win) = enumerate_windows().into_iter().find(|w| w.window_id == *window_id) {
                if let Some(app) = CfRef::new(unsafe { AXUIElementCreateApplication(win.pid) }) {
                    unsafe {
                        AXUIElementSetMessagingTimeout(app.as_ptr(), 0.25);
                        if is_electron_or_chromium_app(&win.owner_name) {
                            activate_electron_ax(app.as_ptr());
                        }
                    }
                    if let Some(win_ref) = unsafe { ax_copy_attr(app.as_ptr(), "AXFocusedWindow") } {
                        match action {
                            Action::ActivateWindow { .. } => {
                                let _ = unsafe { perform_ax_action(win_ref.as_ptr(), "AXRaise") };
                                let _ = unsafe { set_ax_bool(win_ref.as_ptr(), "AXMain", true) };
                            }
                            Action::MinimizeWindow { .. } => {
                                let _ = unsafe { set_ax_bool(win_ref.as_ptr(), "AXMinimized", true) };
                            }
                            Action::RestoreWindow { .. } => {
                                let _ = unsafe { set_ax_bool(win_ref.as_ptr(), "AXMinimized", false) };
                            }
                            Action::MaximizeWindow { .. } => {
                                let _ = unsafe { set_ax_bool(win_ref.as_ptr(), "AXFullScreen", true) };
                            }
                            Action::CloseWindow { .. } => {
                                if let Some(close_btn) =
                                    unsafe { ax_copy_attr(win_ref.as_ptr(), "AXCloseButton") }
                                {
                                    let _ = unsafe { perform_ax_action(close_btn.as_ptr(), "AXPress") };
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            Ok(ActionOutcome {
                status: ExecutionStatus::ExecutedSemantic,
                resolved_target: None,
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }
        other => Err(OptikosError::UnsupportedOnPlatform {
            platform: "macos",
            operation: format!("{other:?}"),
            reason: "unsupported Action variant on macOS driver".into(),
        }),
    }
}

/// Constructs an [`ActionOutcome`] populated with the resolved node's `ref_id`,
/// `stable_hash`, execution `status`, and elapsed time since `start`.
///
/// # Inputs
/// - `node`: Target [`UiNode`] on which the action was executed.
/// - `status`: Resulting [`ExecutionStatus`].
/// - `start`: [`Instant`] captured at the beginning of action dispatch.
///
/// # Returns
/// - Populated [`ActionOutcome`] with `elapsed_ms` truncated to `u64`.
fn build_outcome(node: &UiNode, status: ExecutionStatus, start: Instant) -> ActionOutcome {
    ActionOutcome {
        status,
        resolved_target: Some(ResolvedTargetInfo {
            ref_id: node.ref_id,
            stable_hash: node.stable_hash,
        }),
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

/// Verifies that `node` does not carry [`Capabilities::DISABLED`].
///
/// # Inputs
/// - `node`: Target [`UiNode`] to validate.
/// - `action_name`: Human-readable action verb included in error diagnostics.
///
/// # Returns
/// - `Ok(())` if the node is enabled.
/// - `Err(OptikosError::InvalidControlState)` if the node is disabled.
fn ensure_enabled(node: &UiNode, action_name: &str) -> OptikosResult<()> {
    if node.capabilities.contains(Capabilities::DISABLED) {
        return Err(OptikosError::InvalidControlState {
            ref_id: node.ref_id,
            role: format!("{:?}", node.role),
            action: action_name.to_owned(),
            reason: format!("node @{} is disabled", node.ref_id),
        });
    }
    Ok(())
}

/// Extracts the center [`Point`] of `node`'s screen bounding box.
///
/// # Inputs
/// - `node`: Target [`UiNode`] whose bounds are required.
/// - `action_name`: Human-readable action verb included in error diagnostics.
///
/// # Returns
/// - `Ok(Point)` containing `(center_x, center_y)`.
/// - `Err(OptikosError::InvalidControlState)` if `node.bounds` is `None`.
fn require_center(node: &UiNode, action_name: &str) -> OptikosResult<Point> {
    node.bounds
        .map(|b| Point {
            x: b.center_x,
            y: b.center_y,
        })
        .ok_or_else(|| OptikosError::InvalidControlState {
            ref_id: node.ref_id,
            role: format!("{:?}", node.role),
            action: action_name.to_owned(),
            reason: format!("node @{} has no valid screen bounding box", node.ref_id),
        })
}

/// Triggers a semantic `AXPress` or `AXConfirm` action on `node`, falling back to a
/// Quartz `CGEvent` mouse click at the node's center if `force_hardware` is set or
/// semantic invocation fails.
///
/// # Inputs
/// - `node`: Target [`UiNode`].
/// - `force_hardware`: When `true`, skips `AXUIElement` actions and clicks directly.
/// - `button`: [`MouseButton`] used on hardware fallback.
/// - `clicks`: Number of clicks used on hardware fallback.
///
/// # Returns
/// - `Ok(false)` when executed semantically via `AXUIElement`.
/// - `Ok(true)` when executed via Quartz hardware fallback.
/// - `Err(OptikosError)` if hardware fallback fails or bounds are missing.
fn dispatch_press_or_click(
    node: &UiNode,
    force_hardware: bool,
    button: MouseButton,
    clicks: u32,
) -> OptikosResult<bool> {
    if !force_hardware {
        if let Some(ax_elem) = find_ax_element_for_node(node) {
            if unsafe { perform_ax_action(ax_elem.as_ptr(), "AXPress") }.is_ok()
                || unsafe { perform_ax_action(ax_elem.as_ptr(), "AXConfirm") }.is_ok()
            {
                return Ok(false);
            }
        }
    }
    let center = require_center(node, "Click")?;
    post_mouse_click(center, button, clicks)?;
    Ok(true)
}

/// Writes `text` into `node` using the requested [`TextEntryMode`], enforcing the
/// policy block against `ClipboardPaste` on [`Capabilities::PASSWORD`] fields.
///
/// When `!force_hardware` and `mode` is `Auto` or `SemanticValue`, attempts to mutate
/// `AXValue` directly. If `SemanticValue` fails, returns
/// [`OptikosError::UnsupportedOnPlatform`]. Otherwise focuses the node, optionally
/// clears existing text via `Cmd+A` (`0x00`) and `Delete` (`0x33`), and enters text via
/// `clipboard_paste_text` or `post_unicode_string`.
///
/// # Inputs
/// - `node`: Target editable [`UiNode`].
/// - `text`: UTF-8 string to enter.
/// - `clear_first`: When `true`, selects all and deletes prior content before typing.
/// - `mode`: [`TextEntryMode`] controlling semantic vs. clipboard vs. keystroke entry.
/// - `force_hardware`: When `true`, bypasses `AXValue` mutation.
///
/// # Returns
/// - `Ok(false)` if completed semantically via `AXValue`.
/// - `Ok(true)` if completed via hardware focus/keystrokes or clipboard paste.
/// - `Err(OptikosError)` on policy rejection, unsupported semantic mode, or I/O error.
fn dispatch_set_text(
    node: &UiNode,
    text: &str,
    clear_first: bool,
    mode: TextEntryMode,
    force_hardware: bool,
) -> OptikosResult<bool> {
    let is_password = node.capabilities.contains(Capabilities::PASSWORD);
    if is_password && matches!(mode, TextEntryMode::ClipboardPaste) {
        return Err(OptikosError::ActionBlockedByPolicy {
            process_name: "macos".into(),
            reason: "ClipboardPaste is strictly prohibited on PASSWORD fields".into(),
        });
    }

    if !force_hardware && matches!(mode, TextEntryMode::Auto | TextEntryMode::SemanticValue) {
        if let Some(ax_elem) = find_ax_element_for_node(node) {
            if unsafe { set_ax_string(ax_elem.as_ptr(), "AXValue", text) }.is_ok() {
                return Ok(false);
            }
        }
        if matches!(mode, TextEntryMode::SemanticValue) {
            return Err(OptikosError::UnsupportedOnPlatform {
                platform: "macos",
                operation: "SetText(SemanticValue)".into(),
                reason: "target element rejected AXValue attribute mutation".into(),
            });
        }
    }

    focus_node(node, "SetText")?;
    if clear_first {
        post_cg_key(0x00, true, 0x0010_0000)?;
        post_cg_key(0x00, false, 0x0010_0000)?;
        post_cg_key(0x33, true, 0)?;
        post_cg_key(0x33, false, 0)?;
    }

    if matches!(mode, TextEntryMode::ClipboardPaste) {
        clipboard_paste_text(text)?;
        return Ok(true);
    }

    if !text.is_empty() {
        post_unicode_string(text)?;
    }
    Ok(true)
}

/// Reads the current UTF-8 text from the macOS general pasteboard via
/// `/usr/bin/pbpaste`.
///
/// # Returns
/// - `Some(String)` if `pbpaste` exits successfully with valid UTF-8 output; `None`
///   otherwise.
fn read_pasteboard() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    if out.status.success() {
        String::from_utf8(out.stdout).ok()
    } else {
        None
    }
}

/// Replaces the macOS general pasteboard contents with `text` by piping it to
/// `/usr/bin/pbcopy`.
///
/// # Inputs
/// - `text`: UTF-8 text to write to the pasteboard.
///
/// # Returns
/// - `Ok(())` when `pbcopy` exits with success.
/// - `Err(OptikosError::Driver)` if spawning, writing stdin, waiting, or exit status
///   fails.
fn write_pasteboard(text: &str) -> OptikosResult<()> {
    let mut child = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| OptikosError::Driver(format!("failed to spawn pbcopy: {e}")))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(text.as_bytes())
            .map_err(|e| OptikosError::Driver(format!("failed to write to pbcopy: {e}")))?;
    }

    let status = child
        .wait()
        .map_err(|e| OptikosError::Driver(format!("failed waiting for pbcopy: {e}")))?;
    if !status.success() {
        return Err(OptikosError::Driver(format!(
            "pbcopy exited with status {status}"
        )));
    }
    Ok(())
}

/// Pastes `text` through the macOS pasteboard using a save, write, `Cmd+V`, sleep
/// (`60 ms`), and restore sequence.
///
/// Uses virtual key `0x09` (`V`) with `kCGEventFlagMaskCommand` (`0x0010_0000`).
///
/// # Inputs
/// - `text`: Text payload to write and paste.
///
/// # Returns
/// - `Ok(())` if writing and posting `Cmd+V` succeed.
/// - `Err(OptikosError)` if writing the pasteboard or posting the key events fails.
fn clipboard_paste_text(text: &str) -> OptikosResult<()> {
    let saved = read_pasteboard();
    write_pasteboard(text)?;

    // Post Cmd+V (virtual key 0x09 with kCGEventFlagMaskCommand = 0x0010_0000).
    let paste_res = post_cg_key(0x09, true, 0x0010_0000)
        .and_then(|()| post_cg_key(0x09, false, 0x0010_0000));

    // Give the target app time to read the pasteboard before restoring it.
    thread::sleep(Duration::from_millis(60));
    if let Some(prev) = saved {
        let _ = write_pasteboard(&prev);
    }

    paste_res
}

/// Moves keyboard focus to `node` by setting `AXFocused = true`, falling back to a
/// left mouse click at the node's center if semantic focus fails.
///
/// # Inputs
/// - `node`: Target [`UiNode`] to focus.
/// - `action_name`: Human-readable action verb included in error diagnostics.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError)` if semantic focus fails and the node lacks bounds or clicking
///   fails.
fn focus_node(node: &UiNode, action_name: &str) -> OptikosResult<()> {
    if let Some(ax_elem) = find_ax_element_for_node(node) {
        if unsafe { set_ax_bool(ax_elem.as_ptr(), "AXFocused", true) }.is_ok() {
            return Ok(());
        }
    }
    let center = require_center(node, action_name)?;
    post_mouse_click(center, MouseButton::Left, 1)?;
    Ok(())
}

/// Resolves a retained `AXUIElementRef` for `node` using the global handle cache,
/// system-wide hit-testing, or the frontmost application as a last resort.
///
/// Lookup order:
/// 1. Global [`MacHandleCache`] keyed by `node.stable_hash`.
/// 2. `AXUIElementCopyElementAtPosition` at `(bounds.center_x, bounds.center_y)`,
///    caching the result on success.
/// 3. `AXUIElementCreateApplication` for the frontmost app PID (or first enumerated
///    window PID) with a `0.25 s` messaging timeout.
///
/// # Inputs
/// - `node`: Target [`UiNode`] to resolve.
///
/// # Returns
/// - `Some(CfRef)` containing a retained `AXUIElementRef`, or `None` if all lookups
///   fail.
fn find_ax_element_for_node(node: &UiNode) -> Option<CfRef> {
    if let Ok(cache) = global_handle_cache().lock() {
        if let Some(cached) = cache.get(node.stable_hash) {
            return Some(cached);
        }
    }

    let bounds = node.bounds?;
    let sys = CfRef::new(unsafe { crate::ax_sys::AXUIElementCreateSystemWide() })?;
    let mut hit_ptr: AXUIElementRef = ptr::null();
    let err = unsafe {
        crate::ax_sys::AXUIElementCopyElementAtPosition(
            sys.as_ptr(),
            bounds.center_x as f32,
            bounds.center_y as f32,
            &mut hit_ptr,
        )
    };
    if err == kAXErrorSuccess && !hit_ptr.is_null() {
        let cf = CfRef::new(hit_ptr)?;
        unsafe { cache_mac_handle(node.stable_hash, cf.as_ptr()) };
        return Some(cf);
    }

    let pid = frontmost_app_pid().or_else(|| enumerate_windows().first().map(|w| w.pid))?;
    let app = CfRef::new(unsafe { AXUIElementCreateApplication(pid) })?;
    unsafe {
        AXUIElementSetMessagingTimeout(app.as_ptr(), 0.25);
    }
    Some(app)
}

/// Invokes `AXUIElementPerformAction` on `elem` for the given Accessibility action
/// name (for example, `"AXPress"`, `"AXConfirm"`, or `"AXShowMenu"`).
///
/// # Inputs
/// - `elem`: Raw `AXUIElementRef` target.
/// - `action_name`: macOS Accessibility action identifier.
///
/// # Returns
/// - `Ok(())` when `AXUIElementPerformAction` returns `kAXErrorSuccess`.
/// - `Err(OptikosError::Driver)` if `CFString` allocation fails or `AXError` is
///   non-zero.
///
/// # Safety
/// `elem` must be a valid, non-null CoreFoundation `AXUIElementRef`.
unsafe fn perform_ax_action(elem: AXUIElementRef, action_name: &str) -> OptikosResult<()> {
    let act = cf_string(action_name)
        .ok_or_else(|| OptikosError::Driver("failed to allocate CFString".into()))?;
    let err = unsafe { AXUIElementPerformAction(elem, act.as_ptr()) };
    if err == kAXErrorSuccess {
        Ok(())
    } else {
        Err(OptikosError::Driver(format!(
            "AXUIElementPerformAction({action_name}) failed with AXError {err}"
        )))
    }
}

/// Sets a boolean CoreFoundation attribute (`kCFBooleanTrue` / `kCFBooleanFalse`) on
/// `elem` via `AXUIElementSetAttributeValue`.
///
/// # Inputs
/// - `elem`: Target `AXUIElementRef`.
/// - `attr_name`: Accessibility attribute name (for example, `"AXFocused"` or
///   `"AXExpanded"`).
/// - `value`: Boolean value to write.
///
/// # Returns
/// - `Ok(())` when `AXUIElementSetAttributeValue` returns `kAXErrorSuccess`.
/// - `Err(OptikosError::Driver)` if `CFString` allocation fails or `AXError` is
///   non-zero.
///
/// # Safety
/// `elem` must be a valid, non-null CoreFoundation `AXUIElementRef`.
unsafe fn set_ax_bool(elem: AXUIElementRef, attr_name: &str, value: bool) -> OptikosResult<()> {
    let attr = cf_string(attr_name)
        .ok_or_else(|| OptikosError::Driver("failed to allocate CFString".into()))?;
    let cf_val = if value {
        unsafe { kCFBooleanTrue }
    } else {
        unsafe { kCFBooleanFalse }
    };
    let err = unsafe { AXUIElementSetAttributeValue(elem, attr.as_ptr(), cf_val) };
    if err == kAXErrorSuccess {
        Ok(())
    } else {
        Err(OptikosError::Driver(format!(
            "AXUIElementSetAttributeValue({attr_name}) failed with AXError {err}"
        )))
    }
}

/// Sets a `CFString` attribute value on `elem` via `AXUIElementSetAttributeValue`.
///
/// # Inputs
/// - `elem`: Target `AXUIElementRef`.
/// - `attr_name`: Accessibility attribute name (for example, `"AXValue"`).
/// - `value`: UTF-8 string value to encode as a `CFString`.
///
/// # Returns
/// - `Ok(())` when `AXUIElementSetAttributeValue` returns `kAXErrorSuccess`.
/// - `Err(OptikosError::Driver)` if `CFString` allocation fails or `AXError` is
///   non-zero.
///
/// # Safety
/// `elem` must be a valid, non-null CoreFoundation `AXUIElementRef`.
unsafe fn set_ax_string(elem: AXUIElementRef, attr_name: &str, value: &str) -> OptikosResult<()> {
    let attr = cf_string(attr_name)
        .ok_or_else(|| OptikosError::Driver("failed to allocate CFString".into()))?;
    let cf_val = cf_string(value)
        .ok_or_else(|| OptikosError::Driver("failed to allocate CFString value".into()))?;
    let err = unsafe { AXUIElementSetAttributeValue(elem, attr.as_ptr(), cf_val.as_ptr()) };
    if err == kAXErrorSuccess {
        Ok(())
    } else {
        Err(OptikosError::Driver(format!(
            "AXUIElementSetAttributeValue({attr_name}) failed with AXError {err}"
        )))
    }
}

/// Wraps `value` in a `CFNumber` (`kCFNumberFloat64Type`) and writes it to `attr_name`
/// on `elem` via `AXUIElementSetAttributeValue`.
///
/// # Inputs
/// - `elem`: Target `AXUIElementRef`.
/// - `attr_name`: Accessibility attribute name (for example, `"AXValue"`).
/// - `value`: `f64` numeric value to write.
///
/// # Returns
/// - `Ok(())` when `AXUIElementSetAttributeValue` returns `kAXErrorSuccess`.
/// - `Err(OptikosError::Driver)` if `CFString`/`CFNumber` allocation fails or `AXError`
///   is non-zero.
///
/// # Safety
/// `elem` must be a valid, non-null CoreFoundation `AXUIElementRef`.
unsafe fn set_ax_f64(elem: AXUIElementRef, attr_name: &str, value: f64) -> OptikosResult<()> {
    let attr = cf_string(attr_name)
        .ok_or_else(|| OptikosError::Driver("failed to allocate CFString".into()))?;
    let num_ref = CfRef::new(unsafe {
        CFNumberCreate(
            ptr::null(),
            kCFNumberFloat64Type,
            (&value as *const f64).cast::<c_void>(),
        )
    })
        .ok_or_else(|| OptikosError::Driver("failed to allocate CFNumber".into()))?;
    let err = unsafe { AXUIElementSetAttributeValue(elem, attr.as_ptr(), num_ref.as_ptr()) };
    if err == kAXErrorSuccess {
        Ok(())
    } else {
        Err(OptikosError::Driver(format!(
            "AXUIElementSetAttributeValue({attr_name}) failed with AXError {err}"
        )))
    }
}

/// Posts a Quartz `kCGEventMouseMoved` event moving the hardware cursor to `pt`.
///
/// # Inputs
/// - `pt`: Destination screen coordinate [`Point`].
///
/// # Returns
/// - `Ok(())` after posting the event to `kCGHIDEventTap`.
/// - `Err(OptikosError::Driver)` if `CGEventCreateMouseEvent` returns null.
fn post_mouse_move(pt: Point) -> OptikosResult<()> {
    let cg_pt = CGPoint {
        x: f64::from(pt.x),
        y: f64::from(pt.y),
    };
    let ev = CfRef::new(unsafe {
        CGEventCreateMouseEvent(ptr::null(), kCGEventMouseMoved, cg_pt, kCGMouseButtonLeft)
    })
        .ok_or_else(|| OptikosError::Driver("CGEventCreateMouseEvent failed".into()))?;
    unsafe {
        CGEventPost(kCGHIDEventTap, ev.as_ptr().cast_mut());
    }
    Ok(())
}

/// Moves the cursor to `pt` and posts `clicks.max(1)` Quartz mouse-down/up event pairs
/// with a `12 ms` pause between clicks.
///
/// Maps `MouseButton::Right` to the right button event pair and all other buttons to
/// the left button event pair.
///
/// # Inputs
/// - `pt`: Target screen coordinate [`Point`].
/// - `button`: [`MouseButton`] to synthesize.
/// - `clicks`: Number of consecutive clicks (floored at `1`).
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if any `CGEventCreateMouseEvent` call fails.
fn post_mouse_click(pt: Point, button: MouseButton, clicks: u32) -> OptikosResult<()> {
    let cg_pt = CGPoint {
        x: f64::from(pt.x),
        y: f64::from(pt.y),
    };
    let (down_type, up_type, cg_btn) = match button {
        MouseButton::Right => (
            kCGEventRightMouseDown,
            kCGEventRightMouseUp,
            kCGMouseButtonRight,
        ),
        _ => (
            kCGEventLeftMouseDown,
            kCGEventLeftMouseUp,
            kCGMouseButtonLeft,
        ),
    };

    post_mouse_move(pt)?;
    for _ in 0..clicks.max(1) {
        let down = CfRef::new(unsafe {
            CGEventCreateMouseEvent(ptr::null(), down_type, cg_pt, cg_btn)
        })
            .ok_or_else(|| OptikosError::Driver("CGEventCreateMouseEvent(down) failed".into()))?;
        let up = CfRef::new(unsafe {
            CGEventCreateMouseEvent(ptr::null(), up_type, cg_pt, cg_btn)
        })
            .ok_or_else(|| OptikosError::Driver("CGEventCreateMouseEvent(up) failed".into()))?;
        unsafe {
            CGEventPost(kCGHIDEventTap, down.as_ptr().cast_mut());
            CGEventPost(kCGHIDEventTap, up.as_ptr().cast_mut());
        }
        thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}

/// Synthesizes a Quartz left-button drag from `from` to `to`.
///
/// Moves the cursor to `from`, posts `kCGEventLeftMouseDown`, sleeps `20 ms`, and posts
/// `kCGEventLeftMouseUp` at `to`.
///
/// # Inputs
/// - `from`: Starting screen coordinate [`Point`].
/// - `to`: Ending screen coordinate [`Point`].
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if moving or creating either mouse event fails.
fn post_drag_and_drop(from: Point, to: Point) -> OptikosResult<()> {
    let p1 = CGPoint {
        x: f64::from(from.x),
        y: f64::from(from.y),
    };
    let p2 = CGPoint {
        x: f64::from(to.x),
        y: f64::from(to.y),
    };
    post_mouse_move(from)?;
    let down = CfRef::new(unsafe {
        CGEventCreateMouseEvent(ptr::null(), kCGEventLeftMouseDown, p1, kCGMouseButtonLeft)
    })
        .ok_or_else(|| OptikosError::Driver("CGEventCreateMouseEvent(drag down) failed".into()))?;
    unsafe {
        CGEventPost(kCGHIDEventTap, down.as_ptr().cast_mut());
    }
    thread::sleep(Duration::from_millis(20));

    let up = CfRef::new(unsafe {
        CGEventCreateMouseEvent(ptr::null(), kCGEventLeftMouseUp, p2, kCGMouseButtonLeft)
    })
        .ok_or_else(|| OptikosError::Driver("CGEventCreateMouseEvent(drag up) failed".into()))?;
    unsafe {
        CGEventPost(kCGHIDEventTap, up.as_ptr().cast_mut());
    }
    Ok(())
}

/// Moves the cursor to `pt` and posts a 2-axis pixel-unit Quartz scroll wheel event
/// (`kCGScrollEventUnitPixel`).
///
/// # Inputs
/// - `pt`: Target screen coordinate [`Point`].
/// - `wheel_y`: Vertical scroll delta in pixels.
/// - `wheel_x`: Horizontal scroll delta in pixels.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if moving or creating the scroll event fails.
fn post_scroll_wheel(pt: Point, wheel_y: i32, wheel_x: i32) -> OptikosResult<()> {
    post_mouse_move(pt)?;
    let ev = CfRef::new(unsafe {
        CGEventCreateScrollWheelEvent(ptr::null(), kCGScrollEventUnitPixel, 2, wheel_y, wheel_x)
    })
        .ok_or_else(|| OptikosError::Driver("CGEventCreateScrollWheelEvent failed".into()))?;
    unsafe {
        CGEventPost(kCGHIDEventTap, ev.as_ptr().cast_mut());
    }
    Ok(())
}

/// Encodes `text` as UTF-16 and posts Quartz keyboard down/up event pairs in chunks of
/// up to `20` `UniChar` code units via `CGEventKeyboardSetUnicodeString`.
///
/// # Inputs
/// - `text`: UTF-8 text to inject as Unicode keystrokes.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if `CGEventCreateKeyboardEvent` returns null.
fn post_unicode_string(text: &str) -> OptikosResult<()> {
    let utf16: Vec<UniChar> = text.encode_utf16().collect();
    for chunk in utf16.chunks(20) {
        let down = CfRef::new(unsafe { CGEventCreateKeyboardEvent(ptr::null(), 0, true) })
            .ok_or_else(|| OptikosError::Driver("CGEventCreateKeyboardEvent failed".into()))?;
        let up = CfRef::new(unsafe { CGEventCreateKeyboardEvent(ptr::null(), 0, false) })
            .ok_or_else(|| OptikosError::Driver("CGEventCreateKeyboardEvent failed".into()))?;
        unsafe {
            CGEventKeyboardSetUnicodeString(down.as_ptr().cast_mut(), chunk.len(), chunk.as_ptr());
            CGEventKeyboardSetUnicodeString(up.as_ptr().cast_mut(), chunk.len(), chunk.as_ptr());
            CGEventPost(kCGHIDEventTap, down.as_ptr().cast_mut());
            CGEventPost(kCGHIDEventTap, up.as_ptr().cast_mut());
        }
    }
    Ok(())
}

/// Creates and posts a single Quartz keyboard event (`down` or `up`) for virtual key
/// code `vk`, optionally applying modifier `flags`.
///
/// # Inputs
/// - `vk`: macOS virtual key code (`CGKeyCode`).
/// - `down`: `true` for key-down; `false` for key-up.
/// - `flags`: Raw `CGEventFlags` bitmask (skipped when `0`).
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if `CGEventCreateKeyboardEvent` returns null.
fn post_cg_key(vk: CGKeyCode, down: bool, flags: u64) -> OptikosResult<()> {
    let ev = CfRef::new(unsafe { CGEventCreateKeyboardEvent(ptr::null(), vk, down) })
        .ok_or_else(|| OptikosError::Driver("CGEventCreateKeyboardEvent failed".into()))?;
    unsafe {
        if flags != 0 {
            CGEventSetFlags(ev.as_ptr().cast_mut(), flags);
        }
        CGEventPost(kCGHIDEventTap, ev.as_ptr().cast_mut());
    }
    Ok(())
}

/// Maps a platform-neutral [`KeyCode`] to its macOS ANSI virtual key code
/// (`CGKeyCode`).
///
/// Covers navigation keys, `F1..=F12`, and US-layout ASCII characters (`Char`), falling
/// back to `0x00` for unmapped variants.
///
/// # Inputs
/// - `key`: [`KeyCode`] to convert.
///
/// # Returns
/// - Corresponding macOS virtual key code (`CGKeyCode`).
fn key_to_cg_vk(key: &KeyCode) -> CGKeyCode {
    match key {
        KeyCode::Enter => 0x24,
        KeyCode::Tab => 0x30,
        KeyCode::Space => 0x31,
        KeyCode::Backspace => 0x33,
        KeyCode::Escape => 0x35,
        KeyCode::Delete => 0x75,
        KeyCode::Home => 0x73,
        KeyCode::End => 0x77,
        KeyCode::PageUp => 0x74,
        KeyCode::PageDown => 0x79,
        KeyCode::ArrowLeft => 0x7B,
        KeyCode::ArrowRight => 0x7C,
        KeyCode::ArrowDown => 0x7D,
        KeyCode::ArrowUp => 0x7E,
        KeyCode::F(1) => 0x7A,
        KeyCode::F(2) => 0x78,
        KeyCode::F(3) => 0x63,
        KeyCode::F(4) => 0x76,
        KeyCode::F(5) => 0x60,
        KeyCode::F(6) => 0x61,
        KeyCode::F(7) => 0x62,
        KeyCode::F(8) => 0x64,
        KeyCode::F(9) => 0x65,
        KeyCode::F(10) => 0x6D,
        KeyCode::F(11) => 0x67,
        KeyCode::F(12) => 0x6F,
        KeyCode::Char(c) => match c.to_ascii_lowercase() {
            'a' => 0x00,
            's' => 0x01,
            'd' => 0x02,
            'f' => 0x03,
            'h' => 0x04,
            'g' => 0x05,
            'z' => 0x06,
            'x' => 0x07,
            'c' => 0x08,
            'v' => 0x09,
            'b' => 0x0B,
            'q' => 0x0C,
            'w' => 0x0D,
            'e' => 0x0E,
            'r' => 0x0F,
            'y' => 0x10,
            't' => 0x11,
            '1' | '!' => 0x12,
            '2' | '@' => 0x13,
            '3' | '#' => 0x14,
            '4' | '$' => 0x15,
            '6' | '^' => 0x16,
            '5' | '%' => 0x17,
            '=' | '+' => 0x18,
            '9' | '(' => 0x19,
            '7' | '&' => 0x1A,
            '-' | '_' => 0x1B,
            '8' | '*' => 0x1C,
            '0' | ')' => 0x1D,
            ']' | '}' => 0x1E,
            'o' => 0x1F,
            'u' => 0x20,
            '[' | '{' => 0x21,
            'i' => 0x22,
            'p' => 0x23,
            'l' => 0x25,
            'j' => 0x26,
            '\'' | '"' => 0x27,
            'k' => 0x28,
            ';' | ':' => 0x29,
            '\\' | '|' => 0x2A,
            ',' | '<' => 0x2B,
            '/' | '?' => 0x2C,
            'n' => 0x2D,
            'm' => 0x2E,
            '.' | '>' => 0x2F,
            '`' | '~' => 0x32,
            _ => 0x00,
        },
        _ => 0x00,
    }
}

/// Synthesizes a key press and release with optional `modifiers`.
///
/// Builds the `CGEventFlags` bitmask (`SHIFT = 0x0002_0000`, `CTRL = 0x0004_0000`,
/// `ALT = 0x0008_0000`, `META = 0x0010_0000`). For unmodified `KeyCode::Char` keys,
/// delegates to [`post_unicode_string`] for layout-independent Unicode injection;
/// otherwise maps the key via [`key_to_cg_vk`] and posts down/up events.
///
/// # Inputs
/// - `key`: Primary [`KeyCode`] to press and release.
/// - `modifiers`: [`ModifierMask`] held during the keystroke.
///
/// # Returns
/// - `Ok(())` on success.
/// - `Err(OptikosError::Driver)` if event creation fails.
fn post_key_chord(key: &KeyCode, modifiers: ModifierMask) -> OptikosResult<()> {
    let mut flags: u64 = 0;
    if modifiers.contains(ModifierMask::SHIFT) {
        flags |= 0x0002_0000;
    }
    if modifiers.contains(ModifierMask::CTRL) {
        flags |= 0x0004_0000;
    }
    if modifiers.contains(ModifierMask::ALT) {
        flags |= 0x0008_0000;
    }
    if modifiers.contains(ModifierMask::META) {
        flags |= 0x0010_0000;
    }

    if let KeyCode::Char(c) = key {
        if flags == 0 {
            let mut buf = [0u8; 4];
            return post_unicode_string(c.encode_utf8(&mut buf));
        }
    }

    let vk = key_to_cg_vk(key);
    post_cg_key(vk, true, flags)?;
    post_cg_key(vk, false, flags)?;
    Ok(())
}