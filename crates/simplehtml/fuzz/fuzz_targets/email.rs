//! Email-shaped HTML from a grammar ([`simplehtml_fuzz::email`]): layout
//! tables, inline styles, media queries and any display on anything.
#![no_main]

use libfuzzer_sys::arbitrary::Unstructured;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The widths come first, so the grammar can use the rest to the end.
    let mut u = Unstructured::new(data);
    let widths = simplehtml_fuzz::widths(&mut u);
    let Ok(html) = simplehtml_fuzz::email::html(&mut u) else { return };
    if std::env::var_os("FUZZ_SHOW").is_some() {
        eprintln!("{html}");
    }
    let doc = simplehtml::normalize(&html);
    simplehtml_fuzz::check(&doc, &widths, &|_| None);
});
