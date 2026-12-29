//! Fuzz target for `optikos_core::codec` binary frame (`OPTK`) parsing, CRC32 framing,
//! and MessagePack payload decoding.
//!
//! Note: Although named `ffi_slice_bounds`, this target currently exercises the core
//! slice-based binary codec and snapshot encoders rather than raw `optikos-ffi` C ABI
//! pointers. Expand this harness when adding direct `OptikosSlice` pointer/length checks.
//!
//! Run with:
//! `cargo +nightly fuzz run ffi_slice_bounds`

#![no_main]

use libfuzzer_sys::fuzz_target;
use optikos_core::codec::{
    decode_binary_frame, encode_binary_frame, encode_snapshot, FormatOptions, OutputFormat,
    BINARY_FRAME_HEADER_LEN, BINARY_FRAME_MAGIC, BINARY_FRAME_SCHEMA_VERSION,
};
use optikos_core::snapshot::{CaptureScope, UiSnapshot};

fuzz_target!(|data: &[u8]| {
    // 1. Exercise outer frame validation on raw arbitrary, truncated, or corrupted bytes.
    //    Verifies magic header checks, length bounds, schema version rejection, and CRC mismatch
    //    handling without panicking or reading out of bounds.
    let _ = decode_binary_frame::<UiSnapshot>(data);

    // 2. Wrap arbitrary bytes in a valid OPTK header + CRC32 to bypass outer frame checks
    //    and stress-test the inner MessagePack deserializer directly.
    if let Ok(len) = u32::try_from(data.len()) {
        let crc = crc32fast::hash(data);
        let mut framed = Vec::with_capacity(BINARY_FRAME_HEADER_LEN + data.len());
        framed.extend_from_slice(BINARY_FRAME_MAGIC);
        framed.extend_from_slice(&BINARY_FRAME_SCHEMA_VERSION.to_le_bytes());
        framed.extend_from_slice(&len.to_le_bytes());
        framed.extend_from_slice(&crc.to_le_bytes());
        framed.extend_from_slice(data);
        let _ = decode_binary_frame::<UiSnapshot>(&framed);
    }

    // 3. Baseline sanity check: ensure an empty snapshot encodes cleanly to both the binary
    //    frame format and text formats (`CompactDsl`, `Json`) without panicking.
    if data.is_empty() {
        let snap = UiSnapshot::new(0, 0, "fuzz", CaptureScope::ActiveWindow);
        let _ = encode_binary_frame(&snap);

        for format in [OutputFormat::CompactDsl, OutputFormat::Json] {
            let opts = FormatOptions {
                format,
                include_bounds: true,
                include_hashes: true,
                max_tokens: None,
            };
            let _ = encode_snapshot(&snap, opts);
        }
    }
});