//! How fast and how well `pdf::Document` reads a set of PDFs: the corpus in
//! `crates/pdf/tests/corpus` by default, or your own folders of PDFs, for ones that
//! can't be committed (`make pdf-bench DIR=~/Documents/Papers`).
//!
//! ```text
//! pdf-perf [--dir DIR]... [FILE]...   time each file (folders are searched for .pdf)
//!     [--width PX]        1x width (default 1000; 2x is twice that)
//!     [--pages N]         at most N pages a file, spread through it (default 12)
//!     [--timeout S]       a file taking longer is stopped (default 60)
//!     [--mem-mb MB]       address-space cap per file, Linux only (default 2048)
//!     [--anon]            name files by a hash of their path, to share results
//!     [--json OUT]        also write the results as JSON
//!     [--compare BASE]    compare with an earlier --json: p50 change per file
//! ```
//!
//! Each file is read in a process of its own, as pdfd's sandboxed worker reads it,
//! so a crash or a runaway allocation is that file's outcome and its peak memory is
//! its own. Prints Markdown.

use pdf::{Document, OpenError};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone)]
struct Options {
    width: u32,
    pages: usize,
    timeout: Duration,
    mem_mb: u64,
}

/// One file's numbers, as the child prints them: `key=value` pairs, one line.
#[derive(Default, Clone)]
struct Row {
    name: String,
    outcome: String,
    pages: usize,
    open_ms: f64,
    p50_1x: f64,
    max_1x: f64,
    p50_2x: f64,
    text_ms: f64,
    peak_mb: f64,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut o = Options { width: 1000, pages: 12, timeout: Duration::from_secs(60), mem_mb: 2048 };
    let (mut paths, mut json, mut compare, mut anon, mut child) = (Vec::new(), None, None, false, false);
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        let mut value = |what: &str| it.next().unwrap_or_else(|| die(&format!("{a} needs {what}")));
        match a.as_str() {
            "--width" => o.width = value("PX").parse().unwrap_or_else(|_| die("--width PX")),
            "--pages" => o.pages = value("N").parse().unwrap_or_else(|_| die("--pages N")),
            "--timeout" => {
                o.timeout = Duration::from_secs(value("S").parse().unwrap_or_else(|_| die("--timeout S")))
            }
            "--mem-mb" => o.mem_mb = value("MB").parse().unwrap_or_else(|_| die("--mem-mb MB")),
            "--dir" => paths.push(home(&value("DIR"))),
            "--json" => json = Some(PathBuf::from(value("OUT"))),
            "--compare" => compare = Some(PathBuf::from(value("BASE"))),
            "--anon" => anon = true,
            "--child" => child = true,
            "-h" | "--help" => die("usage: pdf-perf [--dir DIR]... [FILE]... (see the source for options)"),
            _ => paths.push(PathBuf::from(a)),
        }
    }
    if child {
        let file = paths.first().unwrap_or_else(|| die("--child FILE"));
        println!("{}", measure(file, &o));
        return;
    }
    if paths.is_empty() {
        paths.push(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus"));
    }
    let mut files = Vec::new();
    for p in &paths {
        collect(p, &mut files);
    }
    files.sort();
    files.dedup();
    if files.is_empty() {
        die("no PDFs found");
    }
    let base = compare.map(|p| read_json(&p));

    println!(
        "{} PDFs; pages {} px wide (1x) and {} px (2x), at most {} a file; {} s limit.\n",
        files.len(),
        o.width,
        o.width * 2,
        o.pages,
        o.timeout.as_secs()
    );
    let delta_head = if base.is_some() { " vs base |" } else { "" };
    println!(
        "| File | Outcome | Pages | Open ms | 1x p50 ms | 1x max ms | 2x p50 ms | Text ms/page | Peak MB |{delta_head}"
    );
    println!(
        "| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |{}",
        if base.is_some() { " ---: |" } else { "" }
    );
    let mut rows = Vec::new();
    for f in &files {
        let name = if anon { anon_name(f) } else { display_name(f, &paths) };
        let mut row = run_child(f, &o);
        row.name = name;
        let delta = match base.as_ref().and_then(|b| b.get(&row.name)) {
            Some(&was) if was > 0.0 && row.p50_1x > 0.0 => {
                format!(" {:+.0}% |", (row.p50_1x / was - 1.0) * 100.0)
            }
            _ if base.is_some() => " |".to_owned(),
            _ => String::new(),
        };
        println!(
            "| {} | {} | {} | {:.1} | {:.0} | {:.0} | {:.0} | {:.1} | {:.0} |{delta}",
            row.name,
            row.outcome,
            row.pages,
            row.open_ms,
            row.p50_1x,
            row.max_1x,
            row.p50_2x,
            row.text_ms,
            row.peak_mb
        );
        rows.push(row);
    }
    summary(&rows);
    if let Some(out) = json {
        std::fs::write(&out, to_json(&rows, &o)).unwrap_or_else(|e| die(&format!("{}: {e}", out.display())));
        eprintln!("Wrote {}", out.display());
    }
}

