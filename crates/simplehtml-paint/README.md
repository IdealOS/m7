# simplehtml-paint

A CPU painter for [simplehtml](https://crates.io/crates/simplehtml).

simplehtml lays a page out but never draws it. This crate does the drawing,
for programs with no GPU or that want the pixels in memory. A `Painter` does
two jobs, using one set of fonts so what it draws fits what it measured:

- it measures text for simplehtml's layout;
- it draws the layout's paint list into a
  [tiny-skia](https://crates.io/crates/tiny-skia) pixmap, shaping and
  rasterizing text with [cosmic-text](https://crates.io/crates/cosmic-text).

```rust
use simplehtml_paint::{encode_png, NoImages, Painter, View};

let doc = simplehtml::normalize("<h1>Hello</h1><p>From <b>simplehtml</b>.</p>");
let mut painter = Painter::new();
// 600 CSS pixels wide, at most 2000 tall, at 2x.
let view = View { scale: 2.0, ..View::default() };
let pixmap = painter.render(&doc, 600.0, 2000.0, &NoImages, view).unwrap();
std::fs::write("hello.png", encode_png(pixmap.as_ref())).unwrap();
```

`render` shows email the way mail apps do. It lays a page out at the view's
width; a page that can't be that narrow, such as a 600 px table in a 400 px
view, is laid out at its narrowest and drawn smaller to fit. To draw only part
of a page, or to scroll, call `layout` (or `fit`) and then `paint`.

## What it draws

It draws everything simplehtml's `PAINT.md` describes:

- fills with rounded corners;
- solid, dashed and dotted borders;
- dashed and dotted text decorations;
- text, with its letter spacing;
- pictures, stretched or repeated;
- nested clips.

Colours are blended in sRGB, as browsers do.

Pictures come from your `Images`. It is given a node and returns a decoded
`tiny_skia` pixmap. An image with no picture draws as a faint grey box.

## Fonts

- **With the `fonts` feature** (on by default), `Painter::new` uses the fonts
  from `simplehtml-fonts` and nothing else. They are metric-compatible with
  Arial, Times, Courier, Calibri, Cambria and Georgia, and Liberation stands
  in for the generic families. A page then draws the same on every machine.
- **Without it**, `Painter::new` uses the system's fonts.
- **`Painter::with_font_system`** draws with any fonts you load.

## Tests and timing

- **Golden pictures:** `tests/golden/` holds small pages that use every kind
  of paint, with their expected PNGs. Run the tests with `UPDATE_GOLDEN=1` to
  write the PNGs again.
- **The IdealOS compositor's snapshots:** the corpus pages it keeps pixel
  snapshots of are drawn here with its fonts and compared. They must match
  apart from anti-aliasing, within 1% of a page's pixels.
- **Timing:** `cargo run --release --example paint-timing` times layout and
  painting for every page in simplehtml's test corpus.

## Licence

MIT or Apache-2.0, at your option.
