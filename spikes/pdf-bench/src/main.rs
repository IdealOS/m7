//! Spike H: can hayro, a PDF renderer in pure Rust, draw and read PDFs on the Pi 4?
//!
//! ```text
//! pdf-bench bench FILE...            time opening and rendering, at 1x and 2x; peak memory
//!     [--width PX] [--pages N] [--threads N]
//! pdf-bench render FILE PAGE WIDTH OUT.png   one page, WIDTH pixels wide
//! pdf-bench text FILE [PAGE]         the words on a page, in reading order, with boxes
//! pdf-bench sweep TIMEOUT_S FILE...  page 1 of each file in a child process: ok, error,
//!                                    crash or timeout (what a sandboxed worker would see)
//! ```
//!
//! Every command prints Markdown, so runs on the Mac, in QEMU and on the Pi compare.

mod text;

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::WHITE;
use hayro::{RenderCache, RenderSettings};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let rest = &args.get(1..).unwrap_or_default();
    match args.first().map(String::as_str) {
        Some("bench") => bench(rest),
        Some("render") if rest.len() == 4 => {
            let width: u32 = rest[2].parse().expect("WIDTH");
            let page: usize = rest[1].parse().expect("PAGE");
            let pdf = open(&rest[0]).unwrap_or_else(|e| die(&e));
            let (w, h, rgba) = render(&pdf, page - 1, width).unwrap_or_else(|| die("no such page"));
            write_png(&rest[3], w, h, &rgba);
        }
        Some("text") if !rest.is_empty() => {
            let pdf = open(&rest[0]).unwrap_or_else(|e| die(&e));
            let page: usize = rest.get(1).map_or(1, |p| p.parse().expect("PAGE"));
            let lines = text::page_lines(&pdf, page - 1).unwrap_or_else(|| die("no such page"));
            for l in &lines {
                println!("{:7.1} {:7.1} {:6.1} {:5.1}  {}", l.x0, l.y0, l.x1 - l.x0, l.y1 - l.y0, l.text);
            }
        }
        Some("sweep") if rest.len() >= 2 => sweep(rest[0].parse().expect("TIMEOUT_S"), &rest[1..]),
        _ => die("usage: pdf-bench bench|render|text|sweep … (see the source)"),
    }
}

fn die(msg: &str) -> ! {
    eprintln!("pdf-bench: {msg}");
    std::process::exit(2)
}

fn open(path: &str) -> Result<Pdf, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    Pdf::new(Arc::new(bytes)).map_err(|e| format!("{path}: {e:?}"))
}

/// Page `index` drawn `width` pixels wide on white: (width, height, RGBA).
fn render(pdf: &Pdf, index: usize, width: u32) -> Option<(u32, u32, Vec<u8>)> {
    let page = pdf.pages().get(index)?;
    let cache = RenderCache::new();
    let (pw, _) = page.render_dimensions();
    let scale = width as f32 / pw;
    let settings = RenderSettings { x_scale: scale, y_scale: scale, bg_color: WHITE, ..Default::default() };
    let pixmap = hayro::render(page, &cache, &InterpreterSettings::default(), &settings);
    let (w, h) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    Some((w, h, pixmap.data_as_u8_slice().to_vec()))
}

fn write_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("create PNG"));
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut wr| wr.write_image_data(rgba)).expect("write PNG");
}

/// This process's peak resident memory, in MB (Linux only).
fn peak_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|l| l.starts_with("VmHWM:"))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * p).round() as usize]
}

