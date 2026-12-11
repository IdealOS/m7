//! Any bytes as HTML: normalized, then laid out and checked.
#![no_main]

use libfuzzer_sys::fuzz_target;

const WIDTHS: [f32; 3] = [1.0, 360.0, 600.0];

fuzz_target!(|data: &[u8]| {
    let html = String::from_utf8_lossy(data);
    simplehtml_fuzz::show(|| html.to_string());
    simplehtml_fuzz::save_html("normalize", &html, &WIDTHS);
    let doc = simplehtml::normalize(&html);
    simplehtml_fuzz::check(&doc, &WIDTHS, &|_| None);
});
