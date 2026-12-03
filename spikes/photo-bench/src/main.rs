//! Spike J: what photos cost on the Pi 4.
//!
//! - `jpeg FILE...`: each JPEG decoded whole and at 1/8, and a thumbnail made from
//!   it (decoded at the smallest scale that still covers the thumbnail, shrunk, turned
//!   upright, encoded with jpeg-encoder). Each file runs in a process of its own, so
//!   its peak memory is its own.
//! - `heic FILE...` (built with `--features heic`): each HEIC decoded with libheif
//!   on one thread and on several, its embedded thumbnail, a thumbnail made from it
//!   and a full-size JPEG for showing.
//! - `thumbs FILE...`: thumbnails of every file on several threads at once, as an
//!   import would make them: photos per second. `--out DIR` keeps them.
//! - `exif FILE...`: what kamadak-exif reads from each file (JPEG, HEIC, PNG, WebP).
//! - `grid --thumbs DIR`: a window with a grid of thumbnail image nodes in the
//!   compositor, scrolled: frame times and the GPU memory the images hold.

mod grid;
#[cfg(feature = "heic")]
mod heic;
mod thumb;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use thumb::ms;

fn usage(why: &str) -> ! {
    eprintln!("photo-bench: {why}");
    eprintln!("usage: photo-bench jpeg [--runs N] [--short PX] [--quality Q] [--orientation N] FILE...");
    eprintln!("       photo-bench heic [--runs N] [--threads N] [--short PX] [--quality Q] FILE...");
    eprintln!(
        "       photo-bench thumbs [--threads N] [--repeat N] [--short PX] [--quality Q] [--out DIR] FILE..."
    );
    eprintln!("       photo-bench exif FILE...");
    eprintln!(
        "       photo-bench grid --thumbs DIR [--count N] [--size WxH] [--tile PX] [--frames N] [--step PX] [--placeholders] [--upload-kb N] [--uploads N] [--decoders N] [--shot FILE.png]"
    );
    std::process::exit(2)
}

/// Options shared by the subcommands, and the files named.
struct Opts {
    runs: usize,
    threads: usize,
    repeat: usize,
    short: u32,
    quality: u8,
    out: Option<PathBuf>,
    /// Treat every JPEG as having this EXIF orientation, to time turning it.
    orientation: Option<u16>,
    files: Vec<PathBuf>,
}

fn opts(args: impl Iterator<Item = String>) -> Opts {
    let mut o = Opts {
        runs: 5,
        threads: 4,
        repeat: 1,
        short: 256,
        quality: 80,
        out: None,
        orientation: None,
        files: Vec::new(),
    };
    let mut it = args.peekable();
    while let Some(a) = it.next() {
        let mut value = || it.next().unwrap_or_else(|| usage(&format!("{a} needs a value")));
        match a.as_str() {
            "--runs" => o.runs = value().parse().unwrap_or_else(|_| usage("bad --runs")),
            "--threads" => o.threads = value().parse().unwrap_or_else(|_| usage("bad --threads")),
            "--repeat" => o.repeat = value().parse().unwrap_or_else(|_| usage("bad --repeat")),
            "--short" => o.short = value().parse().unwrap_or_else(|_| usage("bad --short")),
            "--quality" => o.quality = value().parse().unwrap_or_else(|_| usage("bad --quality")),
            "--out" => o.out = Some(value().into()),
            "--orientation" => {
                o.orientation = Some(value().parse().unwrap_or_else(|_| usage("bad --orientation")))
            }
            f if f.starts_with("--") => usage(&format!("unknown {f}")),
            f => o.files.push(f.into()),
        }
    }
    o.runs = o.runs.max(1);
    o
}

fn main() {
    let mut args = std::env::args().skip(1);
    let cmd = args.next().unwrap_or_else(|| usage("no command"));
    match cmd.as_str() {
        "jpeg" => per_file("one-jpeg", opts(args), JPEG_HEADER),
        "heic" => per_file("one-heic", opts(args), HEIC_HEADER),
        "one-jpeg" => one_jpeg(&opts(args)),
        #[cfg(feature = "heic")]
        "one-heic" => one_heic(&opts(args)),
        #[cfg(not(feature = "heic"))]
        "one-heic" => usage("built without --features heic"),
        "thumbs" => thumbs(&opts(args)),
        "exif" => exif(&opts(args)),
        "grid" => grid::main(args),
        _ => usage(&format!("unknown command {cmd}")),
    }
}

/// Peak resident memory of this process so far, in MB.
fn peak_mb() -> f64 {
    // SAFETY: getrusage fills the struct it's given.
    let ru = unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut ru);
        ru
    };
    // Bytes on macOS, KB on Linux.
    let bytes = if cfg!(target_os = "macos") { ru.ru_maxrss as f64 } else { ru.ru_maxrss as f64 * 1024.0 };
    bytes / 1e6
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Run `f` `runs` times; the median time in ms and the last result.
fn timed<T>(runs: usize, mut f: impl FnMut() -> T) -> (f64, T) {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..runs {
        let t = Instant::now();
        last = Some(f());
        times.push(ms(t));
    }
    (median(times), last.expect("ran"))
}

