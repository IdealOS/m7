//! The whole M4 path with real parts and no display: a broker, the db service, the
//! compositor's bus bridge driving a desktop, and app-host running an app. The test
//! clicks the app's button through the desktop's input path, the app writes a Note
//! and updates its label, and the test reads the label back from the scene.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use app_host::install;
use bus_client::Client;
use compositor::bus::{self, Bridge};
use compositor::desktop::Desktop;
use compositor::input::Input;
use tokio::net::UnixListener;

/// The app, written against app-host's raw `__idealos` API (the SDK, which wraps
/// it, has its own tests): a label counting Notes and a button that adds one. It
/// closes its window after two clicks, which ends it.
const APP: &str = r#"
let windowId;
let clicks = 0;
const commit = (ops) => __idealos.request("compositor", "commit", { window: windowId, ops });
const cancel = __idealos.stream("compositor", "open_window", { title: "E2E", width: 300, height: 160 }, async (ev) => {
  if (ev.kind === "opened") {
    windowId = ev.window;
    await commit([
      { op: "create", id: 2, type: "vstack", props: { padding: 10, gap: 8 } },
      { op: "create", id: 3, type: "label", props: { text: "Notes: 0" } },
      { op: "create", id: 4, type: "button", props: { label: "Add" } },
      { op: "insert", parent: 1, child: 2, index: 0 },
      { op: "insert", parent: 2, child: 3, index: 0 },
      { op: "insert", parent: 2, child: 4, index: 1 },
      { op: "listen", id: 4, events: ["click"] },
    ]);
  } else if (ev.kind === "event" && ev.node === 4) {
    clicks += 1;
    await __idealos.request("db", "create", { type: "Note", data: { n: clicks } });
    const { docs } = await __idealos.request("db", "query", { type: "Note" });
    await commit([{ op: "set", id: 3, props: { text: `Notes: ${docs.length}` } }]);
  } else if (ev.kind === "close") {
    cancel();
  }
}, (err) => err && console.error(err.message));
"#;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Shared = Arc<Mutex<(Desktop, Bridge)>>;

/// Whether some text item on screen says exactly `text`.
fn shows(shared: &Shared, text: &str) -> bool {
    // As a backend draws: laid out first.
    let mut s = shared.lock().unwrap();
    s.0.draw_list().layers.iter().flat_map(|l| &l.texts).any(|t| t.text == text)
}

/// Click the middle of the button labelled `text`, as a pointer would.
/// Click the button labelled `text`, or showing the icon named `text`.
fn click(shared: &Shared, text: &str) {
    let list = shared.lock().unwrap().0.draw_list();
    let icon = compositor::fonts::icon(text);
    let t = list
        .layers
        .iter()
        .flat_map(|l| &l.texts)
        .find(|t| t.text == text || (icon.is_some() && t.icon == icon))
        .expect("the button is on screen");
    press(shared, t.rect.x + t.rect.w / 2.0, t.rect.y + t.rect.h / 2.0);
}

/// Click at (x, y).
fn press(shared: &Shared, x: f32, y: f32) {
    let mut s = shared.lock().unwrap();
    let (desktop, bridge) = &mut *s;
    for input in [Input::MotionTo { x, y }, Input::Button { pressed: true }, Input::Button { pressed: false }]
    {
        let (_, outs) = desktop.input(input);
        bridge.send(outs);
    }
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test]
async fn an_app_window_round_trips_through_the_compositor_and_the_database() {
    round_trip("E2E", |client| async move { app_host::runtime::run(client, "e2e.js", APP).await }).await;
}

