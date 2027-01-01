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
//! (`dist/sources.json`). `docs` go in the database first, then each window's app's
//! `screenshot.json` docs, as app-shot reads them, with `$blob` and `$link`
//! (`"setup": false` leaves it out), and its `mail`. Apps open in order,
//! each placed at `x`, `y` and sized `w` by `h` once it has drawn, then given
//! its steps (its screenshot.json's, then its own): text to click, `{"type": "..."}` to
//! type, `{"click_at": [x, y]}` a point in its frame,
//! `{"secondary_at": [x, y]}` a secondary click there, `{"move_to": [x, y]}` the pointer there, `{"wait": ms}` to let
//! it work. `focus` is the window shown active (the last without it; -1 clicks
//! none, so a menu the steps opened stays open), and
//! `snow_caps` piles snow on the windows' tops, as if it had snowed a while.
//! `"battery": {"percent": 78, "state": "discharging", "plugged_in": false}` gives the
//! device a battery (sysmon's, with its other fields if wanted).
//! `"pointer": [x, y]` leaves the pointer there, not out of the way in the top bar.
//! `"controlled": [x, y]` has another computer in control, whose pointer came in there.
//! `"listening": "org.moxon-os.notes"` has that app recording from the microphone.
//! `"backlight": 70` makes it a laptop: its screen has a backlight, at 70%, and a gamma
//! table, and it can sleep.
//!
//! A demo video: with OUT ending in `.mp4`, the scene's `film` steps are played
//! once its windows are as the steps above left them, and filmed (see [`film`]):
//! the pointer glides to what it clicks, and text is typed at a person's pace.
//!
//! cargo run --release -p app-host --example desktop-shot -- SCENE.json OUT.mp4
//!
//! ```json
//! {"size": [1440, 810], "video": {"width": 1920, "fps": 60}, "random": 7,
//!  "windows": [{"app": "mail", "x": 130, "y": 50, "w": 1180, "h": 660}],
//!  "film": [{"caption": "Search as you type"}, "Search", {"type": "lunch"}, {"wait": 800}]}
//! ```
//!
//! The steps are the same as a window's, in the window shown active (or the one
//! `"window"` says), and more besides, which a window's can use too:
//! `{"key": "Enter", "mods": ["shift"]}` a key; `{"action": "undo"}` asks for an
//! action (see docs/keymap.md), whatever its keys are; `{"drag": [x, y], "to": [x, y]}`
//! a drag between points in the frame; `{"scroll": 300}` the wheel, where the
//! pointer is; `{"caption": "..."}` words under the action (`""` takes them
//! away); `{"deliver": {"from", "subject", "text"}}` new mail arriving.
//! `random` seeds the apps' `Math.random`, so a game deals the same cards every
//! time. `mail` can be a list of messages for the sample mailbox, beside the ones
//! it has: `{"from", "subject", "text" or "html", "hours_ago", "labels"}`.
//!
//! Like app-shot, the same scene gives the same picture every time: seeded
//! documents get fixed ids and times, the apps' clocks and the menu bar's stand
//! at [`NOW`], and the snow and animated shaders at [`HELD_SECONDS`].

mod film;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bus_client::Client;
use compositor::desktop::{Call, Desktop};
use compositor::input::{Input, Key, Mods};
use compositor::{bus, demo, headless};
use film::{Camera, VideoSpec};
use protocol::bus::Sender;
use protocol::scene::{ControlEvent, ControlInputParams};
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

#[derive(Debug, Clone, PartialEq)]
enum Step {
    Click(String),
    Type(String),
    ClickAt(f32, f32),
    SecondaryAt(f32, f32),
    Wait(u64),
    MoveTo(f32, f32),
    Key(Key, Mods),
    Act(protocol::keymap::Action),
    Drag((f32, f32), (f32, f32)),
    Scroll(f32),
    /// Words shown under the action; empty takes them away. Only on film.
    Caption(String),
    Deliver(Letter),
}

/// A message for the sample mailbox.
#[derive(Debug, Clone, PartialEq)]
struct Letter {
    from: String,
    subject: String,
    text: String,
    html: Option<String>,
    hours_ago: f64,
    labels: Vec<String>,
}

