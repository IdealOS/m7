//! Capture a whole desktop, with several apps' windows arranged just so, to a
//! PNG without a display: a bus broker, the compositor's desktop and the apps
//! all run in this process, with the same stand-in services as app-shot.
//!
//! cargo run -p app-host --example desktop-shot -- SCENE.json OUT.png [--scale S] [--apps DIR]
//! cargo run -p app-host --example desktop-shot -- SCENE.json FRAMES/ --frames 240 --fps 30
//!
//! With `--frames N`, OUT is a folder of N frames (frame-0000.png...), the snow
//! and animated shaders moving on 1/F of a second each: for a video
//! (`ffmpeg -framerate 30 -i FRAMES/frame-%04d.png -pix_fmt yuv420p out.mp4`).
//!
//! SCENE.json says what's on the desktop (`make desktop-shots` captures the
//! scenes in tools/desktop-shots/):
//!
//! ```json
//! {"size": [1600, 1000], "theme": "dark", "snow_caps": true,
//!  "docs": [{"type": "Setting", "data": {"key": "appearance.candy_cane_title_bars", "value": true}}],
//!  "windows": [{"app": "music", "x": 60, "y": 80, "w": 900, "h": 560, "steps": ["Songs"]}],
//!  "focus": 0}
//! ```
//!
//! A window's `app` is a folder in DIR (`apps` without `--apps`), built
//! (`dist/app.js`). `docs` go in the database first, then each window's app's
//! `screenshot.json` docs, as app-shot reads them, with `$blob` and `$link`
//! (`"setup": false` leaves it out), and its `mail`. Apps open in order,
//! each placed at `x`, `y` and sized `w` by `h` once it has drawn, then given
//! its steps (its screenshot.json's, then its own): text to click, `{"type": "..."}` to
//! type, `{"click_at": [x, y]}` a point in its frame, `{"move_to": [x, y]}` the pointer there, `{"wait": ms}` to let
//! it work. `focus` is the window shown active (the last without it; -1 clicks
//! none, so a menu the steps opened stays open), and
//! `snow_caps` piles snow on the windows' tops, as if it had snowed a while.
//!
//! Like app-shot, the same scene gives the same picture every time: seeded
//! documents get fixed ids and times, the apps' clocks and the menu bar's stand
//! at [`NOW`], and the snow and animated shaders at [`HELD_SECONDS`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bus_client::Client;
use compositor::desktop::Desktop;
use compositor::input::{Input, Key, Mods};
use compositor::{bus, demo, headless};
use serde_json::{Map, Value};

const SETTLE: Duration = Duration::from_millis(500);
const TIMEOUT: Duration = Duration::from_secs(30);
const SEEDED: i64 = 1_796_029_200_000;
const NOW: i64 = 1_796_040_000_000;
const SAMPLES: u32 = 60;
/// The compositor's last second of frames, as `screen` gives it (see app-shot).
const FRAMES: protocol::scene::FrameStats = protocol::scene::FrameStats { fps: 60, avg_ms: 2.4, max_ms: 5.1 };
/// Where animated shaders and the animated background stand: far enough in that
/// snow covers the screen.
const HELD_SECONDS: f32 = 30.0;

enum Step {
    Click(String),
    Type(String),
    ClickAt(f32, f32),
    Wait(u64),
    MoveTo(f32, f32),
}

struct Win {
    bundle: PathBuf,
    x: f32,
    y: f32,
    w: u32,
    h: u32,
    steps: Vec<Step>,
}

struct SceneFile {
    size: (f32, f32),
    dark: bool,
    mail: bool,
    snow_caps: bool,
    docs: Vec<(Value, PathBuf)>,
    windows: Vec<Win>,
    focus: Option<usize>,
    /// `"focus": -1`: click no title bar (a menu the steps opened stays open).
    no_focus: bool,
}

