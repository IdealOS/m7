//! Any bytes as HTML: normalized, then laid out and checked.
#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let html = String::from_utf8_lossy(data);
    let doc = simplehtml::normalize(&html);
    simplehtml_fuzz::check(&doc, &[1.0, 360.0, 600.0], &|_| None);
});
