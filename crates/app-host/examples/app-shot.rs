//! Capture one app's window to a PNG without running the desktop: a bus broker,
//! the compositor's desktop and the app all run in this process, with no display.
//! The window grows until its scroll views show all their content, so the picture
//! holds the whole window, and it's cropped to the window.
//!
//! cargo run -p app-host --example app-shot -- BUNDLE OUT.png [--scale S] [--theme light|dark] [--setup FILE] [--crop-to NAME] [--border PX]
//!
//! BUNDLE is a built app (apps/NAME/dist/sources.json, or a bundle). The services apps use run here
//! too, standing in for a device: the database, silent audio, a pretend system
//! monitor, network, printers and Bluetooth devices, app permissions, wakeups (schedd, by the app's clock), remote servers (a fixed stand-in), a terminal whose shell shows a made-up home folder, an
//! import service with a USB drive if the setup puts files on one, speech from a pretend runtime, the pdf service (when pdf-worker is built
//! beside this example's folder) and (if asked) chat from chatd-dummy, and mail from a pretend Gmail
//! account. The `--setup` file puts documents in the
//! database first and says what to click and type before the picture (see [`Setup`]).
//! `make gallery-shot` captures the widget gallery to docs/screenshots/gallery.png,
//! and `make app-shots` every other app.
//!
//! The same app and setup give the same picture every time, so a changed picture
//! is a changed app (CI commits them, as a record): seeded documents get fixed
//! ids and times, the system monitor answers with the same minute of samples,
//! the app's clock stands still at [`NOW`], and nothing shown depends on this
//! machine (but the USB drive's size is this disk's: don't show it).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use bus_client::Client;
use compositor::desktop::Desktop;
use compositor::input::{Input, Key, Mods};
use compositor::scene::Rect;
use compositor::{bus, demo, headless};
use serde_json::{Map, Value};

/// The desktop around the window, in logical pixels, kept in the picture
/// unless `--border` says otherwise (more shows all of its shadow).
const BORDER: f32 = 16.0;
/// How long nothing has to happen before the window counts as drawn.
const SETTLE: Duration = Duration::from_millis(500);
/// How long the app gets to open its window and draw it.
const TIMEOUT: Duration = Duration::from_secs(20);
/// When seeded documents were made: 2026-11-30 09:00 UTC, in ms since the epoch.
const SEEDED: i64 = 1_796_029_200_000;
/// The time the app is shown at: 2026-11-30 12:00 UTC, three hours after
/// [`SEEDED`]. Its `Date` stays there, and the pretend mail account's clock.
const NOW: i64 = 1_796_040_000_000;
/// How many samples the stand-in system monitor sends: the minute the monitor
/// app's graphs show.
const SAMPLES: u32 = 60;
/// The compositor's last second of frames, as `screen` gives it: smooth, and
/// the same every time.
const FRAMES: protocol::scene::FrameStats = protocol::scene::FrameStats { fps: 60, avg_ms: 2.4, max_ms: 5.1 };

struct Args {
    bundle: PathBuf,
    out: PathBuf,
    scale: f32,
    dark: bool,
    setup: Option<PathBuf>,
    /// Crop to the node the app named this with its `debug` prop, alone,
    /// without the frame and the desktop round it (the SDK's widget pictures).
    crop_to: Option<String>,
    /// The desktop kept round the window, logical px: [`BORDER`] by default.
    border: f32,
}

/// What to show, from the `--setup` file: `{"docs": [...], "steps": [...], "mail": true, "chat": true}`.
///
/// `docs` are created in order before the app starts:
/// `{"type": "Track", "as": "dawn", "data": {...}}`. In `data`,
/// `{"$blob": {"text": "..."}}` or `{"$blob": {"file": "a.jpg"}}` (beside the
/// setup file) is a blob of that text or file (`$cached` instead of `$blob`:
/// a cached copy for the document, named by its hash as a plain string), and
/// `{"$link": "@dawn"}` links to the document created `"as": "dawn"`. Document `i` (from 0) gets the id
/// `01960000-0000-7000-8000-<i + 1 in 12 hex digits>` and was created and last
/// changed at [`SEEDED`] plus `i` minutes.
///
/// `steps` are done once the window is drawn, in order, waiting for the app to
/// settle after each: a string clicks the text that says it (a document's title,
/// to open it), `{"type": "..."}` types into what has the focus, and
/// `{"key": "right"}` presses a key (`up`, `down`, `left`, `right`, `enter`,
/// `escape`, `tab`), `{"paste": {...}}` puts that on the clipboard and presses
/// Command-V (a clipboard item, but a picture's or a file's `"file": "a.jpg"`,
/// beside the setup file, stands for `"blob"`, its hash: a document in `docs` must hold
/// the same file, so db has it), `{"hover": "..."}` leaves the pointer over the text that
/// says it, last of all; `{"menu": "..."}` right-clicks the text that says it, opening
/// its context menu, whose items the next steps can click; `{"drag": [40, 90, 200, 150]}`
/// presses there, from the window's top left, and lets go at the second point (the same
/// one, for a click on something that has no text);
/// `{"open": "..."}`, last of all too, clicks it and leaves what that opens (a
/// select's menu) open.
///
/// A document's `"by"` is the app or service that made it (`app-shot` without it), and
/// `changes` are made to them after, in order: `{"doc": "@dawn", "by":
/// "org.moxon-os.notes", "ago": 3600000, "update": {...}}` (a merge patch), or
/// `"delete": true` in place of the update, `ago` ms before [`NOW`].
///
/// `mail` runs maild with its pretend account, whose mail it syncs into the
/// database (other apps would see it, so only an app that asks gets it).
/// `chat` runs chatd-dummy, still (its friends neither chat unprompted nor
/// come and go), on the same clock.
///
/// `wakeups` are set with schedd before the app starts, as other apps would
/// have: `{"app": "org.moxon-os.clock", "key": "alarm:1", "in": 3600000}`, due
/// `in` ms after [`NOW`] (the Activity Monitor's Scheduled tab).
///
/// `drive` lists files on the USB drive (empty ones, by path: a camera's card
/// is `["DCIM/100CANON/IMG_0001.JPG", ...]`), or `{"path": "a.csv", "file": "b.csv"}`
/// for one that holds what `file`, beside the setup file, does; with none, no drive is
/// plugged in.
///
/// `import` answers for importd in full, for an app that shows where files are:
/// `{"drives": [...], "computers": [...], "logins": [...], "shares": [...],
/// "folders": {"": [...], "Music": [...]}}`, each list as the `import` service gives it
/// (see docs/api.md), and `folders` what each folder holds, by path, wherever it's
/// asked for. Unlike `drive`, sizes and times are the ones written there.
///
/// `behind` opens another app first, for one that shows other windows (Magnifier,
/// Inspector): `{"app": "clock", "x": 300, "y": 160, "w": 700, "h": 560}`, a folder in
/// `apps`, built, placed there on a 1280 by 800 desktop. Its own `screenshot.json`'s
/// `docs` go in the database ahead of these. With `"show": true` the picture takes in
/// both windows, side by side say.
///
/// `sync` lists the document types that sync with other devices, such as `["Video"]`.
///
/// `place` puts the app's own window at `{"x", "y", "w", "h"}` once it has drawn.
///
/// The password vault always holds a few made-up logins, unlocked;
/// `"vault": "locked"` locks it and `"vault": "empty"` leaves it not set up.
struct Setup {
    docs: Vec<Value>,
    changes: Vec<Value>,
    wakeups: Vec<Value>,
    sync: Vec<String>,
    /// Files on the USB drive, by path, each with the file it holds the contents of
    /// (else it's empty); none: unplugged.
    drive: Vec<(String, Option<String>)>,
    steps: Vec<Step>,
    mail: bool,
    chat: bool,
    vault: Vault,
    /// What the stand-in for importd answers, instead of importd itself.
    import: Option<Value>,
    /// An app opened before the one captured.
    behind: Option<Behind>,
    /// Where the captured window's frame goes, if not where it opens.
    place: Option<Rect>,
    /// Which window to capture: the first the app opened, or (`"window":
    /// "last"`) the last, such as a document opened from a list.
    last_window: bool,
    /// Whether to grow the window to show all its content (`"fit": false`
    /// keeps the size the app asked for: a document's pages would make it
    /// very tall).
    fit: bool,
    /// Where `{"file": ...}` blobs are.
    dir: PathBuf,
}

/// Another app's window, opened before the captured one's.
struct Behind {
    /// Its id, such as `org.moxon-os.clock`.
    id: String,
    bundle: PathBuf,
    /// Where its frame goes, in logical pixels.
    place: Rect,
    /// Whether the picture takes it in, beside the captured window.
    show: bool,
}

