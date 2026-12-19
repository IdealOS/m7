//! `make html-compare`: one page showing each HTML corpus case drawn by Chrome
//! beside the compositor's drawing of its simplehtml tree, most different
//! first, for judging a dump diff (or a whole feature) by eye.
//!
//!     html-compare [--width 600] [--out DIR] [--only PREFIX] [DIR...]
//!
//! Every `.html` under each DIR (by default `crates/simplehtml/tests/corpus`,
//! subdirectories included) is drawn `--width` pixels wide by both, and
//! `DIR/index.html` (by default `target/html-compare/index.html`) shows the two
//! pictures and where they differ. Cases are ordered by how different they
//! look: the mean difference in brightness of 4 by 4 pixel blocks, so a font's
//! shapes count for less than a box in the wrong place. Chrome is told it can't
//! reach any host, so neither side shows remote pictures. Where a directory has
//! an `expectations.txt` (as `crates/simplehtml/tests/ahem` does), the cases it
//! marks `fail: REASON` come first, with their reason.
//!
//! CHROME names the browser if it isn't in the usual place.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use compositor::headless::{self, Image};

const BLOCK: u32 = 4;

struct Case {
    name: String,
    html: PathBuf,
    /// Why it's expected to differ from Chrome, if its directory's
    /// `expectations.txt` says it is.
    fails: Option<String>,
}

/// The cases `dir/expectations.txt` marks `NAME: fail: REASON`, by name.
fn expected_failures(dir: &Path) -> std::collections::HashMap<String, String> {
    let text = std::fs::read_to_string(dir.join("expectations.txt")).unwrap_or_default();
    text.lines()
        .filter_map(|l| {
            let (name, outcome) = l.split_once(": ")?;
            Some((name.to_string(), outcome.strip_prefix("fail: ")?.to_string()))
        })
        .collect()
}

/// Every `.html` under `dir`, named by its path from `dir` without `.html`.
fn cases(dir: &Path, root: &Path, out: &mut Vec<Case>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    let fails = expected_failures(dir);
    for path in entries {
        if path.is_dir() {
            cases(&path, root, out);
        } else if path.extension().is_some_and(|e| e == "html") {
            let rel = path.strip_prefix(root).unwrap_or(&path).with_extension("");
            let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            let fails = fails.get(&stem).cloned();
            out.push(Case { name: rel.to_string_lossy().replace('\\', "/"), html: path, fails });
        }
    }
}

fn find_chrome() -> String {
    if let Ok(c) = std::env::var("CHROME") {
        return c;
    }
    let mac = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
    if Path::new(mac).exists() {
        return mac.into();
    }
    for name in ["google-chrome", "chromium", "chromium-browser"] {
        if Command::new("sh")
            .args(["-c", &format!("command -v {name}")])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return name.into();
        }
    }
    eprintln!("html-compare: Chrome not found: set CHROME to its path");
    std::process::exit(2);
}

/// Chrome's drawing of `html`, `width` wide and `height` tall, to `out`.
fn chrome_shot(chrome: &str, html: &Path, width: u32, height: u32, out: &Path) -> Result<(), String> {
    let profile = std::env::temp_dir()
        .join(format!("html-compare-{}-{}", std::process::id(), out.display()).replace(['/', '\\'], "_"));
    let _ = std::fs::remove_file(out);
    let url = format!("file://{}", html.canonicalize().map_err(|e| e.to_string())?.display());
    let r = Command::new(chrome)
        .args([
            "--headless=new",
            "--disable-gpu",
            "--hide-scrollbars",
            "--force-color-profile=srgb",
            "--force-device-scale-factor=1",
            // Nothing is fetched, as simplehtml fetches nothing.
            "--host-resolver-rules=MAP * ~NOTFOUND",
            &format!("--user-data-dir={}", profile.display()),
            &format!("--window-size={width},{height}"),
            &format!("--screenshot={}", out.display()),
            &url,
        ])
        .output()
        .map_err(|e| e.to_string());
    let _ = std::fs::remove_dir_all(&profile);
    let r = r?;
    // Chrome sometimes exits with an error after writing the picture (a
    // watchdog at teardown), so the picture is what counts.
    if !out.exists() {
        return Err(format!("{}: {}", r.status, String::from_utf8_lossy(&r.stderr)));
    }
    Ok(())
}

fn read_png(path: &Path) -> Result<Image, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut reader =
        png::Decoder::new(std::io::BufReader::new(file)).read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size().ok_or("no size")?];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let px = &buf[..info.buffer_size()];
    let pixels = match info.color_type {
        png::ColorType::Rgba => px.to_vec(),
        png::ColorType::Rgb => px.chunks(3).flat_map(|c| [c[0], c[1], c[2], 255]).collect(),
        t => return Err(format!("{}: a {t:?} PNG", path.display())),
    };
    Ok(Image { width: info.width, height: info.height, pixels })
}

