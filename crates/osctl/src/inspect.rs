//! `osctl inspect ...`: the layout inspector, from a terminal (over ssh to a
//! device, say).
//!
//! `windows` lists the app windows; `background` says what the desktop
//! background is and what animating it cost over the last second; `tree` prints a window's nodes, each with
//! where layout put it on screen and the props that shaped it; `at X Y` prints
//! the nodes under a point, outermost first; `overlay` turns the on-screen
//! overlay's parts on and off (as Ctrl+Alt+I, O and P do on the device); `lint`
//! looks for layout mistakes (see [`crate::lint`]) in one window or all of them.
//! `set NODE PROP=VALUE...` changes how one of an app's nodes looks while it runs
//! (`set 12 text=Hello icon=pause`), and `reset [NODE [PROP...]]` puts it back.
//! Add `--json yes` to `windows`, `tree`, `at` or `set` for the compositor's
//! answer as is, or to `lint` for its findings as JSON. `click`, `move`,
//! `type`, `key`, `scroll` and `drag` drive the desktop (see [`crate::drive`]).

use std::io::Write;

use bus_client::Client;
use protocol::Props;
use protocol::scene::{
    InspectAtParams, InspectAtResult, InspectBackgroundResult, InspectNode, InspectOverlayParams,
    InspectOverlayState, InspectRect, InspectResetParams, InspectResetResult, InspectSetParams,
    InspectTreeParams, InspectTreeResult, InspectWindow, InspectWindowsResult, SERVICE, method,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// What to do.
#[derive(Debug, PartialEq)]
pub enum Inspect {
    Windows {
        json: bool,
    },
    Background {
        json: bool,
    },
    Tree {
        params: InspectTreeParams,
        json: bool,
    },
    At {
        x: f32,
        y: f32,
        json: bool,
    },
    /// Change the overlay (nothing, to print what's on).
    Overlay(InspectOverlayParams),
    /// Look for layout mistakes in one window, or every window if none is picked.
    Lint {
        params: InspectTreeParams,
        json: bool,
    },
    /// Show props on one of an app's nodes, over its own.
    Set {
        params: InspectSetParams,
        json: bool,
    },
    /// Put back an app's own props.
    Reset(InspectResetParams),
    /// Click, type, scroll as a person would.
    Drive(crate::drive::Drive),
}

/// Props that shape layout, printed with each node.
const LAYOUT_PROPS: &[&str] = &[
    "w", "h", "x", "y", "grow", "min_w", "min_h", "max_w", "max_h", "padding", "gap", "align", "justify",
    "wrap", "columns", "ratio", "vertical", "clip", "hidden",
];
/// Props that say what a node shows, printed quoted.
const TEXT_PROPS: &[&str] = &["text", "label", "title", "placeholder", "name"];
/// Longest text printed for a node.
const MAX_TEXT: usize = 40;
/// Props `set` reads as JSON (`size=20`, `hidden=true`, `padding=[4,8]`); the
/// rest take what's after `=` as it is, so `text=42` is the text "42".
const JSON_PROPS: &[&str] = &[
    "hidden",
    "truncate",
    "wrap",
    "border_width",
    "radius",
    "size",
    "gap",
    "grow",
    "min_w",
    "min_h",
    "max_w",
    "max_h",
    "padding",
    "w",
    "h",
];

/// `osctl inspect SUB ARGS...`.
pub fn parse(sub: &str, positional: &[String], flags: &[(String, String)]) -> Result<Inspect, String> {
    let flag = |name: &str| flags.iter().find(|(f, _)| f == name).map(|(_, v)| v.as_str());
    let allowed = |names: &[&str]| match flags.iter().find(|(f, _)| !names.contains(&f.as_str())) {
        Some((f, _)) => Err(format!("inspect {sub} has no --{f}")),
        None => Ok(()),
    };
    let json = || match flag("json") {
        None | Some("no") => Ok(false),
        Some("yes") => Ok(true),
        Some(other) => Err(format!("--json takes yes or no, not {other}")),
    };
    if crate::drive::handles(sub) {
        return crate::drive::parse(sub, positional, flags).map(Inspect::Drive);
    }
    match sub {
        "windows" => {
            allowed(&["json"])?;
            if !positional.is_empty() {
                return Err("inspect windows takes no arguments".into());
            }
            Ok(Inspect::Windows { json: json()? })
        }
        "background" => {
            allowed(&["json"])?;
            if !positional.is_empty() {
                return Err("inspect background takes no arguments".into());
            }
            Ok(Inspect::Background { json: json()? })
        }
        "tree" | "lint" => {
            allowed(&["window", "app", "json"])?;
            if !positional.is_empty() {
                return Err(format!(
                    "inspect {sub} takes no arguments; pick a window with --window N or --app ID"
                ));
            }
            let window = flag("window")
                .map(|w| w.parse().map_err(|_| format!("--window must be a window number, not {w}")))
                .transpose()?;
            let app = flag("app").map(str::to_owned);
            if window.is_some() && app.is_some() {
                return Err("give --window or --app, not both".into());
            }
            let params = InspectTreeParams { window, app };
            Ok(if sub == "tree" {
                Inspect::Tree { params, json: json()? }
            } else {
                Inspect::Lint { params, json: json()? }
            })
        }
        "at" => {
            allowed(&["json"])?;
            let [x, y] = positional else { return Err("inspect at takes X and Y".into()) };
            let n = |s: &String| s.parse::<f32>().map_err(|_| format!("not a number: {s}"));
            Ok(Inspect::At { x: n(x)?, y: n(y)?, json: json()? })
        }
        "overlay" => {
            allowed(&[])?;
            overlay_params(positional).map(Inspect::Overlay)
        }
        "set" => {
            allowed(&["window", "app", "json"])?;
            let (window, app) = pick(flag("window"), flag("app"))?;
            let Some((node, assignments)) = positional.split_first() else {
                return Err("inspect set takes a node and PROP=VALUE pairs".into());
            };
            if assignments.is_empty() {
                return Err("inspect set takes PROP=VALUE pairs after the node".into());
            }
            let props = assignments.iter().map(|a| assignment(a)).collect::<Result<Props, _>>()?;
            Ok(Inspect::Set {
                params: InspectSetParams { window, app, node: node_id(node)?, props },
                json: json()?,
            })
        }
        "reset" => {
            allowed(&["window", "app"])?;
            let (window, app) = pick(flag("window"), flag("app"))?;
            let (node, props) = match positional.split_first() {
                Some((node, props)) => (Some(node_id(node)?), props.to_vec()),
                None => (None, Vec::new()),
            };
            Ok(Inspect::Reset(InspectResetParams { window, app, node, props }))
        }
        other => Err(format!("unknown inspect subcommand {other}")),
    }
}

/// `--window N` or `--app ID`, or neither for the frontmost window.
fn pick(window: Option<&str>, app: Option<&str>) -> Result<(Option<u64>, Option<String>), String> {
    let window = window
        .map(|w| w.parse().map_err(|_| format!("--window must be a window number, not {w}")))
        .transpose()?;
    if window.is_some() && app.is_some() {
        return Err("give --window or --app, not both".into());
    }
    Ok((window, app.map(str::to_owned)))
}

/// A node's number, as `inspect tree` prints it (`#12` or `12`).
fn node_id(s: &str) -> Result<u64, String> {
    s.trim_start_matches('#').parse().map_err(|_| format!("not a node number: {s}"))
}

/// `text=Hello` → ("text", "Hello"); `size=20` → ("size", 20); `icon=null` removes.
fn assignment(a: &str) -> Result<(String, Value), String> {
    let Some((k, v)) = a.split_once('=').filter(|(k, _)| !k.is_empty()) else {
        return Err(format!("expected PROP=VALUE, not {a}"));
    };
    let value = if v == "null" {
        Value::Null
    } else if JSON_PROPS.contains(&k) {
        // `w=fill` and `w=50%` aren't JSON; they stay text.
        serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.to_owned()))
    } else {
        Value::String(v.to_owned())
    };
    Ok((k.to_owned(), value))
}