impl Letter {
    fn read(v: &Value) -> Result<Letter, String> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        let labels = v
            .get("labels")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect());
        Ok(Letter {
            from: text("from").ok_or("a message has no \"from\"")?,
            subject: text("subject").ok_or("a message has no \"subject\"")?,
            text: text("text").unwrap_or_default(),
            html: text("html"),
            hours_ago: v.get("hours_ago").and_then(Value::as_f64).unwrap_or(0.0),
            labels: labels.unwrap_or_else(|| vec!["INBOX".into(), "UNREAD".into()]),
        })
    }

    fn deliver(&self, to: &maild::fake::Fake) {
        let date = NOW - (self.hours_ago * 3_600_000.0) as i64;
        let labels: Vec<&str> = self.labels.iter().map(String::as_str).collect();
        match &self.html {
            Some(html) => to.deliver_html_at(&self.from, &self.subject, html, date, &labels),
            None => to.deliver_at(&self.from, &self.subject, &self.text, date, &labels, None),
        };
    }
}

struct Win {
    /// Its app's id.
    app: String,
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
    /// Whether there's a mailbox, and the messages in it beside the sample's.
    mail: Option<Vec<Letter>>,
    snow_caps: bool,
    /// Where the pointer is in the picture, if not out of the way.
    pointer: Option<(f32, f32)>,
    /// The screen's backlight, as a percentage: a laptop's, with a gamma table too.
    backlight: Option<u8>,
    battery: Option<protocol::sysmon::Battery>,
    /// Where the pointer of another computer in control came in.
    controlled: Option<(f32, f32)>,
    /// The app recording from the microphone.
    listening: Option<String>,
    docs: Vec<(Value, PathBuf)>,
    windows: Vec<Win>,
    focus: Option<usize>,
    /// `"focus": -1`: click no title bar (a menu the steps opened stays open).
    no_focus: bool,
    video: VideoSpec,
    /// What to film, each with the window it's in (the one in focus if none).
    film: Vec<(Step, Option<usize>)>,
    random: u32,
}

fn point(v: &Value, what: &str) -> Result<(f32, f32), String> {
    match v.as_array().map(Vec::as_slice) {
        Some([x, y]) if x.is_number() && y.is_number() => {
            Ok((x.as_f64().unwrap_or(0.0) as f32, y.as_f64().unwrap_or(0.0) as f32))
        }
        _ => Err(format!("{what} is [x, y]")),
    }
}

/// A key by its name (`Enter`, `Left`), or the character it types.
fn key_named(name: &str) -> Result<Key, String> {
    Ok(match name {
        "Tab" => Key::Tab,
        "Enter" => Key::Enter,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "Delete" => Key::Delete,
        "Left" => Key::Left,
        "Right" => Key::Right,
        "Up" => Key::Up,
        "Down" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PageUp" => Key::PageUp,
        "PageDown" => Key::PageDown,
        _ => match (name.chars().next(), name.chars().count()) {
            (Some(c), 1) => Key::Char(c),
            _ => return Err(format!("no key named {name:?}")),
        },
    })
}

