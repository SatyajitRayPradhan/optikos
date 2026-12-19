#![no_main]

use libfuzzer_sys::fuzz_target;
use optikos_core::query::SelectorQuery;

fuzz_target!(|data: &[u8]| {
    if let Ok(input) = std::str::from_utf8(data) {
        let _ = SelectorQuery::parse(input);
    }
});