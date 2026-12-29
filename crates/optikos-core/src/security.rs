//! Security guardrails, credential zeroization, process sandboxing, and runtime
//! execution policy primitives for `optikos-core`.
//!
//! Defines [`ZeroizingSecret`] for volatile memory scrubbing, [`AccessControlPolicy`]
//! for process-level perception/actuation gating, [`ConfirmationHook`] for destructive
//! action approval, and [`ExecutionGuardPolicy`] for rate-limiting, loop detection,
//! corner kill-switch monitoring, and audit logging.

use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use regex::RegexSet;
use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::error::{OptikosError, OptikosResult};
use crate::node::{ContentProvenance, NodeValue, PlatformMeta, UiNode, REDACTED_VALUE};
use crate::role::Role;

/// Hard per-field UTF-8 byte ceiling for accessible `name` strings, preventing
/// multi-megabyte DOM attribute memory bombs from untrusted accessibility trees.
pub const MAX_NAME_BYTES: usize = 1_024;
/// Hard per-field UTF-8 byte ceiling for accessible `value` strings, preventing
/// oversized attribute payloads from exhausting host memory.
pub const MAX_VALUE_BYTES: usize = 8_192;

/// Default pixel tolerance around the top-left `(0, 0)` screen corner for the emergency
/// cursor kill-switch.
pub const DEFAULT_CORNER_ABORT_THRESHOLD_PX: i32 = 2;

/// Default polling interval in milliseconds for `CornerAbortMonitor` background watcher
/// threads.
pub const DEFAULT_CORNER_POLL_INTERVAL_MS: u64 = 25;

/// Heap-allocated string buffer holding sensitive credential text destined for a
/// `PASSWORD` field; overwrites its entire backing allocation with zeros via volatile
/// writes immediately on drop.
///
/// Implements a redacted [`std::fmt::Debug`] representation so secrets are never
/// accidentally printed in logs or panic payloads.
#[derive(Clone, PartialEq, Eq)]
pub struct ZeroizingSecret {
    /// Raw UTF-8 byte buffer zeroized on drop across its full `capacity()`.
    buf: Vec<u8>,
}

impl ZeroizingSecret {
    /// Wraps sensitive credential text in a [`ZeroizingSecret`] buffer.
    ///
    /// Consumes `secret` into its underlying UTF-8 byte vector without copying when given a
    /// `String`.
    ///
    /// # Inputs
    /// - `secret`: Sensitive string value convertible into `String`.
    ///
    /// # Returns
    /// - A [`ZeroizingSecret`] that will overwrite its backing allocation with zeros when
    ///   dropped.
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Self {
            buf: secret.into().into_bytes(),
        }
    }

    /// Borrows the secret bytes as a UTF-8 string slice.
    ///
    /// Falls back to `""` only if UTF-8 validation were ever to fail (in practice `buf` is
    /// always constructed from valid UTF-8 `String` bytes).
    ///
    /// # Inputs
    /// - `&self`: The [`ZeroizingSecret`] instance.
    ///
    /// # Returns
    /// - A `&str` view over the underlying credential bytes.
    #[must_use]
    pub fn as_str(&self) -> &str {
        // Safe because `buf` is always constructed from valid UTF-8 `String` bytes.
        std::str::from_utf8(&self.buf).unwrap_or("")
    }

    /// Returns the byte length of the stored secret.
    ///
    /// # Inputs
    /// - `&self`: The [`ZeroizingSecret`] instance.
    ///
    /// # Returns
    /// - Length in UTF-8 bytes (`usize`).
    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// Returns `true` if the stored secret contains zero bytes.
    ///
    /// # Inputs
    /// - `&self`: The [`ZeroizingSecret`] instance.
    ///
    /// # Returns
    /// - `true` when `self.len() == 0`; `false` otherwise.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

/// Overwrites the entire allocated capacity of `self.buf` with `0u8` using
/// `ptr::write_volatile` followed by a `SeqCst` compiler fence.
///
/// Volatile writes and the compiler fence prevent dead-store elimination so credential
/// bytes do not linger in freed heap memory.
impl Drop for ZeroizingSecret {
    fn drop(&mut self) {
        let len = self.buf.capacity();
        let ptr = self.buf.as_mut_ptr();
        for offset in 0..len {
            // Volatile byte zeroization prevents dead-store elimination by the compiler.
            unsafe {
                ptr::write_volatile(ptr.add(offset), 0u8);
            }
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
}

/// Formats a [`ZeroizingSecret`] as `"ZeroizingSecret([REDACTED])"` to prevent secret
/// exposure in debug logs or error reports.
///
/// # Inputs
/// - `&self`: The [`ZeroizingSecret`] instance.
/// - `f`: Destination [`std::fmt::Formatter`].
///
/// # Returns
/// - `std::fmt::Result` propagated from writing to `f`.
impl std::fmt::Debug for ZeroizingSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZeroizingSecret([REDACTED])")
    }
}

/// Process-level sandbox mode governing which desktop applications `optikos` may
/// inspect or automate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AccessPolicyMode {
    /// Permits all applications except those matching `denied_processes` (default).
    #[default]
    Denylist,
    /// Blocks all applications except those explicitly listed in `allowed_processes`.
    Allowlist,
}