fn steps_of(v: Option<&Value>) -> Result<Vec<Step>, String> {
    let Some(v) = v else { return Ok(Vec::new()) };
    let items = v.as_array().ok_or("steps is an array")?;
    items
        .iter()
        .map(|v| {
            if let Value::String(s) = v {
                return Ok(Step::Click(s.clone()));
            }
            if let Some(t) = v.get("type").and_then(Value::as_str) {
                return Ok(Step::Type(t.to_owned()));
            }
            if let Some(ms) = v.get("wait").and_then(Value::as_u64) {
                return Ok(Step::Wait(ms));
            }
            if let Some([x, y]) = v.get("move_to").and_then(Value::as_array).map(|a| a.as_slice()) {
                let n = |v: &Value| v.as_f64().map(|f| f as f32).ok_or("move_to is [x, y]");
                return Ok(Step::MoveTo(n(x)?, n(y)?));
            }
            if let Some([x, y]) = v.get("click_at").and_then(Value::as_array).map(|a| a.as_slice()) {
                let n = |v: &Value| v.as_f64().map(|f| f as f32).ok_or("click_at is [x, y]");
                return Ok(Step::ClickAt(n(x)?, n(y)?));
            }
            Err(format!("a step I don't know: {v}"))
        })
        .collect()
}

impl SceneFile {
    fn read(path: &Path, apps: &Path) -> Result<SceneFile, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| at(&e))?).map_err(|e| at(&e))?;
        let here = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let size = match file.get("size").and_then(Value::as_array).map(|a| a.as_slice()) {
            Some([w, h]) => (w.as_f64().unwrap_or(1600.0) as f32, h.as_f64().unwrap_or(1000.0) as f32),
            _ => (1600.0, 1000.0),
        };
        let mut docs: Vec<(Value, PathBuf)> = file
            .get("docs")
            .and_then(Value::as_array)
            .map(|a| a.iter().map(|d| (d.clone(), here.clone())).collect())
            .unwrap_or_default();
        let mut mail = file.get("mail").and_then(Value::as_bool).unwrap_or(false);
        let mut windows = Vec::new();
        for w in file.get("windows").and_then(Value::as_array).ok_or_else(|| at(&"no windows"))? {
            let app = w.get("app").and_then(Value::as_str).ok_or_else(|| at(&"a window has no app"))?;
            let bundle = apps.join(app).join("dist").join("app.js");
            let mut steps = Vec::new();
            let setup = apps.join(app).join("screenshot.json");
            let use_setup = w.get("setup").and_then(Value::as_bool).unwrap_or(true);
            if use_setup && setup.exists() {
                let s: Value = serde_json::from_str(&std::fs::read_to_string(&setup).map_err(|e| at(&e))?)
                    .map_err(|e| at(&e))?;
                let dir = setup.parent().unwrap_or(Path::new(".")).to_path_buf();
                for d in s.get("docs").and_then(Value::as_array).into_iter().flatten() {
                    docs.push((d.clone(), dir.clone()));
                }
                mail |= s.get("mail").and_then(Value::as_bool).unwrap_or(false);
                if !w.get("skip_setup_steps").and_then(Value::as_bool).unwrap_or(false) {
                    steps.extend(steps_of(s.get("steps")).map_err(|e| at(&e))?);
                }
            }
            steps.extend(steps_of(w.get("steps")).map_err(|e| at(&e))?);
            let num = |k: &str, d: f64| w.get(k).and_then(Value::as_f64).unwrap_or(d);
            windows.push(Win {
                bundle,
                x: num("x", 40.0) as f32,
                y: num("y", 60.0) as f32,
                w: num("w", 800.0) as u32,
                h: num("h", 560.0) as u32,
                steps,
            });
        }
        Ok(SceneFile {
            size,
            dark: file.get("theme").and_then(Value::as_str) == Some("dark"),
            mail,
            snow_caps: file.get("snow_caps").and_then(Value::as_bool).unwrap_or(false),
            docs,
            windows,
            focus: file.get("focus").and_then(Value::as_u64).map(|n| n as usize),
            no_focus: file.get("focus").and_then(Value::as_i64) == Some(-1),
        })
    }
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut files = Vec::new();
    let mut scale = 2.0;
    let mut apps = PathBuf::from("apps");
    let mut video = Video { frames: 0, fps: 30.0 };
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        if a == "--scale" {
            scale = it.next().and_then(|s| s.parse().ok()).unwrap_or(2.0);
        } else if a == "--frames" {
            video.frames = it.next().and_then(|s| s.parse().ok()).unwrap_or(0);
        } else if a == "--fps" {
            video.fps = it.next().and_then(|s| s.parse().ok()).filter(|f: &f32| *f > 0.0).unwrap_or(30.0);
        } else if a == "--apps" {
            apps = it.next().map(PathBuf::from).unwrap_or(apps);
        } else {
            files.push(PathBuf::from(a));
        }
    }
    let [scene, out] = match <[PathBuf; 2]>::try_from(files) {
        Ok(f) => f,
        Err(_) => {
            eprintln!("usage: desktop-shot SCENE.json OUT.png [--scale S] [--apps DIR]");
            return ExitCode::from(2);
        }
    };
    let dir = std::env::temp_dir().join(format!("desktop-shot-{}", std::process::id()));
    let result = SceneFile::read(&scene, &apps)
        .map_err(Into::into)
        .and_then(|s| capture(&s, &out, scale, video, &dir));
    let _ = std::fs::remove_dir_all(&dir);
    match result {
        Ok(()) => {
            println!("wrote {}", out.display());
            std::process::exit(0)
        }
        Err(e) => {
            eprintln!("desktop-shot: {e}");
            ExitCode::FAILURE
        }
    }
}

