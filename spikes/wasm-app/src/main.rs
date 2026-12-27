//! Spike O (moxonhq/moxon-os#840): app-host with Wasmtime in it. It stands in for
//! app-host (`--app`, `--install`, `--bundle`), and also:
//!
//! ```text
//! wasm-app --wasm FILE              run a component (.wasm or .cwasm) by hand
//! wasm-app --wasm-bench FILE        run a component's compute benchmarks
//! wasm-app --native-bench           the same benchmarks compiled natively
//! wasm-app --compile IN [OUT]       compile, timed, on all cores then on one
//! wasm-app --install-wasm ID NAME FILE   install FILE as an app
//! wasm-app --fake-compositor        answers the app's window where there's no desktop
//! wasm-app --launches N [--cold] -- ARGS  start `wasm-app ARGS` N times: time to
//!                                   the first commit's answer, and memory after
//! ```

#[path = "compute.rs"]
mod compute;
#[cfg(feature = "wasm")]
mod engine;

#[cfg(feature = "wasm")]
use std::fs::File;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use app_host::install;
use app_host::modules::App;
use app_host::runtime::{self, Exit, Program};
use bus_client::Client;
use serde_json::json;

type Error = Box<dyn std::error::Error>;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format(|buf, r| {
            std::io::Write::write_all(
                buf,
                app_host::logline::format(r.level(), &r.args().to_string()).as_bytes(),
            )
        })
        .init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match args.as_slice() {
        ["--native-bench"] => {
            native_bench();
            Ok(0)
        }
        #[cfg(feature = "compile")]
        ["--compile", from, to @ ..] => [true, false]
            .iter()
            .try_for_each(|&parallel| {
                println!("{}", engine::compile(Path::new(from), to.first().map(Path::new), parallel)?);
                Ok::<_, Error>(())
            })
            .map(|()| 0),
        ["--launches", n, rest @ ..] => launches(n, rest).map(|()| 0),
        _ => {
            let runtime =
                tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
            tokio::task::LocalSet::new().block_on(&runtime, run(&args))
        }
    };
    match done {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(e) => {
            log::error!("wasm-app: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: &[&str]) -> Result<i32, Error> {
    let bus = Client::connect_default().await.map_err(|e| format!("cannot reach the bus: {e}"))?;
    let (program, app) = match *args {
        #[cfg(feature = "wasm")]
        ["--wasm", file] => return Ok(engine::run(bus, File::open(file)?, None).await?),
        #[cfg(feature = "wasm")]
        ["--wasm-bench", file] => return Ok(engine::run(bus, File::open(file)?, Some("bench")).await?),
        ["--fake-compositor"] => return fake_compositor(bus).await,
        ["--install-wasm", id, name, file] => {
            let manifest = json!({"id": id, "name": name, "version": "0.1.0"});
            let done = install::install(&bus, &serde_json::from_value(manifest)?, Path::new(file)).await?;
            println!("installed {id} as document {} (changed: {})", done.doc, done.changed);
            return Ok(0);
        }
        ["--bundle", file] => (Program::read(Path::new(file))?, None),
        ["--source", dir] => (Program::Sources(App::from_dir(Path::new(dir))?), None),
        ["--app", id] => {
            #[cfg(feature = "wasm")]
            if let Some(file) = wasm_code(&bus, id).await? {
                log::info!("app-host: running {id} (WebAssembly)");
                return Ok(engine::run(bus, file, Some(id)).await?);
            }
            (install::fetch_program(&bus, id).await?, Some(id))
        }
        _ => return Err("see src/main.rs for the options".into()),
    };
    log::info!("app-host: running");
    Ok(match runtime::run_program(bus, program, app).await? {
        Exit::Code(code) => code,
        Exit::Idle => 0,
        Exit::Failed(e) => return Err(format!("failed to load: {e}").into()),
    })
}

/// Installed app `id`'s code, if it's WebAssembly, compiled or not.
#[cfg(feature = "wasm")]
async fn wasm_code(bus: &Client, id: &str) -> Result<Option<File>, Error> {
    use std::os::unix::fs::FileExt;
    let doc = install::find(bus, id).await?.ok_or(format!("no app {id} is installed"))?;
    let hash = doc.data.get("bundle").and_then(|b| b["$blob"].as_str()).ok_or("no bundle")?;
    let reply = bus.request_with("db", "get_blob", json!({"hash": hash}), Vec::new(), None).await?;
    let file = File::from(reply.fds.into_iter().next().ok_or("get_blob sent no descriptor")?);
    let mut magic = [0u8; 4];
    file.read_exact_at(&mut magic, 0)?;
    Ok((&magic == b"\0asm" || &magic == b"\x7fELF").then_some(file))
}

/// Stands in for the compositor where there's none (a cloud container): opens
/// windows, answers commits, and clicks the button once.
async fn fake_compositor(bus: Client) -> Result<i32, Error> {
    bus.claim("compositor").await?;
    let mut requests = bus.take_requests().ok_or("no requests")?;
    let mut window = None;
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, params, .. } = incoming else { continue };
        if method == "open_window" {
            window = Some(id);
            bus.stream(id, json!({"kind": "opened", "window": 7, "width": 260, "height": 130})).await?;
            continue;
        }
        println!("{method} {params}");
        bus.respond(id, Ok(json!(null))).await?;
        if let Some(w) = window.take() {
            bus.stream(w, json!({"kind": "event", "node": 4, "event": "click"})).await?;
        }
    }
    Ok(0)
}