/// Process and window access-control rules enforced prior to tree traversal and
/// actuation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessControlPolicy {
    /// Active sandbox mode (`Denylist` or `Allowlist`).
    pub mode: AccessPolicyMode,
    /// Normalized lowercase executable or process names blocked in `Denylist` mode.
    pub denied_processes: Vec<String>,
    /// Normalized lowercase executable or process names permitted in `Allowlist` mode.
    pub allowed_processes: Vec<String>,
    /// Processes permitted for read-only perception (`capture_snapshot`) but blocked from
    /// actuation.
    pub readonly_processes: Vec<String>,
    /// Optional allowlist of field names exempt from keyword-heuristic redaction.
    pub redaction_allowlist: Vec<String>,
    /// When `true`, scans editable text values against compiled secret regex signatures.
    #[serde(default)]
    pub redact_secret_patterns: bool,
}

/// Returns a conservative default [`AccessControlPolicy`] in [`AccessPolicyMode::Denylist`]
/// mode blocking common OS lock screens, credential prompts, and password managers.
///
/// Blocks `lockapp.exe`, `loginwindow`, `gnome-screensaver`, `credentialuibroker.exe`,
/// `securityagent`, `polkit`, `1password.exe`, `bitwarden.exe`, and `keepassxc.exe`.
///
/// # Returns
/// - The default [`AccessControlPolicy`] with `redact_secret_patterns: false`.
impl Default for AccessControlPolicy {
    fn default() -> Self {
        Self {
            mode: AccessPolicyMode::Denylist,
            denied_processes: vec![
                "lockapp.exe".into(),
                "loginwindow".into(),
                "gnome-screensaver".into(),
                "credentialuibroker.exe".into(),
                "securityagent".into(),
                "polkit".into(),
                "1password.exe".into(),
                "bitwarden.exe".into(),
                "keepassxc.exe".into(),
            ],
            allowed_processes: Vec::new(),
            readonly_processes: Vec::new(),
            redaction_allowlist: Vec::new(),
            redact_secret_patterns: false,
        }
    }
}

impl AccessControlPolicy {
    /// Checks whether read-only perception (`capture_snapshot`) is permitted on
    /// `process_name`.
    ///
    /// Trims and ASCII-lowercases `process_name`, then checks `denied_processes` in
    /// [`AccessPolicyMode::Denylist`] mode or `allowed_processes` in
    /// [`AccessPolicyMode::Allowlist`] mode.
    ///
    /// # Inputs
    /// - `&self`: The active [`AccessControlPolicy`].
    /// - `process_name`: Executable or process name to evaluate.
    ///
    /// # Returns
    /// - `true` if perception is permitted; `false` otherwise.
    #[must_use]
    pub fn can_perceive(&self, process_name: &str) -> bool {
        let norm = process_name.trim().to_ascii_lowercase();
        match self.mode {
            AccessPolicyMode::Denylist => !self.denied_processes.iter().any(|p| p == &norm),
            AccessPolicyMode::Allowlist => self.allowed_processes.iter().any(|p| p == &norm),
        }
    }

    /// Validates whether actuation (`execute_action`) is permitted on `process_name`.
    ///
    /// First verifies [`AccessControlPolicy::can_perceive`], then rejects processes listed in
    /// `readonly_processes` (matched trimmed and ASCII-lowercased).
    ///
    /// # Inputs
    /// - `&self`: The active [`AccessControlPolicy`].
    /// - `process_name`: Executable or process name targeted by an action.
    ///
    /// # Returns
    /// - `Ok(())` when actuation is allowed.
    /// - `Err(OptikosError::ActionBlockedByPolicy)` when the process is excluded by the
    ///   sandbox policy or tagged read-only.
    pub fn check_actuation(&self, process_name: &str) -> OptikosResult<()> {
        if !self.can_perceive(process_name) {
            return Err(OptikosError::ActionBlockedByPolicy {
                process_name: process_name.to_owned(),
                reason: "process excluded by access control policy".into(),
            });
        }
        let norm = process_name.trim().to_ascii_lowercase();
        if self.readonly_processes.iter().any(|p| p == &norm) {
            return Err(OptikosError::ActionBlockedByPolicy {
                process_name: process_name.to_owned(),
                reason: "process is tagged ReadOnly in access control policy".into(),
            });
        }
        Ok(())
    }
}

/// Decision returned by a host-registered [`ConfirmationHook`] when evaluating a
/// high-risk or destructive action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationDecision {
    /// Host explicitly approved executing the action.
    Allow,
    /// Host explicitly rejected executing the action.
    Deny,
    /// Confirmation prompt expired without a user decision.
    Timeout,
}

/// Host callback invoked prior to dispatching high-risk or destructive actions.
///
/// Implementors must be `Send + Sync` so the guard can be shared across driver threads.
pub trait ConfirmationHook: Send + Sync {
    /// Evaluates whether a potentially destructive action should proceed.
    ///
    /// # Inputs
    /// - `&self`: The host confirmation handler.
    /// - `process_name`: Owning process name of the target window.
    /// - `role`: Semantic [`Role`] of the target control.
    /// - `label`: Accessible label or shortcut description of the target control.
    /// - `action_summary`: Human-readable description of the pending action.
    ///
    /// # Returns
    /// - A [`ConfirmationDecision`] indicating whether to allow, deny, or time out.
    fn confirm_destructive_action(
        &self,
        process_name: &str,
        role: Role,
        label: &str,
        action_summary: &str,
    ) -> ConfirmationDecision;
}