fn name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap_or_else(|e| {
        eprintln!("{}: {e}", path.display());
        std::process::exit(1)
    })
}

/// Each file in a child process (this program, as `child`), printing its row.
fn per_file(child: &str, o: Opts, header: &str) {
    if o.files.is_empty() {
        usage("no files");
    }
    println!(
        "{} runs each (median), thumbnails {} px on the short side at quality {}, {} threads where threaded",
        o.runs, o.short, o.quality, o.threads
    );
    println!();
    println!("{header}");
    println!("{}", header.split('|').skip(2).map(|_| "| --- ").collect::<String>() + "|");
    let exe = std::env::current_exe().expect("own path");
    for f in &o.files {
        let status = Command::new(&exe)
            .arg(child)
            .args(["--runs", &o.runs.to_string(), "--threads", &o.threads.to_string()])
            .args(["--short", &o.short.to_string(), "--quality", &o.quality.to_string()])
            .args(o.orientation.iter().flat_map(|n| ["--orientation".to_string(), n.to_string()]))
            .arg(f)
            .status()
            .expect("runs");
        if !status.success() {
            println!("| {} | failed: {status} |", name(f));
        }
    }
}

const JPEG_HEADER: &str = "| File | MB | Pixels (orientation) | Whole ms | 1/8 ms | Thumb: scale | decode ms | shrink ms | turn ms | encode ms | total ms | Thumb size | Thumb KB | Peak MB, thumb | Peak MB, whole |";

fn one_jpeg(o: &Opts) {
    let path = &o.files[0];
    let bytes = read(path);
    let info = match thumb::jpeg_info(&bytes) {
        Ok(i) => i,
        Err(e) => {
            println!("| {} | {e} |", name(path));
            return;
        }
    };
    // The thumbnail first, so its peak memory isn't the whole decode's.
    let thumbs: Vec<thumb::Thumb> = (0..o.runs)
        .map(|_| thumb::jpeg_thumb(&bytes, o.short, o.quality, o.orientation).expect("thumbnail"))
        .collect();
    let peak_thumb = peak_mb();
    let med = |f: fn(&thumb::Thumb) -> f64, t: &[thumb::Thumb]| median(t.iter().map(f).collect());
    let (eighth, _) = timed(o.runs, || thumb::decode_jpeg(&bytes, 8).expect("1/8"));
    let (whole, _) = timed(o.runs, || thumb::decode_jpeg(&bytes, 1).expect("whole"));
    let last = &thumbs[0];
    println!(
        "| {} | {:.1} | {}x{} ({}) | {:.0} | {:.0} | 1/{} | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} | {}x{} | {:.0} | {:.0} | {:.0} |",
        name(path),
        bytes.len() as f64 / 1e6,
        info.width,
        info.height,
        info.orientation,
        whole,
        eighth,
        last.factor,
        med(|t| t.decode, &thumbs),
        med(|t| t.shrink, &thumbs),
        med(|t| t.orient, &thumbs),
        med(|t| t.encode, &thumbs),
        med(thumb::Thumb::total, &thumbs),
        last.width,
        last.height,
        last.jpeg.len() as f64 / 1e3,
        peak_thumb,
        peak_mb(),
    );
}

const HEIC_HEADER: &str = "| File | MB | Pixels | Decode ms, 1 thread | Peak MB | Decode ms, N threads | Embedded thumb | its ms | Thumb from whole ms | Thumb KB | Display JPEG ms (q85) | Display JPEG MB | Peak MB, all |";

#[cfg(feature = "heic")]
fn one_heic(o: &Opts) {
    let path = &o.files[0];
    let bytes = read(path);
    heic::init();
    let open = |threads| heic::Heic::open(&bytes, threads);
    let h = match open(0) {
        Ok(h) => h,
        Err(e) => {
            println!("| {} | {e} |", name(path));
            return;
        }
    };
    let (w, hgt) = h.size();
    let (one, img) = timed(o.runs, || h.decode().expect("decodes"));
    let peak_one = peak_mb();
    drop(h);
    let hn = open(o.threads as i32).expect("opens");
    let (many, _) = timed(o.runs, || hn.decode().expect("decodes"));
    let (embedded_ms, embedded) = timed(o.runs, || hn.thumbnail().expect("thumbnail"));
    let embedded = embedded.map_or("none".to_string(), |t| format!("{}x{}", t.width, t.height));
    let (thumb_ms, t) = timed(o.runs, || {
        let copy = thumb::Rgb { width: img.width, height: img.height, data: img.data.clone() };
        thumb::from_pixels(copy, 1, o.short, o.quality).expect("thumbnail")
    });
    let (display_ms, display) = timed(o.runs, || thumb::encode_jpeg(&img, 85).expect("encodes"));
    println!(
        "| {} | {:.1} | {}x{} | {:.0} | {:.0} | {:.0} | {} | {} | {:.0} | {:.0} | {:.0} | {:.1} | {:.0} |",
        name(path),
        bytes.len() as f64 / 1e6,
        w,
        hgt,
        one,
        peak_one,
        many,
        embedded,
        if embedded == "none" { "".into() } else { format!("{embedded_ms:.1}") },
        thumb_ms,
        t.jpeg.len() as f64 / 1e3,
        display_ms,
        display.len() as f64 / 1e6,
        peak_mb(),
    );
}

