//! weblite-worker itself (unsandboxed: the sandbox needs root): a page in, an
//! answer that passes its checks out.

use std::path::Path;

use weblited::worker::{Answer, Job, run};

fn worker() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_weblite-worker"))
}

fn job() -> Job {
    Job {
        url: "https://a.example/".into(),
        charset: None,
        plain: false,
        sheets: None,
        imports: Vec::new(),
        svg: false,
    }
}

#[test]
fn the_worker_asks_for_sheets_then_makes_a_tree() {
    let html = b"<link rel=stylesheet href=s.css><a href='x'>caf\xe9</a>";
    let asked = run(worker(), &job(), html, false).unwrap();
    assert_eq!(asked, Answer::Sheets(vec![Some("https://a.example/s.css".into())]));
    let with = Job { sheets: Some(vec![Some("a{color:red}".into())]), ..job() };
    let Answer::Page(doc) = run(worker(), &with, html, false).unwrap() else { panic!("asked again") };
    assert_eq!(doc.links, ["https://a.example/x"]);
}

#[test]
fn a_very_long_page_is_cut_short() {
    let html = "<p>Moon and <a href='Star'>stars</a> and planets and comets.</p>".repeat(100_000);
    let Answer::Page(doc) = run(worker(), &job(), html.as_bytes(), false).unwrap() else { panic!("asked") };
    assert!(doc.truncated);
}

#[test]
fn the_worker_draws_an_svg() {
    let svg =
        b"<svg xmlns='http://www.w3.org/2000/svg' width='30' height='20'><rect width='9' height='9'/></svg>";
    let drawn = |body: &[u8]| run(worker(), &Job { svg: true, ..job() }, body, false);
    let Answer::Picture(png) = drawn(svg).unwrap() else { panic!("no picture") };
    let checked = webimage::check(&png).unwrap();
    assert_eq!((checked.width, checked.height), (30, 20));
    assert!(drawn(b"<p>not one</p>").is_err());
}

/// Each shape used ten times by the next, ten deep: too much to draw.
#[test]
fn an_svg_that_never_ends_is_stopped() {
    let mut svg = String::from(
        "<svg xmlns='http://www.w3.org/2000/svg' width='9' height='9'><rect id='a0' width='9' height='9'/>",
    );
    for i in 1..=10 {
        let uses = format!("<use href='#a{}'/>", i - 1).repeat(10);
        svg.push_str(&format!("<g id='a{i}'>{uses}</g>"));
    }
    svg.push_str("</svg>");
    let started = std::time::Instant::now();
    assert!(run(worker(), &Job { svg: true, ..job() }, svg.as_bytes(), false).is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(8));
}