/// Returns [`DEFAULT_CORNER_ABORT_THRESHOLD_PX`] for `serde` deserialization defaults.
///
/// # Returns
/// - Default corner kill-switch pixel tolerance (`2`).
const fn default_corner_abort_threshold_px() -> i32 {
    DEFAULT_CORNER_ABORT_THRESHOLD_PX
}

/// Runtime rate-limiting, loop-detection, destructive-gating, corner-abort, and audit
/// trail settings enforced before dispatching actions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionGuardPolicy {
    /// Maximum actions permitted per second (default: `20`).
    pub max_actions_per_second: u32,
    /// Token bucket burst capacity (default: `5`).
    pub burst_capacity: u32,
    /// Maximum identical `(action_tag, stable_hash)` dispatches within `loop_window_ms`
    /// (default: `5`).
    pub max_consecutive_identical_actions: u32,
    /// Sliding time window in milliseconds for identical-action loop detection
    /// (default: `3_000`).
    pub loop_window_ms: u64,
    /// Require [`ConfirmationHook`] approval on destructive labels or chords
    /// (default: `false`).
    pub require_confirmation_for_destructive: bool,
    /// Abort execution immediately when the physical cursor enters the top-left `(0, 0)`
    /// corner within `corner_abort_threshold_px` (default: `false`).
    #[serde(default)]
    pub enable_corner_abort: bool,
    /// Pixel tolerance around `(0, 0)` for the corner kill-switch (default: `2`).
    #[serde(default = "default_corner_abort_threshold_px")]
    pub corner_abort_threshold_px: i32,
    /// Optional path for append-only JSONL audit trail logging (default: `None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_log_path: Option<PathBuf>,
}

/// Returns a default [`ExecutionGuardPolicy`] configured for typical desktop automation
/// throughput and loop protection.
///
/// Sets `max_actions_per_second: 20`, `burst_capacity: 5`,
/// `max_consecutive_identical_actions: 5`, `loop_window_ms: 3_000`,
/// `require_confirmation_for_destructive: false`, `enable_corner_abort: false`,
/// `corner_abort_threshold_px: DEFAULT_CORNER_ABORT_THRESHOLD_PX`, and
/// `audit_log_path: None`.
///
/// # Returns
/// - Default [`ExecutionGuardPolicy`] instance.
impl Default for ExecutionGuardPolicy {
    fn default() -> Self {
        Self {
            max_actions_per_second: 20,
            burst_capacity: 5,
            max_consecutive_identical_actions: 5,
            loop_window_ms: 3_000,
            require_confirmation_for_destructive: false,
            enable_corner_abort: false,
            corner_abort_threshold_px: DEFAULT_CORNER_ABORT_THRESHOLD_PX,
            audit_log_path: None,
        }
    }
}

/// Returns `true` when physical screen coordinates `(x, y)` lie inside the emergency
/// top-left `(0, 0)` abort zone within `threshold_px`.
///
/// Negative `threshold_px` values are clamped to `0`. Matches any point satisfying
/// `x <= limit && y <= limit`.
///
/// # Inputs
/// - `x`: Physical horizontal cursor coordinate in virtual-desktop pixels.
/// - `y`: Physical vertical cursor coordinate in virtual-desktop pixels.
/// - `threshold_px`: Non-negative pixel tolerance around `(0, 0)` (negative values clamp
///   to `0`).
///
/// # Returns
/// - `true` when `(x, y)` is inside the abort zone; `false` otherwise.
#[must_use]
pub const fn is_in_corner_abort_zone(x: i32, y: i32, threshold_px: i32) -> bool {
    let limit = if threshold_px < 0 { 0 } else { threshold_px };
    x <= limit && y <= limit
}

/// Background cursor watcher that trips an [`ExecutionGuard`] kill-switch when the user
/// slams the mouse pointer into the `(0, 0)` top-left corner.
///
/// The OS driver supplies `poll_cursor` (for example, `GetCursorPos` on Windows,
/// `CGEventGetLocation` on macOS, or `XQueryPointer` on X11). Dropping the monitor signals
/// stop and joins the background thread cleanly.
#[derive(Debug)]
pub struct CornerAbortMonitor {
    /// Shared flag set to `true` to terminate the background polling loop.
    stop_flag: Arc<AtomicBool>,
    /// Join handle for the `"optikos-corner-abort"` polling thread.
    join: Option<JoinHandle<()>>,
}