/// How the password vault starts.
#[derive(Clone, Copy, PartialEq)]
enum Vault {
    Unlocked,
    Locked,
    Empty,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            docs: Vec::new(),
            changes: Vec::new(),
            wakeups: Vec::new(),
            sync: Vec::new(),
            drive: Vec::new(),
            steps: Vec::new(),
            mail: false,
            chat: false,
            vault: Vault::Unlocked,
            import: None,
            behind: None,
            place: None,
            last_window: false,
            fit: true,
            dir: PathBuf::from("."),
        }
    }
}

/// One of a setup's steps.
enum Step {
    Click(String),
    Type(String),
    /// Press a key that types nothing (an arrow key, Enter).
    Press(Key),
    /// Right-click the text that says it.
    Menu(String),
    /// Drag from a point of the window to another.
    Drag([f32; 4]),
    /// Put this on the clipboard, and paste it.
    Paste(protocol::Clipboard),
    /// Leave the pointer over the text that says it, to show a hover look.
    Hover(String),
    /// Click the text that says it once the window has its final size, leaving
    /// what that opens open.
    Open(String),
}

/// The rectangle `{"x", "y", "w", "h"}` says.
fn rect(v: &Value) -> Option<Rect> {
    let number = |key: &str| v[key].as_f64().map(|n| n as f32);
    Some(Rect { x: number("x")?, y: number("y")?, w: number("w")?, h: number("h")? })
}

impl Setup {
    fn read(path: &Path) -> Result<Setup, String> {
        let at = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let file: Value =
            serde_json::from_str(&std::fs::read_to_string(path).map_err(|e| at(&e))?).map_err(|e| at(&e))?;
        let list = |key: &str| match file.get(key) {
            None => Ok(Vec::new()),
            Some(Value::Array(items)) => Ok(items.clone()),
            Some(_) => Err(at(&format!("{key:?} is an array"))),
        };
        let dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
        let steps = list("steps")?
            .into_iter()
            .map(|v| match (&v, v.get("type").and_then(Value::as_str)) {
                _ if v.get("paste").is_some() => {
                    let mut clip = v["paste"].clone();
                    let by_hash = |item: &mut Value| -> Result<(), String> {
                        let Some(f) = item.get("file").and_then(Value::as_str).map(str::to_owned) else {
                            return Ok(());
                        };
                        let bytes = std::fs::read(dir.join(&f)).map_err(|e| at(&format!("{f}: {e}")))?;
                        item["blob"] = db::sha256::hex(&bytes).into();
                        item.as_object_mut().map(|i| i.remove("file"));
                        Ok(())
                    };
                    if let Some(i) = clip.get_mut("image") {
                        by_hash(i)?;
                    }
                    if let Some(Value::Array(files)) = clip.get_mut("files") {
                        files.iter_mut().try_for_each(by_hash)?;
                    }
                    let clip: protocol::Clipboard =
                        serde_json::from_value(clip).map_err(|e| at(&format!("a paste: {e}")))?;
                    clip.check().map_err(|e| at(&format!("a paste: {e}")))?;
                    Ok(Step::Paste(clip))
                }
                (Value::String(s), _) => Ok(Step::Click(s.clone())),
                (_, Some(t)) => Ok(Step::Type(t.to_owned())),
                _ if v.get("key").and_then(Value::as_str).is_some() => {
                    let name = v["key"].as_str().unwrap_or_default();
                    let key = match name {
                        "up" => Key::Up,
                        "down" => Key::Down,
                        "left" => Key::Left,
                        "right" => Key::Right,
                        "enter" => Key::Enter,
                        "escape" => Key::Escape,
                        "tab" => Key::Tab,
                        _ => return Err(at(&format!("no key {name:?}: up, down, left, right, enter, escape or tab"))),
                    };
                    Ok(Step::Press(key))
                }
                _ if v.get("hover").and_then(Value::as_str).is_some() => {
                    Ok(Step::Hover(v["hover"].as_str().unwrap_or_default().to_owned()))
                }
                _ if v.get("menu").and_then(Value::as_str).is_some() => {
                    Ok(Step::Menu(v["menu"].as_str().unwrap_or_default().to_owned()))
                }
                _ if v.get("drag").is_some() => serde_json::from_value(v["drag"].clone())
                    .map(Step::Drag)
                    .map_err(|e| at(&format!("a drag is [x1, y1, x2, y2]: {e}"))),
                _ if v.get("open").and_then(Value::as_str).is_some() => {
                    Ok(Step::Open(v["open"].as_str().unwrap_or_default().to_owned()))
                }
                _ => Err(at(&"a step is text to click, {\"type\": \"...\"}, {\"key\": \"...\"}, {\"menu\": \"...\"}, {\"drag\": [...]}, {\"paste\": {...}}, {\"hover\": \"...\"} or {\"open\": \"...\"}")),
            })
            .collect::<Result<_, _>>()?;
        let mail = match file.get("mail") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(at(&"\"mail\" is true or false")),
        };
        let chat = match file.get("chat") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(at(&"\"chat\" is true or false")),
        };
        let vault = match file.get("vault").map(Value::as_str) {
            None | Some(Some("unlocked")) => Vault::Unlocked,
            Some(Some("locked")) => Vault::Locked,
            Some(Some("empty")) => Vault::Empty,
            Some(_) => return Err(at(&"\"vault\" is \"unlocked\", \"locked\" or \"empty\"")),
        };
        let last_window = match file.get("window").map(Value::as_str) {
            None | Some(Some("first")) => false,
            Some(Some("last")) => true,
            Some(_) => return Err(at(&"\"window\" is \"first\" or \"last\"")),
        };
        let fit = match file.get("fit") {
            None => true,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(at(&"\"fit\" is true or false")),
        };
        let sync = list("sync")?
            .iter()
            .map(|t| t.as_str().map(str::to_owned).ok_or_else(|| at(&"\"sync\" lists document types")))
            .collect::<Result<_, _>>()?;
        let wakeups = list("wakeups")?;
        for w in &wakeups {
            let ok = w.get("app").is_some_and(Value::is_string)
                && w.get("key").is_some_and(Value::is_string)
                && w.get("in").is_some_and(Value::is_i64);
            if !ok {
                return Err(at(&"a wakeup is {\"app\": \"...\", \"key\": \"...\", \"in\": ms}"));
            }
        }
        let drive = list("drive")?
            .into_iter()
            .map(|f| match f.as_str().or_else(|| f["path"].as_str()) {
                Some(p) if !p.is_empty() && !p.starts_with('/') && !p.split('/').any(|s| s == "..") => {
                    Ok((p.to_owned(), f["file"].as_str().map(str::to_owned)))
                }
                _ => Err(at(&"\"drive\" lists paths of files: \"DCIM/100CANON/IMG_0001.JPG\"")),
            })
            .collect::<Result<_, _>>()?;
        let import = match file.get("import") {
            None => None,
            Some(v @ Value::Object(_)) => Some(v.clone()),
            Some(_) => return Err(at(&"\"import\" is an object")),
        };
        let mut docs = list("docs")?;
        let behind = match file.get("behind") {
            None => None,
            Some(b) => {
                let (Some(app), Some(place)) = (b["app"].as_str(), rect(b)) else {
                    return Err(at(&"\"behind\" is {\"app\": \"clock\", \"x\", \"y\", \"w\", \"h\"}"));
                };
                let app = dir.join("..").join(app);
                let manifest = std::fs::read_to_string(app.join("package.json")).map_err(|e| at(&e))?;
                let manifest: Value = serde_json::from_str(&manifest).map_err(|e| at(&e))?;
                let id = manifest["moxon"]["id"].as_str().ok_or_else(|| at(&"the app behind has no id"))?;
                let its_setup = app.join("screenshot.json");
                if its_setup.is_file() {
                    let its = Setup::read(&its_setup)?;
                    docs.splice(0..0, its.docs);
                }
                Some(Behind {
                    id: id.to_owned(),
                    bundle: app.join("dist/sources.json"),
                    place,
                    show: b["show"] == true,
                })
            }
        };
        let place = match file.get("place") {
            None => None,
            Some(p) => Some(rect(p).ok_or_else(|| at(&"\"place\" is {\"x\", \"y\", \"w\", \"h\"}"))?),
        };
        Ok(Setup {
            docs,
            changes: list("changes")?,
            wakeups,
            sync,
            drive,
            steps,
            mail,
            chat,
            vault,
            import,
            behind,
            place,
            last_window,
            fit,
            dir,
        })
    }
}

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args = match parse(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!(
                "app-shot: {e}\nusage: app-shot BUNDLE OUT.png [--scale S] [--theme light|dark] [--setup FILE] [--crop-to NAME] [--border PX]"
            );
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
    let (mut scale, mut dark, mut setup, mut crop_to, mut border) = (1.0, false, None, None, BORDER);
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
            "--setup" => setup = Some(PathBuf::from(it.next().ok_or("--setup needs a file")?)),
            "--crop-to" => crop_to = Some(it.next().ok_or("--crop-to needs a node's debug name")?),
            "--border" => {
                border = it
                    .next()
                    .and_then(|v| v.parse::<f32>().ok())
                    .filter(|b| (0.0..=200.0).contains(b))
                    .ok_or("--border needs a size in px, 0 to 200")?
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            _ => files.push(PathBuf::from(a)),
        }
    }
    let [bundle, out] = <[PathBuf; 2]>::try_from(files).map_err(|_| "give a bundle and an output file")?;
    Ok(Args { bundle, out, scale, dark, setup, crop_to, border })
}

