//! `demo-content [--force] DIR`: write the demo library into DIR, for starting
//! the system with something in it (`make demo`, and images built with
//! `DEMO=1 tools/build-image`).
//!
//! DIR gets `Music` (eight MP3s on two albums, tagged, with covers), `Photos`
//! (twelve JPEG landscapes with EXIF dates), `Documents` (seven Markdown files
//! and three PDFs), `feeds.txt` (RSS feeds for the demo to subscribe to) and
//! `LICENSE.md`. Every file is made here: the songs are
//! synthesized, the pictures painted from noise, the PDFs written byte by byte
//! and the Markdown kept in `content/`, so the repository holds no media and the
//! whole library is CC0. The mail comes from `maild --fake`.
//!
//! The same program writes the same library every time. A DIR already holding
//! this version's library is left as it is unless `--force`.

// Pixels and samples read more plainly by index.
#![allow(clippy::needless_range_loop)]

mod music;
mod pdf;
mod photos;
mod raster;

use std::path::Path;

/// Bumped whenever what's written changes, so old copies are written again.
const VERSION: &str = "3";
const STAMP: &str = ".demo-content-version";

/// RSS feeds the demo subscribes to (`feeds.txt`, read by `tools/run-hosted
/// --demo` and the image's `import-demo`): what Feeds shows, fetched live by
/// feedd, so their stories belong to their publishers, not to this library.
/// RSS only: feedd doesn't read Atom yet.
const FEEDS: &[(&str, &str)] = &[
    ("https://xkcd.com/rss.xml", "xkcd"),
    ("https://feeds.bbci.co.uk/news/rss.xml", "BBC News"),
    ("https://www.nasa.gov/news-release/feed/", "NASA News Releases"),
    ("https://feeds.npr.org/1001/rss.xml", "NPR News"),
];

/// The Markdown documents: their paths under `Documents`, and their text.
const MARKDOWN: &[(&str, &str)] = &[
    ("Welcome to the Demo.md", include_str!("../content/Documents/Welcome to the Demo.md")),
    ("Reading List.md", include_str!("../content/Documents/Reading List.md")),
    ("Notes/Weekly Planning.md", include_str!("../content/Documents/Notes/Weekly Planning.md")),
    ("Notes/Trip to the Coast.md", include_str!("../content/Documents/Notes/Trip to the Coast.md")),
    (
        "Notes/Meeting Notes 2026-11-18.md",
        include_str!("../content/Documents/Notes/Meeting Notes 2026-11-18.md"),
    ),
    ("Recipes/Tomato Soup.md", include_str!("../content/Documents/Recipes/Tomato Soup.md")),
    ("Projects/Garden Shed Plan.md", include_str!("../content/Documents/Projects/Garden Shed Plan.md")),
];

const LICENSE: &str = "# The Ideal OS demo library

Every file here was made by the `demo-content` program in the Ideal OS
repository (crates/demo-content): the songs in Music are synthesized and
encoded by it, the pictures in Photos are painted by it from noise, the PDFs in
Documents are written by it, and the Markdown documents were written for it.
None of it is taken from anywhere else, and none of it is anyone's real data.
The people, places, bands and companies in it are made up.

feeds.txt only names RSS feeds for the demo to subscribe to. Their stories are
fetched from their publishers when the demo runs, and belong to them: they are
not part of this library, and CC0 doesn't cover them.

To the extent possible under law, the Ideal OS authors have waived all
copyright and related or neighboring rights to this library, under CC0 1.0
Universal: https://creativecommons.org/publicdomain/zero/1.0/
";

fn main() {
    let mut force = false;
    let mut dir = None;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--force" => force = true,
            a if a.starts_with('-') => usage(),
            a => dir = Some(a.to_owned()),
        }
    }
    let Some(dir) = dir else { usage() };
    if let Err(e) = run(Path::new(&dir), force) {
        eprintln!("demo-content: {e}");
        std::process::exit(1);
    }
}

fn usage() -> ! {
    eprintln!("usage: demo-content [--force] DIR");
    std::process::exit(2);
}

