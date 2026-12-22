//! Mandelbrot: a map of the Mandelbrot set to wander about in. Drag to move, scroll
//! to zoom.
//!
//! It's written in Rust and runs as WebAssembly, against `sdk/wit/app.wit`: the
//! window's controls are nodes the compositor draws, like any app's, and the map is a
//! `surface` whose pixels it works out, a few rows to a job, on every core. A change
//! shows roughly at once, and is filled in once it's stayed put for a moment.

mod fractal;
mod picture;

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use fractal::{View, WHOLE};
use idealos::app::host::{self, Level};
use picture::{Picture, Roughness, Rows};

wit_bindgen::generate!({ world: "app-with-workers", path: "../../sdk/wit" });

// What the app calls its window, its surface, its timer and its requests.
const WINDOW: u64 = 1;
const MAP: u64 = 2;
const STILL: u64 = 3;
const COMMIT: u64 = 4;
/// The first job. Each has an id of its own.
const JOBS: u64 = 100;

// Nodes. The window's content is 1.
const COLUMN: u64 = 2;
const BAR: u64 = 3;
const ZOOM_IN: u64 = 4;
const ZOOM_OUT: u64 = 5;
const GO_TO: u64 = 6;
const STATUS: u64 = 7;
const SURFACE: u64 = 8;

/// How long the view stays put before it's drawn in full: longer than between two
/// moves of the pointer, so that a drag has every core for itself.
const REST: f64 = 40.0;
/// Rows to a job of a full picture: few, so that a move doesn't wait long for a core.
const ROWS: u32 = 4;
/// How often to show a picture that's still being drawn.
const PROGRESS: Duration = Duration::from_millis(150);
/// One press of a zoom button, or its key.
const ZOOM: f64 = 0.5;
/// How much closer one pixel of scrolling looks.
const SCROLL: f64 = 1.002;
/// Pixels an arrow key moves.
const ARROW: f64 = 60.0;

const PLACES: [(&str, View); 5] = [
    ("The whole set", WHOLE),
    ("Seahorse valley", View { x: -0.7453, y: 0.1127, tall: 0.0065 }),
    ("Elephant valley", View { x: 0.2865, y: 0.0115, tall: 0.012 }),
    ("Spiral valley", View { x: -0.0885, y: 0.6545, tall: 0.012 }),
    ("A copy of itself", View { x: -1.7600, y: 0.0, tall: 0.07 }),
];

struct Map {
    /// The window, once it's open.
    window: Option<u64>,
    /// The map's size, in the screen's pixels, once it's shown.
    size: Option<(u32, u32)>,
    view: View,
    /// Being drawn, or drawn last.
    picture: Picture,
    /// The rows of it that are being worked out, by job.
    jobs: HashMap<u64, Rows>,
    /// The next job's id.
    next: u64,
    roughness: Roughness,
    began: Instant,
    /// When the last frame was shown, and whether the compositor has yet to take it.
    shown: Instant,
    busy: bool,
    /// Where the pointer was last, while it drags the map.
    dragging: Option<(f64, f64)>,
    /// What the toolbar says.
    status: String,
}

thread_local! {
    static APP: RefCell<Option<Map>> = const { RefCell::new(None) };
}

struct App;
export!(App);

impl Guest for App {
    fn start(app: Option<String>) {
        host::surface(MAP, "map");
        let window = json!({"title": "Mandelbrot", "width": 760, "height": 560, "app": app});
        host::stream(WINDOW, "compositor", "open_window", &window.to_string());
        APP.set(Some(Map {
            window: None,
            size: None,
            view: WHOLE,
            picture: Picture::default(),
            jobs: HashMap::new(),
            next: JOBS,
            roughness: Roughness::new(),
            began: Instant::now(),
            shown: Instant::now(),
            busy: false,
            dragging: None,
            status: String::new(),
        }));
    }

    fn dispatch(id: u64, kind: String, data: String) {
        let data: Value = serde_json::from_str(&data).unwrap_or_default();
        APP.with_borrow_mut(|app| {
            let map = app.as_mut().expect("started");
            match (id, kind.as_str()) {
                (WINDOW, "part") => map.window_event(&data),
                (MAP, "part") => map.map_event(&data),
                (STILL, "timer") => map.fill_in(),
                (JOBS.., "ok") => map.worked_out(id, Some(host::output(id))),
                (JOBS.., "err") => {
                    host::log(Level::Error, data["message"].as_str().unwrap_or("no reason given"));
                    map.worked_out(id, None);
                }
                (_, "err") => {
                    host::log(Level::Error, data["message"].as_str().unwrap_or("no reason given"));
                    // Without its window, or the map in it, there's no app.
                    if id != COMMIT {
                        host::exit(1);
                    }
                }
                _ => {}
            }
        });
    }

