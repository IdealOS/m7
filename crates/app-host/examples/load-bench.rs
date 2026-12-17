//! How long apps take to load, and the memory it takes, from their sources and
//! from a bundle (`tools/load-bench.ts` makes both and runs this):
//!
//! ```text
//! load-bench [--runs N] [--json] DIR
//! ```
//!
//! `DIR/APP/sources.json` and `DIR/APP/app.js` are the same app each way. Each
//! run loads one of them in a process of its own, as app-host does, until its
//! modules have been evaluated (openWindow is asked for, but nobody answers);
//! the numbers are medians. `ms` is from opening the file, so it counts reading
//! and parsing sources.json; the process's start and its bus connection, the
//! same both ways, aren't counted.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use app_host::runtime::{self, Program};
use bus_client::Client;
use serde_json::{Value, json};
use tokio::net::UnixListener;

type Error = Box<dyn std::error::Error>;

fn main() -> Result<(), Error> {
    let mut runs = 5;
    let mut as_json = false;
    let mut rest = Vec::new();
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--child" => {
                let (Some(file), Some(socket)) = (args.next(), args.next()) else {
                    return Err("--child".into());
                };
                return child(Path::new(&file), Path::new(&socket));
            }
            "--runs" => runs = args.next().ok_or("--runs needs a number")?.parse::<usize>()?.max(1),
            "--json" => as_json = true,
            _ => rest.push(a),
        }
    }
    let [dir] = rest.as_slice() else { return Err("usage: load-bench [--runs N] [--json] DIR".into()) };

    let scratch = std::env::temp_dir().join(format!("load-bench-{}", std::process::id()));
    std::fs::create_dir_all(&scratch)?;
    let socket = scratch.join("bus.sock");
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build()?;
    let result = {
        let listener = rt.block_on(async { UnixListener::bind(&socket) })?;
        rt.spawn(busd::serve(listener, Box::new(busd::AllowAll), None));
        bench(Path::new(dir), &socket, runs)
    };
    let _ = std::fs::remove_dir_all(&scratch);
    let rows = result?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        print_table(&rows);
    }
    Ok(())
}

/// One row per app: `{app, source: {...}, bundle: {...}}`, each way's medians.
fn bench(dir: &Path, socket: &Path, runs: usize) -> Result<Vec<Value>, Error> {
    let mut apps: Vec<PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok().map(|e| e.path())).collect();
    apps.retain(|p| p.join("sources.json").is_file() && p.join("app.js").is_file());
    apps.sort();
    let exe = std::env::current_exe()?;
    let mut rows = Vec::new();
    for app in apps {
        let name = app.file_name().unwrap_or_default().to_string_lossy().into_owned();
        // Turn about, so a slow spell falls on both.
        let mut each = [Vec::new(), Vec::new()];
        for _ in 0..runs {
            for (i, file) in ["sources.json", "app.js"].iter().enumerate() {
                let out = Command::new(&exe).arg("--child").arg(app.join(file)).arg(socket).output()?;
                if !out.status.success() {
                    let why = String::from_utf8_lossy(&out.stderr);
                    return Err(format!("{name}/{file}: {why}").into());
                }
                each[i].push(serde_json::from_slice::<Value>(&out.stdout)?);
            }
        }
        rows.push(json!({"app": name, "source": medians(&each[0]), "bundle": medians(&each[1])}));
    }
    Ok(rows)
}

fn medians(runs: &[Value]) -> Value {
    let keys = runs[0].as_object().expect("an object").keys();
    keys.map(|k| {
        let mut all: Vec<f64> = runs.iter().filter_map(|r| r[k].as_f64()).collect();
        all.sort_by(f64::total_cmp);
        (k.clone(), json!(all[all.len() / 2]))
    })
    .collect::<serde_json::Map<_, _>>()
    .into()
}

/// Load `file` once and print what it took.
fn child(file: &Path, socket: &Path) -> Result<(), Error> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    let local = tokio::task::LocalSet::new();
    local.block_on(&rt, async {
        let bus = Client::connect(socket).await?;
        let before = peak_rss();
        let started = Instant::now();
        let program = Program::read(file)?;
        let stats = runtime::load(bus, program)??;
        let ms = started.elapsed().as_secs_f64() * 1e3;
        let out = json!({
            "ms": ms,
            "strip_ms": stats.strip.as_secs_f64() * 1e3,
            "modules": stats.modules,
            "heap_bytes": stats.heap,
            "rss_before_bytes": before,
            "peak_rss_bytes": peak_rss(),
        });
        println!("{out}");
        Ok(())
    })
}

/// The most memory this process has had resident, in bytes.
#[cfg(target_os = "linux")]
fn peak_rss() -> u64 {
    // Not getrusage's: that starts from what the parent had before exec.
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"));
    line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0) * 1024
}

/// The most memory this process has had resident, in bytes.
#[cfg(not(target_os = "linux"))]
fn peak_rss() -> u64 {
    // SAFETY: getrusage fills the zeroed struct it's given. Its unit on macOS is bytes.
    unsafe {
        let mut u: libc::rusage = std::mem::zeroed();
        libc::getrusage(libc::RUSAGE_SELF, &mut u);
        u.ru_maxrss as u64
    }
}

fn print_table(rows: &[Value]) {
    const MIB: f64 = 1024.0 * 1024.0;
    println!(
        "| App | Modules | Load ms, source (types) | bundle | Heap MiB, source | bundle | Peak RSS MiB, source | bundle |"
    );
    println!("|---|--:|--:|--:|--:|--:|--:|--:|");
    let line = |name: &str, get: &dyn Fn(&str, &str) -> f64| {
        println!(
            "| {name} | {:.0} | {:.1} ({:.1}) | {:.1} | {:.1} | {:.1} | {:.1} | {:.1} |",
            get("source", "modules"),
            get("source", "ms"),
            get("source", "strip_ms"),
            get("bundle", "ms"),
            get("source", "heap_bytes") / MIB,
            get("bundle", "heap_bytes") / MIB,
            get("source", "peak_rss_bytes") / MIB,
            get("bundle", "peak_rss_bytes") / MIB,
        );
    };
    for r in rows {
        line(r["app"].as_str().unwrap_or(""), &|way, key| r[way][key].as_f64().unwrap_or(0.0));
    }
    let n = rows.len().max(1) as f64;
    line("**Mean**", &|way, key| rows.iter().filter_map(|r| r[way][key].as_f64()).sum::<f64>() / n);
}
