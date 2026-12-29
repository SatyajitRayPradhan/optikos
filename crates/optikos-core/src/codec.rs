//! Serialization codecs for encoding [`UiSnapshot`] and [`SnapshotDelta`] payloads.
//!
//! Supports text-based output formats ([`OutputFormat::CompactDsl`], [`OutputFormat::Json`],
//! and [`OutputFormat::JsonPretty`]) with optional approximate token-budget truncation, as
//! well as framed binary `OPTK` encoding constants used by the wire codec.

use std::fmt::Write as _;

use serde::{Deserialize, Serialize};

use crate::capabilities::Capabilities;
use crate::diff::{DeltaOp, SnapshotDelta};
use crate::error::{OptikosError, OptikosResult};
use crate::node::{ContentProvenance, NodeValue, ToggleState, UiNode, REDACTED_VALUE};
use crate::snapshot::UiSnapshot;

/// Binary wire frame magic bytes (`"OPTK"`) identifying an Optikos binary packet.
pub const BINARY_FRAME_MAGIC: &[u8; 4] = b"OPTK";

/// Current binary wire frame schema version.
pub const BINARY_FRAME_SCHEMA_VERSION: u16 = 1;

/// Fixed binary frame header length in bytes: 4 (magic) + 2 (`schema_version`) +
/// 4 (`byte_len`) + 4 (`crc32`) = 14 bytes.
pub const BINARY_FRAME_HEADER_LEN: usize = 14;

/// Wire serialization format selector for [`encode_snapshot`] and [`encode_delta`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum OutputFormat {
    /// Token-optimized indented line-oriented DSL for LLM/VLM contexts (default).
    #[default]
    CompactDsl,
    /// Structured RFC 8259 JSON envelope.
    Json,
    /// Pretty-printed JSON for human inspection and CLI debugging.
    JsonPretty,
}

/// Formatting and approximate token-budget controls for snapshot and delta rendering.
///
/// Selects the output format, toggles optional bounding-box and hash annotations in DSL
/// output, and optionally caps the rendered character length via `max_tokens`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormatOptions {
    /// Target serialization format.
    pub format: OutputFormat,
    /// Include physical `(x,y,w,h)` bounding boxes on every line (`default: true`).
    pub include_bounds: bool,
    /// Include 16-hex-digit `#stable_hash` suffixes on every node (`default: false`).
    pub include_hashes: bool,
    /// Optional approximate token ceiling (`~4 chars/token`); truncates cleanly when
    /// exceeded.
    pub max_tokens: Option<usize>,
}

/// Returns default [`FormatOptions`] tuned for compact LLM/VLM prompts.
///
/// Selects [`OutputFormat::CompactDsl`], enables physical bounding boxes
/// (`include_bounds: true`), omits 64-bit hashes (`include_hashes: false`), and imposes
/// no token budget (`max_tokens: None`).
///
/// # Returns
/// - A [`FormatOptions`] instance populated with default rendering settings.
impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            format: OutputFormat::CompactDsl,
            include_bounds: true,
            include_hashes: false,
            max_tokens: None,
        }
    }
}

/// Encodes a [`UiSnapshot`] into a string according to `options`.
///
/// Dispatches to the compact DSL renderer or `serde_json` depending on
/// [`FormatOptions::format`], then applies approximate token-budget truncation when
/// [`FormatOptions::max_tokens`] is `Some`.
///
/// # Inputs
/// - `snapshot`: The [`UiSnapshot`] to serialize.
/// - `options`: Formatting and optional token-budget controls.
///
/// # Returns
/// - `Ok(String)` containing the rendered snapshot payload.
/// - `Err(OptikosError::Codec)` if JSON serialization fails.
pub fn encode_snapshot(snapshot: &UiSnapshot, options: FormatOptions) -> OptikosResult<String> {
    let mut rendered = match options.format {
        OutputFormat::CompactDsl => render_snapshot_dsl(snapshot, options),
        OutputFormat::Json => serde_json::to_string(snapshot)
            .map_err(|e| OptikosError::Codec(format!("JSON snapshot encode failed: {e}")))?,
        OutputFormat::JsonPretty => serde_json::to_string_pretty(snapshot)
            .map_err(|e| OptikosError::Codec(format!("JSON pretty snapshot encode failed: {e}")))?,
    };

    if let Some(max_tokens) = options.max_tokens {
        apply_token_budget(&mut rendered, max_tokens);
    }

    Ok(rendered)
}

