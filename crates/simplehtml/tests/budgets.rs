//! Budgets: what a large email costs. Mail keeps a tree of at most 512 KB on
//! an email, and the html-worker has 256 MB and 5 s; these keep well inside
//! them, with room for slower machines (the Pi 4 is several times slower than
//! a CI runner).

use std::time::Instant;

use simplehtml::layout::{FixedMeasure, layout};
use simplehtml::{Limits, normalize};

/// A newsletter of `n` stories, each a table row with styles, an image and links,
/// as marketing email is built.
fn newsletter(n: usize) -> String {
    let mut html = String::from(
        "<html><head><style>.story td{padding:12px;font:15px Arial,sans-serif}\
         .story h2{font:bold 18px Georgia,serif;margin:0 0 6px}.btn{background:#0f766e;color:#fff;padding:8px 14px}\
         @media (max-width:480px){.story td{display:block;width:100%!important}}</style></head>\
         <body style='margin:0;background:#eee'><table width='600' align='center' bgcolor='#ffffff'>",
    );
    for i in 0..n {
        html.push_str(&format!(
            "<tr class='story'><td width='200'><img src='https://news.example.com/img/{i}.jpg' width='180' height='120' alt='Story {i}'></td>\
             <td><h2>Story number {i}</h2><p style='margin:0 0 8px;color:#333'>Lorem ipsum dolor sit amet, consectetur \
             adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam.</p>\
             <a class='btn' href='https://news.example.com/story/{i}?utm_source=email&amp;utm_medium=newsletter'>Read more</a></td></tr>"
        ));
    }
    html.push_str("</table></body></html>");
    html
}

#[test]
fn a_large_newsletter_stays_within_budget() {
    let html = newsletter(400);
    assert!(html.len() > 180_000, "{}", html.len());
    let started = Instant::now();
    let doc = normalize(&html);
    let normalized = started.elapsed();
    doc.validate(&Limits::default()).unwrap();
    assert!(!doc.truncated, "400 stories fit the limits");
    let json = serde_json::to_vec(&doc).unwrap();
    // What Mail keeps: under its 512 KB, about the size of the HTML.
    assert!(json.len() < 512 * 1024, "{} bytes of tree for {} of HTML", json.len(), html.len());
    let started = Instant::now();
    let laid = layout(&doc, 600.0, &mut FixedMeasure, &|_| None);
    let laid_out = started.elapsed();
    assert_eq!(laid.links.len(), 400);
    // Generous: about 0.1 s each in a debug build on a laptop.
    assert!(normalized.as_secs_f32() < 3.0, "normalizing took {normalized:?}");
    assert!(laid_out.as_secs_f32() < 3.0, "layout took {laid_out:?}");
    eprintln!(
        "{} KB of HTML: {} nodes, {} styles, {} KB of tree; normalized in {normalized:?}, laid out in {laid_out:?}, {} paints",
        html.len() / 1024,
        doc.nodes.len(),
        doc.styles.len(),
        json.len() / 1024,
        laid.paints.len()
    );
}

#[test]
fn an_email_past_the_limits_is_cut_short_not_refused() {
    // More nodes than the limit allows: what fits is kept, and it says so.
    let doc = normalize(&newsletter(3000));
    doc.validate(&Limits::default()).unwrap();
    assert!(doc.truncated);
    assert!(doc.nodes.len() <= Limits::default().nodes);
}

#[test]
fn every_email_in_the_perf_corpus_normalizes_and_lays_out() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/perf");
    let mut n = 0;
    let mut most = 0.0f64;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let text = std::fs::read_to_string(&path).unwrap();
        let doc: simplehtml::Doc = match path.extension().and_then(|x| x.to_str()) {
            Some("html") => normalize(&text),
            Some("json") => serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display())),
            _ => continue,
        };
        doc.validate(&Limits::default()).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(!doc.truncated, "{}", path.display());
        let budget = simplehtml::layout::fuel_budget(&doc);
        for width in [320.0, 600.0, 1000.0] {
            let l = layout(&doc, width, &mut FixedMeasure, &|_| None);
            assert!(l.height > 0.0 && !l.paints.is_empty(), "{} at {width}", path.display());
            // Far from the depth limit and the fuel budget: hitting either
            // means a bug, not a big email.
            assert_eq!(l.cut_offs, 0, "{} at {width}", path.display());
            assert!(!l.truncated && l.fuel_used * 10 < budget, "{} at {width}", path.display());
            most = most.max(l.fuel_used as f64 / budget as f64);
        }
        n += 1;
    }
    assert_eq!(n, 25, "every email tools/gen-email-corpus writes, and the 15 ads");
    println!("most fuel any email used: {:.1}% of its budget", most * 100.0);
}

#[test]
fn floats_stay_cheap_however_many() {
    // A float as high as can be with paragraphs beside it, each of which
    // finds its lines' room; then thousands of floats side by side.
    let mut html = String::from("<div style='float:left;width:100px;height:99999px'></div>");
    for i in 0..2000 {
        html.push_str(&format!("<p>Paragraph {i} beside a tall float, with a few words to wrap.</p>"));
    }
    for i in 0..3000 {
        html.push_str(&format!(
            "<div style='float:left;width:{}px;height:{}px'>{i}</div>",
            10 + i % 7,
            5 + i % 11
        ));
    }
    let doc = normalize(&html);
    let started = Instant::now();
    let laid = layout(&doc, 600.0, &mut FixedMeasure, &|_| None);
    let laid_out = started.elapsed();
    assert!(laid.height >= 99999.0, "the page holds its floats: {}", laid.height);
    assert!(laid_out.as_secs_f32() < 3.0, "layout took {laid_out:?}");
}