fn run(dir: &Path, force: bool) -> std::io::Result<()> {
    let stamp = dir.join(STAMP);
    if !force && std::fs::read_to_string(&stamp).is_ok_and(|v| v.trim() == VERSION) {
        println!("demo-content: {} is up to date", dir.display());
        return Ok(());
    }
    for sub in ["Music", "Photos", "Documents"] {
        match std::fs::remove_dir_all(dir.join(sub)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    let _ = std::fs::remove_file(&stamp);
    std::fs::create_dir_all(dir)?;
    let songs = music::write(&dir.join("Music"))?;
    let pictures = photos::write(&dir.join("Photos"))?;
    let documents = dir.join("Documents");
    for (path, text) in MARKDOWN {
        let path = documents.join(path);
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(path, text)?;
    }
    let pdfs = pdf::write(&documents)?;
    std::fs::write(dir.join("LICENSE.md"), LICENSE)?;
    std::fs::write(dir.join("feeds.txt"), feeds_txt())?;
    std::fs::write(&stamp, format!("{VERSION}\n"))?;
    println!(
        "demo-content: {songs} songs, {pictures} photos, {} documents in {}",
        MARKDOWN.len() + pdfs,
        dir.display()
    );
    Ok(())
}

/// One feed's address a line, then its name; `#` starts a comment.
fn feeds_txt() -> String {
    let mut s = String::from("# RSS feeds the demo subscribes to: one address a line, then its name.\n");
    for (url, name) in FEEDS {
        s.push_str(&format!("{url} {name}\n"));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdfs_open_with_their_pages_text_and_outline() {
        for (bytes, pages, words) in [
            (pdf::quick_start(), 3, "demo mode"),
            (pdf::trail_guide(), 2, "Cedar Summit"),
            (pdf::invoice(), 1, "$2,862.00"),
        ] {
            let doc = ::pdf::Document::open(bytes).expect("a PDF");
            assert_eq!(doc.page_count(), pages);
            let text: String = (0..pages).filter_map(|i| doc.page_text(i)).collect::<Vec<_>>().join("\n");
            assert!(text.contains(words), "{words:?} not in {text:?}");
            assert_eq!(doc.outline(10).len(), pages, "a bookmark a page");
            let (_, _, rgba) = doc.render(0, 300, 400).expect("page 1 draws");
            assert!(rgba.chunks(4).any(|p| p[0] < 128), "something dark is drawn");
        }
    }

    #[test]
    fn songs_are_mp3_a_decoder_reads() {
        let mp3 = music::mp3(&music::sample_song());
        let mut decoder = rusty_mp3::Mp3Decoder::new();
        decoder.push(&mp3);
        decoder.flush();
        let mut samples = 0;
        let mut loudest = 0.0f32;
        while let Ok(frame) = decoder.next_frame() {
            assert_eq!(frame.channels, 2);
            samples += frame.samples.len();
            loudest = frame.samples.iter().fold(loudest, |a, s| a.max(s.abs()));
        }
        assert!(samples > 44_100 * 2 * 3, "about four seconds: {samples}");
        assert!(loudest > 0.05, "not silence: {loudest}");
    }

    #[test]
    fn photos_say_when_they_were_taken() {
        let jpeg = photos::sample_jpeg();
        let exif = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(&jpeg)).expect("EXIF");
        let taken = exif.get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY).expect("a date");
        assert_eq!(taken.display_value().to_string(), "2026-03-14 06:42:10");
    }

    #[test]
    fn feeds_are_https_one_a_line() {
        let text = feeds_txt();
        let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines.len(), FEEDS.len());
        for l in lines {
            assert!(l.starts_with("https://") && !l.split_whitespace().next().unwrap().contains(' '), "{l}");
        }
    }

    #[test]
    fn a_second_run_leaves_the_library_alone() {
        let dir = std::env::temp_dir().join(format!("demo-content-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(STAMP), format!("{VERSION}\n")).unwrap();
        run(&dir, false).unwrap();
        assert!(!dir.join("Music").exists(), "nothing written over an up-to-date library");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