fn capture(args: &Args, dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let program = app_host::runtime::Program::read(&args.bundle)?;
    // The app's clock stands still, so what it shows of the time (dates said
    // relative to today) is the same every time.
    let preamble = format!(
        "{{ const Real = Date; globalThis.Date = class extends Real {{ \
           constructor(...a) {{ super(...(a.length ? a : [{NOW}])); }} static now() {{ return {NOW}; }} }}; }}\n"
    );
    let setup = args.setup.as_deref().map(Setup::read).transpose()?.unwrap_or_default();
    std::fs::create_dir_all(dir)?;
    for (file, holds) in &setup.drive {
        let path = dir.join("drive").join(file);
        std::fs::create_dir_all(path.parent().unwrap_or(dir))?;
        let bytes = match holds {
            Some(f) => {
                let from = setup.dir.join(f);
                std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?
            }
            None => Vec::new(),
        };
        std::fs::write(path, bytes)?;
    }
    let socket = dir.join("bus.sock");

    // The broker and the services, on their own thread, all in the temporary
    // directory.
    let (ready_tx, ready) = std::sync::mpsc::channel();
    let (services_socket, services_dir) = (socket.clone(), dir.to_path_buf());
    let changes = setup.changes;
    let (docs, docs_dir, mail, chat, vault) = (setup.docs, setup.dir, setup.mail, setup.chat, setup.vault);
    let (wakeups, sync, pretend_import) = (setup.wakeups, setup.sync, setup.import);
    // The images the app ships with, beside its bundle, as installing stores them.
    let assets = args.bundle.parent().map(|d| d.join("assets")).unwrap_or_default();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async move {
            let seeds =
                Seeds { docs: &docs, changes: &changes, docs_dir: &docs_dir, wakeups: &wakeups, sync: &sync };
            let started = start_services(
                &services_socket,
                &services_dir,
                seeds,
                &assets,
                mail,
                chat,
                vault,
                pretend_import,
            )
            .await;
            let ok = started.is_ok();
            let _ = ready_tx.send(started);
            if ok {
                // Serve until the process ends.
                std::future::pending::<()>().await;
            }
        });
    });
    ready.recv()?.map_err(|e| format!("starting the services: {e}"))?;

    // The compositor: its bus bridge, pumped into a desktop with nothing else on it.
    let bridge =
        bus::connect_with(Some(socket.clone()), || {}).ok_or("the compositor couldn't reach the bus")?;
    let (w, h) = (1280.0, 800.0);
    let mut desktop = Desktop::new(w, h);
    desktop.scene.set_dark(args.dark);
    desktop.scene.apply_all(demo::build(w, h, 0));
    desktop.set_screen(w, h);
    desktop.set_pixel_scale(args.scale);
    // A steady second of frames for the `screen` method, as the hosted and KMS
    // backends count them, so Activity Monitor's frame tiles have something to show.
    desktop.set_frame_stats(FRAMES);

    // The window behind, opened and placed before the app starts.
    let mut others = Vec::new();
    if let Some(behind) = &setup.behind {
        let program = app_host::runtime::Program::read(&behind.bundle)?;
        let _ = BEHIND.set(behind.id.clone());
        run(program, socket.clone(), preamble.clone());
        serve_until_quiet(&mut desktop, &bridge, Instant::now())?;
        others.extend(desktop.apps.windows());
        let Rect { x, y, w, h } = behind.place;
        for window in &others {
            bridge.send(desktop.place_window(*window, x, y, w as u32, h as u32));
        }
        serve_until_quiet(&mut desktop, &bridge, Instant::now())?;
    }
    run(program, socket, preamble);

    // Serve it until its window is open and quiet, do the setup's steps
    // (serving until quiet after each), grow the window to show everything,
    // and serve until it's quiet again.
    let started = Instant::now();
    while !desktop.apps.windows().any(|w| !others.contains(&w)) {
        if started.elapsed() > TIMEOUT {
            return Err(format!("no window from the app in {TIMEOUT:?}").into());
        }
        serve_for(&mut desktop, &bridge, Duration::from_millis(20));
    }
    serve_until_quiet(&mut desktop, &bridge, started)?;
    // A floating window (the assistant's) opens hidden until the launch key.
    desktop.show_floating_windows();
    serve_until_quiet(&mut desktop, &bridge, started)?;
    if let Some(Rect { x, y, w, h }) = setup.place {
        let window = desktop.apps.windows().find(|w| !others.contains(w)).ok_or("no window")?;
        bridge.send(desktop.place_window(window, x, y, w as u32, h as u32));
        serve_until_quiet(&mut desktop, &bridge, Instant::now())?;
    }
    let (mut hover, mut open) = (None, None);
    for step in &setup.steps {
        match step {
            Step::Click(label) => {
                let r = find_text(&mut desktop, &bridge, label)?;
                click(&mut desktop, &bridge, r.x + r.w / 2.0, r.y + r.h / 2.0);
            }
            Step::Menu(label) => {
                let r = find_text(&mut desktop, &bridge, label)?;
                let (x, y) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
                for input in [
                    Input::MotionTo { x, y },
                    Input::Secondary { pressed: true },
                    Input::Secondary { pressed: false },
                ] {
                    bridge.send(desktop.input(input).1);
                }
            }
            Step::Drag([x1, y1, x2, y2]) => {
                let window =
                    desktop.apps.windows().filter(|w| !others.contains(w)).max().ok_or("no window")?;
                let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
                let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
                let at =
                    |k: f32| Input::MotionTo { x: r.x + x1 + (x2 - x1) * k, y: r.y + y1 + (y2 - y1) * k };
                for input in [at(0.0), Input::Button { pressed: true }, at(0.25), at(0.5), at(0.75), at(1.0)]
                {
                    bridge.send(desktop.input(input).1);
                    // The app hears each move before the next, as it would a hand's.
                    serve_for(&mut desktop, &bridge, Duration::from_millis(30));
                }
                bridge.send(desktop.input(Input::Button { pressed: false }).1);
            }
            // Last of all, once the window has its final size.
            Step::Hover(label) => hover = Some(label),
            Step::Open(label) => open = Some(label),
            Step::Press(key) => {
                bridge.send(desktop.input(Input::Key { key: *key, mods: Mods::default() }).1);
            }
            Step::Paste(clip) => {
                desktop.clipboard = clip.clone();
                let cmd = Mods { logo: true, ..Mods::default() };
                bridge.send(desktop.input(Input::Key { key: Key::Char('v'), mods: cmd }).1);
            }
            Step::Type(text) => {
                for c in text.chars() {
                    let key = Input::Key { key: Key::Char(c), mods: Mods::default() };
                    bridge.send(desktop.input(key).1);
                }
            }
        }
        serve_until_quiet(&mut desktop, &bridge, Instant::now())?;
    }
    // Window ids count up, so the newest has the highest.
    let own: Vec<u64> = desktop.apps.windows().filter(|w| !others.contains(w)).collect();
    let window = if setup.last_window { own.iter().max() } else { own.first() }.copied();
    let window = window.ok_or("no window")?;
    // Click its title bar, so it's always shown active (otherwise that depends
    // on whether the desktop looked for the frontmost window before now). Not with a
    // list open from the last step (emoji, as they're typed): that would put it away.
    let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
    let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
    if !desktop.menu_is_open() {
        click(&mut desktop, &bridge, r.x + r.w / 2.0, r.y + 10.0);
    }
    if setup.fit {
        bridge.send(desktop.fit_window_to_content(window));
    }
    // Drawn once, it restyles for the click (a list that had the focus loses
    // it) and starts its fades, which then finish while it settles.
    desktop.draw_list();
    serve_until_quiet(&mut desktop, &bridge, started)?;
    // A screen big enough for the window, before any hover: the pointer stays
    // on the screen, so text below its first size couldn't be hovered.
    let frame = desktop.apps.frame_of(window).ok_or("the window closed")?;
    let r = desktop.scene.local_rect(frame).ok_or("the window closed")?;
    let border = args.border;
    let (sw, sh) = (w.max(r.x + r.w + border), h.max(r.y + r.h + border));
    desktop.scene.apply_all(demo::resize(sw, sh));
    desktop.set_screen(sw, sh);
    if let Some(label) = open {
        let r = find_text(&mut desktop, &bridge, label)?;
        click(&mut desktop, &bridge, r.x + r.w / 2.0, r.y + r.h / 2.0);
        desktop.draw_list();
        serve_until_quiet(&mut desktop, &bridge, Instant::now())?;
    }
    if let Some(label) = hover {
        let r = find_text(&mut desktop, &bridge, label)?;
        bridge.send(desktop.input(Input::MotionTo { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 }).1);
        // Drawn once, it restyles for the hover and starts its fades, which
        // then finish while it settles.
        desktop.draw_list();
        serve_until_quiet(&mut desktop, &bridge, Instant::now())?;
    }

    // Render that screen and crop to the window.
    let img = headless::render_weighted(
        &desktop.draw_list(),
        sw as u32,
        sh as u32,
        args.scale,
        desktop.text_weight(),
    )?;
    let s = args.scale;
    if let Some(name) = &args.crop_to {
        let rects = desktop.scene.screen_rects();
        let found = rects.iter().find(|(id, _)| {
            desktop.scene.node(**id).and_then(|n| n.props.get("debug")).and_then(|v| v.as_str())
                == Some(name.as_str())
        });
        let (c, _) = found.map(|(_, r)| *r).ok_or_else(|| format!("no node named {name:?} on screen"))?;
        img.crop(Rect { x: c.x * s, y: c.y * s, w: c.w * s, h: c.h * s }).save_png(&args.out)?;
        return Ok(());
    }
    // Both windows, if the setup shows the one behind.
    let mut r = r;
    if setup.behind.as_ref().is_some_and(|b| b.show) {
        for window in &others {
            let frame = desktop.apps.frame_of(*window).ok_or("the window behind closed")?;
            let o = desktop.scene.local_rect(frame).ok_or("the window behind closed")?;
            let (right, bottom) = ((r.x + r.w).max(o.x + o.w), (r.y + r.h).max(o.y + o.h));
            let (x, y) = (r.x.min(o.x), r.y.min(o.y));
            r = Rect { x, y, w: right - x, h: bottom - y };
        }
    }
    // As much of `border` round it as the screen has.
    let (x0, y0) = ((r.x - border).max(0.0), (r.y - border).max(0.0));
    let around =
        Rect { x: x0 * s, y: y0 * s, w: (r.x + r.w + border - x0) * s, h: (r.y + r.h + border - y0) * s };
    img.crop(around).save_png(&args.out)?;
    Ok(())
}

