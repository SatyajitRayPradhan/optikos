#![no_main]

use libfuzzer_sys::fuzz_target;
use optikos_core::codec::{
    decode_binary_frame, encode_binary_frame, encode_snapshot, FormatOptions, OutputFormat,
    BINARY_FRAME_HEADER_LEN, BINARY_FRAME_MAGIC, BINARY_FRAME_SCHEMA_VERSION,
};
use optikos_core::snapshot::{CaptureScope, UiSnapshot};

fuzz_target!(|data: &[u8]| {
    // 1. Exercise outer frame validation on raw arbitrary/truncated/corrupted bytes.
    let _ = decode_binary_frame::<UiSnapshot>(data);

    // 2. Wrap arbitrary bytes in a valid OPTK header + CRC32 to stress-test the inner MessagePack decoder.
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

    // 3. Sanity check: empty snapshot encodes to binary frame and CompactDsl/Json without panicking.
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