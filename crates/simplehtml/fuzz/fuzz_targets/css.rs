//! Any text as CSS: the input up to its first NUL as a style sheet, the rest
//! as an inline `style` attribute, on a page with the elements email uses.
#![no_main]

use libfuzzer_sys::fuzz_target;

const PAGE: [&str; 3] = [
    "<html><head><style>",
    "</style></head><body><div class=a style=\"",
    "\"><p class=b>Some <span class=c>text</span> to <a href=\"https://example.com/\">lay out</a>.</p>\
     <table class=d><tr><td class=a>one</td><td width=\"50%\">two <img src=\"cid:x\" width=20></td></tr></table>\
     <ul><li>item</li></ul></div></body></html>",
];

const WIDTHS: [f32; 4] = [1.0, 360.0, 600.0, 900.0];

fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let (sheet, inline) = text.split_once('\0').unwrap_or((&text, ""));
    // Quotes would end the attribute: the inline part is a declaration list.
    let inline = inline.replace('"', "'");
    let html = format!("{}{sheet}{}{inline}{}", PAGE[0], PAGE[1], PAGE[2]);
    simplehtml_fuzz::show(|| html.clone());
    simplehtml_fuzz::save_html("css", &html, &WIDTHS);
    let doc = simplehtml::normalize(&html);
    simplehtml_fuzz::check(&doc, &WIDTHS, &|_| None);
});
