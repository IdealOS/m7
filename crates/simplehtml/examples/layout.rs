//! The README's example: normalize an email's HTML, lay it out 600 pixels wide
//! and print what to draw. `cargo run -p simplehtml --example layout`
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