/// `off`, or pairs of a part (`hover`, `outlines`, `flash`) and `on` or `off`.
fn overlay_params(args: &[String]) -> Result<InspectOverlayParams, String> {
    if let [only] = args
        && only == "off"
    {
        return Ok(InspectOverlayParams { hover: Some(false), outlines: Some(false), flash: Some(false) });
    }
    if !args.len().is_multiple_of(2) {
        return Err("inspect overlay takes off, or parts each followed by on or off".into());
    }
    let mut p = InspectOverlayParams::default();
    for pair in args.chunks(2) {
        let on = match pair[1].as_str() {
            "on" => true,
            "off" => false,
            other => return Err(format!("{} takes on or off, not {other}", pair[0])),
        };
        match pair[0].as_str() {
            "hover" => p.hover = Some(on),
            "outlines" => p.outlines = Some(on),
            "flash" => p.flash = Some(on),
            other => return Err(format!("no overlay part {other}: hover, outlines or flash")),
        }
    }
    Ok(p)
}

/// The background in a line, as the Inspector shows it: `snow · 15 of 15 fps ·
/// 31.0 ms each · 46% of the time`, or why it's paused, or just its kind for one
/// that doesn't move.
fn background_line(b: &InspectBackgroundResult) -> String {
    let line = moving_line(b);
    match &b.settled {
        Some(s) => format!(
            "{line} · snow on {} window{}, {:.0} px² in all, {:.1} px at most",
            s.windows,
            if s.windows == 1 { "" } else { "s" },
            s.area,
            s.deepest
        ),
        None => line,
    }
}

