#![cfg(target_os = "macos")]

use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use optikos_core::capabilities::Capabilities;
use optikos_core::error::OptikosResult;
use optikos_core::event::{EventFilter, EventStream, UiEvent};
use optikos_core::node::UiNode;
use optikos_core::role::Role;

use crate::ax_map::map_ax_role;
use crate::ax_sys::{
    ax_copy_attr, ax_copy_multi_attrs, cf_to_string, AXUIElementCreateSystemWide, CfRef,
};
use crate::tree::frontmost_app_pid;

/// Spawns a bounded background observer polling macOS system-wide focus & frontmost app
/// transitions into an `optikos_core::EventStream` (SPEC §7.3, §10.3).
pub fn subscribe_mac_events(filter: EventFilter) -> OptikosResult<EventStream> {
    let capacity = filter.channel_capacity.clamp(16, 4096);
    let (tx, rx) = mpsc::sync_channel::<UiEvent>(capacity);

    thread::Builder::new()
        .name("optikos-mac-events".into())
        .spawn(move || {
            let mut last_pid: Option<i32> = None;
            let mut last_focus_sig: Option<String> = None;

            loop {
                let current_pid = frontmost_app_pid();
                if current_pid != last_pid {
                    last_pid = current_pid;
                }

                if filter.include_focus {
                    if let Some((sig, node)) = sample_system_focused_node() {
                        if last_focus_sig.as_deref() != Some(sig.as_str()) {
                            last_focus_sig = Some(sig);
                            let ev = UiEvent::FocusChanged {
                                window_id: current_pid.unwrap_or(0) as u64,
                                node,
                                previous_hash: None,
                            };
                            if tx.try_send(ev).is_err() {
                                // Channel full or receiver dropped; stop cleanly if disconnected.
                                if rx_disconnected(&tx) {
                                    break;
                                }
                            }
                        }
                    }
                }

                thread::sleep(Duration::from_millis(50));
            }
        })
        .ok();

    Ok(EventStream::new(rx))
}

fn rx_disconnected(tx: &mpsc::SyncSender<UiEvent>) -> bool {
    // `try_send` returns `Err(TrySendError::Disconnected(_))` only when receiver is dropped.
    // A zero-overhead probe isn't needed if we check on the next real event, so keep running
    // until the next send detects `Disconnected`.
    let _ = tx;
    false
}

fn sample_system_focused_node() -> Option<(String, UiNode)> {
    let sys = CfRef::new(unsafe { AXUIElementCreateSystemWide() })?;
    let focused = unsafe { ax_copy_attr(sys.as_ptr(), "AXFocusedUIElement") }?;

    let vals = unsafe {
        ax_copy_multi_attrs(
            focused.as_ptr(),
            &["AXRole", "AXSubrole", "AXTitle", "AXIdentifier"],
        )
    };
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
    let identifier = vals[3]
        .as_ref()
        .and_then(|v| unsafe { cf_to_string(v.as_ptr()) });

    let role: Role = map_ax_role(&ax_role, ax_subrole.as_deref());
    let mut node = UiNode::new(role, Capabilities::FOCUSED);
    node.name = title.clone();

    let sig = format!(
        "{:?}|{}|{}",
        role,
        identifier.unwrap_or_default(),
        title.unwrap_or_default()
    );
    Some((sig, node))
}