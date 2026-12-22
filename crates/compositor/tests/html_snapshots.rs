//! Pixel snapshots of HTML pages: each corpus or stress page listed in
//! `tests/html-snapshots/pages.txt` drawn 600 px wide as Mail's pane draws it
//! (`headless::html_page`, its top 800 px), and compared with
//! `tests/html-snapshots/EMBEDDER--NAME.png`. This catches drawing bugs that
//! the layout dumps can't see: clipping, borders, baselines, zoom.
//!
//! As in `css_conformance`, each channel may be off by [`TOLERANCE`], and
//! pixels at a hard edge in either picture are masked, where a renderer may
//! round a pixel the other way.
//!
//! The pictures are drawn on Mesa's software Vulkan (lavapipe), as in CI's
//! html-snapshots job, which runs this with `HTML_SNAPSHOTS=require`. Elsewhere
//! (another GPU, or none) the test skips itself unless that variable is set,
//! since a GPU's anti-aliasing differs. On a mismatch, the expected, actual
//! and difference pictures go to `target/html-snapshots/`, which CI keeps as
//! the run's `html-snapshots` artifact. To accept a change, run with
//! `UPDATE_SNAPSHOTS=1` on lavapipe, or take the actual pictures from that
//! artifact.

use std::path::{Path, PathBuf};

use compositor::headless::{self, Image, Offscreen};

const WIDTH: u32 = 600;
const HEIGHT: u32 = 800;
/// How far a channel may be from the snapshot's.
const TOLERANCE: u8 = 2;
/// A neighbour this much different in any channel makes a pixel an edge.
const EDGE: u8 = 24;

fn here() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn pages() -> Vec<String> {
    let list = std::fs::read_to_string(here().join("tests/html-snapshots/pages.txt")).unwrap();
    list.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect()
}

fn read_png(path: &Path) -> Option<Image> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let px = &buf[..info.buffer_size()];
    let pixels = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        _ => return None,
    };
    Some(Image { width: info.width, height: info.height, pixels })
}

/// Whether the pixel at `x`, `y` differs from a neighbour by `EDGE` or more.
fn edge(img: &Image, x: u32, y: u32) -> bool {
    let p = img.pixel(x, y);
    let near = [(-1i32, 0i32), (1, 0), (0, -1), (0, 1)];
    near.iter().any(|&(dx, dy)| {
        let (nx, ny) = (x as i32 + dx, y as i32 + dy);
        if nx < 0 || ny < 0 || nx >= img.width as i32 || ny >= img.height as i32 {
            return false;
        }
        let q = img.pixel(nx as u32, ny as u32);
        p.iter().zip(q).any(|(a, b)| a.abs_diff(b) >= EDGE)
    })
}

/// The pixels that differ by more than the tolerance and aren't at an edge in
/// either picture, and a picture of them: red where they differ, the expected
/// picture faded elsewhere. None for pictures of different sizes.
fn differences(expected: &Image, actual: &Image) -> Option<(usize, Image)> {
    if (expected.width, expected.height) != (actual.width, actual.height) {
        return None;
    }
    let mut bad = 0;
    let mut pixels = Vec::with_capacity(expected.pixels.len());
    for y in 0..expected.height {
        for x in 0..expected.width {
            let (e, a) = (expected.pixel(x, y), actual.pixel(x, y));
            let off = e.iter().zip(a).any(|(p, q)| p.abs_diff(q) > TOLERANCE);
            if off && !edge(expected, x, y) && !edge(actual, x, y) {
                bad += 1;
                pixels.extend_from_slice(&[255, 0, 0, 255]);
            } else {
                pixels.extend(e[..3].iter().map(|&c| 255 - (255 - c) / 4));
                pixels.push(255);
            }
        }
    }
    Some((bad, Image { width: expected.width, height: expected.height, pixels }))
}

#[test]
fn html_pages_draw_as_their_snapshots() {
    let required = std::env::var("HTML_SNAPSHOTS").is_ok_and(|v| v == "require");
    let update = std::env::var_os("UPDATE_SNAPSHOTS").is_some();
    let adapter = match Offscreen::new(1, 1, wgpu::TextureFormat::Rgba8UnormSrgb) {
        Ok(o) => o.adapter,
        Err(e) if !required => return eprintln!("skipped: no GPU ({e})"),
        Err(e) => panic!("HTML_SNAPSHOTS=require, but there's no GPU: {e}"),
    };
    // lavapipe's adapter is named for llvmpipe, the Mesa driver it shares.
    if !adapter.name.contains("llvmpipe") && !required {
        return eprintln!("skipped: the snapshots are lavapipe's, this is {}", adapter.name);
    }
    let fixtures = here().join("../../fixtures/html");
    let snapshots = here().join("tests/html-snapshots");
    let out = here().join("../../target/html-snapshots");
    let mut wrong = Vec::new();
    for page in pages() {
        // A corpus page, or a stress page (fixtures/html/stress).
        let dir = if page.starts_with("stress/") { fixtures.clone() } else { fixtures.join("corpus") };
        let html = std::fs::read_to_string(dir.join(format!("{page}.html")))
            .unwrap_or_else(|e| panic!("pages.txt names {page}: {e}"));
        // Help pages, store listings and Markdown previews as their
        // embedders normalize them.
        let first_party = ["help/", "store/", "editor/", "stress/"].iter().any(|e| page.starts_with(e));
        let profile =
            if first_party { simplehtml::Profile::FirstParty } else { simplehtml::Profile::Untrusted };
        let limits = simplehtml::Limits {
            link_schemes: &protocol::HTML_LINK_SCHEMES,
            image_schemes: &protocol::HTML_IMAGE_SCHEMES,
            ..simplehtml::Limits::of(profile)
        };
        let doc = serde_json::to_value(simplehtml::normalize_profile_with(&html, profile, &limits)).unwrap();
        let actual = headless::html_page(&doc, WIDTH, HEIGHT).unwrap_or_else(|e| panic!("{page}: {e}"));
        let file = page.replace('/', "--");
        let path = snapshots.join(format!("{file}.png"));
        if update {
            actual.save_png(&path).unwrap();
            continue;
        }
        let expected = read_png(&path);
        let verdict = match &expected {
            None => Some(("no snapshot".to_string(), None)),
            Some(e) => match differences(e, &actual) {
                None => Some((
                    format!("{}x{} now, {}x{} before", actual.width, actual.height, e.width, e.height),
                    None,
                )),
                Some((0, _)) => None,
                Some((n, diff)) => Some((format!("{n} pixels differ"), Some(diff))),
            },
        };
        if let Some((why, diff)) = verdict {
            std::fs::create_dir_all(&out).unwrap();
            actual.save_png(&out.join(format!("{file}-actual.png"))).unwrap();
            if let Some(e) = &expected {
                e.save_png(&out.join(format!("{file}-expected.png"))).unwrap();
            }
            if let Some(d) = diff {
                d.save_png(&out.join(format!("{file}-diff.png"))).unwrap();
            }
            wrong.push(format!("{page}: {why}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "drawn on {}: {} pages differ from their snapshots (pictures in target/html-snapshots/):\n{}",
        adapter.name,
        wrong.len(),
        wrong.join("\n")
    );
}