/// Run the app `program` in app-host's runtime, on a thread of its own, with the
/// script `preamble` before it.
fn run(program: app_host::runtime::Program, socket: PathBuf, preamble: String) {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime");
        let local = tokio::task::LocalSet::new();
        let ended = local.block_on(&rt, async move {
            let client = Client::connect(&socket).await.map_err(|e| e.to_string())?;
            app_host::runtime::run_program_with(client, program, None, Some(&preamble)).await
        });
        log::info!("the app ended: {ended:?}");
    });
}

/// What the services start holding, from the setup file (see [`Setup`]).
struct Seeds<'a> {
    /// The database's documents.
    docs: &'a [Value],
    /// Changes made to them after.
    changes: &'a [Value],
    /// Where their `{"file": ...}` blobs are.
    docs_dir: &'a Path,
    /// schedd's wakeups.
    wakeups: &'a [Value],
    /// The types that sync.
    sync: &'a [String],
}

#[allow(clippy::too_many_arguments)]
/// Start the broker on `socket` and the services, with their files in `dir`
/// and holding `seeds`, with `mail` maild, and with `chat` chatd-dummy. They run as tasks on the
/// calling runtime's local set.
async fn start_services(
    socket: &Path,
    dir: &Path,
    seeds: Seeds<'_>,
    assets: &Path,
    mail: bool,
    chat: bool,
    vault: Vault,
    pretend_import: Option<Value>,
) -> Result<(), String> {
    let Seeds { docs, changes, docs_dir, wakeups, sync } = seeds;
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
    seed(&mut store, &config.blobs, docs, changes, docs_dir)?;
    store_assets(&mut store, &config.blobs, assets)?;
    if !sync.is_empty() {
        let types: Vec<&str> = sync.iter().map(String::as_str).collect();
        store.set_sync_types(&types).map_err(|e| e.to_string())?;
    }
    tokio::spawn(dbd::serve(claim(protocol::db::SERVICE).await?, store, config));

    let silent = audiod::Config { silent: true, tone_input: true, volume: 0.0, ..Default::default() };
    let engine = audiod::Engine::start(&silent);
    tokio::task::spawn_local(audiod::serve(claim(protocol::audio::SERVICE).await?, engine));
    tokio::spawn(serve_sysmon(claim(protocol::sysmon::SERVICE).await?));
    tokio::spawn(serve_session(claim(protocol::session::SERVICE).await?));
    tokio::spawn(serve_backup(claim(protocol::backup::SERVICE).await?));
    tokio::spawn(serve_computers(claim(protocol::computers::SERVICE).await?));
    tokio::spawn(serve_remote(claim(protocol::remote::SERVICE).await?));
    tokio::spawn(serve_perm(claim(protocol::perm::SERVICE).await?));
    tokio::spawn(serve_jellyfin(claim(protocol::jellyfin::SERVICE).await?));
    // It has no decoder here, so nothing plays, but it reads what a file holds.
    tokio::spawn(videod::serve(claim(protocol::video::SERVICE).await?, videod::Config::device()));
    tokio::spawn(serve_print(claim(protocol::print::SERVICE).await?));
    let weather = weatherd::Weatherd::new(std::sync::Arc::new(weatherd::fake::Fake));
    tokio::task::spawn_local(weatherd::serve(claim(protocol::weather::SERVICE).await?, weather));
    // Offline wikis: the demo archive, its articles made into trees here.
    let zim_dir =
        std::env::var_os("APPSHOT_ZIM_DIR").map(std::path::PathBuf::from).unwrap_or_else(|| dir.join("zim"));
    if std::env::var_os("APPSHOT_ZIM_DIR").is_none() {
        zimd::fake::write_demo(&zim_dir).map_err(|e| e.to_string())?;
    }
    let tree: zimd::Tree =
        std::sync::Arc::new(|html| serde_json::to_value(zimd::worker::work(html)).map_err(|e| e.to_string()));
    tokio::task::spawn_local(zimd::serve(
        claim(protocol::zim::SERVICE).await?,
        zimd::Zimd::new(zim_dir, tree),
    ));
    // Simple web pages: one made-up site, its pages made into trees here. With
    // APPSHOT_WEBLITE_BIN (a folder with net-fetch and weblite-worker), the real web.
    let web: weblited::Fetcher = match std::env::var_os("APPSHOT_WEBLITE_BIN") {
        Some(bin) => std::sync::Arc::new(fetch::helper::NetFetch {
            program: Path::new(&bin).join("net-fetch"),
            sandboxed: false,
        }),
        None => std::sync::Arc::new(weblited::fake::Site),
    };
    let web_lite =
        weblited::Weblited::new(web, std::sync::Arc::new(|job, body| Ok(weblited::worker::work(job, body))));
    tokio::task::spawn_local(weblited::serve(claim(protocol::weblite::SERVICE).await?, web_lite));
    // Wakeups, kept nowhere, by the app's clock (one set for then or before comes due at once).
    let sched = schedd::Config { now: std::rc::Rc::new(|| NOW), ..Default::default() };
    let mut sched_store = schedd::Store::in_memory();
    for w in wakeups {
        let (app, key) = (w["app"].as_str().unwrap_or_default(), w["key"].as_str().unwrap_or_default());
        let at = NOW + w["in"].as_i64().unwrap_or_default();
        sched_store.set(app, key, at, w.get("note").cloned().unwrap_or_default()).map_err(|r| r.message())?;
    }
    tokio::task::spawn_local(schedd::serve(claim(protocol::sched::SERVICE).await?, sched_store, sched));
    // Spelling, in American English.
    let spell = spelld::Config::new(std::path::PathBuf::from("/nowhere"));
    tokio::task::spawn_local(spelld::serve(claim(protocol::spell::SERVICE).await?, spell));
    // Speech: both voices and the recognizers "installed" (empty files where
    // speechd looks), each utterance a moment's silence that says it took as
    // long as Piper on a Pi 4, and each listen hearing the sample clip's words
    // as fast as Moonshine v2 tiny on a Pi 4.
    let voices = dir.join("voices");
    let files = speechd::voices::VOICES
        .iter()
        .flat_map(|v| v.files(&voices))
        .chain(speechd::listen::RECOGNIZERS.iter().flat_map(|r| r.files(&voices)))
        .chain(speechd::listen::CLIPS.iter().map(|c| c.path(&voices)));
    for f in files {
        std::fs::create_dir_all(f.parent().expect("in the voices directory")).map_err(|e| e.to_string())?;
        std::fs::write(&f, b"").map_err(|e| e.to_string())?;
    }
    let silence = dir.join("speech.wav");
    speechd::synth::write_silence(&silence, 22_050, 0.2).map_err(|e| e.to_string())?;
    let synth = speechd::synth::Fake {
        wav: silence,
        delay: Duration::from_millis(50),
        total: 9.62,
        generate: 5.81,
        audio: 9.31,
    };
    let listener = speechd::listen::FakeListener {
        text: "Ask not what your country can do for you. Ask what you can do for your country.".into(),
        delay: Duration::from_millis(50),
        total: 2.12,
        decode: 0.69,
        audio: 3.85,
    };
    let speech_bus = claim(protocol::speech::SERVICE).await?;
    let speech = speechd::Speechd::new(
        voices,
        std::sync::Arc::new(synth),
        std::sync::Arc::new(listener),
        speechd::AudiodPlayer { bus: speech_bus.clone() },
    );
    tokio::task::spawn_local(speechd::serve(speech_bus, speech));
    let social = std::sync::Arc::new(sociald::fake::Fake::default());
    tokio::task::spawn_local(sociald::serve(
        claim(protocol::social::SERVICE).await?,
        social.clone(),
        social,
        true,
    ));
    // The app connects without an identity here, so it's let in as the Passwords app.
    let passwords = passwordsd::Service::for_screenshots(sample_vault(vault)?);
    tokio::task::spawn_local(passwordsd::serve(claim(protocol::passwords::SERVICE).await?, passwords));
    let network = netd::Backend::Fake(netd::fake::Fake::at_home());
    let ssh = netd::ssh::Ssh::Fake(Default::default());
    tokio::spawn(netd::serve(claim(protocol::net::SERVICE).await?, network, ssh));
    let bluetooth = btd::Backend::Fake(Default::default());
    tokio::spawn(btd::serve(claim(protocol::bluetooth::SERVICE).await?, bluetooth));
    let import = importd::Config {
        mounts: dir.join("mounts"),
        // A folder that's there only when the setup puts files on the drive.
        drives: drives::Drives::Dir(dir.join("drive")),
        dir_root: None,
        reader: dir.join("no-reader"),
        zone: importd::photo::Zone::Fixed(0),
        covers: None,
        archive: None,
        cover_pause: std::time::Duration::ZERO,
    };
    let import_bus = claim(protocol::import::SERVICE).await?;
    if let Some(answers) = pretend_import {
        tokio::spawn(serve_import(import_bus, answers));
    } else {
        tokio::spawn(importd::serve(import_bus, import));
    }
    let shell = ptyd::Config { shell: shell(&dir.join("home"))?, dir: dir.join("home") };
    tokio::spawn(ptyd::serve(claim(protocol::pty::SERVICE).await?, shell));
    // PDFs are read by pdf-worker, built into target/debug beside this
    // example's examples/ folder; without it there's no pdf service.
    if let Some(worker) = beside_examples("pdf-worker") {
        let config = pdfd::Config::new(worker);
        tokio::spawn(pdfd::serve(claim(protocol::pdf::SERVICE).await?, config));
    }
    if mail {
        // HTML emails are read by html-worker, built into target/debug beside
        // this example's examples/ folder.
        let exe = std::env::current_exe().ok();
        if let Some(worker) = exe.as_deref().and_then(|e| e.parent()?.parent()).map(|d| d.join("html-worker"))
            && worker.is_file()
        {
            maild::html::set_worker(worker);
        }
        let fake = maild::fake::Fake::sample();
        fake.deliver_sample_invite();
        fake.set_clock(NOW);
        let source = maild::Source::Fake(std::sync::Arc::new(fake));
        tokio::task::spawn_local(maild::serve(claim(protocol::mail::SERVICE).await?, source));
    }
    if chat {
        let config = chatd_dummy::Config::still(NOW);
        tokio::task::spawn_local(chatd_dummy::serve(claim(protocol::chat::DUMMY_SERVICE).await?, config));
    }
    Ok(())
}

