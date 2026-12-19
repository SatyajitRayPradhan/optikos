#![no_main]

use libfuzzer_sys::fuzz_target;
use optikos_core::codec::{
    decode_binary_frame, encode_binary_frame, encode_snapshot, FormatOptions, OutputFormat,
};
use optikos_core::snapshot::{CaptureScope, UiSnapshot};

fuzz_target!(|data: &[u8]| {
    // Exercise binary OPTK frame decoder on arbitrary/truncated/corrupted byte slices.
    let _ = decode_binary_frame::<UiSnapshot>(data);

    // Sanity check: empty snapshot encodes to binary frame and CompactDsl/Json without panicking.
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