/// Encodes an incremental [`SnapshotDelta`] into a string according to `options`.
///
/// Dispatches to the compact delta DSL renderer or `serde_json` depending on
/// [`FormatOptions::format`], then applies approximate token-budget truncation when
/// [`FormatOptions::max_tokens`] is `Some`.
///
/// # Inputs
/// - `delta`: The [`SnapshotDelta`] to serialize.
/// - `options`: Formatting and optional token-budget controls.
///
/// # Returns
/// - `Ok(String)` containing the rendered delta payload.
/// - `Err(OptikosError::Codec)` if JSON serialization fails.
pub fn encode_delta(delta: &SnapshotDelta, options: FormatOptions) -> OptikosResult<String> {
    let mut rendered = match options.format {
        OutputFormat::CompactDsl => render_delta_dsl(delta, options),
        OutputFormat::Json => serde_json::to_string(delta)
            .map_err(|e| OptikosError::Codec(format!("JSON delta encode failed: {e}")))?,
        OutputFormat::JsonPretty => serde_json::to_string_pretty(delta)
            .map_err(|e| OptikosError::Codec(format!("JSON pretty delta encode failed: {e}")))?,
    };

    if let Some(max_tokens) = options.max_tokens {
        apply_token_budget(&mut rendered, max_tokens);
    }

    Ok(rendered)
}

/// Renders a [`UiSnapshot`] into the token-dense, indented `CompactDsl` representation.
///
/// Preallocates the output buffer based on `snapshot.stats.total_nodes_emitted` (`~64`
/// bytes per node, floored at `256` bytes), writes a `# snapshot=...` metadata header,
/// emits one `# window=...` header line per top-level window context (appending
/// `[ACCESS_BLOCKED]` when access is denied), and recursively serializes every root node
/// via [`write_node_dsl`].
///
/// # Inputs
/// - `snapshot`: The [`UiSnapshot`] to render.
/// - `options`: Formatting options controlling bounds and hash suffixes on node lines.
///
/// # Returns
/// - A `String` containing the full `CompactDsl` snapshot representation.
#[must_use]
pub fn render_snapshot_dsl(snapshot: &UiSnapshot, options: FormatOptions) -> String {
    let estimated_bytes = snapshot.stats.total_nodes_emitted.saturating_mul(64).max(256);
    let mut out = String::with_capacity(estimated_bytes);

    let _ = writeln!(
        out,
        "# snapshot={} os={} nodes={} latency={}ms",
        snapshot.snapshot_id,
        snapshot.os,
        snapshot.stats.total_nodes_emitted,
        snapshot.stats.capture_duration_ms,
    );

    for win in &snapshot.windows {
        let _ = writeln!(
            out,
            "# window=0x{:x} pid={} app=\"{}\" title=\"{}\" focused={} z={}{}",
            win.window_id,
            win.pid,
            escape_dsl_str(&win.process_name),
            escape_dsl_str(&win.title),
            win.is_focused,
            win.z_order,
            if win.access_blocked {
                " [ACCESS_BLOCKED]"
            } else {
                ""
            },
        );
    }

    for root in &snapshot.roots {
        write_node_dsl(&mut out, root, 0, options, false);
    }

    out
}