fn capture(
    scene: &SceneFile,
    out: &Path,
    scale: f32,
    video: Video,
    dir: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    std::fs::create_dir_all(dir)?;
    let socket = dir.join("bus.sock");

    let (ready_tx, ready) = std::sync::mpsc::channel();
    let (services_socket, services_dir) = (socket.clone(), dir.to_path_buf());
    let (docs, mail) = (scene.docs.clone(), scene.mail);
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async move {
            let started = start_services(&services_socket, &services_dir, &docs, mail).await;
            let ok = started.is_ok();
            let _ = ready_tx.send(started);
            if ok {
                std::future::pending::<()>().await;
            }
        });
    });
    ready.recv()?.map_err(|e| format!("starting the services: {e}"))?;

    let bridge =
        bus::connect_with(Some(socket.clone()), || {}).ok_or("the compositor couldn't reach the bus")?;
    let (w, h) = scene.size;
    let mut desktop = Desktop::new(w, h);
    desktop.scene.set_dark(scene.dark);
    desktop.scene.apply_all(demo::build(w, h, 0));
    desktop.set_screen(w, h);
    desktop.set_pixel_scale(scale);
    desktop.set_frame_stats(FRAMES);
    // The menu bar's clock, the snow and animated shaders stand still.
    desktop.hold_time(std::time::UNIX_EPOCH + Duration::from_millis(NOW as u64), HELD_SECONDS);
    // Let the settings (theme, background, title bars) arrive.
    serve_for(&mut desktop, &bridge, Duration::from_millis(800));

    let mut opened: Vec<u64> = Vec::new();
    for win in &scene.windows {
        let source =
            std::fs::read_to_string(&win.bundle).map_err(|e| format!("{}: {e}", win.bundle.display()))?;
        let source = format!(
            "{{ const Real = Date; globalThis.Date = class extends Real {{ \
               constructor(...a) {{ super(...(a.length ? a : [{NOW}])); }} static now() {{ return {NOW}; }} }}; }}\n{source}"
        );
        let name = win.bundle.display().to_string();
        let app_socket = socket.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
            let local = tokio::task::LocalSet::new();
            let ended = local.block_on(&rt, async move {
                let client = Client::connect(&app_socket).await.map_err(|e| e.to_string())?;
                app_host::runtime::run(client, &name, &source).await
            });
            log::info!("the app ended: {ended:?}");
        });
        let want = opened.len() + 1;
        serve_until_quiet(&mut desktop, &bridge, Instant::now(), want)?;
        let window = desktop
            .apps
            .windows()
            .find(|w| !opened.contains(w))
            .ok_or_else(|| format!("no window from {}", win.bundle.display()))?;
        opened.push(window);
        bridge.send(desktop.place_window(window, win.x, win.y, win.w, win.h));
        serve_until_quiet(&mut desktop, &bridge, Instant::now(), want)?;
        for step in &win.steps {
            match step {
                Step::Click(label) => {
                    let deadline = Instant::now() + TIMEOUT;
                    let r = loop {
                        let list = desktop.draw_list();
                        if let Some(t) = list.layers.iter().flat_map(|l| &l.texts).rfind(|t| &t.text == label)
                        {
                            break t.rect;
                        }
                        if Instant::now() > deadline {
                            return Err(format!("nothing says {label:?} to click").into());
                        }
                        serve_for(&mut desktop, &bridge, Duration::from_millis(50));
                    };
                    click(&mut desktop, &bridge, r.x + r.w / 2.0, r.y + r.h / 2.0);
                }
                Step::ClickAt(x, y) => {
                    let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
                    let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
                    click(&mut desktop, &bridge, r.x + x, r.y + y);
                }
                Step::Type(text) => {
                    for c in text.chars() {
                        let key = Input::Key { key: Key::Char(c), mods: Mods::default() };
                        bridge.send(desktop.input(key).1);
                    }
                }
                Step::MoveTo(x, y) => {
                    let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
                    let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
                    bridge.send(desktop.input(Input::MotionTo { x: r.x + x, y: r.y + y }).1);
                }
                Step::Wait(ms) => serve_for(&mut desktop, &bridge, Duration::from_millis(*ms)),
            }
            serve_until_quiet(&mut desktop, &bridge, Instant::now(), want)?;
        }
    }
    // Show the chosen window active: click its title bar, away from its title.
    let focus = scene.focus.and_then(|i| opened.get(i)).or(opened.last()).copied();
    if let Some(window) = focus.filter(|_| !scene.no_focus) {
        let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
        let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
        click(&mut desktop, &bridge, r.x + r.w - 160.0, r.y + 10.0);
        serve_until_quiet(&mut desktop, &bridge, Instant::now(), opened.len())?;
    }
    // The pointer off to the top bar's empty middle, so nothing shows hovered,
    // and transitions finished.
    bridge.send(desktop.input(Input::MotionTo { x: w / 2.0, y: 8.0 }).1);
    serve_for(&mut desktop, &bridge, Duration::from_millis(1500));
    if scene.snow_caps {
        desktop.fill_snow_caps();
    }
    serve_for(&mut desktop, &bridge, Duration::from_millis(100));
    if video.frames == 0 {
        let img = headless::render(&desktop.draw_list(), w as u32, h as u32, scale)?;
        img.save_png(out)?;
        return Ok(());
    }
    // A video: OUT is a folder of frames, the snow and shaders moving on a
    // frame's worth of time each.
    std::fs::create_dir_all(out)?;
    let wall = std::time::UNIX_EPOCH + Duration::from_millis(NOW as u64);
    for i in 0..video.frames {
        desktop.hold_time(wall, HELD_SECONDS + i as f32 / video.fps);
        desktop.tick(Instant::now());
        let img = headless::render(&desktop.draw_list(), w as u32, h as u32, scale)?;
        img.save_png(&out.join(format!("frame-{i:04}.png")))?;
    }
    Ok(())
}

