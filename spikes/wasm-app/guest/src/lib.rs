//! The spike's app: opens a window with a label and a button by sending raw
//! `open_window` and `commit` JSON over the bus. Started as `bench`, it runs the
//! compute benchmarks instead.

use std::cell::Cell;

use serde_json::{Value, json};

#[path = "../../src/compute.rs"]
mod compute;

wit_bindgen::generate!({ world: "app", path: "../wit" });
use idealos::app::host;

const WINDOW: u64 = 1;
const FIRST_COMMIT: u64 = 2;

thread_local! {
    static WINDOW_ID: Cell<u64> = const { Cell::new(0) };
    static CLICKS: Cell<u64> = const { Cell::new(0) };
}

struct App;
export!(App);

impl Guest for App {
    fn start(app: Option<String>) {
        if app.as_deref() == Some("bench") {
            return bench();
        }
        host::stream(
            WINDOW,
            "compositor",
            "open_window",
            &json!({"title": "Spike", "width": 260, "height": 130}).to_string(),
        );
    }

    fn dispatch(id: u64, kind: String, data: String) {
        match (id, kind.as_str()) {
            (WINDOW, "part") => event(&serde_json::from_str(&data).unwrap_or_default()),
            (FIRST_COMMIT, "ok") => host::log("info", &format!("READY {}", host::now())),
            (_, "err") => host::log("error", &data),
            _ => {}
        }
    }
}

fn event(ev: &Value) {
    match ev["kind"].as_str() {
        Some("opened") => {
            WINDOW_ID.set(ev["window"].as_u64().unwrap_or(0));
            commit(
                FIRST_COMMIT,
                json!([
                    {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 18, "gap": 14}},
                    {"op": "create", "id": 3, "type": "label", "props": {"text": "Count: 0", "size": 22, "weight": "bold"}},
                    {"op": "create", "id": 4, "type": "button", "props": {"label": "Add one"}},
                    {"op": "insert", "parent": 1, "child": 2, "index": 0},
                    {"op": "insert", "parent": 2, "child": 3, "index": 0},
                    {"op": "insert", "parent": 2, "child": 4, "index": 1},
                    {"op": "listen", "id": 4, "events": ["click"]},
                ]),
            );
        }
        Some("event") if ev["node"] == 4 => {
            CLICKS.set(CLICKS.get() + 1);
            let text = format!("Count: {}", CLICKS.get());
            commit(FIRST_COMMIT + CLICKS.get(), json!([{"op": "set", "id": 3, "props": {"text": text}}]));
        }
        Some("close") => host::cancel(WINDOW),
        _ => {}
    }
}

fn commit(id: u64, ops: Value) {
    host::request(id, "compositor", "commit", &json!({"window": WINDOW_ID.get(), "ops": ops}).to_string());
}

fn bench() {
    for _ in 0..3 {
        let t = host::now();
        let r = compute::blur(512, 512, 4);
        host::log("info", &format!("BENCH blur {:.1} ms ({r})", host::now() - t));
        let t = host::now();
        let r = compute::mandelbrot(350, 200, 200);
        host::log("info", &format!("BENCH mandelbrot {:.1} ms ({r})", host::now() - t));
    }
}
