//! What dragging costs per frame: moving an app window full of text by its title bar,
//! and resizing it by its corner, so the text reflows, in front of demo windows. Run
//! with `make drag-bench`; `make drag-bench ARGS="--size 3440x1440 --windows 20"`
//! matches the Pi 4's test monitor and `kms-probe --windows 20`.
//!
//! Each frame is one step of the pointer, then what the KMS backend does with it:
//! the desktop handling the motion and laying out, the draw list, region damage
//! (over three scanout buffers, as direct scanout has; `--buffers 1` for the copy
//! path), and the GPU drawing only the damage, waited on. There's no readback, so the
//! times compare with the KMS backend's frame times. The pointer moves about 10
//! pixels a frame, a brisk drag at 60 fps.
//!
//! `--buffered` draws each window into a buffer of its own, as the
//! `display.buffered_windows` setting does (see `compositor::buffered`), so a moved
//! window is shown from its buffer, not drawn again. With it, `--opaque` copies
//! windows' opaque parts without blending and `--direct-resize` draws the window
//! being resized straight onto the screen, as their settings do, and
//! `--load-partial` redraws a change in a window's buffer in place, over the whole
//! buffer, as before changes went through a scratch texture.
//!
//! To compare: `--no-occlusion` draws every quad whole, the backdrop too, rather than
//! only what opaque quads in front leave showing (see `compositor::occlusion`), and
//! `--no-plain` draws single-colour quads with the gradient pipeline, and
//! `--no-shadows` draws windows without their soft shadows (the
//! `display.window_shadows` setting off), and `--no-solid` draws the insides of
//! plain quads through the whole quad shader rather than its fill-only path.
//! `--no-backdrop-cache` draws a still gradient background from its mesh every
//! frame rather than once into a texture. The `shade`
//! column is how many times the quad and backdrop shaders ran per pixel redrawn
//! (buffered, the pixels drawn into window buffers, per pixel of the screen redrawn).
//!
//! To see where the GPU's time goes: `--aliases` draws partial frames as the KMS
//! backend does with direct scanout, each damaged rectangle through a render target
//! of its own (an alias, see `compositor::alias`), so a pass loads and stores only
//! the damage's tiles, not the whole screen's; without it, a partial frame is drawn
//! with scissors on the whole screen, which on the Pi costs a whole-screen load and
//! store (~11.6 ms at 3440x1440) whatever the damage. `--strip KIND,...` leaves
//! kinds of item out of what's drawn: `text`, `images`, `paths`, `shadows`,
//! `quads` (all other quads), `backdrop` (the desktop's background quad and its
//! snow), or `all`. Damage is still worked out on the whole list, so every run
//! redraws the same rectangles, and the GPU columns of runs with more and more
//! stripped add up to what each kind costs.
//!
//! A stock desktop draws no gradient quads, so `--candy-cane` turns on candy-cane
//! title bars (the `appearance.candy_cane_title_bars` setting), which take the
//! gradient pipeline, and `--candy-border` gives them a solid border as well,
//! which sends them through the border pipeline instead.
//!
//! `--desktop real` is a desktop like the Pi's, not a stack of demo windows: three
//! app windows, large and barely overlapping, laid out as on its 3440x1440 monitor
//! (scaled to `--size`), the dragged one a style editor with a long CSS sheet,
//! highlighted, beside a preview, the others a contact list and a settings page.
//! `--windows` adds demo windows behind them.
//!
//! `--desktop mail` is a Mail window (1180x760, `--window WxH` for another size)
//! with an HTML email open: mailboxes, a list of threads and the message in the
//! splits Mail uses, so a resize lays the email out again at each width. The
//! email is one from the HTML email perf corpus (fixtures/html/perf):
//! `--email NAME`, stories-40 (40 stories in a 600px table, shown smaller to
//! fit a narrower pane, as Mail does) unless given; or `--html FILE`.
//!
//! `--animate` times whole-window animations instead of drags (see
//! `compositor::winanim`): the front window minimized into the top bar, restored from
//! its entry, closed (its ghost fading out) and opened again, `--cycles` times, every
//! frame of each animation drawn and timed as a drag's are. Drawn onto the screen, an
//! animating window is drawn into a temporary texture first; the peak size of those is
//! reported.
//!
//! `--genie` minimizes and restores with the genie effect (the
//! `appearance.minimize_effect` setting) instead of scaling, for `--animate`,
//! whose rows are then `genie-minimize` and `genie-restore`.
//! `--minimize-shot FILE.png` saves frames a quarter, half and three quarters of
//! the way through minimizing the front window (FILE-25.png...), to see it.
//!
//! `--desktop grain|linear|shadows|shadow1|conic|gtext|ptext` is one big window
//! (80% of the screen) of style effects, set by the system sheet
//! ([`EFFECTS_CSS`]): a gradient background with grain behind text, or the
//! same without grain; 40 cards each with two outer and two inset shadows, or
//! one outer shadow; 32 tiles of a 16-stop conic gradient; or 30 labels of
//! gradient text (`background-clip: text`), or the same in a solid colour.
//! A commit without one of these effects drops its rule, and draws the rest.
//!
//! `--edit` types one character a frame into the front window's text (the style
//! editor's sheet with `--desktop real`) instead, as someone typing does. With
//! `--buffered` it times the layer updates (the window's buffer redrawn where the
//! text changed) and the composite apart: each layer update is waited for as it's
//! submitted, which a real frame doesn't do. `--caret` moves the caret a character
//! a frame instead (the right arrow): a change a few pixels big in a big window.
//!
//! `--busy` puts a label at the top of the dragged window whose text the app sets
//! again every frame of the drag, as Activity Monitor's numbers change, with a commit
//! timed in the frame's `desktop` part: the window's kept items and buffer are then
//! stale each frame. `--busy-behind` does the same in a window of its own behind the
//! dragged one, at the left of the screen, where no drag covers it. With either, or
//! both, the rows are `busy-move` and `busy-resize`.
//!
//! `--background KIND` (or a JSON value of the `desktop.background` setting) puts
//! that background on the desktop: `snow`, `drift`, `color`... For an animated one,
//! an `anim` scenario first times its updates with no input, one frame per update
//! at its own rate, as the desktop shows it at rest. Animated backgrounds pause
//! during drags; `--keep-animating` keeps them going, to see what that costs.
//! `--radial` makes the desktop's gradient ellipses round the middle of the
//! screen through the same colours, to compare a full-screen radial gradient
//! (the backdrop's rings) with a linear one (its bands).
//!
//! `--tint KELVIN` draws the frames through Night Shift's colour matrix (see
//! `compositor::night`), which puts them together from layers' buffers whether or
//! not `--buffered` is given.
//!
//! `--each` prints every frame's parts as well, with the CPU's text work split
//! into shaping and preparing glyphs (rasterizing those new to the atlas), to
//! find the frames that cost more than the rest, such as a drag's first.
//!
//! This times the work, not the display: refresh pacing, input latency and where the
//! cursor is are in the KMS backend's `drag (…)` log lines.

use std::f32::consts::TAU;
use std::time::{Duration, Instant};

use compositor::alias::{self, PxRect};
use compositor::damage::DamageTracker;
use compositor::desktop::{Call, Desktop, Out};
use compositor::headless::Offscreen;
use compositor::input::{Input, Key, Mods};
use compositor::render::{Alias, FrameStats, scissor};
use compositor::scene::{DrawList, Rect, Rgba};
use compositor::stats::percentile;

#[path = "common/emails.rs"]
mod emails;
use protocol::{NodeId, NodeKind, Sender};
use serde_json::{Value, json};

struct Args {
    w: f32,
    h: f32,
    windows: usize,
    frames: usize,
    buffers: usize,
    buffered: bool,
    opaque: bool,
    direct_resize: bool,
    real: bool,
    /// `--desktop grain|shadows|...`: the effects window ([`effects_window`]).
    effects: Option<String>,
    /// The front window built as Mail builds it, an HTML email open (`--desktop
    /// mail`), from `--html FILE` or the perf corpus.
    mail: bool,
    html: Option<String>,
    /// The email from the perf corpus shown (`--email NAME`), stories-40 unless given.
    email: String,
    /// The mail window's size (`--window WxH`), 1180x760 unless given.
    window: (u32, u32),
    /// A directory of JPEGs shown as thumbnails in a window behind (`--photos
    /// DIR`), as Photos shows a library.
    photos: Option<String>,
    /// Draw every quad whole, not just what opaque quads leave showing.
    no_occlusion: bool,
    /// Draw single-colour quads with the gradient pipeline.
    no_plain: bool,
    /// Draw windows without their shadows.
    no_shadows: bool,
    /// Draw plain quads' insides through the whole quad shader too.
    no_solid: bool,
    /// Draw a still gradient backdrop's mesh every frame, not from its cache.
    no_backdrop_cache: bool,
    /// Save the desktop as it starts, to see what's dragged on.
    shot: Option<String>,
    /// Time window animations rather than drags, this many rounds.
    animate: Option<usize>,
    /// Minimize with the genie effect.
    genie: bool,
    /// Save frames of the front window minimizing, as this path with -25, -50...
    minimize_shot: Option<String>,
    /// The `desktop.background` setting's value.
    background: Option<Value>,
    /// Keep an animated background going during drags.
    keep_animating: bool,
    /// Animated backgrounds' pixel budget: the GPU's own (see
    /// background::budget_for) unless --no-budget.
    no_budget: bool,
    /// Make the desktop's gradient radial.
    radial: bool,
    /// Still grain over the background, 0 to 1 (the `desktop.grain` setting).
    grain: f32,
    /// Candy-cane title bars, so gradients are on screen (a stock desktop draws
    /// none): `--candy-cane`. With `--candy-border` they have a solid border too,
    /// which sends them through the border pipeline instead of the gradient one.
    candy_cane: bool,
    candy_border: bool,
    budget: Option<f64>,
    /// Time landing snow on windows' tops instead (see `time_landing`).
    landing: bool,
    /// Start every window with a full cap of snow.
    caps: bool,
    burst: bool,
    fill: bool,
    snowfall: Option<f32>,
    /// Type into the front window's text instead of dragging it.
    edit: bool,
    caret: bool,
    /// A label in the dragged window changes every frame of a drag (`--busy`).
    busy: bool,
    /// One in a window behind it does (`--busy-behind`).
    busy_behind: bool,
    /// Buffered: redraw a change in a window's buffer in place, over the whole
    /// buffer, as before the scratch texture (`Buffering::load_partial`).
    load_partial: bool,
    /// Night Shift's temperature (`--tint`).
    tint: Option<f32>,
    /// Draw partial frames through aliases, as the KMS backend does (`--aliases`).
    aliases: bool,
    /// Kinds of item left out of what's drawn (`--strip`).
    strip: Strip,
}