/// The program `name` in the folder above this example's (target/debug), if built.
fn beside_examples(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let path = exe.parent()?.parent()?.join(name);
    path.is_file().then_some(path)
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
/// Store each of the app's asset files (`assets`, its `assets` folder) as a
/// blob, as installing it does, so its images show: the SDK's `asset(name)`
/// names them by hash.
fn store_assets(store: &mut db::Store, blobs: &Path, assets: &Path) -> Result<(), String> {
    let blobs = db::Blobs::new(blobs).map_err(|e| e.to_string())?;
    for (_, path) in app_host::install::asset_files(assets)? {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (hash, size) = blobs.write(&mut bytes.as_slice(), u64::MAX).map_err(|e| e.to_string())?;
        store.add_blob(&hash, size).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn seed(
    store: &mut db::Store,
    blobs: &Path,
    docs: &[Value],
    changes: &[Value],
    beside: &Path,
) -> Result<(), String> {
    let blobs = db::Blobs::new(blobs).map_err(|e| e.to_string())?;
    let mut ids: HashMap<String, String> = HashMap::new();
    for (i, entry) in docs.iter().enumerate() {
        let at = |why: &str| format!("setup docs[{i}]: {why}");
        let doc_type = entry.get("type").and_then(Value::as_str).ok_or_else(|| at("no \"type\""))?;
        let mut data = entry.get("data").cloned().unwrap_or_else(|| Value::Object(Map::new()));
        let mut cache: Vec<String> = Vec::new();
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
            // `$cached` is a cached copy (a picture from the web): its hash as
            // a plain string, kept for the document (see db's `cache_blob`).
            let (blob, cached) = match (obj.get("$blob"), obj.get("$cached")) {
                (Some(Value::Object(b)), None) => (b, false),
                (None, Some(Value::Object(b))) => (b, true),
                _ => return None,
            };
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
                if cached {
                    cache.push(hash.clone());
                    return Ok(Value::String(hash));
                }
                Ok(serde_json::json!({ "$blob": hash }))
            }))
        })
        .map_err(|e| at(&e))?;
        let data = data.as_object().ok_or_else(|| at("\"data\" is an object"))?;
        let doc = store
            .create(doc_type, data, entry["by"].as_str().unwrap_or("app-shot"))
            .map_err(|e| at(&e.to_string()))?;
        let id = format!("01960000-0000-7000-8000-{:012x}", i + 1);
        settle(store, &doc.id, &id, SEEDED + 60_000 * i as i64).map_err(|e| at(&e.to_string()))?;
        for hash in cache {
            store.cache_blob(&hash, &id, i64::MAX).map_err(|e| at(&e.to_string()))?;
        }
        if let Some(name) = entry.get("as").and_then(Value::as_str) {
            ids.insert(name.to_string(), id);
        }
    }
    for (i, c) in changes.iter().enumerate() {
        let at = |why: &str| format!("setup changes[{i}]: {why}");
        let name = c["doc"].as_str().and_then(|d| d.strip_prefix('@'));
        let id = name.and_then(|n| ids.get(n)).ok_or_else(|| at("\"doc\" is \"@name\", of one of docs"))?;
        let by = c["by"].as_str().unwrap_or("app-shot");
        match (c["update"].as_object(), c["delete"].as_bool()) {
            (Some(patch), None) => store.update(id, patch, by).map(|_| ()),
            (None, Some(true)) => store.delete(id, by).map(|_| ()),
            _ => return Err(at("has an \"update\" or \"delete\": true")),
        }
        .map_err(|e| at(&e.to_string()))?;
        let when = NOW - c["ago"].as_i64().ok_or_else(|| at("no \"ago\""))?;
        let conn = store.connection();
        conn.execute("UPDATE change_sets SET at = ?1 WHERE id = (SELECT max(id) FROM change_sets)", [when])
            .and_then(|_| {
                conn.execute(
                    "UPDATE documents SET updated = ?1, deleted = iif(deleted IS NULL, NULL, ?1) WHERE id = ?2",
                    rusqlite::params![when, id],
                )
            })
            .map_err(|e| at(&e.to_string()))?;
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
/// A password vault of made-up logins, changed and used at fixed times before
/// [`NOW`], in the state `how` asks for.
fn sample_vault(how: Vault) -> Result<passwordsd::Vault, String> {
    let mut v = passwordsd::Vault::open_in_memory(passwordsd::Kdf::TEST).map_err(|e| e.to_string())?;
    if how == Vault::Empty {
        return Ok(v);
    }
    v.setup("app-shot passphrase").map_err(|e| e.to_string())?;
    let day = 86_400_000;
    let logins = [
        ("Bluesky", &["https://bsky.app"][..], "rosa.example.com", "tidal-ferns-40-quiet", "", 2, Some(0)),
        (
            "Google",
            &["https://accounts.google.com"][..],
            "rosa@example.com",
            "Kx7#pWq2!vLm9zRt",
            "Recovery codes are in the safe.",
            40,
            Some(1),
        ),
        ("GitHub", &["https://github.com"][..], "rosamendes", "orbit-lantern-cobalt-88", "", 12, Some(5)),
        ("Library card", &[][..], "29900 1234 5678", "4417", "Lisbon city libraries.", 200, None),
        ("Jellyfin", &["http://192.168.1.20:8096"][..], "rosa", "popcorn-sunday", "", 90, Some(3)),
        (
            "Wikipedia",
            &["https://en.wikipedia.org", "https://www.wikipedia.org"][..],
            "RosaM",
            "mosaic-river-1907",
            "",
            300,
            Some(60),
        ),
    ];
    for (i, (title, origins, username, password, notes, changed, used)) in logins.into_iter().enumerate() {
        let entry = protocol::passwords::SavedLogin {
            id: format!("0000000000000000000000000000000{}", i + 1),
            title: title.into(),
            origins: origins.iter().map(|o| o.to_string()).collect(),
            username: username.into(),
            password: password.into(),
            notes: notes.into(),
            otp: None,
            created: NOW - (changed + 30) * day,
            modified: NOW - changed * day,
            last_used: used.map(|d| NOW - d * day),
        };
        v.save(&entry).map_err(|e| e.to_string())?;
    }
    if how == Vault::Locked {
        v.lock();
    }
    Ok(v)
}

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
        if method == method::ACTIVITY {
            let list = serde_json::to_value(pretend_activity()).expect("activities serialize");
            if stream {
                let _ = bus.stream(id, list).await;
            } else {
                let _ = bus.respond(id, Ok(list)).await;
            }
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

/// The Activity tab's background work: an import part way through a file, mail
/// pictures loading, and a sync that can't yet say how far it has got.
fn pretend_activity() -> protocol::activity::ActivityList {
    use protocol::activity::Activity;
    use protocol::progress::Progress;
    let mb = 1024 * 1024;
    let job = |service: &str, id: &str, title: &str, progress| Activity {
        service: service.into(),
        id: id.into(),
        title: title.into(),
        progress,
        ended: false,
    };
    protocol::activity::ActivityList {
        activities: vec![
            job(
                "import",
                "import",
                "Importing from Photos on nas.local",
                Some(Progress {
                    item: Some(Box::new(Progress::bytes(14 * mb, Some(23 * mb)))),
                    ..Progress::items(128, Some(412)).with_step("IMG_2041.HEIC")
                }),
            ),
            job(
                "mail",
                "pictures-88",
                "Loading pictures in \u{201c}Trip photos\u{201d}",
                Some(Progress::items(3, Some(7))),
            ),
            job("jellyfin", "sync", "Syncing Jellyfin libraries", None),
        ],
    }
}

/// The workspace's lock file, for the stand-in session's crates.
const CARGO_LOCK: &str = include_str!("../../../Cargo.lock");

/// Stand in for session's `info` and `about`, as a pretend Raspberry Pi 4 with
/// one display, so Settings' About shows what a device's does (session's own
/// answers come from this machine). Anything else is refused, as with no session.
async fn serve_session(bus: Client) {
    use protocol::session::{
        AboutResult, BINARIES, BinaryInfo, BuildStamp, DisplayInfo, InfoResult, Space, method,
    };
    let Some(mut requests) = bus.take_requests() else { return };
    let gb = 1024 * 1024 * 1024;
    let stamp = BuildStamp {
        version: env!("CARGO_PKG_VERSION").into(),
        branch: "main".into(),
        commit: "0123456789".into(),
        committed: SEEDED,
    };
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, .. } = incoming else { continue };
        let answer = match method.as_str() {
            method::INFO => Ok(serde_json::to_value(InfoResult {
                version: env!("CARGO_PKG_VERSION").into(),
                hostname: "moxon".into(),
                kernel: "Linux 6.12.58".into(),
                machine: "aarch64".into(),
                uptime_secs: 3 * 3600 + 25 * 60,
                services: vec!["busd".into(), "dbd".into(), "compositor".into(), "audiod".into()],
                model: Some("Raspberry Pi 4 Model B Rev 1.4".into()),
                memory: Some(Space { total: 8 * gb, free: 5 * gb }),
                disk: Some(Space { total: 64 * gb, free: 41 * gb }),
            })),
            method::ABOUT => Ok(serde_json::to_value(AboutResult {
                build: stamp.clone(),
                binaries: BINARIES
                    .iter()
                    .enumerate()
                    .map(|(i, name)| BinaryInfo {
                        name: (*name).into(),
                        path: Some(format!("/usr/bin/{name}")),
                        deployed: false,
                        bytes: 2_000_000 + 350_000 * i as u64,
                        modified: SEEDED,
                        build: Some(stamp.clone()),
                    })
                    .collect(),
                crates: protocol::build::crates(CARGO_LOCK),
                displays: vec![DisplayInfo {
                    connector: "HDMI-A-1".into(),
                    name: Some("DELL U2720Q".into()),
                    mode: Some("2560x1440".into()),
                }],
            })),
            // The compositor passes the time zone on; nothing here starts processes.
            method::TIME_ZONE | method::LANGUAGE => Ok(Ok(Value::Null)),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in session has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, answer.map(|v| v.expect("serializes"))).await;
    }
}

