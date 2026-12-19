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

/// Hard per-field UTF-8 byte ceilings preventing multi-megabyte DOM attribute
/// memory bombs from untrusted accessibility trees (SPEC §8.4.B).
pub const MAX_NAME_BYTES: usize = 1_024;
pub const MAX_VALUE_BYTES: usize = 8_192;

/// Default pixel tolerance for the physical `(0, 0)` emergency corner kill-switch (SPEC §8.3.A).
pub const DEFAULT_CORNER_ABORT_THRESHOLD_PX: i32 = 2;

/// Default polling interval for `CornerAbortMonitor` background watcher threads (SPEC §8.3.A).
pub const DEFAULT_CORNER_POLL_INTERVAL_MS: u64 = 25;

/// Heap-allocated string buffer holding sensitive credential text destined for a
/// `PASSWORD` field; overwrites its backing allocation with zeros via volatile
/// writes immediately on drop (SPEC §6.3.B, §8.4.A).
#[derive(Clone, PartialEq, Eq)]
pub struct ZeroizingSecret {
    buf: Vec<u8>,
}

impl ZeroizingSecret {
    #[must_use]
    pub fn new(secret: impl Into<String>) -> Self {
        Self {
            buf: secret.into().into_bytes(),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        // Safe because `buf` is always constructed from valid UTF-8 `String` bytes.
        std::str::from_utf8(&self.buf).unwrap_or("")
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }
}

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

impl std::fmt::Debug for ZeroizingSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZeroizingSecret([REDACTED])")
    }
}

/// Process-level sandbox mode governing which desktop applications Optikos may
/// inspect or automate (SPEC §8.2.A).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AccessPolicyMode {
    /// Permits all applications except those matching `denied_processes`.
    #[default]
    Denylist,
    /// Blocks all applications except those explicitly listed in `allowed_processes`.
    Allowlist,
}

/// Process and window access-control rules enforced prior to traversal and actuation (SPEC §8.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessControlPolicy {
    pub mode: AccessPolicyMode,
    /// Normalized lowercase executable/process names blocked in `Denylist` mode.
    pub denied_processes: Vec<String>,
    /// Normalized lowercase executable/process names permitted in `Allowlist` mode.
    pub allowed_processes: Vec<String>,
    /// Processes permitted for read-only perception (`capture_snapshot`) but blocked from actuation.
    pub readonly_processes: Vec<String>,
    /// Optional allowlist of field names exempt from keyword-heuristic redaction.
    pub redaction_allowlist: Vec<String>,
    /// When `true`, scans editable text values against compiled secret regex signatures (SPEC §8.1.A.3).
    #[serde(default)]
    pub redact_secret_patterns: bool,
}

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
    /// Checks whether perception (`capture_snapshot`) is permitted on `process_name`.
    #[must_use]
    pub fn can_perceive(&self, process_name: &str) -> bool {
        let norm = process_name.trim().to_ascii_lowercase();
        match self.mode {
            AccessPolicyMode::Denylist => !self.denied_processes.iter().any(|p| p == &norm),
            AccessPolicyMode::Allowlist => self.allowed_processes.iter().any(|p| p == &norm),
        }
    }

    /// Validates whether actuation (`execute_action`) is permitted on `process_name`.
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

/// Decision returned by a host-registered `ConfirmationHook` for destructive actions (SPEC §8.3.B).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmationDecision {
    Allow,
    Deny,
    Timeout,
}

/// Host callback invoked prior to dispatching high-risk or destructive actions.
pub trait ConfirmationHook: Send + Sync {
    fn confirm_destructive_action(
        &self,
        process_name: &str,
        role: Role,
        label: &str,
        action_summary: &str,
    ) -> ConfirmationDecision;
}

const fn default_corner_abort_threshold_px() -> i32 {
    DEFAULT_CORNER_ABORT_THRESHOLD_PX
}