/// `--frames N --fps F`: N frames, F a second, instead of one picture.
#[derive(Clone, Copy)]
struct Video {
    frames: u32,
    fps: f32,
}

/// Start the broker on `socket` and the services, with their files in `dir`
/// and the database holding `docs` (see [`Setup`]; `{"file": ...}` blobs are
/// in `docs_dir`), and with `mail` maild. They run as tasks on the calling
/// runtime's local set.
async fn start_services(
    socket: &Path,
    dir: &Path,
    docs: &[(Value, PathBuf)],
    mail: bool,
) -> Result<(), String> {
    let listener = tokio::net::UnixListener::bind(socket).map_err(|e| e.to_string())?;
    tokio::spawn(busd::serve(listener, Box::new(busd::AllowAll), None));
    let claim = async |name: &str| -> Result<Client, String> {
        let client = Client::connect(socket).await.map_err(|e| e.to_string())?;
        client.claim(name).await.map_err(|e| format!("{name}: {e}"))?;
        Ok(client)
    };

    let db_path = dir.join("app-shot.db");
    let config = dbd::Config::beside(&db_path);
    let mut store = db::Store::open(&db_path).map_err(|e| e.to_string())?;
    seed(&mut store, &config.blobs, docs)?;
    tokio::spawn(dbd::serve(claim(protocol::db::SERVICE).await?, store, config));

    let silent = audiod::Config { silent: true, volume: 0.0, ..Default::default() };
    let engine = audiod::Engine::start(&silent);
    tokio::task::spawn_local(audiod::serve(claim(protocol::audio::SERVICE).await?, engine));
    tokio::spawn(serve_sysmon(claim(protocol::sysmon::SERVICE).await?));
    let network = netd::Backend::Fake(Default::default());
    tokio::spawn(netd::serve(claim(protocol::net::SERVICE).await?, network));
    let bluetooth = btd::Backend::Fake(Default::default());
    tokio::spawn(btd::serve(claim(protocol::bluetooth::SERVICE).await?, bluetooth));
    let import = importd::Config {
        mounts: dir.join("mounts"),
        // A folder that isn't there: a drive with no size, the same everywhere.
        drives: drives::Drives::Dir(dir.join("no-drive")),
        dir_root: None,
        reader: dir.join("no-reader"),
        zone: importd::photo::Zone::Fixed(0),
        covers: None,
        cover_pause: std::time::Duration::ZERO,
    };
    tokio::spawn(importd::serve(claim(protocol::import::SERVICE).await?, import));
    let shell = ptyd::Config { shell: shell(&dir.join("home"))?, dir: dir.join("home") };
    tokio::spawn(ptyd::serve(claim(protocol::pty::SERVICE).await?, shell));
    if mail {
        let fake = maild::fake::Fake::sample();
        fake.set_clock(NOW);
        let source = maild::Source::Fake(std::sync::Arc::new(fake));
        tokio::task::spawn_local(maild::serve(claim(protocol::mail::SERVICE).await?, source));
    }
    Ok(())
}

