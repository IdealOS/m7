//! Capture one app's window to a PNG without running the desktop: a bus broker,
//! the compositor's desktop and the app all run in this process, with no display
//! and no other services. The window grows until its scroll views show all their
//! content, so the picture holds the whole window, and it's cropped to the window.
//!
//! cargo run -p app-host --example app-shot -- BUNDLE OUT.png [--scale S] [--theme light|dark]
//!
//! BUNDLE is a built app (apps/NAME/dist/app.js). `make gallery-shot` builds the
//! widget gallery and captures it to docs/screenshots/gallery.png at 2x.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bus_client::Client;
use compositor::desktop::Desktop;
use compositor::scene::Rect;
use compositor::{bus, demo, headless};

/// The desktop around the window, in logical pixels, kept in the picture.
const BORDER: f32 = 16.0;
/// How long nothing has to happen before the window counts as drawn.
const SETTLE: Duration = Duration::from_millis(500);
/// How long the app gets to open its window and draw it.
const TIMEOUT: Duration = Duration::from_secs(20);

struct Args {
    bundle: PathBuf,
    out: PathBuf,
    scale: f32,
    dark: bool,
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("app-shot: {e}\nusage: app-shot BUNDLE OUT.png [--scale S] [--theme light|dark]");
            return ExitCode::from(2);
        }
    };
    let dir = std::env::temp_dir().join(format!("app-shot-{}", std::process::id()));
    let result = capture(&args, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    match result {
        Ok(()) => {
            println!("wrote {}", args.out.display());
            // The broker and the app still run on their threads: just end.
            std::process::exit(0)
        }
        Err(e) => {
            eprintln!("app-shot: {e}");
            ExitCode::FAILURE
        }
    }
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut files = Vec::new();
    let (mut scale, mut dark) = (1.0, false);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--scale" => {
                scale = it
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|&s: &f32| s > 0.0)
                    .ok_or("--scale needs a number")?
            }
            "--theme" => {
                dark = match it.next().as_deref() {
                    Some("dark") => true,
                    Some("light") => false,
                    _ => return Err("--theme is light or dark".into()),
                }
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let [bundle, out] = <[PathBuf; 2]>::try_from(files).map_err(|_| "give a bundle and an output file")?;
    Ok(Args { bundle, out, scale, dark })
}

fn capture(args: &Args, dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let source =
        std::fs::read_to_string(&args.bundle).map_err(|e| format!("{}: {e}", args.bundle.display()))?;
    std::fs::create_dir_all(dir)?;
    let socket = dir.join("bus.sock");

    // The broker and a database (the gallery keeps a note in it), on their own
    // thread, both in the temporary directory.
    let (ready_tx, ready) = std::sync::mpsc::channel();
    let (services_socket, db_path) = (socket.clone(), dir.join("app-shot.db"));
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        rt.block_on(async move {
            let started = start_services(&services_socket, &db_path).await;
            let ok = started.is_ok();
            let _ = ready_tx.send(started);
            if ok {
                // Serve until the process ends.
                std::future::pending::<()>().await;
            }
        });
    });
    ready.recv()?.map_err(|e| format!("starting the bus and db: {e}"))?;

    // The compositor: its bus bridge, pumped into a desktop with nothing else on it.
    let bridge =
        bus::connect_with(Some(socket.clone()), || {}).ok_or("the compositor couldn't reach the bus")?;
    let (w, h) = (1280.0, 800.0);
    let mut desktop = Desktop::new(w, h);
    desktop.scene.set_dark(args.dark);
    desktop.scene.apply_all(demo::build(w, h, 0));
    desktop.set_screen(w, h);
    desktop.set_pixel_scale(args.scale);

    // The app, in app-host's runtime on its own thread.
    let name = args.bundle.display().to_string();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let local = tokio::task::LocalSet::new();
        let ended = local.block_on(&rt, async move {
            let client = Client::connect(&socket).await.map_err(|e| e.to_string())?;
            app_host::runtime::run(client, &name, &source).await
        });
        log::info!("the app ended: {ended:?}");
    });

    // Serve it until its window is open and quiet, grow the window to show
    // everything, and serve until it's quiet again.
    let started = Instant::now();
    serve_until_quiet(&mut desktop, &bridge, started)?;
    let window = desktop.apps.windows().next().ok_or("no window")?;
    bridge.send(desktop.fit_window_to_content(window));
    serve_until_quiet(&mut desktop, &bridge, started)?;

    // Render a screen big enough for the window and crop to it.
    let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
    let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
    let (sw, sh) = (w.max(r.x + r.w + BORDER), h.max(r.y + r.h + BORDER));
    desktop.scene.apply_all(demo::resize(sw, sh));
    desktop.set_screen(sw, sh);
    let img = headless::render(&desktop.draw_list(), sw as u32, sh as u32, args.scale)?;
    let s = args.scale;
    let around = Rect {
        x: (r.x - BORDER) * s,
        y: (r.y - BORDER) * s,
        w: (r.w + 2.0 * BORDER) * s,
        h: (r.h + 2.0 * BORDER) * s,
    };
    img.crop(around).save_png(&args.out)?;
    Ok(())
}

/// Start the broker on `socket` and the db service with a database at `db`.
/// They run as tasks on the calling runtime.
async fn start_services(socket: &Path, db: &Path) -> Result<(), String> {
    let listener = tokio::net::UnixListener::bind(socket).map_err(|e| e.to_string())?;
    tokio::spawn(busd::serve(listener, Box::new(busd::AllowAll), None));
    let service = Client::connect(socket).await.map_err(|e| e.to_string())?;
    service.claim(protocol::db::SERVICE).await.map_err(|e| e.to_string())?;
    let store = db::Store::open(db).map_err(|e| e.to_string())?;
    tokio::spawn(dbd::serve(service, store, dbd::Config::beside(db)));
    Ok(())
}

/// Serve the app until its window is open and nothing has happened for
/// [`SETTLE`].
fn serve_until_quiet(desktop: &mut Desktop, bridge: &bus::Bridge, started: Instant) -> Result<(), String> {
    let mut last = Instant::now();
    loop {
        let calls: Vec<_> = bridge.calls().collect();
        if !calls.is_empty() {
            last = Instant::now();
        }
        for call in calls {
            bridge.send(desktop.call(call));
        }
        desktop.tick(Instant::now());
        if !desktop.apps.is_empty() && last.elapsed() >= SETTLE {
            return Ok(());
        }
        if started.elapsed() > TIMEOUT {
            return Err(format!("no window from the app in {TIMEOUT:?}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