    /// Work out some rows, in one of the app's workers.
    fn work(input: Vec<u8>) -> Vec<u8> {
        Rows::read(&input).draw()
    }
}

impl Map {
    fn window_event(&mut self, e: &Value) {
        match (e["kind"].as_str(), e["node"].as_u64()) {
            (Some("opened"), _) => {
                self.window = e["window"].as_u64();
                self.build();
            }
            (Some("close"), _) => {
                host::clear_timer(STILL);
                self.forget();
                host::cancel(MAP);
                host::cancel(WINDOW);
            }
            (Some("event"), Some(ZOOM_IN)) => self.zoom(ZOOM),
            (Some("event"), Some(ZOOM_OUT)) => self.zoom(1.0 / ZOOM),
            (Some("event"), Some(GO_TO)) => {
                if let Some((_, view)) = PLACES.iter().find(|(name, _)| e["value"] == *name) {
                    self.look(*view);
                }
            }
            _ => {}
        }
    }

    fn build(&self) {
        let places: Vec<&str> = PLACES.iter().map(|(name, _)| *name).collect();
        let create = |id: u64, kind: &str, props: Value| json!({"op": "create", "id": id, "type": kind, "props": props});
        let insert = |parent: u64, child: u64, index: u64| json!({"op": "insert", "parent": parent, "child": child, "index": index});
        self.commit(json!([
            create(COLUMN, "vstack", json!({"grow": 1, "gap": 0, "align": "stretch"})),
            create(BAR, "toolbar", json!({"gap": 8, "padding": [6, 10], "align": "center"})),
            create(ZOOM_IN, "button", json!({"icon": "zoom-in", "label": "Zoom In"})),
            create(ZOOM_OUT, "button", json!({"icon": "zoom-out", "label": "Zoom Out"})),
            create(GO_TO, "menu", json!({"label": "Go To", "options": places})),
            create(STATUS, "label", json!({"text": "", "grow": 1, "align": "right", "truncate": true, "color": "$muted"})),
            create(SURFACE, "surface", json!({"id": "map", "grow": 1})),
            insert(1, COLUMN, 0),
            insert(COLUMN, BAR, 0),
            insert(BAR, ZOOM_IN, 0),
            insert(BAR, ZOOM_OUT, 1),
            insert(BAR, GO_TO, 2),
            insert(BAR, STATUS, 3),
            insert(COLUMN, SURFACE, 1),
            {"op": "listen", "id": ZOOM_IN, "events": ["click"]},
            {"op": "listen", "id": ZOOM_OUT, "events": ["click"]},
            {"op": "listen", "id": GO_TO, "events": ["choose"]},
        ]));
    }

    fn commit(&self, ops: Value) {
        let Some(window) = self.window else { return };
        host::request(
            COMMIT,
            "compositor",
            "commit",
            &json!({"window": window, "ops": ops}).to_string(),
            None,
        );
    }

    fn map_event(&mut self, e: &Value) {
        match e["kind"].as_str() {
            Some("size") => {
                let side = |k: &str| e[k].as_u64().map(|v| v as u32);
                self.size = side("width").zip(side("height"));
                self.look(self.view);
            }
            Some("drawn") => self.busy = false,
            Some("input") => self.input(&e["event"]),
            _ => {}
        }
    }

    fn input(&mut self, e: &Value) {
        let Some((w, h)) = self.size else { return };
        let n = |k: &str| e[k].as_f64().unwrap_or(0.0);
        let (x, y) = (n("x"), n("y"));
        match e["kind"].as_str() {
            Some("button") if e["button"] == "left" => {
                self.dragging = (e["pressed"] == true).then_some((x, y))
            }
            Some("move") => {
                if let Some((from_x, from_y)) = self.dragging.replace((x, y)) {
                    self.look(self.view.moved(x - from_x, y - from_y, h));
                } else {
                    self.dragging = None;
                }
            }
            Some("wheel") => self.look(self.view.zoomed(SCROLL.powf(n("dy")), x, y, w, h)),
            Some("key") if e["pressed"] == true => match e["key"].as_str() {
                Some("+" | "=") => self.zoom(ZOOM),
                Some("-") => self.zoom(1.0 / ZOOM),
                Some("0" | "Home") => self.look(WHOLE),
                Some("ArrowLeft") => self.look(self.view.moved(ARROW, 0.0, h)),
                Some("ArrowRight") => self.look(self.view.moved(-ARROW, 0.0, h)),
                Some("ArrowUp") => self.look(self.view.moved(0.0, ARROW, h)),
                Some("ArrowDown") => self.look(self.view.moved(0.0, -ARROW, h)),
                _ => {}
            },
            _ => {}
        }
    }