/// A stand-in backupd: no drive, offsite backup set up with a backup done this
/// morning, and to-dos syncing. It answers `status` and `watch`, and nothing else.
/// A stand-in remoted: the same key, two servers and one folder every time,
/// with the second seeded document's file in conflict and the rest saved, so
/// pictures of Settings' Servers and the Editor's remote files don't change
/// from run to run.
async fn serve_remote(bus: Client) {
    use protocol::remote::{RemoteKeyResult, RemoteServer, RemoteServersResult, method};
    let Some(mut requests) = bus.take_requests() else { return };
    let server = |id: &str, name: &str, host: &str, port: u16, user: &str, fingerprint: &str| RemoteServer {
        id: id.into(),
        name: name.into(),
        host: host.into(),
        port,
        user: user.into(),
        host_key: String::new(),
        fingerprint: fingerprint.into(),
    };
    // A server added here (rosa.example.com) doesn't take the device's key until
    // it's signed in to with a password.
    let added = server(
        "c3",
        "rosa.example.com",
        "rosa.example.com",
        22,
        "rosa",
        "SHA256:7kQm2vXc9RtY5bNw8LpZ3hJd6FgS1aKe4UoTi0VxWyE",
    );
    let (mut signed_in, mut servers) = (
        false,
        RemoteServersResult {
            servers: vec![
                server(
                    "a1",
                    "Home server",
                    "nas.local",
                    22,
                    "rosa",
                    "SHA256:q3m0kF2xY9oV7tLr8bN1cZ5wHs4dE6gJ0aPiUe7fK2c",
                ),
                server(
                    "b2",
                    "Web box",
                    "web.example.com",
                    2222,
                    "deploy",
                    "SHA256:Zt8nW1pQ4sX7vB2mR6yH9cL3kF5jD0gA8eUoI1wN4qE",
                ),
            ],
        },
    );
    let key = RemoteKeyResult {
        public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKl9mS2pX7wQ4tR8vY1zB5nC3hJ6fG0dE2aU9oL7kM4s moxon"
            .into(),
    };
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, params, stream, .. } = incoming else { continue };
        // A document's writing state: the second seeded document's file changed
        // on the server too, and every other one is saved.
        if method == method::STATUS && stream {
            let doc = params.get("doc").and_then(serde_json::Value::as_str).unwrap_or_default();
            let state = if doc.ends_with("000000000002") { "conflict" } else { "saved" };
            let _ = bus.stream(id, serde_json::json!({"state": state})).await;
            continue;
        }
        let answer = match method.as_str() {
            method::KEY => Ok(serde_json::to_value(&key).expect("serializes")),
            method::ADD => {
                if !servers.servers.contains(&added) {
                    servers.servers.push(added.clone());
                }
                Ok(serde_json::to_value(&added).expect("serializes"))
            }
            method::LIST
                if params.get("server").and_then(serde_json::Value::as_str) == Some("c3") && !signed_in =>
            {
                Err(protocol::bus::BusError {
                    code: protocol::remote::code::AUTH_FAILED.into(),
                    message: "rosa.example.com:22 doesn't accept this device's key for rosa yet".into(),
                })
            }
            method::SIGN_IN => {
                signed_in = true;
                Ok(serde_json::json!({"key_added": true}))
            }
            // The home folder, and the same few files in any folder inside it.
            method::LIST => {
                let path = params.get("path").and_then(serde_json::Value::as_str);
                let home = if params.get("server").and_then(serde_json::Value::as_str) == Some("b2") {
                    "/home/deploy"
                } else {
                    "/home/rosa"
                };
                let entries = match path {
                    Some(p) if p != home => serde_json::json!([
                        {"name": "index.html", "size": 5120, "mtime": SEEDED / 1000},
                        {"name": "site.css", "size": 2048, "mtime": SEEDED / 1000},
                    ]),
                    _ => serde_json::json!([
                        {"name": "site", "dir": true, "mtime": SEEDED / 1000},
                        {"name": "scripts", "dir": true, "mtime": SEEDED / 1000},
                        {"name": ".profile", "size": 807, "mtime": SEEDED / 1000},
                        {"name": "deploy.sh", "size": 1460, "mtime": SEEDED / 1000},
                        {"name": "nginx.conf", "size": 3172, "mtime": SEEDED / 1000},
                        {"name": "README.md", "size": 2210, "mtime": SEEDED / 1000},
                    ]),
                };
                Ok(serde_json::json!({"path": path.unwrap_or(home), "entries": entries}))
            }
            method::THEIRS => Ok(serde_json::json!({"text": "body { margin: 0; }\n"})),
            method::RESOLVE => Ok(serde_json::json!({})),
            method::SERVERS => Ok(serde_json::to_value(&servers).expect("serializes")),
            method::PROBE => Ok(serde_json::json!({
                "host_key": "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGq0nV3tR7wY2zB5mC8hJ1fK4dE6aU9oL3sX7pQ2kN5r",
                "fingerprint": "SHA256:Hn4wE8tY2pL6vR0sK9mZ3cB7xJ1fD5gA2qUoI8eW6kT",
            })),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in remote has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, answer).await;
    }
}