/// `img` without the rows at its bottom that are all the colour of its last
/// pixel (the page's background below its content), keeping at least one.
fn trim(img: Image) -> Image {
    let row = (img.width * 4) as usize;
    let last = img.pixels[img.pixels.len() - 4..].to_vec();
    let mut h = img.height as usize;
    while h > 1 && img.pixels[(h - 1) * row..h * row].chunks(4).all(|p| p == last.as_slice()) {
        h -= 1;
    }
    Image { width: img.width, height: h as u32, pixels: img.pixels[..h * row].to_vec() }
}

fn luma(img: &Image, x: u32, y: u32) -> f32 {
    if x >= img.width || y >= img.height {
        return 255.0;
    }
    let [r, g, b, _] = img.pixel(x, y);
    0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32
}

/// How different `a` and `b` look, 0 to 100, and a picture of where: the mean
/// difference in brightness of `BLOCK`-pixel squares (past an image's end
/// counts as white), shown red over the pale page.
fn difference(a: &Image, b: &Image) -> (f32, Image) {
    let (w, h) = (a.width.max(b.width), a.height.max(b.height));
    let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    let mut blocks = vec![0.0f32; (bw * bh) as usize];
    for by in 0..bh {
        for bx in 0..bw {
            let (mut sa, mut sb) = (0.0, 0.0);
            for y in by * BLOCK..(by + 1) * BLOCK {
                for x in bx * BLOCK..(bx + 1) * BLOCK {
                    sa += luma(a, x, y);
                    sb += luma(b, x, y);
                }
            }
            blocks[(by * bw + bx) as usize] = (sa - sb).abs() / (BLOCK * BLOCK) as f32;
        }
    }
    let score = blocks.iter().sum::<f32>() / blocks.len() as f32 / 255.0 * 100.0;
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let d = blocks[((y / BLOCK) * bw + x / BLOCK) as usize] / 255.0;
            let pale = 255.0 - (255.0 - luma(a, x, y)) * 0.25;
            let mix = |to: f32| (pale + (to - pale) * (d * 3.0).min(1.0)) as u8;
            pixels.extend_from_slice(&[mix(230.0), mix(0.0), mix(0.0), 255]);
        }
    }
    (score, Image { width: w, height: h, pixels })
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

struct Row {
    name: String,
    fails: Option<String>,
    html: PathBuf,
    score: Option<f32>,
    file: String,
    note: String,
}