/// The background's kind and what moving it costs, or why it's paused.
fn moving_line(b: &InspectBackgroundResult) -> String {
    let Some(rate) = b.rate else { return b.kind.clone() };
    if let Some(why) = &b.paused {
        return format!("{} · paused: {why}", b.kind);
    }
    let rate = rate.round();
    if b.frames == 0 {
        return format!("{} · 0 of {rate} fps", b.kind);
    }
    format!(
        "{} · {} of {rate} fps · {:.1} ms each · {}% of the time",
        b.kind,
        b.frames,
        b.frame_ms,
        (b.share * 100.0).round()
    )
}

pub async fn run(bus: &Client, what: Inspect, out: &mut impl Write) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    match what {
        Inspect::Windows { json } => {
            let v = call(bus, method::INSPECT_WINDOWS, Value::Null).await?;
            if json {
                return writeln!(out, "{}", pretty(&v)).map_err(w);
            }
            let r: InspectWindowsResult = decode(v)?;
            if r.windows.is_empty() {
                writeln!(out, "no windows").map_err(w)?;
            }
            for win in &r.windows {
                writeln!(out, "{}", window_line(win)).map_err(w)?;
            }
        }
        Inspect::Background { json } => {
            let v = call(bus, method::INSPECT_BACKGROUND, Value::Null).await?;
            if json {
                return writeln!(out, "{}", pretty(&v)).map_err(w);
            }
            let r: InspectBackgroundResult = decode(v)?;
            writeln!(out, "{}", background_line(&r)).map_err(w)?;
        }
        Inspect::Tree { params, json } => {
            let v =
                call(bus, method::INSPECT_TREE, serde_json::to_value(params).expect("serializes")).await?;
            if json {
                return writeln!(out, "{}", pretty(&v)).map_err(w);
            }
            let r: InspectTreeResult = decode(v)?;
            write!(out, "{}", format_tree(&r)).map_err(w)?;
        }
        Inspect::At { x, y, json } => {
            let v = call(
                bus,
                method::INSPECT_AT,
                serde_json::to_value(InspectAtParams { x, y }).expect("serializes"),
            )
            .await?;
            if json {
                return writeln!(out, "{}", pretty(&v)).map_err(w);
            }
            let r: InspectAtResult = decode(v)?;
            write!(out, "{}", format_path(&r)).map_err(w)?;
        }
        Inspect::Overlay(p) => {
            let v = call(bus, method::INSPECT_OVERLAY, serde_json::to_value(p).expect("serializes")).await?;
            let s: InspectOverlayState = decode(v)?;
            let on = |b: bool| if b { "on" } else { "off" };
            writeln!(out, "hover {}, outlines {}, flash {}", on(s.hover), on(s.outlines), on(s.flash))
                .map_err(w)?;
        }
        Inspect::Lint { params, json } => return lint(bus, params, json, out).await,
        Inspect::Drive(d) => {
            let said = crate::drive::run(bus, d).await?;
            writeln!(out, "{said}").map_err(w)?;
        }
        Inspect::Set { params, json } => {
            let v = call(bus, method::INSPECT_SET, serde_json::to_value(params).expect("serializes")).await?;
            if json {
                return writeln!(out, "{}", pretty(&v)).map_err(w);
            }
            let node: InspectNode = decode(v)?;
            writeln!(out, "{}", node_line(&node, None)).map_err(w)?;
        }
        Inspect::Reset(params) => {
            let v =
                call(bus, method::INSPECT_RESET, serde_json::to_value(params).expect("serializes")).await?;
            let r: InspectResetResult = decode(v)?;
            match r.reset {
                0 => writeln!(out, "nothing to reset"),
                1 => writeln!(out, "reset 1 prop"),
                n => writeln!(out, "reset {n} props"),
            }
            .map_err(w)?;
        }
    }
    Ok(())
}