/// The same app in Rust (tests/guest), installed from its built folder and started
/// by its id.
#[tokio::test]
async fn so_does_a_webassembly_apps() {
    round_trip("Wasm", |client| async move {
        let id = "org.example.wasm";
        let dir = Dir(std::env::temp_dir().join(format!("ah-e2e-app-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(
            dir.0.join("manifest.json"),
            format!(r#"{{"id": "{id}", "name": "Wasm", "version": "0.1.0"}}"#),
        )
        .unwrap();
        let guest = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/guest.wasm");
        std::fs::copy(guest, dir.0.join("app.wasm")).unwrap();
        let manifest = install::Manifest::read(&dir.0.join("manifest.json")).unwrap();
        let code = install::code_file(&dir.0).unwrap();
        install::install(&client, &manifest, &code).await.unwrap();
        let program = install::fetch_program(&client, id).await.unwrap();
        app_host::runtime::run_program(client, program, Some(id)).await
    })
    .await;
}

/// An app that draws its own pixels: one colour, and another once it's been clicked.
const PAINT: &str = r#"
const mine = __idealos.surface("mine", (ev) => {
  if (ev.kind === "size") mine.draw(2, 1, new Uint8Array([10, 20, 30, 255, 10, 20, 30, 255]));
  // Part of a bigger array: only that part is drawn.
  if (ev.kind === "input" && ev.event.pressed) mine.draw(1, 1, new Uint8Array([0, 40, 50, 60, 255, 0]).subarray(1, 5));
}, (err) => err && console.error(err.message));
const cancel = __idealos.stream("compositor", "open_window", { title: "Paint", width: 300, height: 160 }, (ev) => {
  if (ev.kind === "opened") {
    __idealos.request("compositor", "commit", { window: ev.window, ops: [
      { op: "create", id: 2, type: "vstack", props: { grow: 1 } },
      { op: "create", id: 3, type: "surface", props: { id: "mine", grow: 1 } },
      { op: "insert", parent: 1, child: 2, index: 0 },
      { op: "insert", parent: 2, child: 3, index: 0 },
    ] });
  } else if (ev.kind === "close") {
    mine.close();
    cancel();
  }
});
"#;

#[tokio::test]
async fn an_app_draws_its_own_pixels_and_hears_whats_done_to_them() {
    paints("js", |client| async move { app_host::runtime::run(client, "paint.js", PAINT).await }).await;
}

#[tokio::test]
async fn so_does_a_webassembly_app_that_draws() {
    paints("wasm", |client| async move {
        let guest = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/guest.wasm");
        let program = app_host::runtime::Program::read(std::path::Path::new(guest)).unwrap();
        app_host::runtime::run_program(client, program, Some("paint")).await
    })
    .await;
}

/// The frames shown of surfaces: each one's pixels, and the middle of where it is.
fn frames(shared: &Shared) -> Vec<(Vec<u8>, (f32, f32))> {
    let mut s = shared.lock().unwrap();
    let list = s.0.draw_list();
    let images = list.layers.iter().flat_map(|l| &l.images).filter(|i| i.blob.starts_with("surface:"));
    images
        .filter_map(|i| {
            let middle = (i.rect.x + i.rect.w / 2.0, i.rect.y + i.rect.h / 2.0);
            Some((i.pixels.as_ref()?.rgba.clone(), middle))
        })
        .collect()
}

/// Runs an app with `run` whose window is all its own pixels.
async fn paints<F>(name: &str, run: impl FnOnce(Client) -> F + Send + 'static)
where
    F: Future<Output = Result<app_host::runtime::Exit, String>>,
{
    let Running { shared, app, _dir, .. } = start(&format!("paint-{name}"), run).await;
    let one = [10, 20, 30, 255, 10, 20, 30, 255];
    until("the first frame", || frames(&shared).iter().any(|f| f.0 == one)).await;
    let (_, (x, y)) = frames(&shared).remove(0);
    press(&shared, x, y);
    until("the next frame", || frames(&shared).iter().any(|f| f.0 == [40, 50, 60, 255])).await;
    assert_eq!(frames(&shared).len(), 1, "in place of the first");
    click(&shared, "x");
    until("the window to go", || shared.lock().unwrap().0.apps.is_empty()).await;
    assert_eq!(app.join().unwrap().unwrap(), app_host::runtime::Exit::Idle);
}

/// An app running against a broker, db and a compositor with no display.
struct Running {
    shared: Shared,
    app: std::thread::JoinHandle<Result<app_host::runtime::Exit, String>>,
    socket: PathBuf,
    _dir: Dir,
}

/// Runs an app with `run`, in a folder named for `name`.
async fn start<F>(name: &str, run: impl FnOnce(Client) -> F + Send + 'static) -> Running
where
    F: Future<Output = Result<app_host::runtime::Exit, String>>,
{
    let dir = Dir(std::env::temp_dir().join(format!("ah-e2e-{name}-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&dir.0);
    std::fs::create_dir_all(&dir.0).unwrap();
    let socket = dir.0.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));

    let db_path = dir.0.join("test.db");
    let service = Client::connect(&socket).await.unwrap();
    service.claim(protocol::db::SERVICE).await.unwrap();
    let store = db::Store::open(&db_path).unwrap();
    tokio::spawn(dbd::serve(service, store, dbd::Config::beside(&db_path)));

    // The compositor: its real bus bridge, pumped into a headless desktop.
    let bridge = tokio::task::spawn_blocking({
        let socket = socket.clone();
        move || bus::connect_with(Some(socket), || {})
    })
    .await
    .unwrap()
    .expect("the compositor reached the bus");
    let shared: Shared = Arc::new(Mutex::new((Desktop::new(1280.0, 800.0), bridge)));
    let pump = shared.clone();
    tokio::spawn(async move {
        loop {
            {
                let mut s = pump.lock().unwrap();
                let (desktop, bridge) = &mut *s;
                let calls: Vec<_> = bridge.calls().collect();
                for call in calls {
                    let outs = desktop.call(call);
                    bridge.send(outs);
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });

    // The app, in app-host's runtime on its own thread.
    let app_socket = socket.clone();
    let app = std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let local = tokio::task::LocalSet::new();
        local.block_on(&rt, async move {
            let client = Client::connect(&app_socket).await.unwrap();
            run(client).await
        })
    });
    Running { shared, app, socket, _dir: dir }
}

/// Runs an app with `run`: its window, called `title`, counts Notes and adds them.
async fn round_trip<F>(title: &str, run: impl FnOnce(Client) -> F + Send + 'static)
where
    F: Future<Output = Result<app_host::runtime::Exit, String>>,
{
    let Running { shared, app, socket, _dir } = start(title, run).await;
    until("the app's window", || shows(&shared, "Notes: 0")).await;
    assert_eq!(shared.lock().unwrap().0.apps.len(), 1);
    assert!(shows(&shared, title), "the compositor drew the title");

    click(&shared, "Add");
    until("the first note", || shows(&shared, "Notes: 1")).await;
    click(&shared, "Add");
    until("the second note", || shows(&shared, "Notes: 2")).await;

    // The close button: the app closes its window and, with nothing left to do, ends.
    click(&shared, "x");
    until("the window to go", || shared.lock().unwrap().0.apps.is_empty()).await;
    assert_eq!(app.join().unwrap().unwrap(), app_host::runtime::Exit::Idle);
    let check = Client::connect(&socket).await.unwrap();
    let notes = check.request("db", "query", serde_json::json!({"type": "Note"})).await.unwrap();
    assert_eq!(notes["docs"].as_array().unwrap().len(), 2);
}