impl CornerAbortMonitor {
    /// Spawns a background polling thread named `"optikos-corner-abort"` that sets
    /// `abort_handle` to `true` as soon as `poll_cursor()` reports coordinates inside the
    /// `(0, 0)` corner abort zone.
    ///
    /// Floors `poll_interval` to at least `5 ms` to prevent busy-spinning. If spawning the OS
    /// thread fails, stores `join: None` rather than panicking.
    ///
    /// # Inputs
    /// - `abort_handle`: Shared kill-switch flag flipped to `true` when triggered.
    /// - `threshold_px`: Pixel tolerance around `(0, 0)` passed to
    ///   [`is_in_corner_abort_zone`].
    /// - `poll_interval`: Delay between consecutive cursor polls (floored at `5 ms`).
    /// - `poll_cursor`: Thread-safe closure returning the current physical cursor `(x, y)`
    ///   coordinates, or `None` if unavailable.
    ///
    /// # Returns
    /// - A [`CornerAbortMonitor`] owning the stop flag and optional thread join handle.
    pub fn spawn<F>(
        abort_handle: Arc<AtomicBool>,
        threshold_px: i32,
        poll_interval: Duration,
        poll_cursor: F,
    ) -> Self
    where
        F: Fn() -> Option<(i32, i32)> + Send + 'static,
    {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let interval = poll_interval.max(Duration::from_millis(5));

        let join = thread::Builder::new()
            .name("optikos-corner-abort".to_owned())
            .spawn(move || {
                while !stop_clone.load(Ordering::Relaxed) {
                    if let Some((x, y)) = poll_cursor() {
                        if is_in_corner_abort_zone(x, y, threshold_px) {
                            abort_handle.store(true, Ordering::SeqCst);
                            break;
                        }
                    }
                    thread::sleep(interval);
                }
            })
            .ok();

        Self { stop_flag, join }
    }

    /// Signals the background watcher thread to exit on its next loop iteration without
    /// blocking to join it.
    ///
    /// # Inputs
    /// - `&self`: The [`CornerAbortMonitor`] instance.
    pub fn signal_stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

/// Signals the watcher thread to stop and joins it if still running so no background
/// polling thread leaks after the monitor goes out of scope.
impl Drop for CornerAbortMonitor {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

/// Stateful runtime guard enforcing token-bucket rate limits, identical-action loop
/// detection, and emergency kill-switch cancellation.
#[derive(Debug)]
pub struct ExecutionGuard {
    /// Active rate, loop, confirmation, corner-abort, and audit configuration.
    policy: ExecutionGuardPolicy,
    /// Available action tokens in the rate-limiting bucket.
    tokens: f64,
    /// Timestamp of the previous token-bucket refill calculation.
    last_refill: Instant,
    /// Sliding window of recent `(action_tag, stable_hash, timestamp)` dispatches.
    recent_actions: VecDeque<(String, u64, Instant)>,
    /// Shared atomic kill-switch flag checked before every guarded action.
    aborted: Arc<AtomicBool>,
}

impl ExecutionGuard {
    /// Creates a new [`ExecutionGuard`] initialized with a full token bucket sized to
    /// `policy.burst_capacity.max(1)` and an un-triggered kill-switch.
    ///
    /// # Inputs
    /// - `policy`: [`ExecutionGuardPolicy`] governing limits and abort behavior.
    ///
    /// # Returns
    /// - A newly initialized [`ExecutionGuard`].
    #[must_use]
    pub fn new(policy: ExecutionGuardPolicy) -> Self {
        let initial_tokens = f64::from(policy.burst_capacity.max(1));
        Self {
            policy,
            tokens: initial_tokens,
            last_refill: Instant::now(),
            recent_actions: VecDeque::with_capacity(16),
            aborted: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Returns a cloned, thread-safe kill-switch handle that external listeners (such as a
    /// `(0, 0)` corner monitor or global hotkey) can flip to `true` to abort execution
    /// immediately.
    ///
    /// # Inputs
    /// - `&self`: The [`ExecutionGuard`] instance.
    ///
    /// # Returns
    /// - An `Arc<AtomicBool>` sharing the guard's kill-switch flag.
    #[must_use]
    pub fn abort_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.aborted)
    }

    /// Returns a read-only reference to the active [`ExecutionGuardPolicy`].
    ///
    /// # Inputs
    /// - `&self`: The [`ExecutionGuard`] instance.
    ///
    /// # Returns
    /// - Borrowed reference to `&ExecutionGuardPolicy`.
    #[must_use]
    pub const fn policy(&self) -> &ExecutionGuardPolicy {
        &self.policy
    }

    /// Engages the emergency kill-switch using `Ordering::SeqCst`.
    ///
    /// # Inputs
    /// - `&self`: The [`ExecutionGuard`] instance.
    pub fn trigger_abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
    }

    /// Resets the emergency kill-switch flag to `false` using `Ordering::SeqCst`.
    ///
    /// # Inputs
    /// - `&self`: The [`ExecutionGuard`] instance.
    pub fn clear_abort(&self) {
        self.aborted.store(false, Ordering::SeqCst);
    }

    /// Synchronously checks a cursor position against the `(0, 0)` corner abort zone when
    /// `policy.enable_corner_abort` is enabled.
    ///
    /// If triggered, calls [`ExecutionGuard::trigger_abort`] and returns
    /// [`OptikosError::UserAborted`].
    ///
    /// # Inputs
    /// - `&self`: The [`ExecutionGuard`] instance.
    /// - `x`: Physical horizontal cursor coordinate.
    /// - `y`: Physical vertical cursor coordinate.
    ///
    /// # Returns
    /// - `Ok(())` when corner abort is disabled or `(x, y)` is outside the abort zone.
    /// - `Err(OptikosError::UserAborted)` when the cursor enters the corner abort zone.
    pub fn check_corner_position(&self, x: i32, y: i32) -> OptikosResult<()> {
        if self.policy.enable_corner_abort
            && is_in_corner_abort_zone(x, y, self.policy.corner_abort_threshold_px)
        {
            self.trigger_abort();
            return Err(OptikosError::UserAborted {
                reason: format!("cursor entered corner abort zone at ({x}, {y})"),
            });
        }
        Ok(())
    }