fn usage(why: &str) -> ! {
    eprintln!("drag-bench: {why}");
    eprintln!(
        "usage: drag-bench [--size WxH] [--desktop demo|real|mail [--email NAME | --html FILE] [--window WxH]] [--photos DIR] [--windows N] [--frames N] [--buffers N] [--buffered [--opaque] [--direct-resize] [--load-partial]] [--no-occlusion] [--no-plain] [--no-shadows] [--no-solid] [--no-backdrop-cache] [--shot FILE.png] [--minimize-shot FILE.png] [--animate [--cycles N]] [--genie] [--edit [--caret]] [--busy] [--busy-behind] [--background KIND|JSON [--keep-animating] [--no-budget]] [--radial] [--grain 0..1] [--candy-cane] [--candy-border] [--aliases] [--tint KELVIN] [--strip text,images,paths,shadows,quads,backdrop|all] [--caps] [--burst] [--snowfall MINUTES] | --landing [--size WxH] [--windows N] | --fill [--size WxH]"
    );
    std::process::exit(2)
}

fn args() -> Args {
    let mut a = Args {
        w: 1920.0,
        h: 1080.0,
        windows: 12,
        frames: 240,
        buffers: 3,
        buffered: false,
        opaque: false,
        direct_resize: false,
        real: false,
        effects: None,
        mail: false,
        html: None,
        email: "stories-40".into(),
        window: (1180, 760),
        photos: None,
        no_occlusion: false,
        no_plain: false,
        no_shadows: false,
        no_solid: false,
        no_backdrop_cache: false,
        shot: None,
        animate: None,
        genie: false,
        minimize_shot: None,
        background: None,
        keep_animating: false,
        no_budget: false,
        radial: false,
        grain: 0.0,
        candy_cane: false,
        candy_border: false,
        budget: None,
        landing: false,
        caps: false,
        burst: false,
        fill: false,
        snowfall: None,
        edit: false,
        caret: false,
        busy: false,
        busy_behind: false,
        load_partial: false,
        tint: None,
        aliases: false,
        strip: Strip::default(),
    };
    let mut windows = None;
    let mut cycles = 8;
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut value = || it.next().unwrap_or_else(|| usage(&format!("{flag} needs a value")));
        match flag.as_str() {
            "--size" => {
                let v = value();
                let (w, h) = v.split_once('x').unwrap_or_else(|| usage("--size is WxH"));
                a.w = w.parse().unwrap_or_else(|_| usage("bad --size"));
                a.h = h.parse().unwrap_or_else(|_| usage("bad --size"));
            }
            "--windows" => windows = Some(value().parse().unwrap_or_else(|_| usage("bad --windows"))),
            "--frames" => a.frames = value().parse().unwrap_or_else(|_| usage("bad --frames")),
            "--buffers" => a.buffers = value().parse().unwrap_or_else(|_| usage("bad --buffers")),
            "--buffered" => a.buffered = true,
            "--opaque" => a.opaque = true,
            "--direct-resize" => a.direct_resize = true,
            "--no-occlusion" => a.no_occlusion = true,
            "--no-plain" => a.no_plain = true,
            "--no-shadows" => a.no_shadows = true,
            "--no-solid" => a.no_solid = true,
            "--no-backdrop-cache" => a.no_backdrop_cache = true,
            "--shot" => a.shot = Some(value()),
            "--animate" => a.animate = Some(0),
            "--genie" => a.genie = true,
            "--minimize-shot" => a.minimize_shot = Some(value()),
            "--edit" => a.edit = true,
            "--caret" => a.caret = true,
            "--busy" => a.busy = true,
            "--busy-behind" => a.busy_behind = true,
            "--load-partial" => a.load_partial = true,
            "--aliases" => a.aliases = true,
            "--tint" => a.tint = Some(value().parse().unwrap_or_else(|_| usage("bad --tint"))),
            "--strip" => a.strip = Strip::parse(&value()),
            "--cycles" => cycles = value().parse().unwrap_or_else(|_| usage("bad --cycles")),
            "--background" => {
                let v = value();
                a.background = Some(if v.starts_with('{') {
                    serde_json::from_str(&v).unwrap_or_else(|_| usage("--background's JSON doesn't parse"))
                } else {
                    json!({ "kind": v })
                });
            }
            "--keep-animating" => a.keep_animating = true,
            "--no-budget" => a.no_budget = true,
            "--each" => EACH.store(true, std::sync::atomic::Ordering::Relaxed),
            "--radial" => a.radial = true,
            "--grain" => a.grain = value().parse().unwrap_or_else(|_| usage("bad --grain")),
            "--candy-cane" => a.candy_cane = true,
            "--candy-border" => (a.candy_cane, a.candy_border) = (true, true),
            "--landing" => a.landing = true,
            "--fill" => a.fill = true,
            "--snowfall" => {
                a.snowfall =
                    Some(value().parse().unwrap_or_else(|_| usage("--snowfall is a number of minutes")))
            }
            "--caps" => a.caps = true,
            "--burst" => (a.caps, a.burst) = (true, true),
            "--desktop" => {
                let v = value();
                (a.real, a.mail) = match v.as_str() {
                    "real" => (true, false),
                    "mail" => (false, true),
                    "demo" => (false, false),
                    "grain" | "linear" | "shadows" | "shadow1" | "conic" | "gtext" | "ptext" => {
                        a.effects = Some(v.clone());
                        (false, false)
                    }
                    _ => usage(
                        "--desktop is demo, real, mail, grain, linear, shadows, shadow1, conic, gtext or ptext",
                    ),
                }
            }
            "--html" => a.html = Some(value()),
            "--email" => a.email = value(),
            "--photos" => a.photos = Some(value()),
            "--window" => {
                let v = value();
                let (w, h) = v.split_once('x').unwrap_or_else(|| usage("--window is WxH"));
                a.window = (
                    w.parse().unwrap_or_else(|_| usage("bad --window")),
                    h.parse().unwrap_or_else(|_| usage("bad --window")),
                );
            }
            _ => usage(&format!("unknown {flag}")),
        }
    }
    if a.frames == 0 || a.buffers == 0 {
        usage("--frames and --buffers are at least 1");
    }
    if a.caret && !a.edit {
        usage("--caret moves the caret in --edit's text");
    }
    if a.edit && a.animate.is_some() {
        usage("--edit and --animate are different scenarios");
    }
    if (a.busy || a.busy_behind) && (a.edit || a.animate.is_some() || a.landing || a.fill) {
        usage("--busy and --busy-behind are for drags, not --edit, --animate, --landing or --fill");
    }
    if (a.opaque || a.direct_resize) && !a.buffered {
        usage("--opaque and --direct-resize choose how --buffered draws");
    }
    if cycles == 0 {
        usage("--cycles is at least 1");
    }
    a.animate = a.animate.map(|_| cycles);
    // The real desktop has no demo windows unless asked for.
    a.windows = windows.unwrap_or(if a.real || a.mail || a.effects.is_some() { 0 } else { 12 });
    a
}

/// What landing snow on windows' tops costs the desktop each time it looks
/// (`compositor::snowfall`, every `SHORTEST_STEP` of snow): heavy snow over
/// `--windows` windows (20 unless given) staggered down a `--size` screen, at
/// scale 1. No GPU: it's all CPU work in the desktop's tick.
/// How fast snow fills a cap, at each density and speed: one window 600 pixels
/// wide, a third of the way down the screen, with nothing over its edge, under
/// snow stepped as the desktop steps it. Prints the minutes until the cap holds a
/// quarter, half and nine tenths of what it can, and how lumpy it is at half (the
/// spread of its column heights over their mean).
fn time_fill(a: &Args) {
    use compositor::background::{Density, Particles, SNOW_RATE, Speed};
    use compositor::snowcap::Cap;
    use compositor::snowfall::{Edge, Snowfall};
    let width = 600.0;
    let edge = Edge::new(0, (a.w - width) / 2.0, a.h / 3.0, width, std::iter::empty());
    let full = Cap::full(width).area();
    let size = (a.w as u32, a.h as u32);
    println!("fill: {}x{}, a window {width} wide, full at {full:.0} px²", a.w, a.h);
    println!("{:<7} {:<7} {:>8} {:>8} {:>8} {:>8}", "density", "speed", "quarter", "half", "9/10", "lumpy");
    for density in [Density::Light, Density::Medium, Density::Heavy] {
        for speed in [Speed::Slow, Speed::Medium, Speed::Fast] {
            let (mut s, mut cap, mut out, mut shed) =
                (Snowfall::default(), Cap::new(width), Vec::new(), Vec::new());
            let mut at: [Option<f32>; 3] = [None; 3];
            let mut lumpy = None;
            let dt = SNOW_RATE.as_secs_f32();
            let mut t = 0.0;
            while t < 60.0 * 60.0 && at[2].is_none() {
                t += dt;
                out.clear();
                let snow =
                    Particles { time: 5.0 + t * speed.factor(), per_megapixel: density.per_megapixel() };
                s.step(snow, 1.0, size, std::slice::from_ref(&edge), &mut out);
                for l in &out {
                    cap.land(l.x, l.area, &mut shed);
                }
                let share = cap.area() / full;
                for (i, goal) in [0.25, 0.5, 0.9].into_iter().enumerate() {
                    if share >= goal && at[i].is_none() {
                        at[i] = Some(t / 60.0);
                        if i == 1 {
                            let h = cap.heights();
                            let mean = h.iter().sum::<f32>() / h.len() as f32;
                            let var = h.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / h.len() as f32;
                            lumpy = Some(var.sqrt() / mean);
                        }
                    }
                }
            }
            let min = |m: Option<f32>| m.map_or("> 60".to_string(), |m| format!("{m:.1}"));
            println!(
                "{:<7} {:<7} {:>8} {:>8} {:>8} {:>8}",
                format!("{density:?}").to_lowercase(),
                format!("{speed:?}").to_lowercase(),
                min(at[0]),
                min(at[1]),
                min(at[2]),
                lumpy.map_or("-".into(), |l| format!("{l:.2}"))
            );
        }
    }
    println!("(minutes)");
}