fn bench(args: &[String]) {
    let mut width = 1000u32;
    let mut max_pages = 20usize;
    let mut threads = 4usize;
    let mut files = Vec::new();
    let mut child = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--width" => width = it.next().and_then(|v| v.parse().ok()).expect("--width PX"),
            "--pages" => max_pages = it.next().and_then(|v| v.parse().ok()).expect("--pages N"),
            "--threads" => threads = it.next().and_then(|v| v.parse().ok()).expect("--threads N"),
            "--child" => child = true,
            f => files.push(f.to_string()),
        }
    }
    if !child {
        // Each file in a process of its own, so its peak memory is its own.
        let me = std::env::current_exe().expect("own path");
        println!(
            "Pages {width} px wide (1x) and {} px (2x); at most {max_pages} pages a file, spread through it.\n",
            width * 2
        );
        println!(
            "| File | Pages | Open ms | 1x p50 ms | 1x max ms | 2x p50 ms | 2x max ms | {threads} threads, pages/s at 1x | Text ms/page | Peak MB |"
        );
        println!("| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |");
        for f in &files {
            let out = Command::new(&me)
                .args(["bench", "--child", "--width", &width.to_string(), "--pages", &max_pages.to_string()])
                .args(["--threads", &threads.to_string(), f])
                .output()
                .expect("spawn");
            let name = f.rsplit('/').next().unwrap_or(f);
            match out.status.success() {
                true => print!("{}", String::from_utf8_lossy(&out.stdout)),
                false => println!("| {name} | crashed: {} | | | | | | | | |", out.status),
            }
        }
        return;
    }
    for f in &files {
        let name = f.rsplit('/').next().unwrap_or(f);
        let t = Instant::now();
        let pdf = match open(f) {
            Ok(p) => p,
            Err(e) => {
                println!("| {name} | – | failed: {} | | | | | | | |", e.replace('|', "/"));
                continue;
            }
        };
        let open_ms = ms(t.elapsed());
        let n = pdf.pages().len();
        let step = n.div_ceil(max_pages).max(1);
        let picks: Vec<usize> = (0..n).step_by(step).collect();
        let time = |w: u32| {
            let mut v: Vec<f64> = picks
                .iter()
                .map(|&i| {
                    let t = Instant::now();
                    let _ = render(&pdf, i, w);
                    ms(t.elapsed())
                })
                .collect();
            v.sort_by(f64::total_cmp);
            v
        };
        let one = time(width);
        let two = time(width * 2);
        // Several pages at once, each thread with its own cache, as a viewer filling
        // the screen would.
        let t = Instant::now();
        std::thread::scope(|s| {
            for k in 0..threads {
                let (pdf, picks) = (&pdf, &picks);
                s.spawn(move || {
                    for &i in picks.iter().skip(k).step_by(threads) {
                        let _ = render(pdf, i, width);
                    }
                });
            }
        });
        let par = picks.len() as f64 / t.elapsed().as_secs_f64();
        let t = Instant::now();
        for &i in &picks {
            let _ = text::page_lines(&pdf, i);
        }
        let text_ms = ms(t.elapsed()) / picks.len() as f64;
        let peak = peak_mb().map_or("–".into(), |m| format!("{m:.0}"));
        println!(
            "| {name} | {n} | {open_ms:.1} | {:.0} | {:.0} | {:.0} | {:.0} | {par:.1} | {text_ms:.1} | {peak} |",
            pct(&one, 0.5),
            pct(&one, 1.0),
            pct(&two, 0.5),
            pct(&two, 1.0)
        );
    }
}

/// Render page 1 of each file in a child process, as pdfd's sandboxed worker would,
/// and count how each ends.
fn sweep(timeout_s: u64, files: &[String]) {
    let me = std::env::current_exe().expect("own path");
    let (mut ok, mut err, mut crash, mut slow) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut times = Vec::new();
    for f in files {
        let t = Instant::now();
        let mut child = Command::new(&me)
            .args(["render", f, "1", "800", "/dev/null"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn");
        let status = loop {
            if let Some(s) = child.try_wait().expect("wait") {
                break Some(s);
            }
            if t.elapsed() > Duration::from_secs(timeout_s) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        let name = f.rsplit('/').next().unwrap_or(f).to_string();
        match status {
            None => slow.push(name),
            Some(s) if s.success() => {
                ok.push(name);
                times.push(ms(t.elapsed()));
            }
            Some(s) if s.code() == Some(2) => err.push(name),
            Some(_) => crash.push(name),
        }
    }
    times.sort_by(f64::total_cmp);
    println!("| Outcome | Files |\n| --- | --- |");
    println!("| Rendered | {} |", ok.len());
    println!("| Refused to open (error) | {} |", err.len());
    println!("| Crashed (panic or signal) | {} |", crash.len());
    println!("| Over {timeout_s} s | {} |", slow.len());
    if !times.is_empty() {
        println!(
            "\nWall time per rendered file (process start included): p50 {:.0} ms, p95 {:.0} ms, max {:.0} ms.",
            pct(&times, 0.5),
            pct(&times, 0.95),
            pct(&times, 1.0)
        );
    }
    for (label, v) in [("Refused", &err), ("Crashed", &crash), ("Timed out", &slow)] {
        if !v.is_empty() {
            println!("\n{label}: {}", v.join(", "));
        }
    }
}
