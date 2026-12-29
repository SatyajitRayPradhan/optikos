//! Fuzz target for `optikos_core::query::SelectorQuery::parse`.
//!
//! Exercises the selector parser against arbitrary valid UTF-8 strings to verify that
//! malformed queries, unexpected tokens, deep nesting, or unusual Unicode inputs return
//! errors cleanly without panicking, hanging, or triggering excessive allocations.
//!
//! Run with:
//! `cargo +nightly fuzz run selector_parse`

#![no_main]

use libfuzzer_sys::fuzz_target;
use optikos_core::query::SelectorQuery;

fuzz_target!(|data: &[u8]| {
    // Only feed valid UTF-8 into the string-based selector parser; invalid byte sequences
    // are discarded by `from_utf8`.
    if let Ok(input) = std::str::from_utf8(data) {
        let _ = SelectorQuery::parse(input);
    }
});