fn mods_of(v: Option<&Value>) -> Result<Mods, String> {
    let mut mods = Mods::default();
    for m in v.and_then(Value::as_array).into_iter().flatten() {
        match m.as_str() {
            Some("ctrl") => mods.ctrl = true,
            Some("alt") => mods.alt = true,
            Some("shift") => mods.shift = true,
            Some("logo") => mods.logo = true,
            _ => return Err(format!("no modifier key {m}")),
        }
    }
    Ok(mods)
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
            if let Some(t) = v.get("click").and_then(Value::as_str) {
                return Ok(Step::Click(t.to_owned()));
            }
            if let Some(t) = v.get("type").and_then(Value::as_str) {
                return Ok(Step::Type(t.to_owned()));
            }
            if let Some(ms) = v.get("wait").and_then(Value::as_u64) {
                return Ok(Step::Wait(ms));
            }
            if let Some(to) = v.get("move_to") {
                return point(to, "move_to").map(|(x, y)| Step::MoveTo(x, y));
            }
            if let Some(at) = v.get("click_at") {
                return point(at, "click_at").map(|(x, y)| Step::ClickAt(x, y));
            }
            if let Some(at) = v.get("secondary_at") {
                return point(at, "secondary_at").map(|(x, y)| Step::SecondaryAt(x, y));
            }
            if let Some(from) = v.get("drag") {
                let to = v.get("to").ok_or("a drag has no \"to\"")?;
                return Ok(Step::Drag(point(from, "drag")?, point(to, "to")?));
            }
            if let Some(k) = v.get("key").and_then(Value::as_str) {
                return Ok(Step::Key(key_named(k)?, mods_of(v.get("mods"))?));
            }
            if let Some(a) = v.get("action").and_then(Value::as_str) {
                return Ok(Step::Act(a.parse()?));
            }
            if let Some(dy) = v.get("scroll").and_then(Value::as_f64) {
                return Ok(Step::Scroll(dy as f32));
            }
            if let Some(t) = v.get("caption").and_then(Value::as_str) {
                return Ok(Step::Caption(t.to_owned()));
            }
            if let Some(m) = v.get("deliver") {
                return Letter::read(m).map(Step::Deliver);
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
        let mut mail = match file.get("mail") {
            Some(Value::Array(letters)) => {
                Some(letters.iter().map(Letter::read).collect::<Result<_, _>>().map_err(|e| at(&e))?)
            }
            v => v.and_then(Value::as_bool).unwrap_or(false).then(Vec::new),
        };
        let mut windows = Vec::new();
        let mut installed = Vec::new();
        for w in file.get("windows").and_then(Value::as_array).ok_or_else(|| at(&"no windows"))? {
            let app = w.get("app").and_then(Value::as_str).ok_or_else(|| at(&"a window has no app"))?;
            let bundle = apps.join(app).join("dist").join(app_host::install::SOURCES_FILE);
            // As installing it would, what the compositor reads of an app: its keys.
            let manifest = app_host::install::Manifest::read(&bundle.with_file_name("manifest.json"))?;
            if let Some(keymap) = &manifest.keymap {
                let data = serde_json::json!({"id": manifest.id, "name": manifest.name, "keymap": keymap});
                let doc = serde_json::json!({"type": "App", "data": data});
                if !installed.iter().any(|(d, _)| *d == doc) {
                    installed.push((doc, apps.to_path_buf()));
                }
            }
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
                if s.get("mail").and_then(Value::as_bool).unwrap_or(false) {
                    mail.get_or_insert_default();
                }
                if !w.get("skip_setup_steps").and_then(Value::as_bool).unwrap_or(false) {
                    steps.extend(steps_of(s.get("steps")).map_err(|e| at(&e))?);
                }
            }
            steps.extend(steps_of(w.get("steps")).map_err(|e| at(&e))?);
            let num = |k: &str, d: f64| w.get(k).and_then(Value::as_f64).unwrap_or(d);
            windows.push(Win {
                app: manifest.id,
                bundle,
                x: num("x", 40.0) as f32,
                y: num("y", 60.0) as f32,
                w: num("w", 800.0) as u32,
                h: num("h", 560.0) as u32,
                steps,
            });
        }
        docs.extend(installed);
        let steps = steps_of(file.get("film")).map_err(|e| at(&e))?;
        let places = file.get("film").and_then(Value::as_array).into_iter().flatten();
        let places = places.map(|v| v.get("window").and_then(Value::as_u64).map(|n| n as usize));
        let film: Vec<_> = steps.into_iter().zip(places).collect();
        if let Some(n) = film.iter().filter_map(|(_, w)| *w).find(|n| *n >= windows.len()) {
            return Err(at(&format!("a film step is in window {n}, which isn't there")));
        }
        Ok(SceneFile {
            size,
            dark: file.get("theme").and_then(Value::as_str) == Some("dark"),
            mail,
            snow_caps: file.get("snow_caps").and_then(Value::as_bool).unwrap_or(false),
            pointer: file.get("pointer").map(|v| point(v, "pointer")).transpose()?,
            backlight: file.get("backlight").and_then(Value::as_u64).and_then(|v| u8::try_from(v).ok()),
            battery: file
                .get("battery")
                .map(|v| serde_json::from_value(v.clone()).map_err(|e| at(&format!("battery: {e}"))))
                .transpose()?,
            controlled: file
                .get("controlled")
                .map(|v| point(v, "controlled"))
                .transpose()
                .map_err(|e| at(&e))?,
            listening: file.get("listening").and_then(Value::as_str).map(str::to_owned),
            docs,
            windows,
            focus: file.get("focus").and_then(Value::as_u64).map(|n| n as usize),
            no_focus: file.get("focus").and_then(Value::as_i64) == Some(-1),
            video: VideoSpec::of(file.get("video")),
            film,
            random: file.get("random").and_then(Value::as_u64).unwrap_or(1) as u32,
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
            eprintln!("usage: desktop-shot SCENE.json OUT.png|OUT.mp4 [--scale S] [--apps DIR]");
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

    let filming = out.extension().is_some_and(|e| e == "mp4");

    let (ready_tx, ready) = std::sync::mpsc::channel();
    let (post, letters) = tokio::sync::mpsc::unbounded_channel();
    let (services_socket, services_dir) = (socket.clone(), dir.to_path_buf());
    let (docs, mail, battery) = (scene.docs.clone(), scene.mail.clone(), scene.battery);
    // The images each app ships with, beside its bundle, as installing stores them.
    let assets: Vec<PathBuf> = scene.windows.iter().map(|w| w.bundle.with_file_name("assets")).collect();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async move {
            let started =
                start_services(&services_socket, &services_dir, &docs, &assets, mail, battery, letters).await;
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
    // As on a device, not in a window on a Mac.
    desktop.set_restarts(true);
    desktop.set_pixel_scale(scale);
    desktop.set_frame_stats(FRAMES);
    if let Some(level) = scene.backlight {
        desktop.set_panel(Some(level), true);
        desktop.set_suspends(false);
    }
    // The menu bar's clock, the snow and animated shaders stand still.
    desktop.hold_time(std::time::UNIX_EPOCH + Duration::from_millis(NOW as u64), HELD_SECONDS);
    // Let the settings (theme, background, title bars) arrive.
    serve_for(&mut desktop, &bridge, Duration::from_millis(800));

    let mut stage = Stage { desktop, bridge, post, camera: None };
    // Filmed, a game deals the same cards every time.
    let random = if filming { seeded_random(scene.random) } else { String::new() };
    let mut opened: Vec<u64> = Vec::new();
    for win in &scene.windows {
        let program = app_host::runtime::Program::read(&win.bundle)?;
        let preamble = format!(
            "{{ const Real = Date; globalThis.Date = class extends Real {{ \
               constructor(...a) {{ super(...(a.length ? a : [{NOW}])); }} static now() {{ return {NOW}; }} }}; }}{random}\n"
        );
        let app_socket = socket.clone();
        let app = win.app.clone();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
            let local = tokio::task::LocalSet::new();
            let ended = local.block_on(&rt, async move {
                let client = Client::connect(&app_socket).await.map_err(|e| e.to_string())?;
                app_host::runtime::run_program_with(client, program, Some(&app), Some(&preamble)).await
            });
            log::info!("the app ended: {ended:?}");
        });
        let want = opened.len() + 1;
        stage.settle(want)?;
        let window = stage
            .desktop
            .apps
            .windows()
            .find(|w| !opened.contains(w))
            .ok_or_else(|| format!("no window from {}", win.bundle.display()))?;
        opened.push(window);
        stage.bridge.send(stage.desktop.place_window(window, win.x, win.y, win.w, win.h));
        stage.settle(want)?;
        for step in &win.steps {
            stage.perform(step, window)?;
            stage.settle(want)?;
        }
    }
    // Show the chosen window active: click its title bar, away from its title.
    let focus = scene.focus.and_then(|i| opened.get(i)).or(opened.last()).copied();
    if let Some(window) = focus.filter(|_| !scene.no_focus) {
        let r = stage.frame(window)?;
        stage.click(r.x + r.w - 160.0, r.y + 10.0)?;
        stage.settle(opened.len())?;
    }
    if filming {
        stage.pass(Duration::from_millis(1500))?;
        let mut camera = Camera::open(out, scene.size, scene.video)?;
        // Out of the way, and where the desktop thinks it is.
        camera.pointer = (w * 0.62, h * 0.95);
        stage
            .bridge
            .send(stage.desktop.input(Input::MotionTo { x: camera.pointer.0, y: camera.pointer.1 }).1);
        stage.camera = Some(camera);
        for (i, (step, place)) in scene.film.iter().enumerate() {
            let window = place.and_then(|i| opened.get(i).copied()).or(focus).ok_or("no window to film")?;
            let at = stage.camera.as_ref().map_or(0.0, Camera::at);
            log::info!("{at:6.2}s film[{i}]: {step:?}");
            stage.perform(step, window).map_err(|e| format!("film[{i}]: {e}"))?;
            if !matches!(step, Step::Caption(_) | Step::Wait(_)) {
                stage.settle(opened.len())?;
            }
        }
        let seconds = stage.camera.take().map(Camera::finish).transpose()?.unwrap_or(0.0);
        println!("{seconds:.1} seconds");
        return Ok(());
    }
    let Stage { mut desktop, bridge, .. } = stage;
    // The pointer off to the top bar's empty middle, so nothing shows hovered (unless
    // the scene says where), and transitions finished.
    let (x, y) = scene.pointer.unwrap_or((w / 2.0, 8.0));
    bridge.send(desktop.input(Input::MotionTo { x, y }).1);
    serve_for(&mut desktop, &bridge, Duration::from_millis(1500));
    if scene.snow_caps {
        desktop.fill_snow_caps();
    }
    if let Some(at) = scene.controlled {
        control(&mut desktop, at);
    }
    if let Some(app) = &scene.listening {
        let status = serde_json::json!({"state": "stopped", "queue": [], "position": 0, "at": 0, "volume": 0.5,
            "shuffle": false, "repeat": "off", "recording": app});
        let status = serde_json::from_value(status).expect("audiod's status");
        bridge.send(desktop.call(Call::Audio(Some(Box::new(status)))));
    }
    serve_for(&mut desktop, &bridge, Duration::from_millis(100));
    if video.frames == 0 {
        let img = headless::render_weighted(
            &desktop.draw_list(),
            w as u32,
            h as u32,
            scale,
            desktop.text_weight(),
        )?;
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
        let img = headless::render_weighted(
            &desktop.draw_list(),
            w as u32,
            h as u32,
            scale,
            desktop.text_weight(),
        )?;
        img.save_png(&out.join(format!("frame-{i:04}.png")))?;
    }
    Ok(())
}

/// The desktop and what's done on it: at once, or on film once there's a camera.
struct Stage {
    desktop: Desktop,
    bridge: bus::Bridge,
    /// New mail, for the pretend mailbox.
    post: tokio::sync::mpsc::UnboundedSender<Letter>,
    camera: Option<Camera>,
}

impl Stage {
    /// Where window `window`'s frame is.
    fn frame(&self, window: u64) -> Result<compositor::scene::Rect, String> {
        let frame = self.desktop.apps.frame_of(window).ok_or("the window closed")?;
        self.desktop.scene.local_rect(frame).ok_or_else(|| "the window closed".into())
    }

    fn input(&mut self, input: Input) {
        self.bridge.send(self.desktop.input(input).1);
    }

    /// Let `time` go by, filming it if there's a camera.
    fn pass(&mut self, time: Duration) -> Result<(), String> {
        let Some(camera) = &mut self.camera else {
            serve_for(&mut self.desktop, &self.bridge, time);
            return Ok(());
        };
        let until = camera.at() + time.as_secs_f32();
        while camera.at() < until {
            camera.shoot(&mut self.desktop, &self.bridge)?;
        }
        Ok(())
    }

    /// Let the apps answer, until they've been quiet for [`SETTLE`]. On film, for a
    /// few seconds at most: something may well be moving all along.
    fn settle(&mut self, windows: usize) -> Result<(), String> {
        let Some(camera) = &mut self.camera else {
            return serve_until_quiet(&mut self.desktop, &self.bridge, Instant::now(), windows);
        };
        let began = camera.at();
        let mut busy = began;
        while camera.at() - busy < SETTLE.as_secs_f32() && camera.at() - began < 4.0 {
            if camera.shoot(&mut self.desktop, &self.bridge)? || self.desktop.decoding_images() {
                busy = camera.at();
            }
        }
        Ok(())
    }

    /// Move the pointer to (`x`, `y`): at once, or on film, gliding there.
    fn point(&mut self, x: f32, y: f32) -> Result<(), String> {
        let Some((from, start)) = self.camera.as_ref().map(|c| (c.pointer, c.at())) else {
            self.input(Input::MotionTo { x, y });
            return Ok(());
        };
        let time = film::glide_time((x - from.0).hypot(y - from.1));
        loop {
            let at = self.camera.as_ref().map_or(0.0, Camera::at);
            let p = if time > 0.0 { film::ease((at - start) / time) } else { 1.0 };
            let to = (from.0 + (x - from.0) * p, from.1 + (y - from.1) * p);
            self.input(Input::MotionTo { x: to.0, y: to.1 });
            if let Some(camera) = &mut self.camera {
                camera.pointer = to;
                camera.shoot(&mut self.desktop, &self.bridge)?;
            }
            if p >= 1.0 {
                return Ok(());
            }
        }
    }

    /// Click at (`x`, `y`) on the desktop, at a person's pace.
    fn click(&mut self, x: f32, y: f32) -> Result<(), String> {
        let beat = Duration::from_millis(80);
        self.point(x, y)?;
        self.pass(beat)?;
        self.button(true)?;
        self.pass(beat)?;
        self.button(false)?;
        self.pass(beat)
    }

    fn button(&mut self, pressed: bool) -> Result<(), String> {
        if let Some(camera) = self.camera.as_mut().filter(|_| pressed) {
            camera.clicked();
        }
        self.input(Input::Button { pressed });
        Ok(())
    }

    /// Where the text `label` is, the topmost if several say it, once there is one.
    fn find(&mut self, label: &str) -> Result<compositor::scene::Rect, String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let list = self.desktop.draw_list();
            if let Some(t) = list.layers.iter().flat_map(|l| &l.texts).rfind(|t| t.text == label) {
                return Ok(t.rect);
            }
            if Instant::now() > deadline {
                return Err(format!("nothing says {label:?} to click"));
            }
            self.pass(Duration::from_millis(50))?;
        }
    }

    /// Do `step`, its points in window `window`'s frame.
    fn perform(&mut self, step: &Step, window: u64) -> Result<(), String> {
        match step {
            Step::Click(label) => {
                let r = self.find(label)?;
                self.click(r.x + r.w / 2.0, r.y + r.h / 2.0)
            }
            Step::ClickAt(x, y) => {
                let r = self.frame(window)?;
                self.click(r.x + x, r.y + y)
            }
            Step::SecondaryAt(x, y) => {
                let r = self.frame(window)?;
                self.point(r.x + x, r.y + y)?;
                for pressed in [true, false] {
                    self.input(Input::Secondary { pressed });
                    self.pass(Duration::from_millis(80))?;
                }
                Ok(())
            }
            Step::MoveTo(x, y) => {
                let r = self.frame(window)?;
                self.point(r.x + x, r.y + y)
            }
            Step::Drag(from, to) => {
                let r = self.frame(window)?;
                self.point(r.x + from.0, r.y + from.1)?;
                self.pass(Duration::from_millis(80))?;
                self.button(true)?;
                self.pass(Duration::from_millis(120))?;
                self.point(r.x + to.0, r.y + to.1)?;
                self.pass(Duration::from_millis(120))?;
                self.button(false)
            }
            Step::Type(text) => {
                for (i, c) in text.chars().enumerate() {
                    let key = if c == '\n' { Key::Enter } else { Key::Char(c) };
                    self.input(Input::Key { key, mods: Mods::default() });
                    if self.camera.is_some() {
                        self.pass(Duration::from_secs_f32(film::key_time(c, i)))?;
                    }
                }
                Ok(())
            }
            Step::Key(key, mods) => {
                self.input(Input::Key { key: *key, mods: *mods });
                Ok(())
            }
            Step::Act(action) => {
                let (done, _, out) = self.desktop.do_action(action, None);
                self.bridge.send(out);
                if done.by == protocol::scene::ActionBy::None {
                    return Err(format!("nothing did {action}"));
                }
                Ok(())
            }
            Step::Scroll(dy) => {
                // A little at a time, as a finger on a wheel does.
                const PARTS: u16 = 24;
                for _ in 0..PARTS {
                    self.input(Input::Scroll { dx: 0.0, dy: dy / f32::from(PARTS) });
                    self.pass(Duration::from_millis(16))?;
                }
                Ok(())
            }
            Step::Caption(text) => {
                if let Some(camera) = &mut self.camera {
                    camera.caption(text);
                }
                Ok(())
            }
            Step::Deliver(letter) => {
                self.post.send(letter.clone()).map_err(|_| "there's no mailbox".to_string())
            }
            Step::Wait(ms) => self.pass(Duration::from_millis(*ms)),
        }
    }
}