/// Lint the window `params` picks, or every window if it picks none. Fails, after
/// printing them, if there were warnings, so a script can tell.
async fn lint(
    bus: &Client,
    params: InspectTreeParams,
    json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let w = |e: std::io::Error| e.to_string();
    let picks: Vec<InspectTreeParams> = if params.window.is_none() && params.app.is_none() {
        let r: InspectWindowsResult = decode(call(bus, method::INSPECT_WINDOWS, Value::Null).await?)?;
        r.windows.iter().map(|win| InspectTreeParams { window: Some(win.window), app: None }).collect()
    } else {
        vec![params]
    };
    let mut warnings = 0;
    let mut all = Vec::new();
    for p in picks {
        let tree: InspectTreeResult =
            decode(call(bus, method::INSPECT_TREE, serde_json::to_value(p).expect("serializes")).await?)?;
        let findings = crate::lint::lint(&tree);
        warnings += findings.iter().filter(|f| f.level == crate::lint::Level::Warning).count();
        if json {
            all.push(serde_json::json!({ "window": tree.window, "findings": findings }));
            continue;
        }
        writeln!(out, "{}", window_line(&tree.window)).map_err(w)?;
        if findings.is_empty() {
            writeln!(out, "  no problems found").map_err(w)?;
        }
        write!(out, "{}", crate::lint::format(&findings)).map_err(w)?;
    }
    if json {
        writeln!(out, "{}", pretty(&Value::Array(all))).map_err(w)?;
    }
    match warnings {
        0 => Ok(()),
        1 => Err("1 layout warning".into()),
        n => Err(format!("{n} layout warnings")),
    }
}

async fn call(bus: &Client, method: &str, params: Value) -> Result<Value, String> {
    bus.request(SERVICE, method, params).await.map_err(|e| e.to_string())
}

fn decode<T: DeserializeOwned>(v: Value) -> Result<T, String> {
    serde_json::from_value(v).map_err(|e| format!("the compositor answered oddly: {e}"))
}

fn pretty(v: &Value) -> String {
    serde_json::to_string_pretty(v).expect("serializes")
}

/// `window 3 "Music" (org.moxon-os.music) 0,30 1280×760, workspace 1, active;
/// 412 nodes, buffer 8.0 MB, images 1.2 MB` (bytes left out where there are none,
/// and all of it from a compositor that doesn't count: a window has a node at least).
fn window_line(w: &InspectWindow) -> String {
    let owner = w.owner.as_deref().map(|o| format!(" ({o})")).unwrap_or_default();
    let active = if w.active { ", active" } else { "" };
    let line = format!(
        "window {} {:?}{owner} {}, workspace {}{active}",
        w.window,
        w.title,
        rect(&w.rect),
        w.workspace
    );
    let m = &w.memory;
    if m.nodes == 0 {
        return line;
    }
    let mut memory = format!("{} nodes", m.nodes);
    for (name, n) in [("buffer", m.buffer), ("images", m.images), ("surfaces", m.surfaces)] {
        if n > 0 {
            memory.push_str(&format!(", {name} {}", bytes(n)));
        }
    }
    format!("{line}; {memory}")
}

/// `0 B`, `512 B`, `1.5 KB`, `12 MB`: as the Monitor app shows bytes.
fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    match i {
        0 => format!("{n} B"),
        _ if v < 10.0 => format!("{v:.1} {}", UNITS[i]),
        _ => format!("{} {}", v.round(), UNITS[i]),
    }
}

/// `X,Y W×H`, in whole pixels unless they aren't.
fn rect(r: &InspectRect) -> String {
    let n = |v: f32| if v.fract() == 0.0 { format!("{v}") } else { format!("{v:.1}") };
    format!("{},{} {}×{}", n(r.x), n(r.y), n(r.w), n(r.h))
}

