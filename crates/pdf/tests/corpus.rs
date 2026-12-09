//! Real PDFs from the corpus in `tests/corpus` (see its README): each opens, every
//! page draws something and most have text, page 1 reads as it should, and a few
//! pages match pictures taken when they were last checked by eye.
//!
//! `UPDATE_GOLDEN=1 cargo test -p pdf --test corpus` writes the pictures again;
//! look at the new ones before committing them.

use pdf::Document;
use std::fs::File;
use std::path::{Path, PathBuf};

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus")
}

fn open(name: &str) -> Document {
    Document::open(std::fs::read(corpus().join(name)).unwrap()).unwrap()
}

/// What each corpus file should be: its name, page count, and words on page 1.
const FILES: &[(&str, usize, &[&str])] = &[
    (
        "naturalistic-programming.pdf",
        52,
        &["A Model for Naturalistic Programming", "Abstract:", "Controlled Natural English"],
    ),
    (
        "smalltalk-evolution-excerpt.pdf",
        8,
        &["The Evolution of Smalltalk", "From Smalltalk-72 through Squeak", "DANIEL INGALLS"],
    ),
];

#[test]
fn every_pdf_in_the_corpus_is_listed() {
    let mut on_disk: Vec<String> = std::fs::read_dir(corpus())
        .unwrap()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.ends_with(".pdf"))
        .collect();
    on_disk.sort();
    let mut listed: Vec<&str> = FILES.iter().map(|f| f.0).collect();
    listed.sort();
    assert_eq!(on_disk, listed, "add new corpus files to FILES (and the README)");
}

#[test]
fn every_page_draws_and_most_have_text() {
    for &(name, pages, _) in FILES {
        let doc = open(name);
        assert_eq!(doc.page_count(), pages, "{name}'s pages");
        let mut with_text = 0;
        for i in 0..pages {
            let (w, h, rgba) = doc.render(i, 160, 400).unwrap_or_else(|| panic!("{name} page {}", i + 1));
            let inked = rgba.as_chunks::<4>().0.iter().filter(|p| p[..3].iter().any(|&c| c < 200)).count();
            assert!(inked * 500 > (w * h) as usize, "{name} page {} is blank", i + 1);
            with_text += usize::from(doc.page_text(i).is_some_and(|t| t.split_whitespace().count() > 20));
        }
        assert!(with_text * 10 >= pages * 9, "{name}: only {with_text} of {pages} pages have text");
    }
}

#[test]
fn page_one_reads_as_it_should() {
    for &(name, _, phrases) in FILES {
        // Lines are joined with spaces, since where a line breaks is the layout's
        // business, not the text's.
        let text = open(name).page_text(0).unwrap().replace('\n', " ");
        for p in phrases {
            assert!(text.contains(p), "{name} page 1 has no {p:?}:\n{text}");
        }
    }
}

#[test]
fn pages_look_as_they_did() {
    for (name, page, golden) in [
        ("naturalistic-programming.pdf", 0, "naturalistic-1.png"),
        ("naturalistic-programming.pdf", 8, "naturalistic-9.png"),
        ("smalltalk-evolution-excerpt.pdf", 0, "smalltalk-1.png"),
        ("smalltalk-evolution-excerpt.pdf", 1, "smalltalk-2.png"),
    ] {
        let (w, h, rgba) = open(name).render(page, 400, 800).unwrap();
        check(golden, w, h, &rgba);
    }
}

/// Compare with `tests/corpus/golden/NAME`, allowing small anti-aliasing
/// differences (as pdfd's tests do), or write it with `UPDATE_GOLDEN`.
fn check(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let path = corpus().join("golden").join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut enc = png::Encoder::new(File::create(&path).unwrap(), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut want).unwrap();
    assert_eq!((info.width, info.height), (width, height), "{name}'s size");
    let (mut off, mut worst) = (0, 0);
    for (a, b) in rgba.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0) {
        let d = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        worst = worst.max(d);
        off += usize::from(d > 0);
    }
    let pixels = (width * height) as usize;
    assert!(worst <= 24 && off * 200 <= pixels, "{name}: {off} of {pixels} pixels differ, by up to {worst}");
}