    /// Zoom about the middle.
    fn zoom(&mut self, by: f64) {
        self.look(View { tall: self.view.zoomed(by, 0.0, 0.0, 1, 1).tall, ..self.view });
    }

    /// Look at `view`: roughly now, or after the rough picture that's being worked
    /// out, and then in full.
    fn look(&mut self, view: View) {
        self.view = view;
        let Some((w, h)) = self.size else { return };
        self.say(status(view, None));
        host::clear_timer(STILL);
        // Finishing it keeps a long drag moving.
        if self.jobs.is_empty() || !self.picture.is_rough() {
            self.draw(Picture::rough(view, w, h, self.roughness.cell()));
        }
    }

    /// Nothing's moved for a while: draw what's roughly there in full.
    fn fill_in(&mut self) {
        if self.jobs.is_empty() && self.picture.is_rough() {
            self.draw(self.picture.in_full());
        }
    }

    /// Have `picture` worked out, in place of any other.
    fn draw(&mut self, picture: Picture) {
        self.forget();
        // A rough one is wanted all at once: a few jobs for each core even out.
        let rows = match picture.is_rough() {
            true => picture.height.div_ceil(4 * host::cores()),
            false => ROWS,
        };
        for rows in picture.in_rows(rows) {
            host::job(self.next, &rows.write());
            self.jobs.insert(self.next, rows);
            self.next += 1;
        }
        self.picture = picture;
        self.began = Instant::now();
    }

    /// Stop working out the picture.
    fn forget(&mut self) {
        for (job, _) in self.jobs.drain() {
            host::cancel(job);
        }
    }

    /// Job `id` is done: its rows' pixels, unless it failed.
    fn worked_out(&mut self, id: u64, pixels: Option<Vec<u8>>) {
        // One that finished just before it was cancelled may still be heard of.
        let Some(rows) = self.jobs.remove(&id) else { return };
        if let Some(pixels) = pixels {
            self.picture.put(&rows, &pixels);
        }
        let took = self.began.elapsed();
        if !self.jobs.is_empty() {
            if !self.picture.is_rough() && !self.busy && self.shown.elapsed() >= PROGRESS {
                self.show();
            }
            return;
        }
        // Whether or not the last frame's been taken: this one replaces it.
        self.show();
        if !self.picture.is_rough() {
            self.say(status(self.view, Some(took)));
            return;
        }
        self.roughness.after(took);
        if self.size.is_some_and(|(w, h)| self.picture.is_of(self.view, w, h)) {
            host::set_timer(STILL, REST);
        } else {
            self.look(self.view);
        }
    }

    /// Say `text` in the toolbar, if it doesn't already.
    fn say(&mut self, text: String) {
        if self.status != text {
            self.commit(json!([{"op": "set", "id": STATUS, "props": {"text": text}}]));
            self.status = text;
        }
    }

    fn show(&mut self) {
        self.busy = true;
        self.shown = Instant::now();
        let Picture { width, height, ref rgba, .. } = self.picture;
        host::draw(MAP, width, height, rgba);
    }
}

/// How close `view` is, and how long it took to draw once it has been.
fn status(view: View, took: Option<Duration>) -> String {
    let close = format!("×{}", large(view.magnification()));
    match took {
        Some(took) => format!("{close} · {}", time(took)),
        None => close,
    }
}

/// A magnification in a few digits.
fn large(n: f64) -> String {
    let (n, unit) = match n {
        n if n >= 1e12 => (n / 1e12, " trillion"),
        n if n >= 1e9 => (n / 1e9, " billion"),
        n if n >= 1e6 => (n / 1e6, " million"),
        n if n >= 1e4 => (n / 1e3, "k"),
        n => (n, ""),
    };
    format!("{}{unit}", if n < 10.0 { (n * 10.0).round() / 10.0 } else { n.round() })
}

fn time(t: Duration) -> String {
    match t.as_millis() {
        ms if ms < 1000 => format!("{ms} ms"),
        _ => format!("{:.1} s", t.as_secs_f64()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_is_only_given_once_its_drawn() {
        assert_eq!(status(WHOLE, None), "×1");
        assert_eq!(status(WHOLE, Some(Duration::from_millis(130))), "×1 · 130 ms");
    }

    #[test]
    fn numbers_read_well() {
        assert_eq!(
            [1.0, 1.52, 64.0, 9999.0, 65536.0, 2.1e6, 2.6e12].map(large),
            ["1", "1.5", "64", "9999", "66k", "2.1 million", "2.6 trillion"]
        );
        assert_eq!([Duration::from_micros(41900), Duration::from_millis(1500)].map(time), ["41 ms", "1.5 s"]);
    }
}