    /// Spawns a [`CornerAbortMonitor`] bound to this guard's [`ExecutionGuard::abort_handle`]
    /// when `policy.enable_corner_abort` is `true`.
    ///
    /// Uses `policy.corner_abort_threshold_px` and [`DEFAULT_CORNER_POLL_INTERVAL_MS`].
    ///
    /// # Inputs
    /// - `&self`: The [`ExecutionGuard`] instance.
    /// - `poll_cursor`: Thread-safe closure returning the current physical cursor `(x, y)`.
    ///
    /// # Returns
    /// - `Some(CornerAbortMonitor)` if corner abort is enabled; `None` otherwise.
    pub fn spawn_corner_monitor<F>(&self, poll_cursor: F) -> Option<CornerAbortMonitor>
    where
        F: Fn() -> Option<(i32, i32)> + Send + 'static,
    {
        if !self.policy.enable_corner_abort {
            return None;
        }
        Some(CornerAbortMonitor::spawn(
            self.abort_handle(),
            self.policy.corner_abort_threshold_px,
            Duration::from_millis(DEFAULT_CORNER_POLL_INTERVAL_MS),
            poll_cursor,
        ))
    }

    /// Validates kill-switch state, token-bucket rate budget, and consecutive identical-action
    /// loop limits before recording an action dispatch on `stable_hash`.
    ///
    /// Checks in order:
    /// 1. **Kill-switch**: Rejects immediately with [`OptikosError::UserAborted`] if
    ///    `aborted` is `true`.
    /// 2. **Token bucket**: Refills `tokens` based on elapsed time and
    ///    `max_actions_per_second.max(1)` capped at `burst_capacity.max(1)`, rejecting with
    ///    [`OptikosError::RateLimitExceeded`] if fewer than `1.0` token remains.
    /// 3. **Loop detection**: Evicts entries older than `loop_window_ms.max(100)`, counts
    ///    trailing identical `(action_tag, stable_hash)` entries, and rejects with
    ///    [`OptikosError::ActionLoopDetected`] once `max_consecutive_identical_actions.max(1)`
    ///    is reached.
    ///
    /// # Inputs
    /// - `&mut self`: The [`ExecutionGuard`] instance.
    /// - `action_tag`: Short canonical verb tag describing the action (for example, `"click"`).
    /// - `stable_hash`: Deterministic 64-bit hash of the target node.
    ///
    /// # Returns
    /// - `Ok(())` when the action is permitted and recorded.
    /// - `Err(OptikosError::UserAborted)`, `Err(OptikosError::RateLimitExceeded)`, or
    ///   `Err(OptikosError::ActionLoopDetected)` when a guard check fails.
    pub fn check_and_record(&mut self, action_tag: &str, stable_hash: u64) -> OptikosResult<()> {
        if self.aborted.load(Ordering::SeqCst) {
            return Err(OptikosError::UserAborted {
                reason: "emergency kill-switch engaged".into(),
            });
        }

        // 1. Token-bucket refill & rate check
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_refill).as_secs_f64();
        let rate = f64::from(self.policy.max_actions_per_second.max(1));
        let cap = f64::from(self.policy.burst_capacity.max(1));
        self.tokens = (self.tokens + elapsed * rate).min(cap);
        self.last_refill = now;

        if self.tokens < 1.0 {
            return Err(OptikosError::RateLimitExceeded {
                max_per_sec: self.policy.max_actions_per_second,
            });
        }
        self.tokens -= 1.0;

        // 2. Identical-action loop detection
        let window = Duration::from_millis(self.policy.loop_window_ms.max(100));
        while let Some((_, _, ts)) = self.recent_actions.front() {
            if now.duration_since(*ts) > window {
                self.recent_actions.pop_front();
            } else {
                break;
            }
        }

        let consecutive = self
            .recent_actions
            .iter()
            .rev()
            .take_while(|(tag, hash, _)| *hash == stable_hash && tag == action_tag)
            .count() as u32;

        let limit = self.policy.max_consecutive_identical_actions.max(1);
        if consecutive >= limit {
            return Err(OptikosError::ActionLoopDetected {
                stable_hash,
                attempts: consecutive + 1,
            });
        }

