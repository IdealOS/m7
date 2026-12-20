//! Instruction counts for scrolling an HTML page a screenful in the
//! compositor, as Mail's reading pane does: 60 frames of a scroll view's
//! offset moving on and a new draw list, with the real fonts and no GPU.
//! A scroll redraws the window's layer, so each frame draws the page's laid
//! items again, keeping those in view (`compositor::html::draw`).
//!
//! The other HTML renderer counts (normalize, layout, resize) are
//! simplehtml's, in its own repository.
use compositor::layout::Layout;
use compositor::scene::{ROOT, Scene};
use gungraun::prelude::*;
use gungraun::{Callgrind, EventKind};
use protocol::{NodeKind, SceneOp};
use serde_json::{Value, json};
use std::hint::black_box;
use std::path::Path;

const WIDTH: f32 = 600.0;
const SCREEN: f32 = 800.0;
const FRAMES: usize = 60;
const VIEW: u64 = 2;

fn props(v: Value) -> protocol::Props {
    v.as_object().expect("an object").clone()
}

/// A screen showing the page at `path` (relative to `fixtures/html`) in a scroll
/// view `WIDTH` wide, laid out and drawn once.
fn shown(path: &str) -> (Scene, Layout) {
    // The tree build.rs normalized: normalizing here would make the counts
    // vary from run to run (see build.rs).
    let tree = Path::new(env!("OUT_DIR")).join("trees").join(format!("{path}.json"));
    let json = std::fs::read_to_string(&tree).unwrap_or_else(|e| panic!("{}: {e}", tree.display()));
    let doc: Value = serde_json::from_str(&json).expect("a tree as JSON");
    let mut scene = Scene::new();
    scene.apply_all([
        SceneOp::Create {
            id: 1,
            kind: NodeKind::Vstack,
            props: props(json!({"x": 0, "y": 0, "w": WIDTH, "h": SCREEN})),
        },
        SceneOp::Insert { parent: ROOT, child: 1, index: usize::MAX },
        SceneOp::Create { id: VIEW, kind: NodeKind::Scroll, props: props(json!({"grow": 1})) },
        SceneOp::Insert { parent: 1, child: VIEW, index: usize::MAX },
        SceneOp::Create { id: 3, kind: NodeKind::Html, props: props(json!({"doc": doc})) },
        SceneOp::Insert { parent: VIEW, child: 3, index: usize::MAX },
    ]);
    let mut layout = Layout::new(compositor::fonts::ui_only());
    // Scrolling a page already shown is what's counted. Measuring a new
    // page's words on threads is first-layout work: here, in a process with
    // no other threads that drops its layout, it would count glibc's
    // allocator turning thread-safe and the threads' font systems being
    // freed, which the compositor never pays (see `Layout::measure_ahead`).
    layout.measure_ahead = false;
    layout.run(&mut scene);
    drop(scene.draw_list());
    (scene, layout)
}

// Scrolled down a screenful, a frame at a time.
#[library_benchmark]
#[bench::perf_stories_400(shown("perf/stories-400.html"))]
#[bench::perf_digest(shown("perf/digest.html"))]
#[bench::mail_newsletter(shown("corpus/mail/newsletter.html"))]
// A long help page, as the help window shows it (#706).
#[bench::help_terminal_osctl(shown("corpus/help/terminal-osctl.html"))]
// The stress pages (fixtures/html/stress): the newer drawing in bulk.
#[bench::stress_corners(shown("stress/corners.html"))]
#[bench::stress_pictures(shown("stress/pictures.html"))]
#[bench::stress_shadows(shown("stress/shadows.html"))]
#[bench::stress_gradients(shown("stress/gradients.html"))]
#[bench::stress_borders(shown("stress/borders.html"))]
#[bench::stress_mixed(shown("stress/mixed.html"))]
fn scroll((mut scene, mut layout): (Scene, Layout)) -> usize {
    let mut items = 0;
    for frame in 1..=FRAMES {
        let y = SCREEN * frame as f32 / FRAMES as f32;
        scene.apply(SceneOp::Set { id: VIEW, props: props(json!({ "_scroll": y })) });
        layout.run(&mut scene);
        items += scene.draw_list().layers.iter().map(|l| l.items()).sum::<usize>();
    }
    black_box(items)
}

library_benchmark_group!(name = scrolling, benchmarks = [scroll]);

// Instructions only: the cache simulation would double Valgrind's time, and
// CI gates on instructions alone.
main!(
    config = LibraryBenchmarkConfig::default()
        .tool(Callgrind::with_args(["--cache-sim=no"]).format([EventKind::Ir]));
    library_benchmark_groups = scrolling
);