/// A shell for the terminal that shows nothing of this machine: it lists a
/// made-up home folder, then prompts with `$`, with no environment.
fn shell(home: &Path) -> Result<Vec<String>, String> {
    for folder in ["Music", "Pictures", "projects"] {
        std::fs::create_dir_all(home.join(folder)).map_err(|e| e.to_string())?;
    }
    for file in ["notes.md", "todo.txt"] {
        std::fs::write(home.join(file), "").map_err(|e| e.to_string())?;
    }
    let script = "printf '$ ls -F\\n'; ls -F; exec env -i HOME=\"$PWD\" TERM=\"$TERM\" PS1='$ ' /bin/sh -i";
    Ok(["/bin/sh", "-c", script].map(String::from).to_vec())
}

/// Create the setup's `docs` in `store`, in order, with their blobs in
/// `blobs` (see [`Setup`]).
fn seed(store: &mut db::Store, blobs: &Path, docs: &[(Value, PathBuf)]) -> Result<(), String> {
    let blobs = db::Blobs::new(blobs).map_err(|e| e.to_string())?;
    let mut ids: HashMap<String, String> = HashMap::new();
    for (i, (entry, beside)) in docs.iter().enumerate() {
        let at = |why: &str| format!("setup docs[{i}]: {why}");
        let doc_type = entry.get("type").and_then(Value::as_str).ok_or_else(|| at("no \"type\""))?;
        let mut data = entry.get("data").cloned().unwrap_or_else(|| Value::Object(Map::new()));
        resolve(&mut data, &mut |v| {
            let obj = v.as_object()?;
            if obj.len() != 1 {
                return None;
            }
            if let Some(Value::String(name)) = obj.get("$link") {
                let name = name.strip_prefix('@')?;
                return Some(
                    ids.get(name)
                        .map(|id| serde_json::json!({ "$link": id }))
                        .ok_or(format!("no document as {name:?} yet")),
                );
            }
            let blob = obj.get("$blob")?.as_object()?;
            let bytes = match (blob.get("text"), blob.get("file")) {
                (Some(Value::String(t)), None) => Ok(t.clone().into_bytes()),
                (None, Some(Value::String(f))) => {
                    std::fs::read(beside.join(f)).map_err(|e| format!("{f}: {e}"))
                }
                _ => Err("a $blob is {\"text\": ...} or {\"file\": ...}".to_string()),
            };
            Some(bytes.and_then(|bytes| {
                let (hash, size) = blobs.write(&mut bytes.as_slice(), u64::MAX).map_err(|e| e.to_string())?;
                store.add_blob(&hash, size).map_err(|e| e.to_string())?;
                Ok(serde_json::json!({ "$blob": hash }))
            }))
        })
        .map_err(|e| at(&e))?;
        let data = data.as_object().ok_or_else(|| at("\"data\" is an object"))?;
        let doc = store.create(doc_type, data, "app-shot").map_err(|e| at(&e.to_string()))?;
        let id = format!("01960000-0000-7000-8000-{:012x}", i + 1);
        settle(store, &doc.id, &id, SEEDED + 60_000 * i as i64).map_err(|e| at(&e.to_string()))?;
        if let Some(name) = entry.get("as").and_then(Value::as_str) {
            ids.insert(name.to_string(), id);
        }
    }
    Ok(())
}