/// JavaScript that makes `Math.random` give the same numbers every time, from
/// `seed` (mulberry32).
fn seeded_random(seed: u32) -> String {
    format!(
        "{{ let s = {seed}; Math.random = () => {{ s = (s + 0x6d2b79f5) | 0; \
           let t = Math.imul(s ^ (s >>> 15), 1 | s); t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t; \
           return ((t ^ (t >>> 14)) >>> 0) / 4294967296; }}; }}"
    )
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
    assets: &[PathBuf],
    mail: Option<Vec<Letter>>,
    battery: Option<protocol::sysmon::Battery>,
    mut letters: tokio::sync::mpsc::UnboundedReceiver<Letter>,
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
    assets.iter().try_for_each(|a| store_assets(&mut store, &config.blobs, a))?;
    tokio::spawn(dbd::serve(claim(protocol::db::SERVICE).await?, store, config));

    let silent = audiod::Config { silent: true, volume: 0.0, ..Default::default() };
    let engine = audiod::Engine::start(&silent);
    tokio::task::spawn_local(audiod::serve(claim(protocol::audio::SERVICE).await?, engine));
    tokio::spawn(serve_sysmon(claim(protocol::sysmon::SERVICE).await?, battery));
    let network = netd::Backend::Fake(Default::default());
    tokio::spawn(netd::serve(
        claim(protocol::net::SERVICE).await?,
        network,
        netd::ssh::Ssh::Fake(Default::default()),
    ));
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
        archive: None,
        cover_pause: std::time::Duration::ZERO,
    };
    tokio::spawn(importd::serve(claim(protocol::import::SERVICE).await?, import));
    tokio::spawn(videod::serve(claim(protocol::video::SERVICE).await?, videod::Config::device()));
    let shell = ptyd::Config { shell: shell(&dir.join("home"))?, dir: dir.join("home") };
    tokio::spawn(ptyd::serve(claim(protocol::pty::SERVICE).await?, shell));
    if let Some(first) = mail {
        let fake = std::sync::Arc::new(maild::fake::Fake::sample());
        fake.set_clock(NOW);
        first.iter().for_each(|m| m.deliver(&fake));
        // HTML emails are read by html-worker, built beside the examples' folder;
        // without it they show as text.
        let beside = std::env::current_exe().ok();
        let worker = beside.as_deref().and_then(|e| e.parent()?.parent()).map(|d| d.join("html-worker"));
        if let Some(worker) = worker.filter(|w| w.is_file()) {
            maild::html::set_worker(worker);
        }
        let source = maild::Source::Fake(fake.clone());
        // Mail that comes while filming: maild hears of it at once, not at its
        // next look.
        let bus = Client::connect(socket).await.map_err(|e| e.to_string())?;
        tokio::task::spawn_local(async move {
            while let Some(m) = letters.recv().await {
                m.deliver(&fake);
                if let Err(e) =
                    bus.request(protocol::mail::SERVICE, protocol::mail::method::SYNC, Value::Null).await
                {
                    log::warn!("new mail: {e}");
                }
            }
        });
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

/// Store each of an app's asset files (its `assets` folder) as a blob, as
/// installing it does, so its images show: `asset(name)` names them by hash.
fn store_assets(store: &mut db::Store, blobs: &Path, assets: &Path) -> Result<(), String> {
    let blobs = db::Blobs::new(blobs).map_err(|e| e.to_string())?;
    for (_, path) in app_host::install::asset_files(assets)? {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (hash, size) = blobs.write(&mut bytes.as_slice(), u64::MAX).map_err(|e| e.to_string())?;
        store.add_blob(&hash, size).map_err(|e| e.to_string())?;
    }
    Ok(())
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
async fn serve_sysmon(bus: Client, battery: Option<protocol::sysmon::Battery>) {
    use protocol::sysmon::{SampleParams, method};
    let Some(mut requests) = bus.take_requests() else { return };
    let mut fake = battery.map_or_else(sysmond::fake::Fake::default, sysmond::fake::Fake::with_battery);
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
        if method == method::BATTERY && stream {
            let status = protocol::sysmon::BatteryStatus { battery };
            let _ = bus.stream(id, serde_json::to_value(status).expect("the battery serializes")).await;
            continue;
        }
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

/// Have another computer take control, its pointer coming in at `(x, y)`, as the
/// `computers` service would. There's none here to answer.
fn control(desktop: &mut Desktop, (x, y): (f32, f32)) {
    const START: u64 = u64::MAX;
    let events = vec![ControlEvent::Move { x, y }];
    let input = serde_json::to_value(ControlInputParams { control: START, events }).expect("serializes");
    for (id, method, params, stream) in [
        (START, protocol::scene::method::CONTROL_START, Value::Null, true),
        (START - 1, protocol::scene::method::CONTROL_INPUT, input, false),
    ] {
        let from = Some(Sender::Service(protocol::computers::SERVICE.into()));
        let _ = desktop.call(Call::Request { id, from, method: method.into(), params, stream });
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn steps_read_as_written() {
        let steps = steps_of(Some(&json!([
            "Songs",
            {"click": "Reply", "window": 1},
            {"type": "hi"},
            {"drag": [1, 2], "to": [3, 4]},
            {"key": "z", "mods": ["logo", "shift"]},
            {"key": "Enter"},
            {"action": "undo"},
            {"scroll": 200},
            {"caption": ""},
        ])));
        let mods = Mods { logo: true, shift: true, ..Mods::default() };
        assert_eq!(
            steps.unwrap(),
            [
                Step::Click("Songs".into()),
                Step::Click("Reply".into()),
                Step::Type("hi".into()),
                Step::Drag((1.0, 2.0), (3.0, 4.0)),
                Step::Key(Key::Char('z'), mods),
                Step::Key(Key::Enter, Mods::default()),
                Step::Act(protocol::keymap::Standard::Undo.into()),
                Step::Scroll(200.0),
                Step::Caption(String::new()),
            ]
        );
    }

    #[test]
    fn a_step_that_makes_no_sense_says_so() {
        let wrong = |v: Value| steps_of(Some(&json!([v]))).unwrap_err();
        assert!(wrong(json!({"drag": [1, 2]})).contains("no \"to\""));
        wrong(json!({"action": "undoo"}));
        assert!(wrong(json!({"key": "Entre"})).contains("no key named"));
        assert!(wrong(json!({"key": "a", "mods": ["hyper"]})).contains("no modifier"));
        assert!(wrong(json!({"click_at": [1]})).contains("click_at is [x, y]"));
        assert!(wrong(json!({"deliver": {"from": "a@example.com"}})).contains("no \"subject\""));
        assert!(wrong(json!({"jump": 1})).contains("don't know"));
    }

    #[test]
    fn a_message_is_new_and_unread_unless_it_says() {
        let m = Letter::read(&json!({"from": "a@example.com", "subject": "Hi"})).unwrap();
        assert_eq!((m.labels, m.hours_ago), (vec!["INBOX".to_string(), "UNREAD".into()], 0.0));
    }
}