fn time_landing(a: &Args) {
    use compositor::background::{Density, Particles};
    use compositor::snowfall::{Edge, SHORTEST_STEP, Snowfall};
    let n = if a.windows == 0 || (!a.real && a.windows == 12) { 20 } else { a.windows };
    // Windows a fifth of the screen wide, stepping right and down, each over the
    // last, so their edges are partly closed as on a busy desktop.
    let (ww, step_x, step_y) = (a.w / 5.0, a.w * 0.8 / n as f32, a.h * 0.6 / n as f32);
    let rects: Vec<[f32; 3]> = (0..n).map(|i| [i as f32 * step_x, 40.0 + i as f32 * step_y, ww]).collect();
    let edges: Vec<Edge<usize>> = rects
        .iter()
        .enumerate()
        .map(|(i, &[x, y, w])| {
            let over = rects.iter().enumerate().filter(|&(j, _)| j != i).filter_map(|(_, &[ox, oy, ow])| {
                // Each window is a third of the screen tall.
                (oy <= y - 0.5 && y - 0.5 < oy + a.h / 3.0).then_some([ox, ox + ow])
            });
            Edge::new(i, x, y, w, over)
        })
        .collect();
    let size = (a.w as u32, a.h as u32);
    let per_megapixel = Density::Heavy.per_megapixel();
    let flakes = Particles { time: 0.0, per_megapixel }.count(a.w, a.h);
    let mut s = Snowfall::default();
    let (mut times, mut landed, mut out) = (Vec::new(), 0, Vec::new());
    let dt = SHORTEST_STEP;
    for k in 0..2000 {
        out.clear();
        let snow = Particles { time: 5.0 + k as f32 * dt, per_megapixel };
        let started = Instant::now();
        s.step(snow, 1.0, size, &edges, &mut out);
        // The first step works out the flakes, which happens once.
        if k > 1 {
            times.push(started.elapsed().as_secs_f64() * 1e6);
        }
        landed += out.len();
    }
    times.sort_by(f64::total_cmp);
    println!(
        "landing: {}x{}, {n} windows, {flakes} flakes, {:.1} landings a look; per look median {:.0} µs, p99 {:.0} µs",
        a.w,
        a.h,
        landed as f64 / 2000.0,
        percentile(&times, 0.5),
        percentile(&times, 0.99)
    );
}

/// About `bytes` of CSS in rules, as the Style Editor holds.
fn css(bytes: usize) -> String {
    const PROPS: &[&str] =
        &["color", "background", "border-color", "font-size", "font-weight", "accent-color"];
    const VALUES: &[&str] =
        &["var(--accent)", "#1f2937", "#e5e7eb", "14px", "600", "var(--muted)", "transparent"];
    let mut s = String::from(
        ":root { --accent: #3b82f6; --text: #1f2937; font-family: \"Inter Variable\", sans-serif; }\n\n",
    );
    let mut i = 0usize;
    while s.len() < bytes {
        s.push_str(&format!("button.kind-{i}, .panel-{i}:hover {{\n"));
        for j in 0..4 {
            let n = i * 4 + j;
            s.push_str(&format!("  {}: {};\n", PROPS[n % PROPS.len()], VALUES[n * 3 % VALUES.len()]));
        }
        s.push_str("}\n\n");
        i += 1;
    }
    s
}

/// About `bytes` of prose in paragraphs, for the window's text to reflow.
fn prose(bytes: usize) -> String {
    const WORDS: &[&str] = &[
        "the",
        "light",
        "over",
        "harbour",
        "was",
        "thin",
        "and",
        "grey",
        "when",
        "she",
        "walked",
        "down",
        "to",
        "boats",
        "a",
        "gull",
        "cried",
        "somewhere",
        "beyond",
        "breakwater",
        "nobody",
        "answered",
    ];
    let mut s = String::new();
    let mut i = 0usize;
    while s.len() < bytes {
        for _ in 0..60 {
            s.push_str(WORDS[i * 7 % WORDS.len()]);
            s.push(' ');
            i += 1;
        }
        s.push_str("\n\n");
    }
    s
}

/// The desktop to drag on, drawing buffered as asked, and the window dragged: in
/// front of demo windows, an app window whose text area fills it or, with `--desktop
/// real`, the style editor of a desktop like the Pi's.
fn desktop(a: &Args) -> (Desktop, u64) {
    let mut d = Desktop::with_fonts(a.w, a.h, compositor::fonts::ui_only());
    d.scene.apply_all(compositor::demo::build(a.w, a.h, a.windows));
    d.set_screen(a.w, a.h);
    d.set_buffered_windows(a.buffered);
    d.set_buffered_opaque(a.opaque);
    d.set_buffered_direct_resize(a.direct_resize);
    d.scene.set_shadows(!a.no_shadows);
    if a.genie {
        d.call(Call::MinimizeEffect { how: compositor::winanim::MinimizeEffect::Genie });
    }
    if let Some(value) = &a.background {
        d.call(Call::Background { value: Some(value.clone()) });
    }
    if a.grain > 0.0 {
        d.call(Call::BackgroundGrain { grain: a.grain });
    }
    if a.radial {
        let props = json!({"gradient_shape": "ellipse"}).as_object().cloned().unwrap_or_default();
        d.scene.apply(protocol::SceneOp::Set { id: compositor::demo::DESKTOP, props });
    }
    if a.candy_cane {
        d.call(Call::CandyCaneTitleBars { on: true });
    }
    let mut system = String::new();
    if a.candy_border {
        system.push_str(".candy-titlebar { border-width: 2px; border-color: #a00000; }\n");
    }
    if a.effects.is_some() {
        system.push_str(EFFECTS_CSS);
    }
    if !system.is_empty() {
        d.call(Call::StyleSheets { sheets: vec![("system".into(), system)] });
    }
    d.set_background_drag_pause(!a.keep_animating);
    d.set_animation_budget(a.budget);
    if a.real {
        // As the Pi's monitor had them (3440x1440): Contacts, Settings, then the
        // Style Editor (`front_window`), opened last so it's in front.
        let (sx, sy) = (a.w / 3440.0, a.h / 1440.0);
        let at = |x: f32, y: f32| (x * sx, y * sy);
        let size = |w: f32, h: f32| ((w * sx) as u32, (h * sy) as u32);
        let rows: Vec<Value> = (0..30)
            .map(|i| json!({"type": "label", "props": {"text": format!("Contact {i} · contact{i}@example.com")}}))
            .collect();
        open(&mut d, 1, "Contacts", size(1069.0, 698.0), at(227.0, 259.0), vstack(rows));
        let settings: Vec<Value> = (0..12)
            .flat_map(|i| {
                [
                    json!({"type": "toggle", "props": {"label": format!("Setting {i}"), "checked": i % 2 == 0}}),
                    json!({"type": "label", "props": {"text": "What this setting does, in a sentence.", "color": "$muted"}}),
                ]
            })
            .collect();
        open(&mut d, 2, "Settings", size(760.0, 556.0), at(1988.0, 60.0), vstack(settings));
    }
    if let Some(dir) = &a.photos {
        photos(&mut d, dir);
    }
    if a.busy_behind {
        busy_window(&mut d, a);
    }
    let window = front_window(&mut d, a);
    d.relayout();
    // Windows fade in as they open: let that finish, so the drags start from rest. A
    // window animation starts at the first tick after it's asked for, so tick now
    // first, or it would start two seconds from now.
    d.tick(Instant::now());
    d.tick(Instant::now() + Duration::from_secs(2));
    d.relayout();
    if let Some(minutes) = a.snowfall {
        // Snow falls (heavy, unless --background says otherwise) and settles.
        if a.background.is_none() {
            d.call(Call::Background { value: Some(json!({"kind": "snow", "density": "heavy"})) });
        }
        d.draw_list();
        let t0 = Instant::now() + Duration::from_secs(3);
        let steps = (minutes * 60.0 / compositor::background::SNOW_RATE.as_secs_f32()) as u32;
        for i in 0..steps {
            d.tick(t0 + compositor::background::SNOW_RATE * i);
        }
    }
    if a.caps {
        d.fill_snow_caps();
    }
    (d, window)
}