/// `path` with a leading `~/` made the home folder, for paths that reach here
/// quoted (as `make pdf-bench DIR="~/…"` passes them).
fn home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) => Path::new(&h).join(rest),
        _ => PathBuf::from(path),
    }
}

fn die(msg: &str) -> ! {
    eprintln!("pdf-perf: {msg}");
    std::process::exit(2)
}

/// Every `.pdf` under `p` (or `p` itself), skipping hidden files and folders.
fn collect(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_dir() {
        let Ok(entries) = std::fs::read_dir(p) else { return };
        for e in entries.flatten() {
            if !e.file_name().to_string_lossy().starts_with('.') {
                collect(&e.path(), out);
            }
        }
    } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
        out.push(p.to_path_buf());
    }
}

/// The file's path within the folder it was found in, or its file name.
fn display_name(f: &Path, roots: &[PathBuf]) -> String {
    let rel = roots.iter().find_map(|r| f.strip_prefix(r).ok()).filter(|r| !r.as_os_str().is_empty());
    let s =
        rel.unwrap_or_else(|| Path::new(f.file_name().unwrap_or_default())).to_string_lossy().into_owned();
    s.replace('|', "\\|")
}

/// A short stable name that says nothing about the file: FNV-1a of its path.
fn anon_name(f: &Path) -> String {
    let h = f
        .to_string_lossy()
        .bytes()
        .fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100000001b3));
    format!("pdf-{:08x}", h as u32)
}

fn run_child(f: &Path, o: &Options) -> Row {
    let me = std::env::current_exe().unwrap_or_else(|e| die(&format!("own path: {e}")));
    let mut cmd = Command::new(me);
    cmd.args(["--child", "--width", &o.width.to_string(), "--pages", &o.pages.to_string()])
        .args(["--mem-mb", &o.mem_mb.to_string()])
        .arg(f)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let fail = |outcome: String| Row { outcome, ..Row::default() };
    let Ok(mut child) = cmd.spawn() else { return fail("couldn't start".into()) };
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if start.elapsed() > o.timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return fail(format!("over {} s", o.timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => return fail(format!("wait: {e}")),
        }
    };
    let mut out = String::new();
    if let Some(mut s) = child.stdout.take() {
        let _ = std::io::Read::read_to_string(&mut s, &mut out);
    }
    if !status.success() {
        return fail(format!("crashed ({status})"));
    }
    parse_row(out.trim())
}

fn parse_row(line: &str) -> Row {
    let mut r = Row::default();
    for kv in line.split('\t') {
        let Some((k, v)) = kv.split_once('=') else { continue };
        let n = || v.parse().unwrap_or(0.0);
        match k {
            "outcome" => r.outcome = v.to_owned(),
            "pages" => r.pages = v.parse().unwrap_or(0),
            "open_ms" => r.open_ms = n(),
            "p50_1x" => r.p50_1x = n(),
            "max_1x" => r.max_1x = n(),
            "p50_2x" => r.p50_2x = n(),
            "text_ms" => r.text_ms = n(),
            "peak_mb" => r.peak_mb = n(),
            _ => {}
        }
    }
    r
}

/// In the child: open, then render up to `pages` pages spread through the file at
/// 1x and 2x, and read their text.
fn measure(file: &Path, o: &Options) -> String {
    cap_memory(o.mem_mb);
    let bytes = match std::fs::read(file) {
        Ok(b) => b,
        Err(e) => return format!("outcome=unreadable: {}", e.kind()),
    };
    let t = Instant::now();
    let doc = match Document::open(bytes) {
        Ok(d) => d,
        Err(OpenError::Locked) => return "outcome=locked".into(),
        Err(OpenError::Invalid) => return "outcome=invalid".into(),
    };
    let open_ms = ms(t.elapsed());
    let n = doc.page_count();
    let picks = spread(n, o.pages);
    let time_at = |width: u32| -> Vec<f64> {
        let mut v: Vec<f64> = picks
            .iter()
            .filter_map(|&i| {
                let t = Instant::now();
                doc.render(i, width, width * 4).map(|_| ms(t.elapsed()))
            })
            .collect();
        v.sort_by(f64::total_cmp);
        v
    };
    let one = time_at(o.width);
    let two = time_at(o.width * 2);
    let t = Instant::now();
    let words: usize =
        picks.iter().filter_map(|&i| doc.page_text(i)).map(|s| s.split_whitespace().count()).sum();
    let text_ms = ms(t.elapsed()) / picks.len().max(1) as f64;
    let outcome = match (one.len() == picks.len(), words) {
        (false, _) => format!("{} of {} pages drawn", one.len(), picks.len()),
        (true, 0) => "ok, no text".into(),
        _ => "ok".into(),
    };
    let p =
        |v: &[f64], q: f64| if v.is_empty() { 0.0 } else { v[((v.len() - 1) as f64 * q).round() as usize] };
    format!(
        "outcome={outcome}\tpages={n}\topen_ms={open_ms:.2}\tp50_1x={:.2}\tmax_1x={:.2}\tp50_2x={:.2}\ttext_ms={text_ms:.2}\tpeak_mb={:.1}",
        p(&one, 0.5),
        p(&one, 1.0),
        p(&two, 0.5),
        peak_mb()
    )
}