/// A window's tree, one node a line, drawn as a tree.
pub fn format_tree(r: &InspectTreeResult) -> String {
    let mut s = format!("{}\n", window_line(&r.window));
    s.push_str(&node_line(&r.root, None));
    s.push('\n');
    branches(&r.root, "", &mut s);
    if r.omitted > 0 {
        s.push_str(&format!("… and {} more nodes not shown\n", r.omitted));
    }
    s
}

fn branches(parent: &InspectNode, prefix: &str, s: &mut String) {
    for (i, child) in parent.children.iter().enumerate() {
        let last = i + 1 == parent.children.len();
        let line = node_line(child, debug_name(parent));
        s.push_str(&format!("{prefix}{}{line}\n", if last { "└─ " } else { "├─ " }));
        let deeper = format!("{prefix}{}", if last { "   " } else { "│  " });
        branches(child, &deeper, s);
    }
}

/// The nodes under a point, outermost first, one a line, indented.
pub fn format_path(r: &InspectAtResult) -> String {
    let mut s = match &r.window {
        Some(w) => format!("{}\n", window_line(w)),
        None if r.path.is_empty() => "nothing there\n".to_owned(),
        None => String::new(),
    };
    for (depth, node) in r.path.iter().enumerate() {
        let parent = depth.checked_sub(1).and_then(|i| debug_name(&r.path[i]));
        s.push_str(&format!("{}{}\n", "  ".repeat(depth), node_line(node, parent)));
    }
    s
}

/// The name the SDK gave a node: the app function that made it (its `debug` prop).
fn debug_name(n: &InspectNode) -> Option<&str> {
    n.props.get("debug").and_then(Value::as_str)
}

/// `noteRow: label #4 "Groceries"`: a node on its own, for a message about it.
pub fn node_ref(n: &InspectNode) -> String {
    let mut s = kind_and_id(n, None);
    s.push_str(&shown_text(n));
    s
}

