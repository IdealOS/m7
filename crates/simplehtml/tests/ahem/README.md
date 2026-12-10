# Layout compared with Chrome, in Ahem

Each `NAME.html` is a small page covering one layout feature, with an `id` on each element whose box is compared. `NAME.json` is what Chrome measured: the border box of each element with an `id`, and the line boxes of each drawn text node. `node tools/css-conformance.ts --layout [PREFIX]` writes these files; run it after changing a page.

`tests/ahem.rs` lays each page out with `simplehtml::layout::AhemMeasure` and compares the result with Chrome's to within 1 px. `expectations.txt` says whether each page matches. When a page that was marked `pass` stops matching, or one marked `fail` starts matching, the test fails, so the count of matching pages can only go up. A feature lands together with its pages flipping to `pass`.

To see the failing pages next to Chrome's rendering, run `make html-compare ARGS="crates/simplehtml/tests/ahem"`. It lists them first, along with their reasons.

## Ahem

`Ahem.ttf` is the Ahem test font from [web-platform-tests](https://github.com/web-platform-tests/wpt/blob/master/fonts/Ahem.ttf). Every glyph in it, including the space, is a square 1em wide, 0.8em above the baseline and 0.2em below, so a layout depends only on font sizes. The font belongs to the public domain, and a CC0 waiver covers jurisdictions that don't recognize that. Its copyright notice says: "The Ahem font belongs to the public domain. In jurisdictions that do not recognize public domain ownership of these files, the following Creative Commons Zero declaration applies".
