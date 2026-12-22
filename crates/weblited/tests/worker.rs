//! weblite-worker itself (unsandboxed: the sandbox needs root): a page in, an
//! answer that passes its checks out.

use std::path::Path;

use weblited::worker::{Answer, Job, run};

fn worker() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_weblite-worker"))
}

fn job() -> Job {
    Job { url: "https://a.example/".into(), charset: None, plain: false, sheets: None }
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