/// A stand-in importd that says what the setup's `import` does (see [`Setup`]), so
/// nothing of this machine, its disk or its network shows. No import is running,
/// and none can be started.
async fn serve_import(bus: Client, answers: Value) {
    use protocol::import::{BrowseParams, ImportStatus, method};
    let Some(mut requests) = bus.take_requests() else { return };
    let list = |key: &str| answers.get(key).cloned().unwrap_or_else(|| Value::Array(Vec::new()));
    let idle = serde_json::to_value(ImportStatus::default()).expect("serializes");
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, params, stream, .. } = incoming else { continue };
        if method == method::WATCH && stream {
            let _ = bus.stream(id, idle.clone()).await;
            continue;
        }
        let answer = match method.as_str() {
            method::DRIVES => Ok(serde_json::json!({ "drives": list("drives") })),
            method::COMPUTERS => Ok(serde_json::json!({ "computers": list("computers") })),
            method::LOGINS => Ok(serde_json::json!({ "logins": list("logins") })),
            method::SHARES => Ok(serde_json::json!({ "shares": list("shares") })),
            method::BROWSE => {
                let path = serde_json::from_value::<BrowseParams>(params).map(|p| p.path).unwrap_or_default();
                let entries = answers["folders"].get(&path).cloned();
                Ok(serde_json::json!({ "entries": entries.unwrap_or_else(|| Value::Array(Vec::new())) }))
            }
            method::STATUS => Ok(idle.clone()),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in import has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, answer).await;
    }
}

/// A stand-in computersd: all of it on, with one computer allowed and one waiting for
/// control, and one whose messages are shown.
async fn serve_computers(bus: Client) {
    use protocol::computers::{ComputersStatus, LendingComputer, method};
    let Some(mut requests) = bus.take_requests() else { return };
    let computer = |key: &str, name: &str, allowed| LendingComputer {
        key: key.into(),
        name: name.into(),
        control: Some(allowed),
        controlling: false,
        messages: (key == "a1").then_some(true),
        sharing: key == "a1",
        seen: NOW - 60_000,
    };
    let status = ComputersStatus {
        on: true,
        messages: true,
        problem: None,
        computers: vec![computer("a1", "Studio Mac", true), computer("b2", "MacBook Air", false)],
    };
    let value = serde_json::to_value(&status).expect("serializes");
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, stream, .. } = incoming else { continue };
        if method == method::WATCH && stream {
            let _ = bus.stream(id, value.clone()).await;
        } else {
            let _ = bus.respond(id, Ok(value.clone())).await;
        }
    }
}

/// A stand-in permd: what a few apps may do, and how that came about. It
/// answers `grants` (every app's, or one's) and `audit`, and nothing else.
async fn serve_perm(bus: Client) {
    use protocol::perm::{
        Access, AuditAction, AuditEntry, AuditResult, Grant, GrantsParams, GrantsResult, Rule, method,
    };
    let Some(mut requests) = bus.take_requests() else { return };
    let hour = 3_600_000;
    let all = [Access::Read, Access::Write, Access::Create];
    let grants: Vec<Grant> = [
        ("org.moxon-os.calendar", Rule::data("Event", &all), "session"),
        ("org.moxon-os.contacts", Rule::data("Contact", &all), "session"),
        ("org.moxon-os.mail", Rule::data("Email", &all[..2]), "session"),
        ("org.moxon-os.mail", Rule::data("Contact", &all[..1]), "user"),
        ("org.moxon-os.mail", Rule::capability("service:print"), "session"),
        ("org.moxon-os.music", Rule::data("Track", &all), "session"),
        ("org.moxon-os.music", Rule::capability("service:audio"), "session"),
        ("org.moxon-os.web", Rule::capability("network"), "user"),
    ]
    .into_iter()
    .zip(1..)
    .map(|((app, rule, by), id)| Grant { id, app: app.into(), rule, granted: SEEDED, by: by.into() })
    .collect();
    let entry = |id, ago, app: &str, action, rule| AuditEntry {
        id,
        at: NOW - ago,
        app: app.into(),
        action,
        rule,
        by: "user".into(),
    };
    let audit = AuditResult {
        entries: vec![
            entry(4, hour / 2, "org.moxon-os.web", AuditAction::Grant, Rule::capability("network")),
            entry(3, 2 * hour, "org.moxon-os.mail", AuditAction::Grant, Rule::data("Contact", &all[..1])),
            entry(2, 26 * hour, "org.moxon-os.music", AuditAction::Deny, Rule::capability("clipboard")),
            entry(1, 50 * hour, "org.moxon-os.calendar", AuditAction::Revoke, Rule::data("Email", &all[..1])),
        ],
    };
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, params, .. } = incoming else { continue };
        let answer = match method.as_str() {
            method::GRANTS => {
                let of = serde_json::from_value::<GrantsParams>(params).unwrap_or_default().app;
                let grants =
                    grants.iter().filter(|g| of.as_ref().is_none_or(|a| *a == g.app)).cloned().collect();
                Ok(serde_json::to_value(GrantsResult { grants, version: 1 }).expect("serializes"))
            }
            method::AUDIT => Ok(serde_json::to_value(&audit).expect("serializes")),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in perm has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, answer).await;
    }
}

/// A stand-in jellyfind, which says every item's file is the same film (the
/// library is the setup's documents).
async fn serve_jellyfin(bus: Client) {
    use protocol::video::{PictureInfo, TrackInfo, VideoInfo};
    let Some(mut requests) = bus.take_requests() else { return };
    let track = |language: &str, codec: &str, channels: Option<u32>| TrackInfo {
        language: Some(language.into()),
        codec: Some(codec.into()),
        channels,
        title: None,
    };
    let film = VideoInfo {
        container: Some("mkv".into()),
        duration: Some(5760.0),
        size: Some(5_840_000_000),
        bitrate: Some(8_111_000),
        picture: Some(PictureInfo {
            codec: Some("hevc".into()),
            profile: Some("Main 10".into()),
            bit_depth: Some(10),
            width: Some(1920),
            height: Some(804),
            frame_rate: Some(23.976),
            range: Some("SDR".into()),
        }),
        sound: vec![track("eng", "eac3", Some(6)), track("nor", "aac", Some(2))],
        subtitles: vec![track("eng", "subrip", None)],
    };
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, .. } = incoming else { continue };
        let result = match method.as_str() {
            protocol::jellyfin::method::DESCRIBE => Ok(serde_json::to_value(&film).expect("serializes")),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in jellyfin has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, result).await;
    }
}