/// Open the window that's dragged (or animated), in front: the style editor of the
/// real desktop, or a window whose text area fills it.
fn front_window(d: &mut Desktop, a: &Args) -> u64 {
    if a.real {
        let (sx, sy) = (a.w / 3440.0, a.h / 1440.0);
        // Built as apps/styles builds it: the sheet beside a preview whose labels
        // wrap to the split's panes, so a resize reflows them. The built-in sheet
        // is hidden, as it starts.
        let editor = json!({"type": "split", "props": {"ratio": 0.62, "grow": 1}, "children": [
            {"type": "vstack", "props": {"gap": 8, "padding": 12, "grow": 1}, "children": [
                {"type": "hstack", "props": {"gap": 8, "align": "center"}, "children": [
                    {"type": "label", "props": {"text": "Sheet"}},
                    {"type": "select", "props": {"options": ["System", "Contacts", "Settings"], "value": "System"}},
                    {"type": "button", "props": {"label": "Reset"}},
                    {"type": "button", "props": {"label": "Show built-in"}}
                ]},
                {"type": "vstack", "props": {"grow": 1}, "children": [
                    {"type": "text_area", "props": {"value": css(12_000), "class": "code", "syntax": "css", "h": "fill"}}
                ]},
                {"type": "label", "props": {"text": "Applied", "class": "ok", "size": 13}},
                {"type": "scroll", "props": {"h": 160, "hidden": true}, "children": [
                    {"type": "label", "props": {"text": css(12_000), "class": "code"}}
                ]}
            ]},
            {"type": "scroll", "props": {"padding": 16, "gap": 12}, "children": [
                {"type": "label", "props": {"text": "Preview", "size": 16, "weight": "bold"}},
                {"type": "label", "props": {"text": "Body text, and a muted line below it."}},
                {"type": "label", "props": {"text": "Secondary text", "color": "$muted"}},
                {"type": "hstack", "props": {"gap": 8}, "children": [
                    {"type": "button", "props": {"label": "Button"}},
                    {"type": "button", "props": {"label": "Primary", "class": "primary"}}
                ]},
                {"type": "checkbox", "props": {"label": "Checkbox", "checked": true}},
                {"type": "toggle", "props": {"label": "Toggle", "checked": true}},
                {"type": "slider", "props": {"value": 60, "min": 0, "max": 100, "w": 200}},
                {"type": "select", "props": {"options": ["One", "Two", "Three"], "value": "One"}},
                {"type": "text_field", "props": {"placeholder": "A text field"}}
            ]}
        ]});
        let at = (1499.0 * sx, 104.0 * sy);
        open(
            d,
            FRONT,
            "Style Editor",
            ((1148.0 * sx) as u32, (1007.0 * sy) as u32),
            at,
            busy_content(a, editor),
        )
    } else if let Some(kind) = &a.effects {
        let (sx, sy) = (a.w / 3440.0, a.h / 1440.0);
        let size = ((2752.0 * sx) as u32, (1152.0 * sy) as u32);
        open(d, FRONT, "Effects", size, (344.0 * sx, 144.0 * sy), busy_content(a, effects_window(kind)))
    } else if a.mail {
        let html = match &a.html {
            Some(path) => std::fs::read_to_string(path).unwrap_or_else(|e| usage(&format!("--html: {e}"))),
            None => emails::email(&a.email)
                .unwrap_or_else(|| usage(&format!("--email is one of {}", emails::names())))
                .to_string(),
        };
        // A tree (an email as maild keeps it) as it is; HTML normalized first.
        let doc = if html.trim_start().starts_with('{') {
            serde_json::from_str(&html).expect("a simplehtml tree")
        } else {
            serde_json::to_value(simplehtml::normalize(&html)).expect("a tree")
        };
        // As apps/mail builds it: mailboxes, a list of threads, and the message,
        // its HTML in a scroll, in splits that keep their shares as it's resized.
        let boxes: Vec<Value> = ["Inbox", "Starred", "Sent", "Drafts", "Archive", "Trash"]
            .iter()
            .map(|b| json!({"type": "label", "props": {"text": b}}))
            .collect();
        let threads: Vec<Value> = (0..14)
            .map(|i| {
                json!({"type": "hstack", "props": {"gap": 8, "padding": [6, 12]}, "children": [
                    {"type": "vstack", "props": {"gap": 2, "grow": 1}, "children": [
                        {"type": "hstack", "props": {"gap": 8, "align": "center"}, "children": [
                            {"type": "label", "props": {"text": format!("Sender number {i}"), "truncate": true, "grow": 1}},
                            {"type": "label", "props": {"text": "Dec 8", "size": 12, "color": "$muted"}}
                        ]},
                        {"type": "label", "props": {"text": format!("The subject of thread {i}, long enough to cut"), "truncate": true}},
                        {"type": "label", "props": {"text": "A snippet of what the message says, longer than the list is wide", "size": 12, "color": "$muted", "truncate": true}}
                    ]}
                ]})
            })
            .collect();
        let content = json!({"type": "split", "props": {"ratio": 0.17, "grow": 1}, "children": [
            {"type": "vstack", "props": {"gap": 4, "padding": 10}, "children": boxes},
            {"type": "split", "props": {"ratio": 0.42, "grow": 1}, "children": [
                {"type": "vstack", "props": {"grow": 1}, "children": [
                    {"type": "label", "props": {"text": "Inbox", "size": 20, "weight": "bold"}},
                    {"type": "text_field", "props": {"placeholder": "Search"}},
                    {"type": "scroll", "props": {"grow": 1}, "children": threads}
                ]},
                {"type": "scroll", "props": {"grow": 1}, "children": [
                    {"type": "vstack", "props": {"gap": 6, "padding": 14}, "children": [
                        {"type": "label", "props": {"text": "News Example", "weight": "bold"}},
                        {"type": "label", "props": {"text": "To: me@example.com", "size": 12, "color": "$muted"}},
                        {"type": "html", "props": {"doc": doc}}
                    ]}
                ]}
            ]}
        ]});
        open(d, FRONT, "Mail", a.window, (f32::NAN, f32::NAN), busy_content(a, content))
    } else {
        // A stack at the top of a window fills it (see `layout`), and the text area
        // fills the stack, as an app's window is built.
        let content = json!({"type": "vstack", "props": {"padding": 8}, "children": [
            {"type": "text_area", "props": {"value": prose(6_000), "w": "fill", "grow": 1}}
        ]});
        open(d, FRONT, "Bench", (900, 600), (f32::NAN, f32::NAN), busy_content(a, content))
    }
}

/// The front window's content: with `--busy`, under the label that changes.
fn busy_content(a: &Args, mut content: Value) -> Value {
    if !a.busy {
        return content;
    }
    // It filled the window as its top stack; now it fills what the label leaves.
    content["props"]["grow"] = json!(1);
    json!({"type": "vstack", "props": {}, "children": [busy_label("front"), content]})
}

/// Open `--busy-behind`'s window: a list under the label that changes, at the
/// screen's left edge, which the dragged window never covers.
fn busy_window(d: &mut Desktop, a: &Args) {
    let mut rows = vec![busy_label("behind")];
    rows.extend((0..8).map(|i| json!({"type": "label", "props": {"text": format!("Process {i}")}})));
    let (w, h) = (600, 300);
    let at = (8.0, (a.h - h as f32 - 8.0).max(40.0));
    open(d, BEHIND, "Activity", (w, h), at, vstack(rows));
}

/// The label that changes, saying which window it's in.
fn busy_label(name: &str) -> Value {
    json!({"type": "label", "props": {"text": busy_text(name, 0)}})
}

/// What it says after `n` changes: as many characters each time.
fn busy_text(name: &str, n: usize) -> String {
    format!("{name} {n:06}")
}

