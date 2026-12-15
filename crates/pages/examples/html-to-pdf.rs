//! `html-to-pdf IN.html OUT.pdf [--a4]`: an HTML file as it would be printed, to look at.
//! A picture named by a relative path is read from beside the file.

use std::path::Path;

use pages::{Paper, Pictures};
use protocol::print::PrintPage;
use simplehtml::{ImageSrc, Kind};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [from, to, rest @ ..] = args.as_slice() else {
        eprintln!("usage: html-to-pdf IN.html OUT.pdf [--a4]");
        std::process::exit(2);
    };
    let html = std::fs::read_to_string(from).expect("reading the HTML");
    let doc = simplehtml::normalize(&html);
    let dir = Path::new(from).parent().unwrap_or(Path::new("."));
    let mut pictures = Pictures::new();
    for n in &doc.nodes {
        if let Kind::Image(simplehtml::Image { src: ImageSrc::Relative(p), .. }) = &n.kind
            && let Ok(bytes) = std::fs::read(dir.join(p))
        {
            pictures.insert(p.to_ascii_lowercase(), bytes);
        }
    }
    let page = PrintPage {
        title: doc.title.clone().unwrap_or_else(|| "Page".into()),
        html: Some(serde_json::to_value(&doc).expect("a tree is JSON")),
        ..PrintPage::default()
    };
    let paper = if rest.iter().any(|a| a == "--a4") {
        Paper { width: 595.28, height: 841.89 }
    } else {
        Paper::LETTER
    };
    let made = pages::make(page, &pictures, paper, &mut osfonts::system()).expect("making the PDF");
    std::fs::write(to, made.pdf).expect("writing the PDF");
    println!("{} pages", made.pages);
}