fn native_bench() {
    for _ in 0..3 {
        let t = Instant::now();
        let r = compute::blur(std::hint::black_box(512), 512, 4);
        println!("BENCH blur {:.1} ms ({r})", t.elapsed().as_secs_f64() * 1e3);
        let t = Instant::now();
        let r = compute::mandelbrot(std::hint::black_box(350), 200, 200);
        println!("BENCH mandelbrot {:.1} ms ({r})", t.elapsed().as_secs_f64() * 1e3);
    }
}

/// Starts this program with `rest` (after `--`) `n` times, one after another.
fn launches(n: &str, rest: &[&str]) -> Result<(), Error> {
    use std::io::BufRead;
    let cold = rest.first() == Some(&"--cold");
    let args = &rest[rest.iter().position(|a| *a == "--").ok_or("no --")? + 1..];
    let (mut times, mut memory) = (Vec::new(), Vec::new());
    for _ in 0..n.parse::<usize>()? {
        if cold {
            // SAFETY: sync has no preconditions.
            unsafe { libc::sync() };
            std::fs::write("/proc/sys/vm/drop_caches", "3")?;
        }
        std::thread::sleep(Duration::from_millis(300));
        let began = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs_f64() * 1e3;
        let mut child = std::process::Command::new(std::env::current_exe()?)
            .args(args)
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        let lines = std::io::BufReader::new(child.stderr.take().ok_or("no stderr")?);
        let mut ready = None;
        for line in lines.lines() {
            let line = line?;
            if let Some((_, at)) = line.split_once("READY ") {
                ready = Some(at.trim().parse::<f64>()? - began);
                break;
            }
            if line.contains("ERROR") || line.contains("wasm:") {
                println!("  {line}");
            }
        }
        // Let it settle: its window drawn, its start's garbage gone.
        std::thread::sleep(Duration::from_millis(700));
        #[cfg(target_os = "linux")]
        memory.push(rollup(child.id())?);
        child.kill()?;
        child.wait()?;
        times.push(ready.ok_or("it ended without READY")?);
    }
    times.sort_by(f64::total_cmp);
    let kind = if cold { "cold" } else { "warm" };
    print!(
        "LAUNCH {kind} {}: median {:.1} ms, {:.1} to {:.1}",
        args.join(" "),
        times[times.len() / 2],
        times[0],
        times[times.len() - 1]
    );
    memory.sort_unstable();
    if let Some((pss, rss, private)) = memory.get(memory.len() / 2) {
        print!("; PSS {pss} kB, RSS {rss} kB, anonymous {private} kB");
    }
    println!();
    Ok(())
}

/// A process's PSS, RSS and anonymous memory (its own, not a file's), in kB.
#[cfg(target_os = "linux")]
fn rollup(pid: u32) -> Result<(u64, u64, u64), Error> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/smaps_rollup"))?;
    let of = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse().ok())
            .ok_or(format!("no {key}"))
    };
    Ok((of("Pss:")?, of("Rss:")?, of("Anonymous:")?))
}