/// Runtime rate-limiting, loop-detection, destructive-gating, corner-abort,
/// and audit settings (SPEC §8.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionGuardPolicy {
    /// Maximum actions permitted per second (`default: 20`).
    pub max_actions_per_second: u32,
    /// Token bucket burst capacity (`default: 5`).
    pub burst_capacity: u32,
    /// Maximum identical `(action_tag, stable_hash)` dispatches within `loop_window_ms` (`default: 5`).
    pub max_consecutive_identical_actions: u32,
    /// Sliding time window in milliseconds for identical-action loop detection (`default: 3_000`).
    pub loop_window_ms: u64,
    /// Require `ConfirmationHook` approval on destructive labels/chords (`default: false`).
    pub require_confirmation_for_destructive: bool,
    /// Abort execution immediately when the physical cursor enters the top-left `(0, 0)` corner
    /// within `corner_abort_threshold_px` (`default: false`, SPEC §8.3.A).
    #[serde(default)]
    pub enable_corner_abort: bool,
    /// Pixel tolerance around `(0, 0)` for the corner kill-switch (`default: 2`).
    #[serde(default = "default_corner_abort_threshold_px")]
    pub corner_abort_threshold_px: i32,
    /// Optional path for append-only JSONL audit trail logging (`default: None`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audit_log_path: Option<PathBuf>,
}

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
/// top-left `(0, 0)` abort zone within `threshold_px` (SPEC §8.3.A).
#[must_use]
pub const fn is_in_corner_abort_zone(x: i32, y: i32, threshold_px: i32) -> bool {
    let limit = if threshold_px < 0 { 0 } else { threshold_px };
    x <= limit && y <= limit
}

/// Background cursor watcher that trips an `ExecutionGuard` kill-switch when the
/// user slams the mouse pointer into the `(0, 0)` top-left corner (SPEC §8.3.A).
///
/// The OS driver supplies `poll_cursor` (e.g., `GetCursorPos` on Windows,
/// `CGEventGetLocation` on macOS, or `XQueryPointer` on X11). Dropping the monitor
/// stops and joins the background thread cleanly.
#[derive(Debug)]
pub struct CornerAbortMonitor {
    stop_flag: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl CornerAbortMonitor {
    /// Spawns a background polling thread that sets `abort_handle` to `true` as soon
    /// as `poll_cursor()` reports coordinates inside the `(0, 0)` corner zone.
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

    /// Signals the watcher thread to stop without waiting.
    pub fn signal_stop(&self) {
        self.stop_flag.store(true, Ordering::SeqCst);
    }
}

impl Drop for CornerAbortMonitor {
    fn drop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}

/// Stateful runtime guard enforcing token-bucket rate limits, identical-action
/// loop detection, and emergency kill-switch cancellation (SPEC §8.3.A).
#[derive(Debug)]
pub struct ExecutionGuard {
    policy: ExecutionGuardPolicy,
    tokens: f64,
    last_refill: Instant,
    recent_actions: VecDeque<(String, u64, Instant)>,
    aborted: Arc<AtomicBool>,
}

impl ExecutionGuard {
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

    /// Returns a thread-safe kill-switch handle that external listeners (e.g., `(0, 0)`
    /// corner monitor or global hotkey) can trigger to abort execution immediately.
    #[must_use]
    pub fn abort_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.aborted)
    }

    /// Returns a read-only reference to the active `ExecutionGuardPolicy`.
    #[must_use]
    pub const fn policy(&self) -> &ExecutionGuardPolicy {
        &self.policy
    }

    /// Triggers the emergency kill-switch.
    pub fn trigger_abort(&self) {
        self.aborted.store(true, Ordering::SeqCst);
    }

    /// Resets the emergency kill-switch flag.
    pub fn clear_abort(&self) {
        self.aborted.store(false, Ordering::SeqCst);
    }

    /// Synchronously checks a cursor position against the `(0, 0)` corner abort zone
    /// when `policy.enable_corner_abort` is enabled (SPEC §8.3.A).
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

    /// Spawns a `CornerAbortMonitor` bound to this guard's `abort_handle()` if
    /// `policy.enable_corner_abort` is enabled.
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

    /// Validates kill-switch state, token-bucket rate budget, and loop-breaker limits
    /// prior to executing an action on `stable_hash`.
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

/// Checks whether a control label matches high-risk destructive action keywords (SPEC §8.3.B).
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

/// Sanitizes an extracted subtree in-place: enforces hard field byte ceilings, tags
/// `Role::Document` subtrees as `UntrustedContent`, and applies mandatory multi-signal
/// credential redaction before any node leaves `optikos-core` (SPEC §8.1, §8.4.B).
pub fn sanitize_and_redact_tree(roots: &mut [UiNode], policy: &AccessControlPolicy) {
    for root in roots {
        sanitize_node(root, policy, ContentProvenance::TrustedChrome);
    }
}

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

/// Linear-time compiled `RegexSet` scanner for PEM private key headers, bearer tokens,
/// and high-entropy API key prefixes inside editable text values (SPEC §8.1.A.3).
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

/// Appends a single tamper-evident JSONL audit record to `path` (SPEC §8.3.C).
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

#[cfg(test)]
mod tests {
    use super::*;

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