        self.recent_actions
            .push_back((action_tag.to_owned(), stable_hash, now));
        Ok(())
    }
}

/// Checks whether a control label matches high-risk destructive action keywords.
///
/// Trims and ASCII-lowercases `label` before testing substring containment against
/// `"delete"`, `"remove permanently"`, `"format"`, `"erase"`, `"uninstall"`,
/// `"purchase"`, `"transfer"`, `"shut down"`, and `"restart"`.
///
/// # Inputs
/// - `label`: Accessible control label or shortcut description to inspect.
///
/// # Returns
/// - `true` if `label` contains any destructive keyword; `false` otherwise.
#[must_use]
pub fn is_destructive_label(label: &str) -> bool {
    const DESTRUCTIVE_TERMS: &[&str] = &[
        "delete",
        "remove permanently",
        "format",
        "erase",
        "uninstall",
        "purchase",
        "transfer",
        "shut down",
        "restart",
    ];
    let lower = label.trim().to_ascii_lowercase();
    DESTRUCTIVE_TERMS.iter().any(|term| lower.contains(term))
}

/// Sanitizes an extracted subtree in place before any node leaves `optikos-core`.
///
/// Walks each root node starting from [`ContentProvenance::TrustedChrome`], delegating to
/// [`sanitize_node`] to propagate [`ContentProvenance::UntrustedContent`] through
/// [`Role::Document`] subtrees, enforce UTF-8 safe byte ceilings, and apply multi-signal
/// credential redaction.
///
/// # Inputs
/// - `roots`: Mutable slice of root [`UiNode`] trees to sanitize in place.
/// - `policy`: Active [`AccessControlPolicy`] governing keyword allowlists and regex
///   secret-pattern scanning.
pub fn sanitize_and_redact_tree(roots: &mut [UiNode], policy: &AccessControlPolicy) {
    for root in roots {
        sanitize_node(root, policy, ContentProvenance::TrustedChrome);
    }
}

/// Recursively sanitizes a single [`UiNode`] and its descendants in pre-order.
///
/// Performs four steps:
/// 1. **Provenance tagging**: Switches to [`ContentProvenance::UntrustedContent`] at
///    [`Role::Document`] boundaries and inherits it downward, allocating `PlatformMeta`
///    if needed when marking untrusted content.
/// 2. **Byte truncation**: Clamps `name` and `description` to [`MAX_NAME_BYTES`] and
///    `NodeValue::Text` values to [`MAX_VALUE_BYTES`] at UTF-8 character boundaries.
/// 3. **Credential redaction**: When [`is_sensitive_node`] returns `true`, sets
///    [`Capabilities::PASSWORD`], replaces `value` with [`REDACTED_VALUE`], and clears
///    `name` on roles with volatile names (`has_volatile_name()`).
/// 4. **Recursion**: Applies the same sanitization pass to all child nodes.
///
/// # Inputs
/// - `node`: Mutable [`UiNode`] to sanitize.
/// - `policy`: Active [`AccessControlPolicy`].
/// - `inherited_provenance`: [`ContentProvenance`] inherited from the parent node.
fn sanitize_node(
    node: &mut UiNode,
    policy: &AccessControlPolicy,
    inherited_provenance: ContentProvenance,
) {
    let provenance = if node.role == Role::Document {
        ContentProvenance::UntrustedContent
    } else {
        inherited_provenance
    };

    if let Some(meta) = node.platform_meta.as_mut() {
        meta.provenance = provenance;
    } else if provenance == ContentProvenance::UntrustedContent {
        node.platform_meta = Some(PlatformMeta {
            provenance,
            ..PlatformMeta::default()
        });
    }

    // Enforce UTF-8 safe byte truncation ceilings
    if let Some(name) = node.name.as_mut() {
        truncate_utf8_in_place(name, MAX_NAME_BYTES);
    }
    if let Some(desc) = node.description.as_mut() {
        truncate_utf8_in_place(desc, MAX_NAME_BYTES);
    }
    if let Some(NodeValue::Text { text, .. }) = node.value.as_mut() {
        truncate_utf8_in_place(text, MAX_VALUE_BYTES);
    }

    // Multi-signal sensitive field detection
    if is_sensitive_node(node, policy) {
        node.capabilities.insert(Capabilities::PASSWORD);
        node.value = Some(NodeValue::text(REDACTED_VALUE));
        if node.role.has_volatile_name() {
            node.name = None;
        }
    }

    for child in &mut node.children {
        sanitize_node(child, policy, provenance);
    }
}

/// Evaluates multi-signal heuristics to determine whether `node` should be treated as a
/// sensitive credential field and redacted.
///
/// Returns `true` immediately when [`Capabilities::PASSWORD`] is already set. Otherwise
/// restricts inspection to [`Role::TextField`] and [`Role::TextArea`] nodes, checking:
/// 1. `policy.redaction_allowlist` (returns `false` early if the trimmed lowercase `name`
///    is explicitly allowlisted).
/// 2. Credential keywords in `node.name` via [`contains_credential_keyword`].
/// 3. Credential keywords in `node.automation_id()` via [`contains_credential_keyword`].
/// 4. Compiled secret regex signatures in `NodeValue::Text` when
///    `policy.redact_secret_patterns` is `true` via [`contains_secret_pattern`].
///
/// # Inputs
/// - `node`: Borrowed [`UiNode`] to evaluate.
/// - `policy`: Active [`AccessControlPolicy`].
///
/// # Returns
/// - `true` if `node` should be marked `PASSWORD` and redacted; `false` otherwise.
fn is_sensitive_node(node: &UiNode, policy: &AccessControlPolicy) -> bool {
    if node.capabilities.contains(Capabilities::PASSWORD) {
        return true;
    }

    if !matches!(node.role, Role::TextField | Role::TextArea) {
        return false;
    }

    if let Some(name) = node.name.as_deref() {
        let lower = name.trim().to_ascii_lowercase();
        if policy
            .redaction_allowlist
            .iter()
            .any(|allowed| allowed.eq_ignore_ascii_case(&lower))
        {
            return false;
        }
        if contains_credential_keyword(&lower) {
            return true;
        }
    }

    if let Some(id) = node.automation_id() {
        let lower_id = id.trim().to_ascii_lowercase();
        if contains_credential_keyword(&lower_id) {
            return true;
        }
    }

    if policy.redact_secret_patterns {
        if let Some(NodeValue::Text { text, .. }) = node.value.as_ref() {
            if contains_secret_pattern(text) {
                return true;
            }
        }
    }

    false
}

/// Returns `true` if `lower_text` contains any known credential-related keyword.
///
/// Matches `"password"`, `"passcode"`, `"pin"`, `"secret"`, `"api_key"`, `"apikey"`,
/// `"access_token"`, `"private_key"`, `"cvv"`, `"ssn"`, `"otp"`, `"2fa"`, and
/// `"recovery_code"`.
///
/// # Inputs
/// - `lower_text`: Pre-lowercased accessible label or automation ID slice.
///
/// # Returns
/// - `true` if any credential keyword appears as a substring; `false` otherwise.
fn contains_credential_keyword(lower_text: &str) -> bool {
    const KEYWORDS: &[&str] = &[
        "password",
        "passcode",
        "pin",
        "secret",
        "api_key",
        "apikey",
        "access_token",
        "private_key",
        "cvv",
        "ssn",
        "otp",
        "2fa",
        "recovery_code",
    ];
    KEYWORDS.iter().any(|kw| lower_text.contains(kw))
}

/// Scans editable text values against a lazily compiled, linear-time [`RegexSet`] of
/// high-confidence secret signatures.
///
/// Detects PEM private key headers (`-----BEGIN ... PRIVATE KEY-----`), HTTP `Bearer`
/// tokens, and common API key prefixes (`sk-...`, `ghp_...`, `AKIA...`).
///
/// # Inputs
/// - `text`: Text value extracted from a [`NodeValue::Text`] field.
///
/// # Returns
/// - `true` if any compiled secret pattern matches `text`; `false` otherwise.
fn contains_secret_pattern(text: &str) -> bool {
    static SECRET_REGEX_SET: OnceLock<RegexSet> = OnceLock::new();
    let set = SECRET_REGEX_SET.get_or_init(|| {
        RegexSet::new([
            // PEM private key header/footer
            r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----",
            // Bearer authorization token
            r"\bBearer\s+[A-Za-z0-9\-._~+/]+=*",
            // Common high-entropy API key prefixes (OpenAI/Stripe, GitHub, AWS)
            r"\bsk-[A-Za-z0-9_-]{8,}",
            r"\bghp_[A-Za-z0-9]{8,}",
            r"\bAKIA[0-9A-Z]{8,}",
        ])
            .expect("secret pattern RegexSet must compile")
    });
    set.is_match(text)
}

/// Truncates `s` in place to at most `max_bytes` without splitting a multi-byte UTF-8
/// character sequence.
///
/// Walks backward from `max_bytes` until `is_char_boundary(boundary)` is `true` before
/// calling `String::truncate`.
///
/// # Inputs
/// - `s`: Mutable `String` to truncate.
/// - `max_bytes`: Maximum permitted UTF-8 byte length.
fn truncate_utf8_in_place(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut boundary = max_bytes;
    while boundary > 0 && !s.is_char_boundary(boundary) {
        boundary -= 1;
    }
    s.truncate(boundary);
}

/// Appends a single JSON Lines (JSONL) audit record describing an executed action to
/// `path`.
///
/// Opens `path` with `create(true)` and `append(true)`, serializing `timestamp_ms`,
/// `process_name`, zero-padded 16-digit hex `stable_hash`, canonical `role`,
/// `action_summary`, `outcome_status`, and `elapsed_ms` as one JSON object per line.
///
/// # Inputs
/// - `path`: Destination audit log file path.
/// - `timestamp_ms`: Unix epoch timestamp in milliseconds.
/// - `process_name`: Owning process name of the target window.
/// - `stable_hash`: Deterministic 64-bit hash of the target node.
/// - `role`: Semantic [`Role`] of the target node.
/// - `action_summary`: Human-readable action description.
/// - `outcome_status`: Execution outcome label.
/// - `elapsed_ms`: Elapsed execution duration in milliseconds.
///
/// # Returns
/// - `Ok(())` once the JSONL line is written.
/// - `Err(OptikosError::Driver)` if opening or writing the audit log file fails.
pub fn append_audit_record(
    path: &std::path::Path,
    timestamp_ms: u64,
    process_name: &str,
    stable_hash: u64,
    role: Role,
    action_summary: &str,
    outcome_status: &str,
    elapsed_ms: u64,
) -> OptikosResult<()> {
    let record = serde_json::json!({
        "timestamp_ms": timestamp_ms,
        "process_name": process_name,
        "stable_hash": format!("{stable_hash:016x}"),
        "role": role.as_str(),
        "action": action_summary,
        "outcome": outcome_status,
        "elapsed_ms": elapsed_ms,
    });

    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| OptikosError::Driver(format!("failed to open audit log: {e}")))?;