/// A stand-in printd: two printers, one of them low on ink, and a letter being
/// printed. It answers `printers`, `printer`, `jobs` and `watch`, and nothing else.
async fn serve_print(bus: Client) {
    use protocol::print::{
        PrintJob, PrintJobs, PrintSides, PrintState, PrinterDetails, PrinterInfo, PrinterParams,
        PrintersResult, method,
    };
    let Some(mut requests) = bus.take_requests() else { return };
    let printer = |id: &str, name: &str, model: &str, place: &str, color, default| PrinterInfo {
        id: id.into(),
        name: name.into(),
        model: Some(model.into()),
        place: Some(place.into()),
        uri: format!("ipp://{id}.local/ipp/print"),
        color: Some(color),
        duplex: Some(true),
        usable: true,
        default,
    };
    let printers = PrintersResult {
        printers: vec![
            printer("office", "Office Printer", "Example LaserJet 400", "Study", false, true),
            printer("photo", "Photo Printer", "Example PhotoJet 8", "Living room", true, false),
        ],
        missing_default: None,
    };
    let jobs = PrintJobs {
        jobs: vec![PrintJob {
            id: 1,
            title: "Letter to the landlord".into(),
            app: Some("org.moxon-os.editor".into()),
            printer: "office".into(),
            printer_name: "Office Printer".into(),
            state: PrintState::Sending,
            pages: 3,
            sent: 1,
            problem: None,
            error: None,
            created: NOW - 20_000,
        }],
    };
    let jobs = serde_json::to_value(&jobs).expect("serializes");
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, params, stream, .. } = incoming else { continue };
        if method == method::WATCH && stream {
            let _ = bus.stream(id, jobs.clone()).await;
            continue;
        }
        let answer = match method.as_str() {
            method::PRINTERS => Ok(serde_json::to_value(&printers).expect("serializes")),
            method::PRINTER => {
                let asked = serde_json::from_value::<PrinterParams>(params).unwrap_or_default().printer;
                let found =
                    printers.printers.iter().find(|p| asked.as_ref().map_or(p.default, |a| *a == p.id));
                found
                    .ok_or_else(|| protocol::bus::BusError {
                        code: protocol::print::code::NO_PRINTER.into(),
                        message: "the stand-in print has no such printer".into(),
                    })
                    .map(|p| {
                        let low =
                            if p.id == "photo" { vec!["toner or ink is low".into()] } else { Vec::new() };
                        serde_json::to_value(PrinterDetails {
                            id: p.id.clone(),
                            name: p.name.clone(),
                            color: p.color == Some(true),
                            sides: vec![PrintSides::One, PrintSides::Long, PrintSides::Short],
                            copies: 99,
                            paper: Vec::new(),
                            loaded: Vec::new(),
                            usual: None,
                            stopped: false,
                            problems: low,
                        })
                        .expect("serializes")
                    })
            }
            method::JOBS => Ok(jobs.clone()),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in print has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, answer).await;
    }
}

async fn serve_backup(bus: Client) {
    use protocol::backup::{
        BackupPlace, BackupStatus, OffsiteBackedUp, OffsiteStatus, Place, SyncRun, SyncStatus, method,
    };
    let Some(mut requests) = bus.take_requests() else { return };
    let status = BackupStatus {
        drives: Vec::new(),
        busy: None,
        error: None,
        offsite: OffsiteStatus {
            resets_passwords: true,
            set_up: true,
            server: Some("https://backup.example.com".into()),
            leave_out_mail: true,
            limit: 1_000_000,
            last: Some(OffsiteBackedUp {
                name: "snapshot-pi-1796029200000".into(),
                taken: SEEDED,
                docs: 1240,
                blobs: 86,
                bytes_total: 412_000_000,
                bytes_uploaded: 3_100_000,
                left_out_docs: 18_400,
                left_out_bytes: 1_900_000_000,
                pieces_uploaded: 12,
                objects_uploaded: 3,
            }),
            busy: None,
            testing: None,
            last_test: None,
            error: None,
        },
        sync: SyncStatus {
            on: true,
            types: ["Todo", "Project", "Area", "TextDocument"].map(String::from).to_vec(),
            last: Some(SyncRun { at: NOW - 60_000, sent: 2, received: 5, changed: 3, skipped: 0 }),
            busy: false,
            error: None,
        },
        went_back: None,
        places: vec![
            BackupPlace {
                place: Place::Drive,
                good: Some(NOW - 2 * 86_400_000),
                restored: None,
                problem: None,
            },
            BackupPlace {
                place: Place::Server,
                good: Some(SEEDED),
                restored: Some(NOW - 3 * 86_400_000),
                problem: None,
            },
        ],
    };
    let value = serde_json::to_value(&status).expect("serializes");
    while let Some(incoming) = requests.next().await {
        let bus_client::Incoming::Request { id, method, stream, .. } = incoming else { continue };
        if method == method::WATCH && stream {
            let _ = bus.stream(id, value.clone()).await;
            continue;
        }
        let answer = match method.as_str() {
            method::STATUS => Ok(value.clone()),
            other => Err(protocol::bus::BusError {
                code: protocol::bus::code::BAD_REQUEST.into(),
                message: format!("the stand-in backup has no method {other:?}"),
            }),
        };
        let _ = bus.respond(id, answer).await;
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

/// The id of the app behind, once it's started.
static BEHIND: OnceLock<String> = OnceLock::new();
/// Its bus connection: the first that calls the desktop once it's started, as the
/// captured app starts after its window has drawn.
static BEHIND_CONN: OnceLock<u64> = OnceLock::new();

/// `call`, from the app behind by its id if it's from that app's connection. Apps
/// have no identity here, and the Inspector would show the connection's number,
/// which changes as services are added.
fn named(mut call: compositor::desktop::Call) -> compositor::desktop::Call {
    use protocol::bus::Sender;
    if let compositor::desktop::Call::Request { from: Some(from), .. } = &mut call
        && let (Some(app), Sender::Conn(conn)) = (BEHIND.get(), &*from)
        && conn == BEHIND_CONN.get_or_init(|| *conn)
    {
        *from = Sender::App { app: app.clone(), conn: *conn };
    }
    call
}

/// What the desktop answers `call` with, but for `watch_devices`: it answers only
/// Settings, by an identity apps don't have here, and nothing is plugged in. So it
/// hears of one pretend keyboard.
fn answer(desktop: &mut Desktop, call: compositor::desktop::Call) -> Vec<compositor::desktop::Out> {
    use compositor::desktop::{Call, Out};
    use protocol::scene::{DeviceEvent, InputDevice, method};
    match named(call) {
        Call::Request { id, method, .. } if method == method::WATCH_DEVICES => {
            let keyboard = InputDevice { id: "046d:c52b@usb-1.2".into(), name: "USB Keyboard".into() };
            let event = DeviceEvent::Devices { devices: vec![keyboard] };
            vec![Out::Part { id, data: serde_json::to_value(event).expect("serializes") }]
        }
        call => desktop.call(call),
    }
}

/// Serve the app for `time`.
fn serve_for(desktop: &mut Desktop, bridge: &bus::Bridge, time: Duration) {
    let until = Instant::now() + time;
    while Instant::now() < until {
        for call in bridge.calls().collect::<Vec<_>>() {
            bridge.send(answer(desktop, call));
        }
        desktop.tick(Instant::now());
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Where the topmost text that says `label` is (a dialog's, over what's behind
/// it), waited for while the app keeps working: on a slow machine it (a list
/// from the database) can come after a quiet spell.
fn find_text(desktop: &mut Desktop, bridge: &bus::Bridge, label: &str) -> Result<Rect, String> {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let list = desktop.draw_list();
        if let Some(t) = list.layers.iter().flat_map(|l| &l.texts).rfind(|t| t.text == label) {
            return Ok(t.rect);
        }
        if Instant::now() > deadline {
            return Err(format!("nothing says {label:?}"));
        }
        serve_for(desktop, bridge, Duration::from_millis(50));
    }
}

/// Click at (`x`, `y`) on the desktop.
fn click(desktop: &mut Desktop, bridge: &bus::Bridge, x: f32, y: f32) {
    for input in [Input::MotionTo { x, y }, Input::Button { pressed: true }, Input::Button { pressed: false }]
    {
        bridge.send(desktop.input(input).1);
    }
}

/// Serve the app until its window is open and nothing has happened for
/// [`SETTLE`].
fn serve_until_quiet(desktop: &mut Desktop, bridge: &bus::Bridge, started: Instant) -> Result<(), String> {
    // The real web takes longer to answer than the stand-ins do.
    let (settle, timeout) = match std::env::var_os("APPSHOT_WEBLITE_BIN") {
        Some(_) => (Duration::from_secs(3), 3 * TIMEOUT),
        None => (SETTLE, TIMEOUT),
    };
    let mut last = Instant::now();
    loop {
        let calls: Vec<_> = bridge.calls().collect();
        if !calls.is_empty() {
            last = Instant::now();
        }
        for call in calls {
            bridge.send(answer(desktop, call));
        }
        desktop.tick(Instant::now());
        // Images still decoding would show as placeholders.
        if !desktop.apps.is_empty() && last.elapsed() >= settle && !desktop.decoding_images() {
            return Ok(());
        }
        if started.elapsed() > timeout {
            return Err(format!("no window from the app in {timeout:?}"));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