fn main() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let repo = repo.canonicalize().unwrap_or(repo);
    let mut width = 600;
    let mut out = repo.join("target/html-compare");
    let mut only = String::new();
    let mut dirs = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--width" => {
                width = args.next().and_then(|n| n.parse().ok()).filter(|&n| n > 0).expect("--width N")
            }
            "--out" => out = PathBuf::from(args.next().expect("--out DIR")),
            "--only" => only = args.next().expect("--only PREFIX"),
            s if s.starts_with('-') => {
                eprintln!("usage: html-compare [--width N] [--out DIR] [--only PREFIX] [DIR...] (not {s})");
                std::process::exit(2);
            }
            dir => dirs.push(PathBuf::from(dir)),
        }
    }
    if dirs.is_empty() {
        dirs.push(repo.join("crates/simplehtml/tests/corpus"));
    }
    let mut all = Vec::new();
    for dir in &dirs {
        cases(dir, dir, &mut all);
    }
    all.retain(|c| c.name.starts_with(&only));
    if all.is_empty() {
        eprintln!("html-compare: no .html cases");
        std::process::exit(2);
    }
    for sub in ["chrome", "simplehtml", "diff"] {
        std::fs::create_dir_all(out.join(sub)).expect("the output directory");
    }
    let chrome = find_chrome();
    let file_of = |name: &str| format!("{}.png", name.replace('/', "--"));

    // The compositor's drawings first (one GPU), then Chrome's, a few at once.
    let mut ours = Vec::new();
    for c in &all {
        let html = std::fs::read_to_string(&c.html).unwrap_or_else(|e| panic!("{}: {e}", c.html.display()));
        // Help pages and store listings as their embedders normalize them.
        let first_party = ["help/", "store/", "editor/"].iter().any(|e| c.name.starts_with(e));
        let profile =
            if first_party { simplehtml::Profile::FirstParty } else { simplehtml::Profile::Untrusted };
        let limits = simplehtml::Limits {
            link_schemes: &protocol::HTML_LINK_SCHEMES,
            image_schemes: &protocol::HTML_IMAGE_SCHEMES,
            ..simplehtml::Limits::of(profile)
        };
        let doc = serde_json::to_value(simplehtml::normalize_profile_with(&html, profile, &limits))
            .expect("a tree");
        let img = headless::html_page(&doc, width, headless::PAGE_MAX_HEIGHT);
        if let Ok(img) = &img {
            img.save_png(&out.join("simplehtml").join(file_of(&c.name))).expect("writes");
        }
        ours.push(img);
    }
    let jobs: Vec<(&Case, u32)> = all
        .iter()
        .zip(&ours)
        .map(|(c, ours)| {
            let tall = ours.as_ref().map_or(1000, |i| i.height);
            (c, (tall * 2).clamp(1200, headless::PAGE_MAX_HEIGHT))
        })
        .collect();
    let shots: Vec<Result<(), String>> = std::thread::scope(|s| {
        let handles: Vec<_> = jobs
            .chunks(jobs.len().div_ceil(4))
            .map(|chunk| {
                let (chrome, out, file_of) = (&chrome, &out, &file_of);
                s.spawn(move || {
                    let shot = |&(c, h): &(&Case, u32)| {
                        chrome_shot(chrome, &c.html, width, h, &out.join("chrome").join(file_of(&c.name)))
                    };
                    chunk.iter().map(shot).collect::<Vec<_>>()
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("a Chrome thread")).collect()
    });

    let mut rows = Vec::new();
    for ((c, ours), shot) in all.iter().zip(ours).zip(shots) {
        let file = file_of(&c.name);
        let (score, note) = match (ours, shot) {
            (Err(e), _) => (None, format!("simplehtml: {e}")),
            (_, Err(e)) => (None, format!("Chrome: {e}")),
            (Ok(ours), Ok(())) => match read_png(&out.join("chrome").join(&file)) {
                Ok(theirs) => {
                    let theirs = trim(theirs);
                    theirs.save_png(&out.join("chrome").join(&file)).expect("writes");
                    let (score, diff) = difference(&theirs, &ours);
                    diff.save_png(&out.join("diff").join(&file)).expect("writes");
                    let note = format!("Chrome {} px tall, simplehtml {} px", theirs.height, ours.height);
                    (Some(score), note)
                }
                Err(e) => (None, e),
            },
        };
        let note = match &c.fails {
            Some(why) => format!("expected to differ: {why} · {note}"),
            None => note,
        };
        println!("{}: {}", c.name, score.map_or_else(|| note.clone(), |s| format!("{s:.1}")));
        rows.push(Row {
            name: c.name.clone(),
            fails: c.fails.clone(),
            html: c.html.clone(),
            score,
            file,
            note,
        });
    }
    // Failures first (drawing failed, then expected to differ), then the most different.
    rows.sort_by(|a, b| {
        let key = |r: &Row| (r.score.is_none(), r.fails.is_some(), r.score.unwrap_or(0.0));
        let (ka, kb) = (key(a), key(b));
        kb.0.cmp(&ka.0).then(kb.1.cmp(&ka.1)).then(kb.2.total_cmp(&ka.2)).then_with(|| a.name.cmp(&b.name))
    });

    let mut page = String::new();
    let _ = write!(
        page,
        "<!DOCTYPE html><html><head><meta charset=utf-8><title>html-compare</title><style>\
         body{{font:14px system-ui,sans-serif;margin:16px;background:#f4f4f4}}\
         section{{background:#fff;margin:0 0 24px;padding:12px;border-radius:8px}}\
         h2{{font-size:16px;margin:0 0 4px}} .meta{{color:#666;margin:0 0 8px}}\
         .row{{display:flex;gap:12px;align-items:flex-start;overflow-x:auto}}\
         figure{{margin:0;flex:1 1 0;min-width:200px}} figcaption{{color:#666;font-size:12px}}\
         img{{border:1px solid #ccc;display:block;width:100%;max-width:{width}px}}\
         </style></head><body><h1>html-compare: Chrome and simplehtml at {width} px</h1>\
         <p>{} cases, most different first. Difference: mean brightness difference of {BLOCK}×{BLOCK} px blocks, 0–100.</p>",
        rows.len()
    );
    for r in &rows {
        let score = r.score.map_or("failed".to_string(), |s| format!("{s:.1}"));
        let src = r.html.canonicalize().unwrap_or(r.html.clone());
        let _ = write!(
            page,
            "<section id=\"{id}\"><h2>{name} — {score}</h2><p class=meta>{note} · <a href=\"file://{src}\">open the HTML</a></p>\
             <div class=row><figure><figcaption>Chrome</figcaption><img loading=lazy src=\"chrome/{file}\"></figure>\
             <figure><figcaption>simplehtml</figcaption><img loading=lazy src=\"simplehtml/{file}\"></figure>\
             <figure><figcaption>Difference</figcaption><img loading=lazy src=\"diff/{file}\"></figure></div></section>",
            id = escape(&r.name),
            name = escape(&r.name),
            note = escape(&r.note),
            src = escape(&src.display().to_string()),
            file = escape(&r.file),
        );
    }
    page.push_str("</body></html>\n");
    let index = out.join("index.html");
    std::fs::write(&index, page).expect("writes the page");
    println!("wrote {}", index.display());
}
