//! Layout compared with Chrome's: each page in `tests/ahem/` (`NAME.html`)
//! laid out with `AhemMeasure` at the width Chrome had, and compared with
//! what Chrome measured with every font made Ahem (`NAME.json`, written by
//! `node tools/css-conformance.ts --layout`, so this test needs no browser).
//! See `boxes` for how they're compared, and `expectations.txt` for which
//! pages match.

mod boxes;

use std::path::Path;

#[test]
fn layout_matches_chrome_as_expected() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ahem");
    let checked = boxes::check(&dir, true);
    println!("{} pages match Chrome, {} don't yet", checked.passing, checked.failing);
    assert!(checked.wrong.is_empty(), "\n{}", checked.wrong.join("\n"));
}
