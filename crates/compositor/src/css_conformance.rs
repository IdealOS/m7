//! Browser conformance: the cases in `tests/css-conformance/cases.json`, each a box
//! with a `background`, drawn through a style sheet as an app's would be and
//! compared per pixel with headless Chromium's rendering of the same CSS
//! (`tools/css-conformance.ts` writes those references).
//!
//! Each channel may be off by [`TOLERANCE`]: both sides dither their gradients,
//! each by up to half a step. Pixels at a hard edge (a hard stop, where either
//! side may round a pixel's centre the other way) are masked. The cases are
//! opaque over an opaque page, so the compositor's linear-light blending, which
//! differs from browsers' sRGB blending everywhere, doesn't enter.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use protocol::{NodeKind, SceneOp};
use serde_json::{Value, json};

use crate::headless;
use crate::scene::{ROOT, Scene};
use crate::style::Sheet;

/// How far a channel may be from Chromium's.
const TOLERANCE: u8 = 2;
/// A neighbour this much different in any channel makes a pixel an edge.
const EDGE: u8 = 24;

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/css-conformance")
}

struct Case {
    name: String,
    background: String,
    w: u32,
    h: u32,
}

fn cases() -> Vec<Case> {
    let text = std::fs::read_to_string(dir().join("cases.json")).expect("cases.json");
    let list: Vec<Value> = serde_json::from_str(&text).expect("cases.json is a list");
    list.iter()
        .map(|c| {
            let s = |k: &str| c[k].as_str().unwrap_or_else(|| panic!("a case's {k}")).to_owned();
            let n = |k: &str, d: u32| c.get(k).and_then(Value::as_u64).map_or(d, |v| v as u32);
            Case { name: s("name"), background: s("background"), w: n("w", 160), h: n("h", 100) }
        })
        .collect()
}

/// Chromium's rendering of case `name`, as RGBA, and its size.
fn reference(name: &str) -> (Vec<u8>, u32, u32) {
    let path = dir().join("chromium").join(format!("{name}.png"));
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().expect("a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("a size")];
    let info = reader.next_frame(&mut buf).expect("a frame");
    let px = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        t => panic!("{name}: a {t:?} PNG"),
    };
    (rgba, info.width, info.height)
}

/// The case drawn by the compositor: a group styled `.case { background: ... }`.
fn draw(case: &Case) -> Result<Vec<u8>, String> {
    let css = format!(".case {{ background: {} }}", case.background);
    let sheet = Sheet::parse(&css).strict().map_err(|e| format!("{css}: {e}"))?;
    let mut scene = Scene::new();
    scene.set_system_edits(Some(Arc::new(sheet)));
    let props = json!({"x": 0, "y": 0, "w": case.w, "h": case.h, "class": "case"});
    scene.apply_all([
        SceneOp::Create { id: 1, kind: NodeKind::Group, props: props.as_object().unwrap().clone() },
        SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
    ]);
    headless::render(&scene.draw_list(), case.w, case.h, 1.0).map(|img| img.pixels)
}

/// Whether the pixel at `i` (of `w` by `h`) is at a hard edge in `px`.
fn edge(px: &[u8], w: u32, h: u32, i: usize) -> bool {
    let (x, y) = ((i as u32 % w) as i64, (i as u32 / w) as i64);
    let at = |x: i64, y: i64| &px[(y as usize * w as usize + x as usize) * 4..][..3];
    (-1..=1).flat_map(|dy| (-1..=1).map(move |dx| (dx, dy))).any(|(dx, dy)| {
        let (nx, ny) = (x + dx, y + dy);
        (0..w as i64).contains(&nx)
            && (0..h as i64).contains(&ny)
            && at(x, y).iter().zip(at(nx, ny)).any(|(a, b)| a.abs_diff(*b) > EDGE)
    })
}

/// How `got` compares with `want` (`w` by `h`): its worst channel, the pixels off
/// by more than [`TOLERANCE`], and the pixels masked as edges.
fn compare(got: &[u8], want: &[u8], w: u32, h: u32) -> (u8, usize, usize) {
    let (mut worst, mut off, mut masked) = (0u8, 0usize, 0usize);
    for i in 0..(w * h) as usize {
        if edge(want, w, h, i) {
            masked += 1;
            continue;
        }
        let d = (0..3).map(|c| got[i * 4 + c].abs_diff(want[i * 4 + c])).max().unwrap_or(0);
        worst = worst.max(d);
        off += usize::from(d > TOLERANCE);
    }
    (worst, off, masked)
}

#[test]
fn backgrounds_match_chromium() {
    let mut failures = Vec::new();
    let mut checked = 0;
    for case in cases() {
        let (want, w, h) = reference(&case.name);
        assert_eq!((w, h), (case.w, case.h), "{}: the reference is the case's size", case.name);
        let got = match draw(&case) {
            Ok(px) => px,
            Err(e) if e.contains("adapter") => return eprintln!("no GPU adapter: skipped ({e})"),
            Err(e) => panic!("{}: {e}", case.name),
        };
        let (worst, off, masked) = compare(&got, &want, w, h);
        // An edge mask over much of the box would hide a mismatch, not an edge.
        assert!(masked * 10 < (w * h) as usize, "{}: {masked} pixels masked as edges", case.name);
        eprintln!("{}: worst {worst}, {masked} masked", case.name);
        if off > 0 {
            failures
                .push(format!("{}: {off} pixels off by more than {TOLERANCE} (worst {worst})", case.name));
        }
        checked += 1;
    }
    assert!(
        failures.is_empty(),
        "{} of {checked} cases differ from Chromium:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The comparison isn't so loose that it passes anything: a gradient 3 degrees
/// off, or a stop 4% out, fails it.
#[test]
fn a_slightly_wrong_background_doesnt_match() {
    for (name, wrong) in [
        ("linear-45deg", "linear-gradient(48deg, #ffcc00, #0033cc)"),
        ("radial-at-percent", "radial-gradient(circle at 25% 79%, #f43f5e, #111827)"),
        ("linear-percent-stops", "linear-gradient(90deg, #000000 20%, #ff0000 44%, #ffffff 80%)"),
    ] {
        let (want, w, h) = reference(name);
        let case = Case { name: name.into(), background: wrong.into(), w, h };
        let got = match draw(&case) {
            Ok(px) => px,
            Err(e) => return eprintln!("no GPU adapter: skipped ({e})"),
        };
        let (worst, off, _) = compare(&got, &want, w, h);
        assert!(off > 100, "{wrong}: only {off} pixels off (worst {worst})");
    }
}