/// A thumbnail of `path`, whatever it is.
fn thumb_of(path: &Path, bytes: &[u8], o: &Opts) -> Result<thumb::Thumb, String> {
    let lower = path.to_string_lossy().to_lowercase();
    if lower.ends_with(".heic") || lower.ends_with(".heif") {
        #[cfg(feature = "heic")]
        {
            let t = Instant::now();
            let img = heic::Heic::open(bytes, 0)?.decode()?;
            let decode = ms(t);
            let mut th = thumb::from_pixels(img, 1, o.short, o.quality)?;
            th.decode = decode;
            return Ok(th);
        }
        #[cfg(not(feature = "heic"))]
        return Err("built without --features heic".into());
    }
    thumb::jpeg_thumb(bytes, o.short, o.quality, o.orientation)
}

/// Thumbnails of every file, `repeat` times over, on `threads` threads.
fn thumbs(o: &Opts) {
    if o.files.is_empty() {
        usage("no files");
    }
    #[cfg(feature = "heic")]
    heic::init();
    let files: Vec<(PathBuf, Vec<u8>)> = o.files.iter().map(|f| (f.clone(), read(f))).collect();
    if let Some(out) = &o.out {
        std::fs::create_dir_all(out).expect("makes --out");
    }
    let jobs = files.len() * o.repeat.max(1);
    let next = AtomicUsize::new(0);
    let started = Instant::now();
    let per: Vec<(f64, usize)> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..o.threads.max(1))
            .map(|_| {
                s.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= jobs {
                            break done;
                        }
                        let (path, bytes) = &files[i % files.len()];
                        let t = Instant::now();
                        match thumb_of(path, bytes, o) {
                            Ok(th) => {
                                if let (Some(out), true) = (&o.out, i < files.len()) {
                                    let stem =
                                        path.file_stem().map_or("thumb".into(), |s| s.to_string_lossy());
                                    std::fs::write(out.join(format!("{stem}.jpg")), &th.jpeg)
                                        .expect("writes");
                                }
                                done.push((ms(t), th.jpeg.len()));
                            }
                            Err(e) => eprintln!("{}: {e}", path.display()),
                        }
                    }
                })
            })
            .collect();
        workers.into_iter().flat_map(|w| w.join().expect("worker")).collect()
    });
    let secs = started.elapsed().as_secs_f64();
    let times: Vec<f64> = per.iter().map(|p| p.0).collect();
    let kb = per.iter().map(|p| p.1).sum::<usize>() as f64 / per.len().max(1) as f64 / 1e3;
    println!(
        "{} thumbnails ({} files x {}) on {} threads in {:.2} s: {:.1} a second, each p50 {:.0} ms, max {:.0} ms, mean {:.0} KB; peak {:.0} MB",
        per.len(),
        files.len(),
        o.repeat,
        o.threads,
        secs,
        per.len() as f64 / secs,
        median(times.clone()),
        times.iter().copied().fold(0.0, f64::max),
        kb,
        peak_mb()
    );
}

/// What kamadak-exif reads from each file. GPS positions are reported as present or
/// not, never printed.
fn exif(o: &Opts) {
    use exif::{In, Tag};
    println!("| File | Read | Taken | Offset | Camera | GPS | Orientation | Fields |");
    println!("| --- | --- | --- | --- | --- | --- | --- | --- |");
    for path in &o.files {
        let file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) => {
                println!("| {} | {e} |", name(path));
                continue;
            }
        };
        let t = Instant::now();
        let read = exif::Reader::new().read_from_container(&mut std::io::BufReader::new(file));
        let took = ms(t);
        match read {
            Err(e) => println!("| {} | no: {e} |  |  |  |  |  |  |", name(path)),
            Ok(e) => {
                let s = |tag| {
                    e.get_field(tag, In::PRIMARY)
                        .map(|f| f.display_value().to_string().trim_matches('"').trim().to_string())
                        .unwrap_or_else(|| "–".into())
                };
                let gps = e.get_field(Tag::GPSLatitude, In::PRIMARY).is_some()
                    && e.get_field(Tag::GPSLongitude, In::PRIMARY).is_some();
                println!(
                    "| {} | yes, {:.2} ms | {} | {} | {} {} | {} | {} | {} |",
                    name(path),
                    took,
                    s(Tag::DateTimeOriginal),
                    s(Tag::OffsetTimeOriginal),
                    s(Tag::Make),
                    s(Tag::Model),
                    if gps { "yes" } else { "no" },
                    e.get_field(Tag::Orientation, In::PRIMARY)
                        .and_then(|f| f.value.get_uint(0))
                        .map_or("–".into(), |v| v.to_string()),
                    e.fields().count(),
                );
            }
        }
    }
}