/// The effects scenes' styles, added to the system sheet. Each declaration a
/// commit doesn't know is dropped with its rule's others kept.
const EFFECTS_CSS: &str = "
.bench-grain { background: linear-gradient(135deg, #1e3a8a, #9333ea, #db2777); background-grain: 0.5; }
.bench-linear { background: linear-gradient(135deg, #1e3a8a, #9333ea, #db2777); }
.bench-light { color: #ffffff; }
.bench-card1 { background: #f8fafc; border-radius: 10px; box-shadow: 0 4px 10px #0004; }
.bench-card { background: #f8fafc; border-radius: 10px;
              box-shadow: 0 4px 10px #0004, 0 1px 2px #0006, inset 0 1px 0 #ffffff99, inset 0 -3px 0 #0003; }
.bench-conic { border-radius: 16px; background: conic-gradient(#ef4444, #f97316, #f59e0b, #eab308, #84cc16,
               #22c55e, #10b981, #14b8a6, #06b6d4, #0ea5e9, #3b82f6, #6366f1, #8b5cf6, #a855f7, #d946ef, #ef4444); }
.bench-gtext { background: linear-gradient(90deg, #f97316, #db2777, #7c3aed); background-clip: text;
               color: transparent; font-size: 22px; }
.bench-gtext-big { background: linear-gradient(90deg, #f97316, #db2777, #7c3aed); background-clip: text;
                   color: transparent; font-size: 56px; font-weight: bold; }
.bench-ptext { color: #db2777; font-size: 22px; }
.bench-ptext-big { color: #db2777; font-size: 56px; font-weight: bold; }
";

/// The content of the effects window for `--desktop KIND`: a text area across
/// the top (which the resize scenario watches narrow), then the effect.
fn effects_window(kind: &str) -> Value {
    let grid = |class: &str, w: u32, h: u32, rows: usize| -> Vec<Value> {
        (0..rows)
            .map(|_| {
                let cells: Vec<Value> = (0..8)
                    .map(|_| json!({"type": "rect", "props": {"class": class, "w": w, "h": h}}))
                    .collect();
                json!({"type": "hstack", "props": {"gap": 24}, "children": cells})
            })
            .collect()
    };
    let lines = |class: &str, big: &str| -> Vec<Value> {
        (0..30)
            .map(|i| {
                let class = if i % 6 == 0 { big } else { class };
                let text = format!("Line {i}: the light falls on the far hills as the river turns west");
                json!({"type": "label", "props": {"text": text, "class": class}})
            })
            .collect()
    };
    let (class, children) = match kind {
        "grain" => ("bench-grain", lines("bench-light", "bench-light")),
        "linear" => ("bench-linear", lines("bench-light", "bench-light")),
        "shadows" => ("", grid("bench-card", 220, 120, 5)),
        "shadow1" => ("", grid("bench-card1", 220, 120, 5)),
        "conic" => ("", grid("bench-conic", 220, 180, 4)),
        "gtext" => ("", lines("bench-gtext", "bench-gtext-big")),
        _ => ("", lines("bench-ptext", "bench-ptext-big")),
    };
    let body = json!({"type": "vstack", "props": {"gap": 24, "padding": 24, "grow": 1, "class": class}, "children": children});
    json!({"type": "vstack", "props": {"padding": 8, "gap": 8}, "children": [
        {"type": "text_area", "props": {"value": prose(600), "w": "fill", "h": 80}},
        body
    ]})
}

/// Open a window of thumbnails, one for each JPEG in `dir`, and load them.
fn photos(d: &mut Desktop, dir: &str) {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| usage(&format!("--photos: {e}")))
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jpg" || x == "jpeg"))
        .collect();
    files.sort();
    let hash = |i: usize| format!("{:064x}", 0xabcd_0000_u64 + i as u64);
    let rows: Vec<Value> = files
        .chunks(8)
        .enumerate()
        .map(|(r, row)| {
            let cells: Vec<Value> = (0..row.len())
                .map(|c| json!({"type": "image", "props": {"blob": hash(r * 8 + c), "w": 120, "h": 90, "fit": "cover"}}))
                .collect();
            json!({"type": "hstack", "props": {"gap": 4}, "children": cells})
        })
        .collect();
    let content = json!({"type": "scroll", "props": {"grow": 1}, "children": [vstack(rows)]});
    open(d, 4, "Photos", (1040, 700), (40.0, 60.0), content);
    let app = Some("org.moxon-os.bench4".to_string());
    for (i, f) in files.iter().enumerate() {
        let bytes = std::fs::read(f).unwrap_or_else(|e| usage(&format!("--photos: {e}")));
        d.call(Call::Blob { hash: hash(i), app: app.clone(), result: Ok(bytes) });
    }
    d.finish_decoding(Duration::from_secs(120));
    println!("photos: {} thumbnails from {dir}", files.len());
}

/// The app number of the front window (its `open_window` request is `FRONT * 10`).
const FRONT: u64 = 3;

/// The app number of `--busy-behind`'s window.
const BEHIND: u64 = 5;

/// The busy label's node in its app: `open` numbers nodes from 2 as it goes down the
/// tree, and the label is the first child of the window's top stack.
const BUSY_LABEL: u64 = 3;

/// App number `n`, as the bus says who a request is from.
fn bench_app(n: u64) -> Option<Sender> {
    Some(Sender::App { app: format!("org.moxon-os.bench{n}"), conn: n })
}

/// A vertical stack of `children`, padded, as an app's window content.
fn vstack(children: Vec<Value>) -> Value {
    json!({"type": "vstack", "props": {"padding": 12, "gap": 8}, "children": children})
}

/// Open a window of `size` for app number `n`, put it `at` (a NaN leaves it where it
/// opened), and fill it with `content`: a tree of `{type, props, children}`. Returns
/// the window.
fn open(d: &mut Desktop, n: u64, title: &str, size: (u32, u32), at: (f32, f32), content: Value) -> u64 {
    let app = bench_app(n);
    let out = d.call(Call::Request {
        id: n * 10,
        from: app.clone(),
        method: "open_window".into(),
        params: json!({"title": title, "width": size.0, "height": size.1}),
        stream: true,
    });
    let window = out
        .iter()
        .find_map(|o| match o {
            Out::Part { data, .. } => data.get("window").and_then(Value::as_u64),
            _ => None,
        })
        .expect("a window");
    // The tree as scene ops, under the window's root (node 1).
    let mut ops = Vec::new();
    let mut next = 2;
    fn build(node: &Value, parent: u64, index: usize, next: &mut u64, ops: &mut Vec<Value>) {
        let id = *next;
        *next += 1;
        ops.push(json!({"op": "create", "id": id, "type": node["type"], "props": node.get("props").cloned().unwrap_or(json!({}))}));
        ops.push(json!({"op": "insert", "parent": parent, "child": id, "index": index}));
        for (i, child) in node.get("children").and_then(Value::as_array).into_iter().flatten().enumerate() {
            build(child, id, i, next, ops);
        }
    }
    build(&content, 1, 0, &mut next, &mut ops);
    d.call(Call::Request {
        id: n * 10 + 1,
        from: app,
        method: "commit".into(),
        params: json!({"window": window, "ops": ops}),
        stream: false,
    });
    if !at.0.is_nan() {
        let frame = d.apps.frame_of(window).expect("the window's frame");
        let props = json!({"x": at.0.round(), "y": at.1.round()}).as_object().expect("an object").clone();
        d.scene.apply(protocol::SceneOp::Set { id: frame, props });
    }
    window
}

/// One frame's parts, in milliseconds, and how much of the screen it redrew.
#[derive(Default, Clone, Copy)]
struct Frame {
    desktop: f64,
    draw_list: f64,
    damage: f64,
    encode: f64,
    gpu: f64,
    /// The fraction of the screen redrawn: 1 for a full redraw.
    area: f64,
    /// Pixels the quad and backdrop shaders ran on, per pixel redrawn.
    shade: f64,
    /// Of `desktop` and `draw_list`: computing styles, and laying out (see
    /// `compositor::stats::Phases`).
    styles: f64,
    layout: f64,
    /// Of `layout`: html nodes' trees (simplehtml). The rest is the widgets'.
    html: f64,
    /// Of the GPU's time, with `--edit --buffered`: the layer updates, each waited
    /// for as it was submitted; `gpu` is then the composite alone.
    layer_gpu: f64,
    /// Nodes styled and laid out this frame, and draw-list items drawn again
    /// (not kept from the frame before).
    styled: usize,
    laid_out: usize,
    items: usize,
    /// Window buffers whose change was drawn in a scratch texture and copied in.
    scratched: usize,
    /// Of `encode`: shaping text, and preparing its glyphs (rasterizing new ones).
    shape: f64,
    glyphs: f64,
    skipped: bool,
}

impl Frame {
    fn total(&self) -> f64 {
        self.desktop + self.draw_list + self.damage + self.encode + self.gpu + self.layer_gpu
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Kinds of draw-list item `--strip` leaves out of what's drawn.
#[derive(Default, Clone, Copy)]
struct Strip {
    text: bool,
    images: bool,
    paths: bool,
    shadows: bool,
    quads: bool,
    backdrop: bool,
}

impl Strip {
    fn parse(v: &str) -> Strip {
        let mut s = Strip::default();
        for kind in v.split(',') {
            match kind {
                "text" => s.text = true,
                "images" => s.images = true,
                "paths" => s.paths = true,
                "shadows" => s.shadows = true,
                "quads" => s.quads = true,
                "backdrop" => s.backdrop = true,
                "all" => {
                    s = Strip {
                        text: true,
                        images: true,
                        paths: true,
                        shadows: true,
                        quads: true,
                        backdrop: true,
                    }
                }
                _ => usage(&format!("--strip: no kind {kind}")),
            }
        }
        s
    }

    /// What's still drawn, for the report.
    fn drawn(&self) -> String {
        let kinds = [
            ("backdrop", self.backdrop),
            ("quads", self.quads),
            ("shadows", self.shadows),
            ("images", self.images),
            ("paths", self.paths),
            ("text", self.text),
        ];
        let kept: Vec<&str> = kinds.iter().filter(|(_, gone)| !gone).map(|(k, _)| *k).collect();
        if kept.len() == kinds.len() {
            "everything".into()
        } else if kept.is_empty() {
            "nothing (each pass only clears or loads, and stores)".into()
        } else {
            kept.join(", ")
        }
    }

    /// Leave the stripped kinds out of `list`. The desktop's background is the first
    /// layer's first quad (when it isn't a shadow), as the renderer's backdrop is.
    fn apply(&self, list: &mut DrawList) {
        for (i, layer) in list.layers.iter_mut().enumerate() {
            if self.text {
                layer.texts.clear();
            }
            if self.images {
                layer.images.clear();
            }
            if self.paths {
                layer.paths.clear();
            }
            let mut n = 0;
            layer.quads.retain(|q| {
                let backdrop = i == 0 && n == 0 && !q.is_shadow();
                n += 1;
                if backdrop {
                    !self.backdrop
                } else if q.is_shadow() {
                    !self.shadows
                } else {
                    !self.quads
                }
            });
        }
        if self.backdrop {
            list.particles = None;
        }
    }
}

/// `--aliases`: partial frames drawn as the KMS backend draws them with direct
/// scanout (`draw_direct` in `backend/kms/run.rs`): each damaged rectangle, aligned
/// and merged by [`alias::plan`], through a render target that is only that
/// rectangle, so a pass loads and stores only its tiles. On Linux they alias one
/// linear dma-buf the screen's size, from a dma-buf heap, as the backend's alias its
/// scanout buffers, and are kept and reused the same way. Elsewhere, or if the
/// driver won't import the heap's buffer, each is a texture of its own: a pass costs
/// V3D the same on a linear or a tiled target (docs/pi4-draw-bench.md), and making
/// one is CPU time before the frame is submitted, not the GPU's.
struct AliasTarget {
    size: (u32, u32),
    /// The dma-buf aliased, while its imports work.
    #[cfg(target_os = "linux")]
    buffer: Option<std::os::fd::OwnedFd>,
    /// Most recently used last, as `backend::kms::aliases` keeps them.
    kept: Vec<(PxRect, wgpu::Texture, wgpu::TextureView)>,
}

/// As many aliases as the KMS backend keeps.
const KEEP_ALIASES: usize = 32;

impl AliasTarget {
    fn new(size: (u32, u32)) -> AliasTarget {
        if !alias::pitch_ok(size.0 * alias::BYTES_PER_PIXEL) {
            usage("--aliases: the screen's rows aren't 64-byte aligned, so the backend wouldn't alias them");
        }
        AliasTarget {
            size,
            #[cfg(target_os = "linux")]
            buffer: dma_heap_buffer(
                u64::from(size.0) * u64::from(size.1) * u64::from(alias::BYTES_PER_PIXEL),
            )
            .map_err(|e| println!("--aliases: {e}; a texture for each rectangle instead"))
            .ok(),
            kept: Vec::new(),
        }
    }

    /// Draw `list` within `region` (`None`: a whole frame), as `draw_direct` does.
    fn draw(&mut self, gpu: &mut Offscreen, list: &DrawList, region: Option<&[Rect]>) -> FrameStats {
        let size = self.size;
        let whole = |gpu: &mut Offscreen| gpu.draw(list, 1.0, Rgba::BLACK, None).expect("draws");
        let Some(region) = region else { return whole(gpu) };
        let scissors: Vec<PxRect> = region.iter().filter_map(|r| scissor(*r, 1.0, size)).collect();
        let Some(rects) = alias::plan(&scissors, size) else { return whole(gpu) };
        let views: Vec<wgpu::TextureView> = rects.iter().map(|&r| self.view(gpu, r)).collect();
        let through: Vec<Alias> =
            rects.iter().zip(&views).map(|(&rect, view)| Alias { rect, view }).collect();
        gpu.render_aliased(&through, size, list, 1.0, Rgba::BLACK).expect("draws")
    }

    /// A render target for `rect`, kept from before or made now.
    fn view(&mut self, gpu: &Offscreen, rect: PxRect) -> wgpu::TextureView {
        if let Some(i) = self.kept.iter().position(|k| k.0 == rect) {
            let k = self.kept.remove(i);
            let view = k.2.clone();
            self.kept.push(k);
            return view;
        }
        let texture = self.texture(gpu, rect);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.kept.push((rect, texture, view.clone()));
        if self.kept.len() > KEEP_ALIASES {
            self.kept.remove(0);
        }
        view
    }

    #[cfg(target_os = "linux")]
    fn texture(&mut self, gpu: &Offscreen, rect: PxRect) -> wgpu::Texture {
        if let Some(buffer) = &self.buffer {
            let pitch = self.size.0 * alias::BYTES_PER_PIXEL;
            let fd = buffer.try_clone().expect("dup the dma-buf");
            match gpu.import_dmabuf_texture(
                fd,
                rect[2],
                rect[3],
                pitch,
                alias::offset(rect, pitch),
                wgpu::TextureUsages::RENDER_ATTACHMENT,
            ) {
                Ok(t) => return t,
                Err(e) => {
                    println!("--aliases: {e}; a texture for each rectangle instead");
                    self.buffer = None;
                }
            }
        }
        Self::own_texture(gpu, rect)
    }

    #[cfg(not(target_os = "linux"))]
    fn texture(&mut self, gpu: &Offscreen, rect: PxRect) -> wgpu::Texture {
        Self::own_texture(gpu, rect)
    }

    fn own_texture(gpu: &Offscreen, rect: PxRect) -> wgpu::Texture {
        gpu.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("alias"),
            size: wgpu::Extent3d { width: rect[2], height: rect[3], depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        })
    }
}

/// A `len`-byte dma-buf from the kernel's CMA heap, where vc4's scanout buffers
/// come from, or failing that its system heap.
#[cfg(target_os = "linux")]
fn dma_heap_buffer(len: u64) -> Result<std::os::fd::OwnedFd, String> {
    use std::os::fd::{AsRawFd, FromRawFd};
    /// `struct dma_heap_allocation_data` (linux/dma-heap.h).
    #[repr(C)]
    struct Allocation {
        len: u64,
        fd: u32,
        fd_flags: u32,
        heap_flags: u64,
    }
    /// `DMA_HEAP_IOCTL_ALLOC`: _IOWR('H', 0, struct dma_heap_allocation_data).
    const ALLOC: u32 = 0xC018_4800;
    let mut why = Vec::new();
    for heap in ["/dev/dma_heap/linux,cma", "/dev/dma_heap/system"] {
        let file = match std::fs::OpenOptions::new().read(true).write(true).open(heap) {
            Ok(f) => f,
            Err(e) => {
                why.push(format!("{heap}: {e}"));
                continue;
            }
        };
        let mut a =
            Allocation { len, fd: 0, fd_flags: (libc::O_RDWR | libc::O_CLOEXEC) as u32, heap_flags: 0 };
        // SAFETY: the request is DMA_HEAP_IOCTL_ALLOC, whose argument is this struct,
        // which outlives the call.
        let r = unsafe { libc::ioctl(file.as_raw_fd(), ALLOC as _, &mut a as *mut Allocation) };
        if r < 0 {
            why.push(format!("{len} bytes from {heap}: {}", std::io::Error::last_os_error()));
            continue;
        }
        println!("--aliases: a dma-buf from {heap}");
        // SAFETY: the kernel just made this fd for us, and nothing else owns it.
        return Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(a.fd as i32) });
    }
    Err(why.join("; "))
}

/// The format the bench draws in.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// A window whose label changes every measured frame.
struct Busy {
    /// Its app's number, and the window.
    app: u64,
    window: u64,
    name: &'static str,
    /// The label in the scene.
    label: NodeId,
}

impl Busy {
    fn new(d: &Desktop, app: u64, name: &'static str) -> Busy {
        let frame = d.apps.frame_of_request(app * 10).expect("the busy window's frame");
        let text = busy_text(name, 0);
        let label = d.scene.ids().find(|&id| label_text(d, id) == Some(&text)).expect("the busy label");
        Busy { app, window: d.apps.window_of(frame).expect("the busy window"), name, label }
    }

    /// Set the label's text for the `n`th time, as its app would.
    fn change(&self, d: &mut Desktop, n: usize) {
        let set = json!({"op": "set", "id": BUSY_LABEL, "props": {"text": busy_text(self.name, n)}});
        d.call(Call::Request {
            id: self.app * 10 + 1,
            from: bench_app(self.app),
            method: "commit".into(),
            params: json!({"window": self.window, "ops": [set]}),
            stream: false,
        });
    }

    /// Whether the label says so, with some of it showing: not all under the front window.
    fn shows(&self, d: &Desktop, n: usize) -> bool {
        let r = d.scene.screen_rects()[&self.label].0;
        let front = d.apps.frame_of_request(FRONT * 10).and_then(|f| d.scene.local_rect(f));
        let covered = self.app != FRONT
            && front.is_some_and(|f| {
                f.x <= r.x && f.y <= r.y && f.x + f.w >= r.x + r.w && f.y + f.h >= r.y + r.h
            });
        label_text(d, self.label) == Some(&busy_text(self.name, n)) && !covered
    }
}

/// What label `id` says, if it is one.
fn label_text(d: &Desktop, id: NodeId) -> Option<&str> {
    d.scene.node(id).filter(|n| n.kind == NodeKind::Label)?.props.get("text")?.as_str()
}

/// A desktop being dragged on, with the KMS backend's damage tracking and buffers.
struct Run<'a> {
    d: Desktop,
    gpu: &'a mut Option<Offscreen>,
    damage: DamageTracker,
    buffers: usize,
    buffer: usize,
    screen: (f32, f32),
    /// Time layer updates apart from the composite (`--edit`).
    time_layers: bool,
    load_partial: bool,
    /// The first frame's quad draws by pipeline (plain, gradient, border).
    pipes: Option<[usize; 3]>,
    /// `--aliases`: where partial frames are drawn.
    aliases: Option<AliasTarget>,
    strip: Strip,
    /// The windows that change in measured frames (`--busy`, `--busy-behind`).
    busy: Vec<Busy>,
    /// Measured frames so far, and whether this is one.
    measured: usize,
    measuring: bool,
}

impl<'a> Run<'a> {
    fn new(d: Desktop, gpu: &'a mut Option<Offscreen>, a: &Args) -> Run<'a> {
        let mut busy = Vec::new();
        if a.busy {
            busy.push(Busy::new(&d, FRONT, "front"));
        }
        if a.busy_behind {
            busy.push(Busy::new(&d, BEHIND, "behind"));
        }
        let mut run = Run {
            d,
            gpu,
            damage: DamageTracker::new(a.buffers),
            buffers: a.buffers,
            buffer: 0,
            screen: (a.w, a.h),
            time_layers: a.edit,
            load_partial: a.load_partial,
            pipes: None,
            aliases: a.aliases.then(|| AliasTarget::new((a.w as u32, a.h as u32))),
            strip: a.strip,
            busy,
            measured: 0,
            measuring: false,
        };
        // Fill every buffer, so measured frames are partial ones.
        for i in 0..a.buffers {
            run.d.scene.apply(compositor::demo::hud("warming up"));
            let f = run.frame(None);
            if EACH.load(std::sync::atomic::Ordering::Relaxed) {
                println!(
                    "warm-up frame {i}: encode {:.2} ms (shape {:.2}, glyphs {:.2})",
                    f.encode, f.shape, f.glyphs
                );
            }
        }
        static COUNTED: std::sync::Once = std::sync::Once::new();
        if let Some([plain, gradient, border]) = run.pipes {
            COUNTED.call_once(|| {
                println!("quad draws in the first full frame, by pipeline: plain {plain}, gradient {gradient}, border {border}")
            });
        }
        run.d.take_phases();
        run
    }

    /// A drag's reported frame: [`Run::frame`], with the busy windows changing in it.
    fn measured_frame(&mut self, input: Input) -> Frame {
        self.measured += 1;
        self.measuring = true;
        let f = self.frame(Some(input));
        self.measuring = false;
        // Or the bench would time a desktop that isn't busy.
        for b in &self.busy {
            assert!(
                b.shows(&self.d, self.measured) && !f.skipped,
                "the {} window's busy label changed, on screen, in measured frame {}",
                b.name,
                self.measured
            );
        }
        f
    }

    /// Apply `input` (if any) and draw the frame, as the KMS loop does.
    fn frame(&mut self, input: Option<Input>) -> Frame {
        self.frame_at(input, Instant::now())
    }

    /// [`Run::frame`], its tick at `now`.
    fn frame_at(&mut self, input: Option<Input>, now: Instant) -> Frame {
        let mut f = Frame::default();
        let started = Instant::now();
        if self.measuring {
            for b in &self.busy {
                b.change(&mut self.d, self.measured);
            }
        }
        if let Some(input) = input {
            self.d.input(input);
        }
        self.d.tick(now);
        self.d.relayout();
        f.desktop = ms(started.elapsed());
        let started = Instant::now();
        let mut list = self.d.draw_list();
        f.draw_list = ms(started.elapsed());
        let phases = self.d.take_phases();
        (f.styles, f.layout, f.html) = (ms(phases.styles.time), ms(phases.layout.time), ms(phases.html.time));
        (f.styled, f.laid_out, f.items) = (phases.styles.nodes, phases.layout.nodes, phases.draw_list.nodes);
        let started = Instant::now();
        let changed = self.damage.next_frame(&list, self.screen);
        if changed.as_ref().is_some_and(Vec::is_empty) {
            f.damage = ms(started.elapsed());
            f.skipped = true;
            return f;
        }
        let region = self.damage.region_for(self.buffer, self.screen);
        f.damage = ms(started.elapsed());
        let screen_area = f64::from(self.screen.0 * self.screen.1);
        f.area = region.as_ref().map_or(1.0, |rects| {
            rects.iter().map(|r| f64::from(r.w * r.h)).sum::<f64>().min(screen_area) / screen_area
        });
        if let Some(gpu) = self.gpu.as_mut() {
            let mut buffering = self.d.buffering();
            buffering.time_layers = self.time_layers;
            buffering.load_partial = self.load_partial;
            gpu.set_buffering(buffering);
            self.strip.apply(&mut list);
            let stats = match self.aliases.as_mut() {
                Some(target) => target.draw(gpu, &list, region.as_deref()),
                None => gpu.draw(&list, 1.0, Rgba::BLACK, region.as_deref()).expect("draws"),
            };
            f.layer_gpu = ms(gpu.take_layer_gpu());
            self.pipes.get_or_insert(stats.pipes);
            f.scratched = stats.scratched;
            f.shade = stats.shaded as f64 / (f.area * screen_area).max(1.0);
            f.encode = ms(gpu.timing.encode);
            f.shape = ms(stats.shape);
            f.glyphs = ms(stats.glyphs);
            f.gpu = ms(gpu.timing.gpu);
        }
        self.damage.drew(self.buffer);
        self.buffer = (self.buffer + 1) % self.buffers;
        self.d.scene.clear_dirty();
        f
    }
}

/// `--each`: print every frame's parts too, before each scenario's line.
static EACH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Print one scenario's line: median and 99th percentile of each part.
fn report(name: &str, frames: &[Frame]) {
    let drawn: Vec<Frame> = frames.iter().copied().filter(|f| !f.skipped).collect();
    if EACH.load(std::sync::atomic::Ordering::Relaxed) {
        for (i, f) in drawn.iter().enumerate() {
            println!(
                "{name} frame {i}: {:.2} ms; desktop {:.2} (layout {:.2}, widgets {:.2}), draw list {:.2}, encode {:.2} (shape {:.2}, glyphs {:.2}), gpu {:.2}",
                f.total(),
                f.desktop,
                f.layout,
                f.layout - f.html,
                f.draw_list,
                f.encode,
                f.shape,
                f.glyphs,
                f.gpu
            );
        }
    }
    let col = |get: fn(&Frame) -> f64| {
        let v: Vec<f64> = drawn.iter().map(get).collect();
        format!("{:>6.2} {:>6.2}", percentile(&v, 0.5), percentile(&v, 0.99))
    };
    let totals: Vec<f64> = drawn.iter().map(Frame::total).collect();
    let area = drawn.iter().map(|f| f.area).sum::<f64>() / drawn.len().max(1) as f64;
    let full = drawn.iter().filter(|f| f.area >= 1.0).count();
    let shade = drawn.iter().map(|f| f.shade).sum::<f64>() / drawn.len().max(1) as f64;
    let mean = |get: fn(&Frame) -> usize| drawn.iter().map(get).sum::<usize>() / drawn.len().max(1);
    println!(
        "{name:<8} {:>5}  {}  {}  {}  {}  {:>6} {:>6} {:>6}  {}  {}  {}  {}  {}  {:>6.2}  {:>5.0}%  {:>4}  {:>5.2}",
        drawn.len(),
        col(|f| f.styles),
        col(|f| f.layout),
        col(|f| f.layout - f.html),
        col(|f| f.desktop),
        mean(|f| f.styled),
        mean(|f| f.laid_out),
        mean(|f| f.items),
        col(|f| f.draw_list),
        col(|f| f.damage),
        col(|f| f.encode),
        col(|f| f.gpu),
        col(Frame::total),
        percentile(&totals, 1.0),
        area * 100.0,
        full,
        shade,
    );
}

/// Draw frames, the first after `input`, until window `frame`'s animation and any
/// ghost it left are over. Returns them and the most the temporary textures for
/// animating windows held, in bytes.
fn settle(run: &mut Run, frame: u64, input: Option<Input>) -> (Vec<Frame>, u64) {
    let effects = |run: &Run| run.gpu.as_ref().map_or(0, Offscreen::effect_bytes);
    let mut frames = vec![run.frame(input)];
    let mut peak = effects(run);
    let started = Instant::now();
    while run.d.scene.window_animating(frame) || run.d.scene.has_ghost(frame) {
        // By time, not frames: a fast GPU draws over a thousand in the genie's 400 ms.
        assert!(started.elapsed() < Duration::from_secs(10), "window {frame}'s animation never ends");
        frames.push(run.frame(None));
        peak = peak.max(effects(run));
    }
    (frames, peak)
}

/// `--animate`: minimize the front window, restore it from the top bar, close it and
/// open it again, `cycles` times, and report each animation's frames.
fn animate(a: &Args, gpu: &mut Option<Offscreen>, cycles: usize) {
    let (d, mut window) = desktop(a);
    let mut run = Run::new(d, gpu, a);
    // Genie's rows go by names of their own, so one report can hold both effects.
    let names = if a.genie {
        ["genie-minimize", "genie-restore", "close", "open"]
    } else {
        ["minimize", "restore", "close", "open"]
    };
    let mut frames: [Vec<Frame>; 4] = Default::default();
    let mut peak = 0;
    let take = |frames: &mut [Vec<Frame>; 4], peak: &mut u64, i: usize, (f, p): (Vec<Frame>, u64)| {
        frames[i].extend(f);
        *peak = (*peak).max(p);
    };
    // How many of each animation's frames the first cycle drew: a texture made for
    // the first time can stall, and only the first cycle would show it.
    let mut first = [0; 4];
    for cycle in 0..cycles {
        let frame = run.d.apps.frame_of(window).expect("the window's frame");
        let cmd_m = Input::Key { key: Key::Char('m'), mods: Mods { logo: true, ..Mods::default() } };
        take(&mut frames, &mut peak, 0, settle(&mut run, frame, Some(cmd_m)));
        assert!(run.d.wm.is_minimized(frame), "Command-M minimized the front window");
        let entry = compositor::shell::minimized_rect(&run.d.scene, frame).expect("its entry in the top bar");
        run.frame(Some(Input::MotionTo { x: entry.x + entry.w / 2.0, y: entry.y + entry.h / 2.0 }));
        take(&mut frames, &mut peak, 1, settle(&mut run, frame, Some(Input::Button { pressed: true })));
        run.frame(Some(Input::Button { pressed: false }));
        assert!(!run.d.wm.is_minimized(frame), "its entry restored it");
        // The app ending its `open_window` request closes the window, as quitting
        // or crashing does.
        run.d.call(Call::Cancel { id: FRONT * 10 });
        take(&mut frames, &mut peak, 2, settle(&mut run, frame, None));
        assert!(run.d.apps.frame_of(window).is_none(), "closed");
        window = front_window(&mut run.d, a);
        let frame = run.d.apps.frame_of(window).expect("the window's frame");
        take(&mut frames, &mut peak, 3, settle(&mut run, frame, None));
        if cycle == 0 {
            first = frames.each_ref().map(Vec::len);
        }
    }
    for (name, f) in names.iter().zip(&frames) {
        report(name, f);
    }
    for ((name, f), first) in names.iter().zip(&frames).zip(first) {
        let worst = |f: &[Frame]| f.iter().filter(|f| !f.skipped).map(Frame::total).fold(0.0, f64::max);
        let totals: Vec<f64> = f.iter().filter(|f| !f.skipped).map(Frame::total).collect();
        println!(
            "{name}: frame p50 {:.2} p95 {:.2} worst {:.2} ms; worst of the first cycle {:.2} ms, of the later ones {:.2} ms",
            percentile(&totals, 0.5),
            percentile(&totals, 0.95),
            percentile(&totals, 1.0),
            worst(&f[..first]),
            worst(&f[first..])
        );
    }
    if !a.buffered {
        println!("temporary textures for animating windows: at most {:.1} MB", peak as f64 / 1e6);
    }
}

/// `--minimize-shot`: the front window minimizing, a quarter, half and three
/// quarters of the way, each saved as `path` with -25, -50 or -75 before its
/// extension.
fn minimize_shots(a: &Args, path: &str) {
    let (mut d, window) = desktop(a);
    let frame = d.apps.frame_of(window).expect("the window's frame");
    let t0 = Instant::now() + Duration::from_secs(1);
    d.tick(t0);
    d.input(Input::Key { key: Key::Char('m'), mods: Mods { logo: true, ..Mods::default() } });
    assert!(d.wm.is_minimized(frame), "Command-M minimized the front window");
    let length = match d.minimize_effect {
        compositor::winanim::MinimizeEffect::Genie => compositor::anim::WINDOW_GENIE,
        compositor::winanim::MinimizeEffect::Scale => compositor::anim::WINDOW_MINIMIZE,
    };
    d.tick(t0);
    let path = std::path::Path::new(path);
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("minimize");
    for pct in [25u32, 50, 75] {
        d.tick(t0 + length.mul_f32(pct as f32 / 100.0));
        let img = compositor::headless::render_as(&d.draw_list(), a.w as u32, a.h as u32, 1.0, a.buffered)
            .expect("renders");
        let out = path.with_file_name(format!("{stem}-{pct}.png"));
        img.save_png(&out).expect("saves");
        println!("saved {pct}% of the way to {}", out.display());
    }
}

/// `--edit`: click into the front window's text, then type one character a frame,
/// and report the frames, with the layer updates and the composite apart.
fn edit(a: &Args, gpu: &mut Option<Offscreen>) {
    let (d, _) = desktop(a);
    let mut run = Run::new(d, gpu, a);
    let area = run
        .d
        .scene
        .ids()
        .find(|&id| run.d.scene.node(id).is_some_and(|n| n.kind == NodeKind::TextArea))
        .expect("the front window's text area");
    let r = run.d.scene.screen_rects()[&area].0;
    run.frame(Some(Input::MotionTo { x: r.x + 60.0, y: r.y + 40.0 }));
    run.frame(Some(Input::Button { pressed: true }));
    run.frame(Some(Input::Button { pressed: false }));
    let length = |run: &Run| {
        let props = run.d.scene.node(area).map(|n| &n.props);
        // What it shows: `_value` once edited, the app's `value` until then.
        let value = props.and_then(|p| p.get("_value").or(p.get("value"))).and_then(Value::as_str);
        value.map_or(0, str::len)
    };
    let before = length(&run);
    const TYPED: &[u8] = b"the quick brown fox jumps over the lazy dog ";
    let frames: Vec<Frame> = (0..a.frames)
        .map(|i| {
            let key = if a.caret { Key::Right } else { Key::Char(TYPED[i % TYPED.len()] as char) };
            run.frame(Some(Input::Key { key, mods: Mods::default() }))
        })
        .collect();
    let typed = if a.caret { 0 } else { a.frames };
    assert_eq!(length(&run), before + typed, "each key typed a character into the text area, or none");
    let drawn: Vec<Frame> = frames.iter().copied().filter(|f| !f.skipped).collect();
    assert!(
        drawn.len() * 2 >= frames.len(),
        "typing redrew the text: {} of {} frames drawn",
        drawn.len(),
        frames.len()
    );
    let name = if a.caret { "caret" } else { "edit" };
    report(name, &frames);
    let pct = |get: fn(&Frame) -> f64| {
        let v: Vec<f64> = drawn.iter().map(get).collect();
        (percentile(&v, 0.5), percentile(&v, 0.99), percentile(&v, 1.0))
    };
    let (l50, l99, lmax) = pct(|f| f.layer_gpu);
    let (c50, c99, cmax) = pct(|f| f.gpu);
    let area = drawn.iter().map(|f| f.area).sum::<f64>() / drawn.len().max(1) as f64;
    println!(
        "{name}: layer updates GPU p50 {l50:.2} p99 {l99:.2} max {lmax:.2} ms; composite GPU p50 {c50:.2} p99 {c99:.2} max {cmax:.2} ms; {:.2}% of the screen redrawn a frame; drawn aside and copied in {} of {} frames",
        area * 100.0,
        drawn.iter().filter(|f| f.scratched > 0).count(),
        drawn.len()
    );
    if let Some(g) = run.gpu.as_ref().filter(|g| g.buffered()) {
        println!("window buffers: {:.1} MB", g.buffer_bytes() as f64 / 1e6);
    }
}

fn main() {
    let mut a = args();
    if a.landing {
        time_landing(&a);
        return;
    }
    if a.fill {
        time_fill(&a);
        return;
    }
    let mut gpu = match Offscreen::new(a.w as u32, a.h as u32, FORMAT) {
        Ok(mut o) => {
            println!("renderer: {} ({:?})", o.adapter.name, o.adapter.backend);
            if !a.no_budget {
                a.budget = compositor::background::budget_for(&o.adapter.name);
            }
            o.set_buffered(a.buffered);
            o.set_tint(a.tint.map(compositor::night::warm));
            o.set_occlusion(!a.no_occlusion);
            o.set_plain_quads(!a.no_plain);
            o.set_solid_insides(!a.no_solid);
            o.set_backdrop_cache(!a.no_backdrop_cache);
            Some(o)
        }
        Err(e) => {
            println!("renderer: none ({e}); timing the desktop only");
            None
        }
    };
    println!(
        "screen {}x{}, {} desktop, {} demo windows, {} frames, {} buffers, windows {}, shadows {}",
        a.w,
        a.h,
        if a.real {
            "real"
        } else if a.mail {
            "mail"
        } else if let Some(kind) = &a.effects {
            kind
        } else {
            "demo"
        },
        a.windows,
        a.frames,
        a.buffers,
        match (a.buffered, a.opaque, a.direct_resize) {
            (false, ..) => "drawn onto the screen".to_string(),
            (true, o, r) => format!(
                "buffered{}{}",
                if o { ", opaque parts unblended" } else { "" },
                if r { ", drawn directly while resized" } else { "" }
            ),
        },
        if a.no_shadows { "off" } else { "on" }
    );
    println!(
        "partial frames {}; drawn: {}",
        if !a.aliases {
            "with scissors on the whole screen"
        } else if cfg!(target_os = "linux") {
            "through aliases of a dma-buf, as the KMS backend draws them"
        } else {
            "through a texture for each damaged rectangle, as the KMS backend's aliases"
        },
        a.strip.drawn()
    );
    match (a.busy, a.busy_behind) {
        (true, true) => println!("changing every frame: the dragged window and one behind it"),
        (true, false) => println!("changing every frame: the dragged window"),
        (false, true) => println!("changing every frame: a window behind the dragged one"),
        (false, false) => {}
    }
    println!(
        "{:<8} {:>5}  {:>13}  {:>13}  {:>13}  {:>13}  {:>6} {:>6} {:>6}  {:>13}  {:>13}  {:>13}  {:>13}  {:>13}  {:>6}  {:>6}  {:>4}  {:>5}",
        "drag",
        "drawn",
        "styles",
        "layout",
        "widgets",
        "desktop",
        "styled",
        "laid",
        "items",
        "draw list",
        "damage",
        "encode",
        "gpu",
        "frame",
        "max",
        "redrew",
        "full",
        "shade"
    );

    if let Some(cycles) = a.animate {
        animate(&a, &mut gpu, cycles);
        println!(
            "(milliseconds, median and 99th percentile of each animation's frames; redrew: mean share of the screen redrawn)"
        );
        return;
    }

    if a.edit {
        edit(&a, &mut gpu);
        println!(
            "(milliseconds, median and 99th percentile; gpu is the composite alone when buffered, the layer updates timed apart)"
        );
        return;
    }

    if let Some(path) = &a.minimize_shot {
        minimize_shots(&a, path);
        return;
    }

    if let Some(path) = &a.shot {
        let (mut d, _) = desktop(&a);
        if a.burst {
            // A sixth of a second into knocking half of every window's snow off.
            d.knock_snow_off(0.5);
            let t0 = Instant::now() + Duration::from_secs(3);
            for i in 0..=10 {
                d.tick(t0 + Duration::from_millis(16 * i));
            }
        }
        let (list, w, h) = (d.draw_list(), a.w as u32, a.h as u32);
        let tint = a.tint.map(compositor::night::warm);
        let img = compositor::headless::render_tinted(&list, w, h, 1.0, a.buffered, tint).expect("renders");
        img.save_png(std::path::Path::new(path)).expect("saves");
        println!("saved the desktop to {path}");
    }

    // An animated background at rest: one frame per update, at the rate the
    // desktop gives it (within the GPU's budget, if it has one).
    if a.background
        .as_ref()
        .is_some_and(|v| compositor::background::Background::parse(Some(v)).rate().is_some())
    {
        let (d, _) = desktop(&a);
        let mut run = Run::new(d, &mut gpu, &a);
        let t0 = Instant::now();
        let mut t = t0;
        run.frame_at(None, t);
        let frames: Vec<Frame> = (0..a.frames)
            .map(|_| {
                t += run.d.background_rate().expect("an animated background");
                run.frame_at(None, t)
            })
            .collect();
        report("anim", &frames);
        let gpu_ms: Vec<f64> = frames.iter().filter(|f| !f.skipped).map(|f| f.gpu).collect();
        let per_second = a.frames as f64 / (t - t0).as_secs_f64();
        println!("anim: budget {:?} pixels a second", a.budget);
        println!(
            "anim: {per_second:.0} updates a second, median GPU {:.2} ms each: {:.1}% of the GPU's time",
            percentile(&gpu_ms, 0.5),
            percentile(&gpu_ms, 0.5) * per_second / 10.0
        );
    }

    // A burst: half of every window's snow knocked off at once, drawn each frame
    // until it's gone.
    if a.burst {
        let (mut d, _) = desktop(&a);
        let t0 = Instant::now() + Duration::from_secs(3);
        d.tick(t0);
        d.knock_snow_off(0.5);
        let flying = d.flying_snow();
        let mut run = Run::new(d, &mut gpu, &a);
        let mut frames = Vec::new();
        let mut t = t0;
        while run.d.flying_snow() > 0 {
            t += Duration::from_millis(16);
            frames.push(run.frame_at(None, t));
        }
        report("burst", &frames);
        println!("burst: {flying} clumps and sparkles, gone after {} frames", frames.len());
    }

    // Busy drags have row names of their own: their times don't compare with the others'.
    let (move_row, resize_row) =
        if a.busy || a.busy_behind { ("busy-move", "busy-resize") } else { ("move", "resize") };

    // Move: grab the title bar, bring the window to the middle, then trace a figure
    // eight around it.
    let (d, window) = desktop(&a);
    let frame = d.apps.frame_of(window).expect("the window's frame");
    let f = d.scene.local_rect(frame).expect("on screen");
    let grab = (f.x + 120.0, f.y + 18.0);
    let mut run = Run::new(d, &mut gpu, &a);
    run.frame(Some(Input::MotionTo { x: grab.0, y: grab.1 }));
    run.frame(Some(Input::Button { pressed: true }));
    assert_eq!(run.d.holding(), Some("move"), "the press grabbed the title bar");
    let (rx, ry) = (a.w * 0.2, a.h * 0.15);
    // Low enough that the window never goes above the top bar, and if it fits, high
    // enough that it never goes off the bottom.
    let highest = 18.0 + ry + 40.0;
    let lowest = a.h - (f.h - 18.0) - ry - 4.0;
    let centre = (a.w / 2.0, (a.h / 3.0).clamp(highest, lowest.max(highest)));
    run.frame(Some(Input::MotionTo { x: centre.0, y: centre.1 }));
    let frames: Vec<Frame> = (1..=a.frames)
        .map(|i| {
            let t = i as f32 / a.frames as f32 * TAU;
            run.measured_frame(Input::MotionTo {
                x: centre.0 + rx * t.sin(),
                y: centre.1 + ry * (2.0 * t).sin(),
            })
        })
        .collect();
    let moved = run.d.scene.local_rect(frame).expect("on screen");
    assert!((moved.x - (centre.0 - 120.0)).abs() < 1.0, "the window followed the pointer to {moved:?}");
    run.frame(Some(Input::Button { pressed: false }));
    report(move_row, &frames);

    // Resize: hold the bottom right corner and swing it out and back, twice.
    let (d, window) = desktop(&a);
    let frame = d.apps.frame_of(window).expect("the window's frame");
    let f = d.scene.local_rect(frame).expect("on screen");
    let corner = (f.x + f.w - 2.0, f.y + f.h - 2.0);
    let size = d.apps.size_of(window).expect("a size");
    let mut run = Run::new(d, &mut gpu, &a);
    run.frame(Some(Input::MotionTo { x: corner.0, y: corner.1 }));
    run.frame(Some(Input::Button { pressed: true }));
    assert_eq!(run.d.holding(), Some("resize"), "the press grabbed the corner");
    let mail = a.mail;
    let text_width = |d: &Desktop| {
        let kind = if mail { NodeKind::Html } else { NodeKind::TextArea };
        let area = d.scene.ids().find(|&id| d.scene.node(id).is_some_and(|n| n.kind == kind));
        d.scene.screen_rects()[&area.expect("the text area")].0.w
    };
    let before = text_width(&run.d);
    let mut narrowest = before;
    let frames: Vec<Frame> = (1..=a.frames)
        .map(|i| {
            let s = (i as f32 / a.frames as f32 * 2.0 * TAU).sin();
            let f = run.measured_frame(Input::MotionTo { x: corner.0 - 300.0 * s, y: corner.1 - 200.0 * s });
            narrowest = narrowest.min(text_width(&run.d));
            f
        })
        .collect();
    // The style editor's sheet is in the split's first pane, which keeps its share.
    let narrower = if a.real {
        300.0 * 0.62
    } else if a.mail {
        // The message is in the inner split's second pane.
        300.0 * 0.83 * 0.58
    } else {
        300.0
    };
    assert!(
        (before - narrowest - narrower).abs() < 2.0,
        "the text reflowed to the window: {before} -> {narrowest}"
    );
    let end = run.d.apps.size_of(window).expect("a size");
    assert!(
        end.0.abs_diff(size.0) <= 1 && end.1.abs_diff(size.1) <= 1,
        "two whole swings end at the start: {end:?}"
    );
    run.frame(Some(Input::Button { pressed: false }));
    report(resize_row, &frames);
    if let Some(g) = gpu.as_ref().filter(|g| g.buffered()) {
        println!("window buffers: {:.1} MB", g.buffer_bytes() as f64 / 1e6);
    }

    println!(
        "(milliseconds, median and 99th percentile; styles and layout: the part of desktop and draw list\n that went on them; widgets: of layout, all but html nodes' trees; styled, laid: mean nodes styled and laid out a frame;\n items: mean draw-list items drawn again a frame (not kept); redrew: mean share of the screen redrawn; full: full redraws;\n shade: mean times the quad and backdrop shaders ran per pixel redrawn, beneath the text)"
    );
}
