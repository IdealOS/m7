# simplehtml

A small, bounded HTML renderer for content you don't trust, such as email.
It turns HTML into a tree with computed styles, lays that tree out at any
width, and gives you a list of draw commands. Drawing them is up to you.

It was written for [IdealOS](https://github.com/IdealOS/m7). There it shows
mail, feed items, help pages and app store listings.

## What it does

The work comes in two stages, so the risky part can run in a sandbox:

1. **Normalize:** `simplehtml::normalize(html)` parses the HTML with
   html5ever. It keeps only the elements and CSS properties the renderer
   supports, resolves the cascade, and returns a `Doc`: a bounded tree of
   nodes with their computed styles. The bounds (`Limits`) cap nodes, depth,
   table cells, text, links and styles.
   - `@media` rules become up to four width bands, each with its own styles.
   - With the default `serde` feature, a `Doc` is plain data you can send
     from a sandboxed worker to the process that shows it.
   - Check a tree from another process with `Doc::validate` before laying it
     out.
2. **Lay out:** `layout::layout(&doc, width, &mut measure, &image_size)`
   lays the tree out at a width, in CSS pixels. It returns a `Layout`:
   - draw commands (`Paint`);
   - link rectangles and anchors;
   - an accessibility tree (`a11y`);
   - counters of the work done.

   Fonts come from you, through the four-method `Measure` trait.
   `FixedMeasure` is a stand-in for tests.

[PAINT.md](PAINT.md) describes every draw command, so you can write a painter
for a GPU, a CPU rasterizer, a PDF or a terminal.

## What it doesn't do, by design

- It runs no JavaScript, fetches nothing, and never writes HTML back out.
  The tree can only say what the renderer can show.
- Untrusted documents get block and inline flow, tables, floats, lists,
  images, borders, backgrounds, right-to-left text and media queries.
  First-party pages (`Profile::FirstParty`, for content that ships with your
  app) also get flexbox and buttons that send commands.
- There's no positioning, grid or forms beyond links.

## Example

```rust
use simplehtml::layout::{FixedMeasure, Paint, layout};

fn main() {
    let html = r#"<h1 style="color:#336">Hello</h1>
                  <p>Your <a href="https://example.com/order">order</a> has shipped.</p>"#;
    // Untrusted HTML, such as an email, becomes a bounded tree with computed
    // styles. Run this part in a sandbox if you like: the tree is plain data.
    let doc = simplehtml::normalize(html);
    // Lay it out 600 CSS pixels wide. FixedMeasure stands in for real fonts;
    // pass your own `Measure` to use yours. No pictures have sizes yet.
    let laid = layout(&doc, 600.0, &mut FixedMeasure, &|_| None);
    println!("{} x {} px, {} links", laid.width, laid.height, laid.links.len());
    for paint in &laid.paints {
        if let Paint::Text { x, y, text, font, .. } = paint {
            println!("text at ({x}, {y}), {} px: {text}", font.size);
        }
    }
}
```

`cargo run --example layout` runs it. `examples/dump.rs` prints a page's
tree.

## Your own link schemes

A first-party page's own links may use schemes you name, besides the web's.
IdealOS gives its help pages `app:`, `settings:` and `doc:`, for example:

```rust,ignore
let limits = Limits { link_schemes: &["app:"], ..Limits::of(Profile::FirstParty) };
let doc = simplehtml::normalize_profile_with(html, Profile::FirstParty, &limits);
```

Untrusted documents never get them.

## Features

- `serde` (default): `Serialize` and `Deserialize` for the tree, styles,
  paints and accessibility tree.

## Testing

`cargo test` normalizes and lays out more than 200 corpus pages at 360, 600
and 900 px, and compares them with checked-in text dumps:
- email templates and feed items;
- help pages and store listings.

Each page's source and licence is listed in `tests/corpus/*/SOURCES.tsv`.
`fuzz/` holds cargo-fuzz targets, and `bench/` holds instruction-count
benchmarks.

Rust 1.90 or newer.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you say otherwise, any
contribution you submit for inclusion is licensed the same way, without any
additional terms or conditions.