/// `button #4`, after the node's debug name unless it's `parent_name`.
fn kind_and_id(n: &InspectNode, parent_name: Option<&str>) -> String {
    let kind =
        serde_json::to_value(n.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let id = if n.system { format!("sys {}", n.id) } else { format!("#{}", n.id) };
    match debug_name(n) {
        Some(name) if Some(name) != parent_name => format!("{name}: {kind} {id}"),
        _ => format!("{kind} {id}"),
    }
}

/// ` "Play"`: what the node shows, quoted and cut short, or nothing.
fn shown_text(n: &InspectNode) -> String {
    let Some(text) = TEXT_PROPS.iter().find_map(|k| n.props.get(*k).and_then(Value::as_str)) else {
        return String::new();
    };
    let short: String = text.chars().take(MAX_TEXT).collect();
    let more = if text.chars().count() > MAX_TEXT { "…" } else { "" };
    format!(" {:?}", format!("{short}{more}"))
}

/// `button #4 "Play"  8,6 72×32  .primary  grow=1`, and whether it's drawn. A node
/// whose debug name differs from its parent's starts with it (`threadRow: hstack #9`),
/// so each name marks where the nodes an app function made begin.
pub fn node_line(n: &InspectNode, parent_name: Option<&str>) -> String {
    let mut line = kind_and_id(n, parent_name);
    line.push_str(&shown_text(n));
    match &n.rect {
        Some(r) => line.push_str(&format!("  {}", rect(r))),
        None => line.push_str("  (not drawn)"),
    }
    if let (Some(r), Some(c)) = (&n.rect, &n.clip) {
        let (x0, y0) = (r.x.max(c.x), r.y.max(c.y));
        let (x1, y1) = ((r.x + r.w).min(c.x + c.w), (r.y + r.h).min(c.y + c.h));
        if x1 <= x0 || y1 <= y0 {
            line.push_str(" (clipped away)");
        } else if x0 > r.x || y0 > r.y || x1 < r.x + r.w || y1 < r.y + r.h {
            line.push_str(" (partly clipped)");
        }
    }
    if let Some(class) = n.props.get("class").and_then(Value::as_str) {
        line.push(' ');
        for c in class.split_whitespace() {
            line.push_str(&format!(" .{c}"));
        }
    }
    let layout: Vec<String> =
        LAYOUT_PROPS.iter().filter_map(|k| n.props.get(*k).map(|v| format!("{k}={}", compact(v)))).collect();
    if !layout.is_empty() {
        line.push_str(&format!("  {}", layout.join(" ")));
    }
    if !n.overridden.is_empty() {
        let edits: Vec<String> = n
            .overridden
            .iter()
            .map(|(k, own)| {
                let now = n.props.get(k).map_or("none".to_owned(), short_value);
                let was = if own.is_null() { "none".to_owned() } else { short_value(own) };
                format!("{k}={now} (was {was})")
            })
            .collect();
        line.push_str(&format!("  edited: {}", edits.join(", ")));
    }
    line
}

/// A prop's value for `edited:`, strings quoted and cut short.
fn short_value(v: &Value) -> String {
    match v {
        Value::String(s) if s.chars().count() > MAX_TEXT => {
            format!("{:?}", format!("{}…", s.chars().take(MAX_TEXT).collect::<String>()))
        }
        Value::String(s) => format!("{s:?}"),
        other => other.to_string(),
    }
}

/// A prop's value, short: strings without quotes, the rest as JSON.
fn compact(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn a_window_line_says_what_the_window_takes() {
        let mut w = InspectWindow {
            window: 3,
            owner: Some("org.moxon-os.music".into()),
            title: "Music".into(),
            rect: InspectRect { x: 0.0, y: 30.0, w: 1280.0, h: 760.0 },
            workspace: 1,
            active: true,
            memory: protocol::scene::InspectMemory { nodes: 412, buffer: 8 << 20, images: 1536, surfaces: 0 },
        };
        assert_eq!(
            window_line(&w),
            "window 3 \"Music\" (org.moxon-os.music) 0,30 1280×760, workspace 1, active; 412 nodes, buffer 8.0 MB, images 1.5 KB"
        );
        w.memory = Default::default();
        assert!(window_line(&w).ends_with("workspace 1, active"), "not counted: nothing said");
        assert_eq!(
            [bytes(0), bytes(1023), bytes(10 << 20), bytes(12_345_678)],
            ["0 B", "1023 B", "10 MB", "12 MB"]
        );
    }

    #[test]
    fn a_background_line_says_what_it_costs_or_why_it_paused() {
        let snow = InspectBackgroundResult {
            kind: "snow".into(),
            rate: Some(15.2),
            paused: None,
            frames: 15,
            frame_ms: 31.04,
            share: 0.4656,
            settled: None,
        };
        assert_eq!(background_line(&snow), "snow · 15 of 15 fps · 31.0 ms each · 47% of the time");
        let paused =
            InspectBackgroundResult { paused: Some("windows cover the desktop".into()), ..snow.clone() };
        assert_eq!(background_line(&paused), "snow · paused: windows cover the desktop");
        let idle = InspectBackgroundResult { frames: 0, frame_ms: 0.0, share: 0.0, ..snow.clone() };
        assert_eq!(background_line(&idle), "snow · 0 of 15 fps");
        let theme = InspectBackgroundResult { kind: "theme".into(), ..Default::default() };
        assert_eq!(background_line(&theme), "theme");
        let settled = InspectBackgroundResult {
            settled: Some(protocol::scene::SettledSnow { windows: 2, area: 5321.4, deepest: 7.26 }),
            ..paused.clone()
        };
        assert_eq!(
            background_line(&settled),
            "snow · paused: windows cover the desktop · snow on 2 windows, 5321 px² in all, 7.3 px at most"
        );
        assert_eq!(parse("background", &[], &[]).unwrap(), Inspect::Background { json: false });
        assert!(parse("background", &args("1"), &[]).is_err());
    }

    #[test]
    fn overlay_takes_off_or_parts_with_on_or_off() {
        assert_eq!(
            parse("overlay", &args("off"), &[]).unwrap(),
            Inspect::Overlay(InspectOverlayParams {
                hover: Some(false),
                outlines: Some(false),
                flash: Some(false)
            })
        );
        assert_eq!(
            parse("overlay", &args("hover on flash off"), &[]).unwrap(),
            Inspect::Overlay(InspectOverlayParams { hover: Some(true), outlines: None, flash: Some(false) })
        );
        assert_eq!(parse("overlay", &[], &[]).unwrap(), Inspect::Overlay(InspectOverlayParams::default()));
        assert!(parse("overlay", &args("hover"), &[]).is_err());
        assert!(parse("overlay", &args("hover maybe"), &[]).is_err());
        assert!(parse("overlay", &args("glow on"), &[]).is_err());
    }

    #[test]
    fn tree_picks_a_window_by_number_or_app_and_at_takes_a_point() {
        let flags = |pairs: &[(&str, &str)]| -> Vec<(String, String)> {
            pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        assert_eq!(
            parse("tree", &[], &flags(&[("window", "3")])).unwrap(),
            Inspect::Tree { params: InspectTreeParams { window: Some(3), app: None }, json: false }
        );
        assert_eq!(
            parse("tree", &[], &flags(&[("app", "org.moxon-os.music"), ("json", "yes")])).unwrap(),
            Inspect::Tree {
                params: InspectTreeParams { window: None, app: Some("org.moxon-os.music".into()) },
                json: true
            }
        );
        assert!(parse("tree", &[], &flags(&[("window", "3"), ("app", "x.y")])).is_err());
        // lint takes the same picks; none means every window.
        assert_eq!(
            parse("lint", &[], &[]).unwrap(),
            Inspect::Lint { params: InspectTreeParams { window: None, app: None }, json: false }
        );
        assert_eq!(
            parse("lint", &[], &flags(&[("window", "2"), ("json", "yes")])).unwrap(),
            Inspect::Lint { params: InspectTreeParams { window: Some(2), app: None }, json: true }
        );
        assert!(parse("lint", &args("2"), &[]).is_err());
        assert!(parse("tree", &[], &flags(&[("window", "three")])).is_err());
        assert_eq!(
            parse("at", &args("10 20.5"), &[]).unwrap(),
            Inspect::At { x: 10.0, y: 20.5, json: false }
        );
        assert!(parse("at", &args("10"), &[]).is_err());
        assert!(parse("windows", &[], &flags(&[("app", "x")])).is_err());
    }

    #[test]
    fn set_takes_a_node_and_props_reading_numbers_only_where_props_are_numbers() {
        let flags = vec![("app".to_owned(), "org.moxon-os.music".to_owned())];
        let Inspect::Set { params, json } = parse(
            "set",
            &args("#12 text=42 icon=pause size=20 hidden=true w=fill padding=[4,8] label=null"),
            &flags,
        )
        .unwrap() else {
            panic!()
        };
        assert!(!json);
        assert_eq!(
            (params.window, params.app.as_deref(), params.node),
            (None, Some("org.moxon-os.music"), 12)
        );
        assert_eq!(
            Value::Object(params.props),
            json!({"text": "42", "icon": "pause", "size": 20, "hidden": true, "w": "fill",
                   "padding": [4, 8], "label": null})
        );
        // Text keeps its spaces and equals signs when quoted as one argument.
        let Inspect::Set { params, .. } = parse("set", &["3".into(), "text=a = b".into()], &[]).unwrap()
        else {
            panic!()
        };
        assert_eq!(params.props["text"], "a = b");
        assert!(parse("set", &args("3"), &[]).is_err(), "nothing to set");
        assert!(parse("set", &[], &[]).is_err());
        assert!(parse("set", &args("three text=x"), &[]).is_err());
        assert!(parse("set", &args("3 text"), &[]).is_err());
        assert!(parse("set", &args("3 =x"), &[]).is_err());
    }

    #[test]
    fn reset_takes_a_node_and_props_or_nothing_for_the_whole_window() {
        assert_eq!(
            parse("reset", &[], &[]).unwrap(),
            Inspect::Reset(InspectResetParams { window: None, app: None, node: None, props: vec![] })
        );
        let flags = vec![("window".to_owned(), "4".to_owned())];
        assert_eq!(
            parse("reset", &args("12 text icon"), &flags).unwrap(),
            Inspect::Reset(InspectResetParams {
                window: Some(4),
                app: None,
                node: Some(12),
                props: vec!["text".into(), "icon".into()]
            })
        );
        assert!(parse("reset", &[], &[("json".into(), "yes".into())]).is_err());
    }

    #[test]
    fn an_edited_node_says_what_it_shows_now_and_what_the_app_had() {
        let node: InspectNode = serde_json::from_value(json!({
            "id": 3, "type": "button", "props": {"label": "Store", "icon": "save"},
            "overridden": {"label": "Save", "icon": null},
            "rect": {"x": 0, "y": 0, "w": 80, "h": 32},
            "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400}
        }))
        .unwrap();
        assert_eq!(
            node_line(&node, None),
            r#"button #3 "Store"  0,0 80×32  edited: icon="save" (was none), label="Store" (was "Save")"#
        );
    }

    #[test]
    fn a_tree_prints_as_a_tree_with_sizes_classes_layout_props_and_clipping() {
        let r: InspectTreeResult = serde_json::from_value(json!({
            "window": {"window": 2, "owner": "org.moxon-os.notes", "title": "Notes",
                       "rect": {"x": 10, "y": 40, "w": 400, "h": 300}, "workspace": 1, "active": true},
            "root": {
                "id": 1, "type": "vstack", "props": {"padding": 12, "gap": 8},
                "rect": {"x": 10, "y": 72, "w": 400, "h": 268},
                "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400},
                "children": [
                    {"id": 2, "type": "button", "props": {"label": "Save", "class": "primary wide"},
                     "rect": {"x": 22, "y": 84, "w": 72.5, "h": 32},
                     "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400}},
                    {"id": 3, "type": "scroll", "props": {"grow": 1},
                     "rect": {"x": 22, "y": 124, "w": 376, "h": 204},
                     "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400},
                     "children": [
                        {"id": 4, "type": "label", "props": {"text": "far down"},
                         "rect": {"x": 22, "y": 900, "w": 100, "h": 20},
                         "clip": {"x": 22, "y": 124, "w": 376, "h": 204},
                         "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400}},
                        {"id": 5, "type": "label", "props": {"text": "hidden", "hidden": true},
                         "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400}}
                     ]}
                ]
            },
            "omitted": 7
        }))
        .unwrap();
        assert_eq!(
            format_tree(&r),
            "window 2 \"Notes\" (org.moxon-os.notes) 10,40 400×300, workspace 1, active\n\
             vstack #1  10,72 400×268  padding=12 gap=8\n\
             ├─ button #2 \"Save\"  22,84 72.5×32  .primary .wide\n\
             └─ scroll #3  22,124 376×204  grow=1\n\
             \x20  ├─ label #4 \"far down\"  22,900 100×20 (clipped away)\n\
             \x20  └─ label #5 \"hidden\"  (not drawn)  hidden=true\n\
             … and 7 more nodes not shown\n"
        );
    }

    #[test]
    fn a_debug_name_shows_where_it_changes_from_the_parents() {
        let node = |id: u64, kind: &str, debug: Option<&str>, children: Vec<Value>| {
            let mut props = json!({});
            if let Some(d) = debug {
                props["debug"] = json!(d);
            }
            json!({"id": id, "type": kind, "props": props, "rect": {"x": 0, "y": 0, "w": 10, "h": 10},
                   "style": {"color": "#000000ff", "font_family": ["Inter"], "font_size": 14, "font_weight": 400},
                   "children": children})
        };
        let row = |id: u64| {
            node(id, "hstack", Some("noteRow"), vec![node(id + 1, "label", Some("noteRow"), vec![])])
        };
        let r: InspectTreeResult = serde_json::from_value(json!({
            "window": {"window": 2, "title": "Notes", "rect": {"x": 0, "y": 0, "w": 10, "h": 10},
                       "workspace": 1, "active": false},
            "root": node(1, "vstack", None, vec![
                node(2, "vstack", Some("noteList"), vec![row(3), row(5)]),
                node(7, "button", Some("Footer"), vec![]),
            ]),
            "omitted": 0
        }))
        .unwrap();
        assert_eq!(
            format_tree(&r),
            "window 2 \"Notes\" 0,0 10×10, workspace 1\n\
             vstack #1  0,0 10×10\n\
             ├─ noteList: vstack #2  0,0 10×10\n\
             │  ├─ noteRow: hstack #3  0,0 10×10\n\
             │  │  └─ label #4  0,0 10×10\n\
             │  └─ noteRow: hstack #5  0,0 10×10\n\
             │     └─ label #6  0,0 10×10\n\
             └─ Footer: button #7  0,0 10×10\n"
        );
        let at: InspectAtResult = serde_json::from_value(json!({
            "window": null,
            "path": [node(2, "vstack", Some("noteList"), vec![]), row(3), node(4, "label", Some("noteRow"), vec![])]
        }))
        .unwrap();
        assert_eq!(
            format_path(&at),
            "noteList: vstack #2  0,0 10×10\n  noteRow: hstack #3  0,0 10×10\n    label #4  0,0 10×10\n"
        );
    }
}