    writeln!(file, "{record}")
        .map_err(|e| OptikosError::Driver(format!("failed to write audit log: {e}")))
}

/// Unit tests verifying heuristic credential redaction, untrusted document provenance
/// tagging, secret-pattern scanning, loop-breaker trips, and synchronous/background
/// corner abort triggers.
#[cfg(test)]
mod tests {
    use super::*;

    /// Verifies that a `TextField` named `"OpenAI API_Key"` inside a [`Role::Document`]
    /// subtree is marked [`Capabilities::PASSWORD`], redacted to [`REDACTED_VALUE`], and
    /// tagged with [`ContentProvenance::UntrustedContent`].
    #[test]
    fn redacts_heuristic_password_fields_and_tags_untrusted_web_content() {
        let mut doc = UiNode::new(Role::Document, Capabilities::empty());
        let mut api_key_input = UiNode::new(Role::TextField, Capabilities::EDITABLE);
        api_key_input.name = Some("OpenAI API_Key".into());
        api_key_input.value = Some(NodeValue::text("sk-secret-12345"));
        doc.children.push(api_key_input);

        let mut roots = vec![doc];
        sanitize_and_redact_tree(&mut roots, &AccessControlPolicy::default());

        let field = &roots[0].children[0];
        assert!(field.capabilities.contains(Capabilities::PASSWORD));
        assert_eq!(
            field.value.as_ref().and_then(NodeValue::as_text),
            Some(REDACTED_VALUE)
        );
        assert_eq!(
            field.platform_meta.as_ref().map(|m| m.provenance),
            Some(ContentProvenance::UntrustedContent)
        );
    }