/// Renders an incremental [`SnapshotDelta`] into compact line-oriented delta markers.
///
/// Emits a `# delta base=... target=... full_resync=... change_ratio=...` header followed
/// by one or more operation lines:
/// - `+ parent=<hash|root> index=<n>`: Precedes a newly added node rendered indented
///   under its parent.
/// - `- @<ref_id> #<stable_hash> <role>`: Marks a removed node.
/// - `~ @<ref_id> #<stable_hash> ...`: Reports modified fields (`name`, `value`,
///   `capabilities`, `bounds`), emitting `name=null` when a name was cleared.
/// - `> focus <prev_hash|none> -> @<ref_id> #<new_hash>`: Records a keyboard focus
///   transition.
///
/// # Inputs
/// - `delta`: The [`SnapshotDelta`] describing changes between two snapshots.
/// - `options`: Formatting options passed through when rendering newly added subtrees.
///
/// # Returns
/// - A `String` containing the compact delta DSL payload.
#[must_use]
pub fn render_delta_dsl(delta: &SnapshotDelta, options: FormatOptions) -> String {
    let mut out = String::with_capacity(256);
    let _ = writeln!(
        out,
        "# delta base={} target={} full_resync={} change_ratio={:.2}",
        delta.base_snapshot_id,
        delta.target_snapshot_id,
        delta.full_snapshot_required,
        delta.change_ratio,
    );

    for op in &delta.operations {
        match op {
            DeltaOp::Added {
                parent_hash,
                sibling_index,
                node,
            } => {
                let parent_str = parent_hash
                    .map(|h| format!("#{h:016x}"))
                    .unwrap_or_else(|| "root".into());
                let _ = writeln!(out, "+ parent={parent_str} index={sibling_index}");
                write_node_dsl(&mut out, node, 1, options, false);
            }
            DeltaOp::Removed {
                stable_hash,
                former_ref_id,
                role,
            } => {
                let _ = writeln!(out, "- @{former_ref_id} #{stable_hash:016x} {role}");
            }
            DeltaOp::Modified {
                stable_hash,
                new_ref_id,
                name,
                value,
                capabilities,
                bounds,
            } => {
                let _ = write!(out, "~ @{new_ref_id} #{stable_hash:016x}");
                if let Some(new_name) = name {
                    match new_name {
                        Some(n) => {
                            let _ = write!(out, " name=\"{}\"", escape_dsl_str(n));
                        }
                        None => {
                            let _ = write!(out, " name=null");
                        }
                    }
                }
                if let Some(new_val) = value {
                    let _ = write!(out, " ");
                    write_node_value_dsl(&mut out, new_val.as_ref(), false);
                }
                if let Some(caps) = capabilities {
                    let _ = write!(out, " [{caps}]");
                }
                if let Some(Some(b)) = bounds {
                    let _ = write!(out, " {b}");
                }
                let _ = writeln!(out);
            }
            DeltaOp::FocusMoved {
                previous_hash,
                new_hash,
                new_ref_id,
            } => {
                let prev_str = previous_hash
                    .map(|h| format!("#{h:016x}"))
                    .unwrap_or_else(|| "none".into());
                let _ = writeln!(out, "> focus {prev_str} -> @{new_ref_id} #{new_hash:016x}");
            }
        }
    }

    out
}

/// Recursively serializes a [`UiNode`] and its descendants into indented `CompactDsl`
/// lines.
///
/// Tracks untrusted provenance across recursion so the outermost node carrying
/// [`ContentProvenance::UntrustedContent`] is wrapped in explicit
/// `--- BEGIN UNTRUSTED CONTENT ---` and `--- END UNTRUSTED CONTENT ---` delimiter lines,
/// while descendants inherit `parent_untrusted = true` without emitting duplicate markers.
///
/// Each node line includes:
/// - Leading indentation (`depth * 2` spaces) via [`write_indent`].
/// - `@<ref_id> <role>` identifier prefix.
/// - Optional quoted, escaped `name` (omitted when `None` or empty).
/// - Optional formatted `value` via [`write_node_value_dsl`], redacting text when
///   [`Capabilities::PASSWORD`] is set.
/// - Optional `[capabilities]` bitflag list when non-empty.
/// - Optional physical bounds when `options.include_bounds` is `true`.
/// - Optional 16-hex-digit `#<stable_hash>` when `options.include_hashes` is `true`.
/// - Optional `key="<shortcut>"` attribute when `shortcut` is present and non-empty.
///
/// # Inputs
/// - `out`: Destination buffer receiving formatted DSL lines.
/// - `node`: The [`UiNode`] to serialize along with its subtree.
/// - `depth`: Current tree nesting depth used for indentation.
/// - `options`: Formatting options controlling bounds and hash output.
/// - `parent_untrusted`: `true` when an ancestor has already opened an untrusted content
///   delimiter block.
fn write_node_dsl(
    out: &mut String,
    node: &UiNode,
    depth: usize,
    options: FormatOptions,
    parent_untrusted: bool,
) {
    let is_untrusted = parent_untrusted
        || node
        .platform_meta
        .as_ref()
        .is_some_and(|m| m.provenance == ContentProvenance::UntrustedContent);

    if is_untrusted && !parent_untrusted {
        write_indent(out, depth);
        let _ = writeln!(out, "--- BEGIN UNTRUSTED CONTENT ---");
    }

    write_indent(out, depth);
    let _ = write!(out, "@{} {}", node.ref_id, node.role);

    if let Some(name) = node.name.as_deref() {
        if !name.is_empty() {
            let _ = write!(out, " \"{}\"", escape_dsl_str(name));
        }
    }

    let is_password = node.capabilities.contains(Capabilities::PASSWORD);
    if let Some(val) = &node.value {
        let _ = write!(out, " ");
        write_node_value_dsl(out, Some(val), is_password);
    }

    if !node.capabilities.is_empty() {
        let _ = write!(out, " [{}]", node.capabilities);
    }

    if options.include_bounds {
        if let Some(bounds) = &node.bounds {
            let _ = write!(out, " {bounds}");
        }
    }

    if options.include_hashes {
        let _ = write!(out, " #{:016x}", node.stable_hash);
    }

    if let Some(shortcut) = node.shortcut.as_deref() {
        if !shortcut.is_empty() {
            let _ = write!(out, " key=\"{}\"", escape_dsl_str(shortcut));
        }
    }

    let _ = writeln!(out);

    for child in &node.children {
        write_node_dsl(out, child, depth + 1, options, is_untrusted);
    }

    if is_untrusted && !parent_untrusted {
        write_indent(out, depth);
        let _ = writeln!(out, "--- END UNTRUSTED CONTENT ---");
    }
}

