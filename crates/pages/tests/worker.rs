//! `page-worker` itself, asked as printd asks it. (Being here, this also has `cargo test`
//! build the program, which printd's tests start.)

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};

use pages::Paper;
use pages::worker::{Done, Job, read, write};
use protocol::print::PrintPage;

/// What the worker answers to `page`, and the PDF after it.
fn ask(page: PrintPage) -> (Done, Vec<u8>) {
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_page-worker"))
        .stdin(Stdio::from(OwnedFd::from(theirs)))
        .spawn()
        .unwrap();
    write(&mut ours, &Job { page, paper: Paper::LETTER, pictures: Vec::new() }).unwrap();
    ours.flush().unwrap();
    let done: Done = read(&mut ours).unwrap();
    let mut pdf = Vec::new();
    ours.read_to_end(&mut pdf).unwrap();
    assert!(child.wait().unwrap().success());
    (done, pdf)
}

#[test]
fn the_worker_answers_with_a_pdf_or_why_not() {
    let text = "A line.\n".repeat(150);
    let (done, pdf) = ask(PrintPage { title: "Lines".into(), text: Some(text), ..PrintPage::default() });
    assert_eq!(done.error, None);
    assert!(done.pages > 1, "{} pages", done.pages);
    assert_eq!(done.len, pdf.len() as u64);
    assert!(pdf.starts_with(b"%PDF-"));

    let html = Some(serde_json::json!({"nodes": 1}));
    let (done, pdf) = ask(PrintPage { html, ..PrintPage::default() });
    assert!(done.error.is_some() && pdf.is_empty());
}