    /// Verifies that enabling `AccessControlPolicy::redact_secret_patterns` detects and
    /// redacts GitHub tokens (`ghp_...`), `Bearer` tokens, and PEM private key headers inside
    /// otherwise unflagged `TextArea` nodes.
    #[test]
    fn redacts_secret_patterns_when_policy_enabled() {
        let samples = [
            "token: ghp_1234567890abcdef",
            "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig",
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA",
        ];

        let policy = AccessControlPolicy {
            redact_secret_patterns: true,
            ..AccessControlPolicy::default()
        };

        for sample in samples {
            let mut field = UiNode::new(Role::TextArea, Capabilities::EDITABLE);
            field.name = Some("Notes".into());
            field.value = Some(NodeValue::text(sample));

            let mut roots = vec![field];
            sanitize_and_redact_tree(&mut roots, &policy);

            assert!(roots[0].capabilities.contains(Capabilities::PASSWORD));
            assert_eq!(
                roots[0].value.as_ref().and_then(NodeValue::as_text),
                Some(REDACTED_VALUE)
            );
        }
    }

    /// Verifies that [`ExecutionGuard::check_and_record`] permits up to
    /// `max_consecutive_identical_actions` (`3`) identical `("Click", 0xabc)` dispatches and
    /// returns [`OptikosError::ActionLoopDetected`] on the 4th consecutive attempt.
    #[test]
    fn loop_breaker_trips_on_repeated_identical_actions() {
        let policy = ExecutionGuardPolicy {
            max_actions_per_second: 100,
            burst_capacity: 20,
            max_consecutive_identical_actions: 3,
            ..ExecutionGuardPolicy::default()
        };
        let mut guard = ExecutionGuard::new(policy);

        assert!(guard.check_and_record("Click", 0xabc).is_ok());
        assert!(guard.check_and_record("Click", 0xabc).is_ok());
        assert!(guard.check_and_record("Click", 0xabc).is_ok());
        assert!(matches!(
            guard.check_and_record("Click", 0xabc),
            Err(OptikosError::ActionLoopDetected { .. })
        ));
    }

    /// Verifies both synchronous [`ExecutionGuard::check_corner_position`] and asynchronous
    /// [`CornerAbortMonitor::spawn`] kill-switch activation when cursor coordinates enter the
    /// `(0, 0)` corner zone within `threshold_px = 2`.
    #[test]
    fn corner_abort_triggers_synchronously_and_via_monitor() {
        let policy = ExecutionGuardPolicy {
            enable_corner_abort: true,
            corner_abort_threshold_px: 2,
            ..ExecutionGuardPolicy::default()
        };
        let mut guard = ExecutionGuard::new(policy);

        assert!(guard.check_corner_position(100, 100).is_ok());
        assert!(matches!(
            guard.check_corner_position(0, 1),
            Err(OptikosError::UserAborted { .. })
        ));
        assert!(matches!(
            guard.check_and_record("Click", 0x1),
            Err(OptikosError::UserAborted { .. })
        ));

        guard.clear_abort();
        let abort_flag = guard.abort_handle();
        let monitor = CornerAbortMonitor::spawn(
            abort_flag.clone(),
            2,
            Duration::from_millis(5),
            || Some((0, 0)),
        );
        thread::sleep(Duration::from_millis(25));
        assert!(abort_flag.load(Ordering::SeqCst));
        drop(monitor);
    }
}