/// Formats a [`NodeValue`] into its compact `val=...` DSL representation and appends it
/// to `out`.
///
/// Handles all four value cases:
/// - `None`: Writes `val=null`.
/// - `Some(NodeValue::Text { text, .. })`: Writes `val="[REDACTED]"` when `is_password`
///   is `true` or `text` already equals [`REDACTED_VALUE`]; otherwise writes an escaped,
///   double-quoted string.
/// - `Some(NodeValue::Range { current, min, max, .. })`: Writes
///   `val=<current>(<min>..<max>)`.
/// - `Some(NodeValue::Toggle(state))`: Writes `val=off`, `val=on`, or `val=indeterminate`.
///
/// # Inputs
/// - `out`: Destination string buffer.
/// - `value`: Optional [`NodeValue`] reference to format.
/// - `is_password`: When `true`, forces text values to emit [`REDACTED_VALUE`] instead
///   of plaintext.
fn write_node_value_dsl(out: &mut String, value: Option<&NodeValue>, is_password: bool) {
    match value {
        None => {
            let _ = write!(out, "val=null");
        }
        Some(NodeValue::Text { text, .. }) => {
            if is_password || text == REDACTED_VALUE {
                let _ = write!(out, "val=\"{REDACTED_VALUE}\"");
            } else {
                let _ = write!(out, "val=\"{}\"", escape_dsl_str(text));
            }
        }
        Some(NodeValue::Range {
                 current, min, max, ..
             }) => {
            let _ = write!(out, "val={current}({min}..{max})");
        }
        Some(NodeValue::Toggle(state)) => {
            let label = match state {
                ToggleState::Off => "off",
                ToggleState::On => "on",
                ToggleState::Indeterminate => "indeterminate",
            };
            let _ = write!(out, "val={label}");
        }
    }
}

/// Appends `depth` levels of two-space indentation directly into `out`.
///
/// Uses a simple loop pushing the static slice `"  "` to avoid allocating temporary
/// padding strings while formatting deeply nested `CompactDsl` trees.
///
/// # Inputs
/// - `out`: Destination string buffer to indent.
/// - `depth`: Number of two-space indentation levels to append (`0` appends nothing).
fn write_indent(out: &mut String, depth: usize) {
    for _ in 0..depth {
        out.push_str("  ");
    }
}

/// Escapes a string slice so it can be safely embedded inside a double-quoted
/// `CompactDsl` literal on a single line.
///
/// Preallocates a buffer matching `input.len()` and transforms special characters:
/// - `"` becomes `\"`
/// - `\` becomes `\\`
/// - `\n`, `\r`, and `\t` become `\n`, `\r`, and `\t` escape sequences
/// - All other Unicode control characters (`ch.is_control()`) are silently stripped
///
/// # Inputs
/// - `input`: Raw text slice to sanitize and escape.
///
/// # Returns
/// - A new `String` safe for single-line quoted `CompactDsl` output.
fn escape_dsl_str(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => {}
            c => escaped.push(c),
        }
    }
    escaped
}

