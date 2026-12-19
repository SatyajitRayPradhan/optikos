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

/// Thread-safe cache of retained `AXUIElementRef` handles keyed by `UiNode::stable_hash`
/// so repeated semantic actions reuse live references instead of re-hit-testing.
#[derive(Default)]
pub struct MacHandleCache {
    handles: HashMap<u64, CfRef>,
}

// `AXUIElementRef` is CoreFoundation-retained and macOS AX calls are thread-safe IPC.
unsafe impl Send for MacHandleCache {}

impl MacHandleCache {
    #[must_use]
    pub fn get(&self, stable_hash: u64) -> Option<CfRef> {
        let existing = self.handles.get(&stable_hash)?;
        let retained = unsafe { CFRetain(existing.as_ptr()) };
        CfRef::new(retained)
    }

    /// Inserts a retained `AXUIElementRef` handle keyed by `stable_hash`.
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

    pub fn remove(&mut self, stable_hash: u64) {
        self.handles.remove(&stable_hash);
    }

    pub fn clear(&mut self) {
        self.handles.clear();
    }
}

fn global_handle_cache() -> &'static Mutex<MacHandleCache> {
    static CACHE: OnceLock<Mutex<MacHandleCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(MacHandleCache::default()))
}

/// Inserts a retained `AXUIElementRef` into the global `MacHandleCache`.
///
/// # Safety
/// `elem` must be either null or a valid CoreFoundation `AXUIElementRef`.
pub unsafe fn cache_mac_handle(stable_hash: u64, elem: AXUIElementRef) {
    if let Ok(mut cache) = global_handle_cache().lock() {
        unsafe { cache.insert(stable_hash, elem) };
    }
}

/// Clears all cached `AXUIElementRef` handles (called alongside snapshot cache invalidation).
pub fn clear_mac_handle_cache() {
    if let Ok(mut cache) = global_handle_cache().lock() {
        cache.clear();
    }
}

/// Dispatches an `Action` against the macOS Accessibility (`AXUIElement`) or Quartz (`CGEvent`) layer.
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

fn read_pasteboard() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    if out.status.success() {
        String::from_utf8(out.stdout).ok()
    } else {
        None
    }
}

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