/// `want` page indexes spread evenly through `n` pages, first and last included.
fn spread(n: usize, want: usize) -> Vec<usize> {
    if n <= want {
        return (0..n).collect();
    }
    let mut v: Vec<usize> = (0..want).map(|i| i * (n - 1) / (want - 1).max(1)).collect();
    v.dedup();
    v
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Cap the address space, as the sandbox caps a worker's: hayro has no allocation
/// limit, and a hostile file can ask for gigabytes. macOS doesn't enforce it.
fn cap_memory(mb: u64) {
    #[cfg(target_os = "linux")]
    unsafe {
        let lim = libc::rlimit { rlim_cur: mb << 20, rlim_max: mb << 20 };
        libc::setrlimit(libc::RLIMIT_AS, &lim);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = mb;
}

/// This process's peak resident memory in MB.
fn peak_mb() -> f64 {
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) } != 0 {
        return 0.0;
    }
    // Kilobytes on Linux, bytes on macOS.
    let kb = if cfg!(target_os = "macos") { u.ru_maxrss as f64 / 1024.0 } else { u.ru_maxrss as f64 };
    kb / 1024.0
}

fn summary(rows: &[Row]) {
    let mut outcomes: BTreeMap<&str, usize> = BTreeMap::new();
    for r in rows {
        let key = if r.outcome.starts_with("ok") {
            "ok"
        } else if r.outcome.starts_with("crashed") {
            "crashed"
        } else if r.outcome.starts_with("over") {
            "too slow"
        } else if r.outcome.contains("pages drawn") {
            "some pages failed"
        } else {
            r.outcome.as_str()
        };
        *outcomes.entry(key).or_default() += 1;
    }
    let list: Vec<String> = outcomes.iter().map(|(k, n)| format!("{n} {k}")).collect();
    println!("\nOutcomes: {}.", list.join(", "));
    let mut p50: Vec<f64> = rows.iter().map(|r| r.p50_1x).filter(|&v| v > 0.0).collect();
    if p50.is_empty() {
        return;
    }
    p50.sort_by(f64::total_cmp);
    let q = |x: f64| p50[((p50.len() - 1) as f64 * x).round() as usize];
    println!(
        "Per-file 1x p50 across files: median {:.0} ms, p90 {:.0} ms, worst {:.0} ms.",
        q(0.5),
        q(0.9),
        q(1.0)
    );
}

// JSON by hand: the crate has no serde, and the shape is flat.
fn to_json(rows: &[Row], o: &Options) -> String {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let items: Vec<String> = rows
        .iter()
        .map(|r| {
            format!(
                "    {{\"name\": \"{}\", \"outcome\": \"{}\", \"pages\": {}, \"open_ms\": {:.2}, \"p50_1x_ms\": {:.2}, \"max_1x_ms\": {:.2}, \"p50_2x_ms\": {:.2}, \"text_ms\": {:.2}, \"peak_mb\": {:.1}}}",
                esc(&r.name), esc(&r.outcome), r.pages, r.open_ms, r.p50_1x, r.max_1x, r.p50_2x, r.text_ms, r.peak_mb
            )
        })
        .collect();
    format!(
        "{{\n  \"width\": {},\n  \"pages\": {},\n  \"files\": [\n{}\n  ]\n}}\n",
        o.width,
        o.pages,
        items.join(",\n")
    )
}

/// The 1x p50 of each file in an earlier `--json`, by name. Reads only what
/// `to_json` writes.
fn read_json(p: &Path) -> BTreeMap<String, f64> {
    let s = std::fs::read_to_string(p).unwrap_or_else(|e| die(&format!("{}: {e}", p.display())));
    let mut out = BTreeMap::new();
    for line in s.lines().filter(|l| l.contains("\"name\"")) {
        let field = |key: &str| {
            let at = line.find(&format!("\"{key}\": "))? + key.len() + 4;
            let rest = &line[at..];
            Some(if let Some(r) = rest.strip_prefix('"') {
                let mut v = String::new();
                let mut chars = r.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '\\' => v.extend(chars.next()),
                        '"' => break,
                        c => v.push(c),
                    }
                }
                v
            } else {
                rest.split([',', '}']).next()?.trim().to_owned()
            })
        };
        if let (Some(name), Some(v)) = (field("name"), field("p50_1x_ms").and_then(|v| v.parse().ok())) {
            out.insert(name, v);
        }
    }
    out
}