/// Truncates `output` in place so its approximate token count does not exceed
/// `max_tokens`, appending a trailing truncation notice.
///
/// Uses a rough heuristic of `4` characters per token and reserves space for
/// `"\n# [... truncated to fit token budget ...]\n"`. If `output` exceeds the resulting
/// character ceiling, walks back to the nearest preceding newline boundary so `CompactDsl`
/// lines are not cut mid-token, truncates `output`, and appends the notice.
///
/// # Inputs
/// - `output`: Mutable string buffer to truncate in place when over budget.
/// - `max_tokens`: Approximate maximum token budget (`~4 chars/token`).
fn apply_token_budget(output: &mut String, max_tokens: usize) {
    // Approximate 4 characters per token, reserving space for the truncation notice.
    const NOTICE: &str = "\n# [... truncated to fit token budget ...]\n";
    let max_chars = max_tokens.saturating_mul(4);
    if output.chars().count() <= max_chars {
        return;
    }

    let keep_chars = max_chars.saturating_sub(NOTICE.len());
    let mut byte_idx = output
        .char_indices()
        .nth(keep_chars)
        .map_or(output.len(), |(idx, _)| idx);

    // Snap backward to the nearest newline so we never cut a DSL line mid-token.
    if let Some(nl) = output[..byte_idx].rfind('\n') {
        byte_idx = nl;
    }

    output.truncate(byte_idx);
    output.push_str(NOTICE);
}

