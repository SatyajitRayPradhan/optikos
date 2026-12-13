#![cfg(target_os = "macos")]

use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use optikos_core::capabilities::Capabilities;
use optikos_core::error::OptikosResult;
use optikos_core::event::{
    EventFilter, EventNodeSummary, EventStream, UiEvent, DEFAULT_EVENT_CHANNEL_CAPACITY,
};
use optikos_core::role::Role;

use crate::ax_map::map_ax_role;
use crate::ax_sys::{
    ax_copy_attr, ax_copy_multi_attrs, cf_to_string, AXUIElementCreateSystemWide, CfRef,
};
use crate::tree::frontmost_app_pid;

/// Spawns a bounded background observer polling macOS system-wide focus & frontmost app
/// transitions into an `optikos_core::EventStream` (SPEC §7.3, §10.3).
pub fn subscribe_mac_events(filter: EventFilter) -> OptikosResult<EventStream> {
    let include_focus = filter.include_focus;
    let (publisher, stream) = EventStream::bounded(DEFAULT_EVENT_CHANNEL_CAPACITY, filter);

    thread::Builder::new()
        .name("optikos-mac-events".into())
        .spawn(move || {
            let mut last_focus_sig: Option<String> = None;

            loop {
                if include_focus {
                    let current_pid = frontmost_app_pid();
                    if let Some((sig, summary)) = sample_system_focused_node() {
                        if last_focus_sig.as_deref() != Some(sig.as_str()) {
                            last_focus_sig = Some(sig);
                            let timestamp_ms = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0);
                            let ev = UiEvent::FocusChanged {
                                timestamp_ms,
                                window_id: current_pid.unwrap_or(0) as u64,
                                node: summary,
                                previous_hash: None,
                            };
                            let _ = publisher.publish(ev);
                        }
                    }
                }

                thread::sleep(Duration::from_millis(50));
            }
        })
        .ok();

    Ok(stream)
}

fn sample_system_focused_node() -> Option<(String, EventNodeSummary)> {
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
    let summary = EventNodeSummary {
        stable_hash: 0,
        role,
        capabilities: Capabilities::FOCUSED,
        name: title.clone(),
        value: None,
    };

    let sig = format!(
        "{:?}|{}|{}",
        role,
        identifier.unwrap_or_default(),
        title.unwrap_or_default()
    );
    Some((sig, summary))
}