/// Give the just-created document `id` the id `new`, made at `at` (ms since
/// the epoch), as if it had always been: nothing links to it yet.
fn settle(store: &db::Store, id: &str, new: &str, at: i64) -> rusqlite::Result<()> {
    let conn = store.connection();
    conn.execute(
        "UPDATE change_sets SET at = ?2 WHERE id IN
             (SELECT change_set FROM doc_versions WHERE doc = (SELECT doc FROM documents WHERE id = ?1))",
        rusqlite::params![id, at],
    )?;
    conn.execute(
        "UPDATE documents SET id = ?2, created = ?3, updated = ?3 WHERE id = ?1",
        rusqlite::params![id, new, at],
    )?;
    Ok(())
}

/// Stand in for sysmond: every `watch` gets a minute of the pretend device's
/// samples a second apart, at once, and stays open; a `sample` gets the last.
/// sysmond's own readings follow the clock, so they'd differ from run to run.
async fn serve_sysmon(bus: Client) {
    use protocol::sysmon::{SampleParams, method};
    let Some(mut requests) = bus.take_requests() else { return };
    let mut fake = sysmond::fake::Fake::default();
    let mut prev = fake.read(0.0, true);
    let samples: Vec<_> = (1..=SAMPLES)
        .map(|i| {
            let now = fake.read(f64::from(i), true);
            let sample = sysmond::reading::sample(&prev, &now);
            prev = now;
            sample
        })
        .collect();
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, params, stream, .. } = incoming else { continue };
        let params: SampleParams = serde_json::from_value(params).unwrap_or_default();
        let view = |s| serde_json::to_value(sysmond::reading::view(s, &params)).expect("samples serialize");
        if method == method::WATCH && stream {
            for s in &samples {
                let _ = bus.stream(id, view(s)).await;
            }
        } else {
            let _ = bus.respond(id, Ok(view(samples.last().expect("a minute of them")))).await;
        }
    }
}

/// Replace each value in `v` for which `f` gives a replacement, outermost first.
fn resolve(v: &mut Value, f: &mut impl FnMut(&Value) -> Option<Result<Value, String>>) -> Result<(), String> {
    if let Some(new) = f(v) {
        *v = new?;
        return Ok(());
    }
    match v {
        Value::Array(items) => items.iter_mut().try_for_each(|item| resolve(item, f)),
        Value::Object(fields) => fields.values_mut().try_for_each(|field| resolve(field, f)),
        _ => Ok(()),
    }
}

/// Serve the app for `time`.
fn serve_for(desktop: &mut Desktop, bridge: &bus::Bridge, time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        for call in bridge.calls().collect::<Vec<_>>() {
            bridge.send(desktop.call(call));
        }
        desktop.tick(Instant::now());
        let _ = desktop.draw_list();
        desktop.frames_done();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Click at (`x`, `y`) on the desktop, at a person's pace.
fn click(desktop: &mut Desktop, bridge: &bus::Bridge, x: f32, y: f32) {
    for input in [Input::MotionTo { x, y }, Input::Button { pressed: true }, Input::Button { pressed: false }]
    {
        bridge.send(desktop.input(input).1);
        serve_for(desktop, bridge, Duration::from_millis(80));
    }
}

/// Serve the app until its window is open and nothing has happened for
/// [`SETTLE`].
fn serve_until_quiet(
    desktop: &mut Desktop,
    bridge: &bus::Bridge,
    started: Instant,
    windows: usize,
) -> Result<(), String> {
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
        // Images still decoding would show as placeholders.
        if desktop.apps.len() >= windows && last.elapsed() >= SETTLE && !desktop.decoding_images() {
            return Ok(());
        }
        if started.elapsed() > TIMEOUT {
            return Err(format!("no window from the app in {TIMEOUT:?}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