/// Encodes a serializable payload into a versioned, CRC32-checksummed binary wire frame:
/// `[4B magic "OPTK"][2B schema_version LE][4B byte_len LE][4B crc32 LE][MessagePack body]`.
///
/// Serializes `payload` with named MessagePack fields via `rmp_serde::to_vec_named`,
/// computes a CRC32 checksum over the body via `crc32fast::hash`, and writes the 14-byte
/// little-endian header followed by the body for low-overhead IPC/FFI transport.
///
/// # Inputs
/// - `payload`: Any [`Serialize`] value to frame.
///
/// # Returns
/// - `Ok(Vec<u8>)` containing the complete framed binary packet.
/// - `Err(OptikosError::Codec)` if MessagePack serialization fails or the body exceeds
///   `u32::MAX` bytes.
pub fn encode_binary_frame<T: Serialize>(payload: &T) -> OptikosResult<Vec<u8>> {
    let body = rmp_serde::to_vec_named(payload)
        .map_err(|e| OptikosError::Codec(format!("binary frame encode failed: {e}")))?;
    let len = u32::try_from(body.len())
        .map_err(|_| OptikosError::Codec("binary frame exceeds u32::MAX bytes".into()))?;
    let crc = crc32fast::hash(&body);

    let mut frame = Vec::with_capacity(BINARY_FRAME_HEADER_LEN + body.len());
    frame.extend_from_slice(BINARY_FRAME_MAGIC);
    frame.extend_from_slice(&BINARY_FRAME_SCHEMA_VERSION.to_le_bytes());
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&crc.to_le_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

/// Decodes and CRC32-verifies a versioned `"OPTK"` binary wire frame back into `T`.
///
/// Validates in order:
/// 1. Frame length is at least [`BINARY_FRAME_HEADER_LEN`] (`14` bytes) and starts with
///    [`BINARY_FRAME_MAGIC`] (`"OPTK"`).
/// 2. The 2-byte little-endian schema version matches [`BINARY_FRAME_SCHEMA_VERSION`].
/// 3. The slice contains at least `14 + declared_len` bytes.
/// 4. The CRC32 checksum computed over the MessagePack body matches `declared_crc`.
///
/// Once verified, deserializes the body slice into `T` via `rmp_serde::from_slice`.
///
/// # Inputs
/// - `frame`: Raw byte slice containing an encoded `OPTK` frame.
///
/// # Returns
/// - `Ok(T)` containing the decoded payload.
/// - `Err(OptikosError::Codec)` if the header is invalid, the schema version is
///   unsupported, the frame is truncated, the CRC32 check fails, or deserialization
///   fails.
pub fn decode_binary_frame<T: for<'de> Deserialize<'de>>(frame: &[u8]) -> OptikosResult<T> {
    if frame.len() < BINARY_FRAME_HEADER_LEN || &frame[0..4] != BINARY_FRAME_MAGIC {
        return Err(OptikosError::Codec("invalid OPTK binary frame header".into()));
    }

    let version = u16::from_le_bytes([frame[4], frame[5]]);
    if version != BINARY_FRAME_SCHEMA_VERSION {
        return Err(OptikosError::Codec(format!(
            "unsupported OPTK schema version: expected {BINARY_FRAME_SCHEMA_VERSION}, got {version}"
        )));
    }

    let declared_len = u32::from_le_bytes([frame[6], frame[7], frame[8], frame[9]]) as usize;
    let declared_crc = u32::from_le_bytes([frame[10], frame[11], frame[12], frame[13]]);

    let total_expected = BINARY_FRAME_HEADER_LEN + declared_len;
    if frame.len() < total_expected {
        return Err(OptikosError::Codec(format!(
            "truncated OPTK frame: expected {total_expected} bytes, got {}",
            frame.len()
        )));
    }

    let body = &frame[BINARY_FRAME_HEADER_LEN..total_expected];
    let actual_crc = crc32fast::hash(body);
    if actual_crc != declared_crc {
        return Err(OptikosError::Codec(format!(
            "OPTK frame CRC32 mismatch: expected 0x{declared_crc:08x}, got 0x{actual_crc:08x}"
        )));
    }

    rmp_serde::from_slice(body)
        .map_err(|e| OptikosError::Codec(format!("binary frame decode failed: {e}")))
}

/// Unit tests verifying `CompactDsl` password redaction and `OPTK` binary frame
/// round-tripping and corruption detection.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::BoundingBox;
    use crate::role::Role;
    use crate::snapshot::{CaptureScope, CaptureStats};

    /// Verifies that [`encode_snapshot`] renders expected `CompactDsl` headers, node lines,
    /// physical bounds, and password redaction.
    ///
    /// Encodes a synthetic `"Login"` window containing a `PASSWORD`-flagged `"Password"` text
    /// field with value `"super-secret"` and asserts that the output includes
    /// `val="[REDACTED]"` and never leaks `"super-secret"`.
    #[test]
    fn renders_compact_dsl_with_bounds_and_redacted_password() {
        let mut snap = UiSnapshot::new(7, 1_700_000_000, "windows", CaptureScope::ActiveWindow);
        snap.stats = CaptureStats {
            total_nodes_emitted: 2,
            capture_duration_ms: 4,
            ..CaptureStats::default()
        };

        let mut win = UiNode::new(Role::Window, Capabilities::empty());
        win.ref_id = 1;
        win.name = Some("Login".into());

        let mut pwd = UiNode::new(
            Role::TextField,
            Capabilities::EDITABLE | Capabilities::FOCUSABLE | Capabilities::PASSWORD,
        );
        pwd.ref_id = 2;
        pwd.name = Some("Password".into());
        pwd.value = Some(NodeValue::text("super-secret"));
        pwd.bounds = Some(BoundingBox::from_physical(100, 200, 240, 32, 1.0));

        win.children.push(pwd);
        snap.roots.push(win);

        let dsl = encode_snapshot(&snap, FormatOptions::default()).unwrap();
        assert!(dsl.contains("# snapshot=7 os=windows nodes=2 latency=4ms"));
        assert!(dsl.contains("@1 Window \"Login\""));
        assert!(dsl.contains(
            "@2 TextField \"Password\" val=\"[REDACTED]\" [editable,focusable,password] (100,200,240,32)"
        ));
        assert!(!dsl.contains("super-secret"));
    }

    /// Verifies that [`encode_binary_frame`] and [`decode_binary_frame`] round-trip a
    /// [`UiSnapshot`] cleanly and reject corrupted payloads via CRC32 verification.
    ///
    /// Encodes a minimal Linux desktop snapshot, decodes it back asserting `snapshot_id` and
    /// `os` match, then flips the last byte of the frame and asserts decoding returns `Err`.
    #[test]
    fn binary_frame_roundtrips_and_detects_corruption() {
        let snap = UiSnapshot::new(3, 999, "linux", CaptureScope::Desktop);
        let mut frame = encode_binary_frame(&snap).unwrap();
        let decoded: UiSnapshot = decode_binary_frame(&frame).unwrap();
        assert_eq!(decoded.snapshot_id, 3);
        assert_eq!(decoded.os, "linux");

        // Flip a payload byte -> CRC32 must reject it.
        let last = frame.len() - 1;
        frame[last] ^= 0xff;
        assert!(decode_binary_frame::<UiSnapshot>(&frame).is_err());
    }
}