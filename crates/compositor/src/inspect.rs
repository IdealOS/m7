//! The layout inspector: what tools see of a window's nodes, and the overlay that
//! shows layout on screen.
//!
//! Layout happens here, in the compositor, so every node's rectangle, clip and
//! computed style is already at hand: [`tree`] and [`path_at`] describe them for
//! the `inspect_*` bus methods, which only tools may call (a window's props hold
//! what's in it, mail and all).
//!
//! The overlay is drawn as one extra layer on top of the draw list, not as scene
//! nodes, so it never needs layout, never takes a click and never shows up in
//! what it inspects. It has three parts, each toggled on its own:
//!
//! - **hover**: the node under the pointer, boxed the way browsers' developer tools
//!   do it (padding green, gaps between a stack's children purple, content blue),
//!   its parent outlined, and a label with its type, id, size and classes;
//! - **outlines**: a hairline around every node of the frontmost window, coloured by
//!   depth, which shows the structure of a layout at a glance;
//! - **flash**: each part of the screen that's redrawn is tinted for a moment,
//!   found by comparing each frame's draw list with the last, as damage tracking
//!   does, so a node that redraws when nothing changed stands out.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use protocol::scene::{
    InspectNode, InspectOverlayParams, InspectOverlayState, InspectRect, InspectSize, InspectStyle,
    InspectWindow, MAX_INSPECT_NODES,
};
use protocol::{NodeId, NodeKind, Props};
use serde_json::{Value, json};

use crate::apps::Apps;
use crate::layout::Layout;
use crate::scene::{DrawList, Layer, Node, QuadItem, ROOT, Rect, Rgba, Scene};
use crate::style::{Font, Style};

/// The overlay layer's key, and the ids of its text; no scene node has them.
pub const OVERLAY: NodeId = 1 << 41;
/// Props' strings longer than this are cut short in what tools see.
const MAX_STRING: usize = 200;
/// Props' lists longer than this are cut short too (a graph's values).
const MAX_LIST: usize = 50;
/// Most nodes outlined at once.
const MAX_OUTLINES: usize = 5_000;
/// Most rectangles one frame's redraw flashes.
const MAX_FLASHES: usize = 64;
/// How long a redrawn part of the screen stays tinted.
const FLASH_FOR: Duration = Duration::from_millis(300);
/// The label's text size and padding.
const LABEL_SIZE: f32 = 12.0;
const LABEL_PAD: f32 = 6.0;
const LABEL_H: f32 = 20.0;

/// Colours, as browsers' developer tools use them.
const CONTENT: Rgba = Rgba([111, 168, 220, 102]);
const PADDING: Rgba = Rgba([147, 196, 125, 115]);
const GAP: Rgba = Rgba([194, 123, 160, 102]);
const EDGE: Rgba = Rgba([246, 178, 107, 255]);
/// The edge of the node chosen in the Inspector (`inspect_highlight`).
const CHOSEN: Rgba = Rgba([59, 130, 246, 255]);
const CHOSEN_WIDTH: f32 = 2.0;
const PARENT: Rgba = Rgba([246, 178, 107, 128]);
pub(crate) const FLASH_FILL: Rgba = Rgba([255, 0, 255, 38]);
const FLASH_EDGE: Rgba = Rgba([255, 0, 255, 179]);
const LABEL_BG: Rgba = Rgba([24, 24, 27, 235]);
/// Outlines by depth: red, amber, green, cyan, blue, violet, then round again.
const DEPTHS: [Rgba; 6] = [
    Rgba([239, 68, 68, 204]),
    Rgba([245, 158, 11, 204]),
    Rgba([34, 197, 94, 204]),
    Rgba([6, 182, 212, 204]),
    Rgba([59, 130, 246, 204]),
    Rgba([168, 85, 247, 204]),
];

/// The overlay's state: which parts are on, and what they're showing.
#[derive(Debug, Default)]
pub struct Inspector {
    pub state: InspectOverlayState,
    /// The node the hover box is on.
    pub target: Option<NodeId>,
    /// The node `inspect_highlight` boxes, whatever parts are on.
    pub chosen: Option<NodeId>,
    /// Redrawn rectangles still tinted, and when each stops being.
    flashes: Vec<(Rect, Instant)>,
    /// The last frame's draw list, without the overlay, to find what the next
    /// one redraws.
    last: Option<DrawList>,
}

impl Inspector {
    /// Whether any part of the overlay is on.
    pub fn active(&self) -> bool {
        self.state.hover || self.state.outlines || self.state.flash || self.chosen.is_some()
    }

    /// Turn parts on or off; those `p` leaves out stay as they are.
    pub fn set(&mut self, p: InspectOverlayParams) {
        let s = &mut self.state;
        s.hover = p.hover.unwrap_or(s.hover);
        s.outlines = p.outlines.unwrap_or(s.outlines);
        s.flash = p.flash.unwrap_or(s.flash);
        if !s.hover {
            self.target = None;
        }
        if !s.flash {
            self.flashes.clear();
            self.last = None;
        }
    }

    /// Note what frame `list` (without the overlay) redraws since the last one,
    /// for flashing.
    pub fn note_frame(&mut self, list: &DrawList, now: Instant) {
        if !self.state.flash {
            return;
        }
        if let Some(rects) = self.last.as_ref().and_then(|last| crate::damage::diff(last, list)) {
            let until = now + FLASH_FOR;
            let fresh = rects.into_iter().filter(|r| !r.is_empty()).take(MAX_FLASHES);
            self.flashes.extend(fresh.map(|r| (r, until)));
        }
        self.last = Some(list.clone());
    }

    /// Drop flashes that are over. Returns whether any were, so the screen changes.
    pub fn tick(&mut self, now: Instant) -> bool {
        let before = self.flashes.len();
        self.flashes.retain(|&(_, until)| until > now);
        self.flashes.len() != before
    }

    /// When the next flash is over, if one is showing.
    pub fn next_wake(&self) -> Option<Instant> {
        self.flashes.iter().map(|&(_, until)| until).min()
    }

    /// The overlay as a layer to draw over everything: the outlines of `outline`
    /// (a window's content area) and what's in it, the hover box, the flashes and
    /// a line saying what's on, for a `screen`-sized display. `measure` gives a
    /// text's width in a font.
    pub fn layer(
        &self,
        scene: &Scene,
        apps: &Apps,
        outline: Option<NodeId>,
        screen: (f32, f32),
        measure: &mut dyn FnMut(&str, &Font) -> f32,
    ) -> Layer {
        let mut layer = Layer { key: (OVERLAY, 0), ..Layer::default() };
        let rects = scene.screen_rects();
        if self.state.outlines
            && let Some(root) = outline
        {
            outlines(scene, root, &mut layer);
        }
        let style = scene.style(ROOT);
        let font = crate::draw::text_font(&style, &props(json!({"size": LABEL_SIZE})));
        let mut measure = |text: &str| measure(text, &font).ceil() + 2.0 * LABEL_PAD;
        let mut texts = Vec::new();
        if self.state.hover
            && let Some(target) = self.target
            && let Some(&(rect, _)) = rects.get(&target)
        {
            hover_box(scene, target, rect, &rects, &mut layer);
            texts.push(Label::near(label_text(scene, apps, target, rect), rect, screen, &mut measure));
        }
        // The node chosen in the Inspector: its box model and label (once, if the
        // hover box is on it already), edged in blue.
        if let Some(chosen) = self.chosen
            && let Some(&(rect, _)) = rects.get(&chosen)
        {
            if !(self.state.hover && self.target == Some(chosen)) {
                hover_box(scene, chosen, rect, &rects, &mut layer);
                texts.push(Label::near(label_text(scene, apps, chosen, rect), rect, screen, &mut measure));
            }
            layer.quads.push(quad(rect, Rgba::TRANSPARENT, CHOSEN, CHOSEN_WIDTH));
        }
        for &(r, _) in &self.flashes {
            layer.quads.push(quad(r, FLASH_FILL, FLASH_EDGE, 1.0));
        }
        // What's on, unless it's only the chosen node's box.
        if self.state.hover || self.state.outlines || self.state.flash {
            texts.push(Label::corner(self.state, screen, &mut measure));
        }
        for (i, label) in texts.into_iter().enumerate() {
            layer.quads.push(QuadItem { radius: 4.0, ..quad(label.rect, LABEL_BG, Rgba::TRANSPARENT, 0.0) });
            let text = Node {
                kind: NodeKind::Text,
                props: props(json!({"text": label.text, "size": LABEL_SIZE, "color": "#f4f4f5"})),
                children: Vec::new(),
                parent: None,
            };
            let at = Rect {
                x: label.rect.x + LABEL_PAD,
                y: label.rect.y + (LABEL_H - LABEL_SIZE * 1.3) / 2.0,
                w: label.rect.w - LABEL_PAD,
                h: LABEL_SIZE * 1.3,
            };
            crate::draw::draw(OVERLAY + 1 + i as NodeId, &text, at, Rect::INFINITE, &style, None, &mut layer);
        }
        layer
    }
}

/// The innermost node drawn at (`x`, `y`), in the topmost root child that has one
/// there (a window, the top bar, a menu), going by where things are drawn and
/// what's clipped.
pub fn node_at(scene: &Scene, x: f32, y: f32) -> Option<NodeId> {
    scene.top_level().iter().rev().find_map(|&top| {
        scene
            .paint_order(top)
            .into_iter()
            .rev()
            .find(|(_, rect, clip)| rect.intersect(clip).contains(x, y))
            .map(|(id, ..)| id)
    })
}

/// What the hover box shows at (`x`, `y`): the node there, unless it covers the
/// whole `screen` (the desktop's backdrop), which would tint everything.
pub fn hover_target(scene: &Scene, x: f32, y: f32, screen: (f32, f32)) -> Option<NodeId> {
    let node = node_at(scene, x, y)?;
    let (rect, _) = *scene.screen_rects().get(&node)?;
    let whole = rect.x <= 0.0 && rect.y <= 0.0 && rect.x + rect.w >= screen.0 && rect.y + rect.h >= screen.1;
    (!whole).then_some(node)
}

/// `node`'s ancestors and itself, outermost first, up to its root child.
pub fn path_to(scene: &Scene, node: NodeId) -> Vec<NodeId> {
    let mut path = vec![node];
    let mut at = node;
    while let Some(p) = scene.parent(at).filter(|&p| p != ROOT) {
        path.push(p);
        at = p;
    }
    path.reverse();
    path
}

/// The window scene node `node` is in (by its frame), if it's in one.
pub fn window_of(scene: &Scene, apps: &Apps, node: NodeId) -> Option<u64> {
    let top = path_to(scene, node).first().copied()?;
    apps.window_of(top)
}

/// What the inspector says about window `window`. `active` is the frontmost
/// window's frame.
pub fn window_info(scene: &Scene, apps: &Apps, window: u64, active: Option<NodeId>) -> Option<InspectWindow> {
    let frame = apps.frame_of(window)?;
    let p = &scene.node(frame)?.props;
    let rect = scene.screen_rects().get(&frame).map(|r| r.0).or_else(|| scene.local_rect(frame))?;
    Some(InspectWindow {
        window,
        owner: apps.window_owner(window),
        title: p.get("title").and_then(Value::as_str).unwrap_or("Window").to_owned(),
        rect: inspect_rect(rect),
        workspace: p.get("workspace").and_then(Value::as_u64).unwrap_or(1) as u32,
        active: active == Some(frame),
        // The desktop fills this in: what it holds for the window isn't in the scene.
        memory: Default::default(),
    })
}

/// Every app window, frontmost first.
pub fn windows(scene: &Scene, apps: &Apps, active: Option<NodeId>) -> Vec<InspectWindow> {
    let order: HashMap<NodeId, usize> =
        scene.top_level().iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut found: Vec<InspectWindow> =
        apps.windows().filter_map(|w| window_info(scene, apps, w, active)).collect();
    found.sort_by_key(|w| {
        let frame = apps.frame_of(w.window);
        std::cmp::Reverse(frame.and_then(|f| order.get(&f).copied()))
    });
    found
}

/// Window `window`'s content area and everything in it, at most
/// [`MAX_INSPECT_NODES`] nodes; the second number is how many more there were.
pub fn tree(scene: &Scene, apps: &Apps, layout: &mut Layout, window: u64) -> Option<(InspectNode, u64)> {
    let content = apps.content_of(window)?;
    let mut at = Describing::new(scene, apps, layout);
    let mut budget = MAX_INSPECT_NODES;
    let mut omitted = 0;
    let root = at.deep(content, &mut budget, &mut omitted)?;
    Some((root, omitted))
}

/// `ids`, each described without its children.
pub fn describe_all(scene: &Scene, apps: &Apps, layout: &mut Layout, ids: &[NodeId]) -> Vec<InspectNode> {
    let mut at = Describing::new(scene, apps, layout);
    ids.iter().filter_map(|&id| at.one(id)).collect()
}

/// What describing nodes needs: where everything's drawn, its style, and the
/// layout's fonts, to measure text.
struct Describing<'a> {
    scene: &'a Scene,
    apps: &'a Apps,
    layout: &'a mut Layout,
    rects: Rects,
    styles: std::sync::Arc<rustc_hash::FxHashMap<NodeId, Style>>,
}

type Rects = rustc_hash::FxHashMap<NodeId, (Rect, Rect)>;

impl<'a> Describing<'a> {
    fn new(scene: &'a Scene, apps: &'a Apps, layout: &'a mut Layout) -> Self {
        Describing { scene, apps, layout, rects: scene.screen_rects(), styles: scene.styles() }
    }

    fn deep(&mut self, id: NodeId, budget: &mut usize, omitted: &mut u64) -> Option<InspectNode> {
        *budget = budget.checked_sub(1)?;
        let mut node = self.one(id)?;
        for &child in &self.scene.node(id)?.children {
            match self.deep(child, budget, omitted) {
                Some(c) => node.children.push(c),
                None => *omitted += count(self.scene, child),
            }
        }
        Some(node)
    }

    /// One node, without its children.
    fn one(&mut self, id: NodeId) -> Option<InspectNode> {
        let (scene, apps) = (self.scene, self.apps);
        let node = scene.node(id)?;
        let (own, system) = own_id(scene, apps, id);
        let drawn = self.rects.get(&id).copied();
        let style = self.styles.get(&id).unwrap_or(&self.styles[&ROOT]);
        let style = inspect_style(style, &node.props);
        let content = drawn
            .and_then(|(rect, _)| self.layout.content_size(scene, id, rect.w))
            .map(|(w, h)| InspectSize { w, h });
        Some(InspectNode {
            id: own,
            system,
            kind: node.kind,
            props: shown_props(&node.props),
            overridden: scene.overridden(id).map(shown_props).unwrap_or_default(),
            rect: drawn.map(|r| inspect_rect(r.0)),
            clip: drawn.map(|r| r.1).filter(|c| *c != Rect::INFINITE).map(inspect_rect),
            content,
            style,
            a11y: scene.html_laid(id).and_then(|l| serde_json::to_value(l.accessibility()).ok()),
            children: Vec::new(),
        })
    }
}

/// Whether `props` are fit for `inspect_set`: each one of
/// [`protocol::scene::INSPECT_EDITABLE`], with a value of the kind the compositor
/// reads it as (or null, to remove it), and an icon one Lucide has, since an
/// unknown name would quietly draw nothing. `kind` is the node's: only an
/// `icon` node's `name` is its icon.
pub fn check_edit(kind: NodeKind, props: &Props) -> Result<(), String> {
    use protocol::scene::INSPECT_EDITABLE;
    if props.is_empty() {
        return Err("no props to set".into());
    }
    for (k, v) in props {
        if !INSPECT_EDITABLE.contains(&k.as_str()) {
            return Err(format!(
                "{k} can't be changed by the inspector; these can: {}",
                INSPECT_EDITABLE.join(", ")
            ));
        }
        if k == "name" && kind != NodeKind::Icon {
            return Err("only an icon node's name can be changed (a button's icon is its icon prop)".into());
        }
        if v.is_null() {
            continue;
        }
        let number = |v: &Value| v.is_number();
        let fits = match k.as_str() {
            "hidden" | "truncate" | "wrap" => v.is_boolean(),
            "border_width" | "radius" | "size" | "gap" | "grow" | "min_w" | "min_h" | "max_w" | "max_h" => {
                number(v)
            }
            // Pixels, or `"50%"` or `"fill"`.
            "w" | "h" => number(v) || v.is_string(),
            // One number, or two or four.
            "padding" => {
                number(v) || v.as_array().is_some_and(|a| matches!(a.len(), 2 | 4) && a.iter().all(number))
            }
            _ => v.is_string(),
        };
        if !fits {
            return Err(format!("{k} can't be {v}"));
        }
        if matches!(k.as_str(), "icon" | "name")
            && let Some(name) = v.as_str()
            && !name.is_empty()
            && crate::fonts::icon(name).is_none()
            && !name.strip_prefix('$').is_some_and(|v| crate::style::ICON_VARIABLES.contains(&v))
        {
            return Err(format!("Lucide has no icon {name:?} (see lucide.dev)"));
        }
    }
    Ok(())
}

/// How many nodes `id` and what's in it make.
fn count(scene: &Scene, id: NodeId) -> u64 {
    1 + scene.node(id).map_or(0, |n| n.children.iter().map(|&c| count(scene, c)).sum())
}

/// The id an app knows node `id` by (1 for a window's content area), or the scene
/// id and true for a node the compositor made.
fn own_id(scene: &Scene, apps: &Apps, id: NodeId) -> (NodeId, bool) {
    if let Some((_, own)) = apps.app_node(id) {
        return (own, false);
    }
    let content = window_of(scene, apps, id).and_then(|w| apps.content_of(w));
    if content == Some(id) { (protocol::scene::CONTENT, false) } else { (id, true) }
}

/// A node's props as tools see them: long strings and lists cut short, and a
/// secret field's text left out.
fn shown_props(p: &Props) -> Props {
    let secret = p.get("secret").and_then(Value::as_bool) == Some(true);
    p.iter()
        .filter(|(k, _)| !(secret && matches!(k.as_str(), "value" | "_value")))
        .map(|(k, v)| (k.clone(), trim(v)))
        .collect()
}

fn trim(v: &Value) -> Value {
    match v {
        Value::String(s) if s.chars().count() > MAX_STRING => {
            Value::String(format!("{}…", s.chars().take(MAX_STRING).collect::<String>()))
        }
        Value::Array(a) if a.len() > MAX_LIST => {
            let mut out: Vec<Value> = a.iter().take(MAX_LIST).map(trim).collect();
            out.push(Value::String(format!("… {} more", a.len() - MAX_LIST)));
            Value::Array(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(trim).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, v)| (k.clone(), trim(v))).collect()),
        other => other.clone(),
    }
}

fn inspect_style(style: &Style, p: &Props) -> InspectStyle {
    let font = crate::draw::text_font(style, p);
    InspectStyle {
        color: crate::anim::hex(style.color),
        background: style.background.map(crate::anim::hex),
        border: style.border.map(crate::anim::hex),
        font_family: font.families.to_vec(),
        font_size: font.size,
        font_weight: font.weight,
        italic: font.italic,
    }
}

fn inspect_rect(r: Rect) -> InspectRect {
    InspectRect { x: r.x, y: r.y, w: r.w, h: r.h }
}

fn props(v: Value) -> Props {
    match v {
        Value::Object(m) => m,
        _ => Props::new(),
    }
}

fn quad(rect: Rect, color: Rgba, border_color: Rgba, border_width: f32) -> QuadItem {
    QuadItem {
        rect,
        color,
        border_color,
        border_width,
        radius: 0.0,
        clip: Rect::INFINITE,
        gradient: None,
        blur: 0.0,
        border_gradient: None,
        square: 0,
        inset: None,
        corners: None,
        dash: crate::scene::Dash::Solid,
    }
}

/// A hairline around each node in `root` (a window's content area), coloured by
/// how deep it is, and cut to what's visible of it.
fn outlines(scene: &Scene, root: NodeId, layer: &mut Layer) {
    let mut depths: HashMap<NodeId, usize> = HashMap::new();
    for (id, rect, clip) in scene.paint_order(root).into_iter().take(MAX_OUTLINES) {
        // Paint order visits a parent before its children.
        let depth = scene.parent(id).and_then(|p| depths.get(&p)).map_or(0, |d| d + 1);
        depths.insert(id, depth);
        let shown = rect.intersect(&clip);
        if shown.w < 1.0 || shown.h < 1.0 {
            continue;
        }
        layer.quads.push(quad(shown, Rgba::TRANSPARENT, DEPTHS[depth % DEPTHS.len()], 1.0));
    }
}

/// The box model of `target`, drawn at `rect`: its padding, the gaps between a
/// stack's children, its content, its edge, and its parent's edge.
fn hover_box(scene: &Scene, target: NodeId, rect: Rect, rects: &Rects, layer: &mut Layer) {
    let Some(node) = scene.node(target) else { return };
    let container = crate::layout::container_kind(node.kind);
    let [top, right, bottom, left] = if container {
        crate::layout::padding_sides(node.props.get("padding")).unwrap_or([0.0; 4])
    } else {
        [0.0; 4]
    };
    let content = Rect {
        x: rect.x + left,
        y: rect.y + top,
        w: (rect.w - left - right).max(0.0),
        h: (rect.h - top - bottom).max(0.0),
    };
    // Padding: four bands between the edge and the content.
    for band in [
        Rect { h: top, ..rect },
        Rect { y: content.y + content.h, h: bottom, ..rect },
        Rect { y: content.y, w: left, h: content.h, ..rect },
        Rect { x: content.x + content.w, y: content.y, w: right, h: content.h },
    ] {
        if band.w > 0.0 && band.h > 0.0 {
            layer.quads.push(quad(band, PADDING, Rgba::TRANSPARENT, 0.0));
        }
    }
    layer.quads.push(quad(content, CONTENT, Rgba::TRANSPARENT, 0.0));
    for gap in gaps(scene, node, content, rects) {
        layer.quads.push(quad(gap, GAP, Rgba::TRANSPARENT, 0.0));
    }
    if let Some(&(parent, _)) = scene.parent(target).and_then(|p| rects.get(&p)) {
        layer.quads.push(quad(parent, Rgba::TRANSPARENT, PARENT, 1.0));
    }
    layer.quads.push(quad(rect, Rgba::TRANSPARENT, EDGE, 1.0));
}

/// The space between consecutive children of a stack, across its `content`.
fn gaps(scene: &Scene, node: &Node, content: Rect, rects: &Rects) -> Vec<Rect> {
    let across = match node.kind {
        NodeKind::Vstack => false,
        NodeKind::Hstack | NodeKind::Toolbar => true,
        _ => return Vec::new(),
    };
    let shown: Vec<Rect> = node
        .children
        .iter()
        .filter(|c| {
            scene.node(**c).is_some_and(|n| n.props.get("hidden").and_then(Value::as_bool) != Some(true))
        })
        .filter_map(|c| rects.get(c).map(|r| r.0))
        .collect();
    shown
        .windows(2)
        .filter_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let r = if across {
                Rect { x: a.x + a.w, y: content.y, w: b.x - (a.x + a.w), h: content.h }
            } else {
                Rect { x: content.x, y: a.y + a.h, w: content.w, h: b.y - (a.y + a.h) }
            };
            (r.w > 0.0 && r.h > 0.0).then_some(r)
        })
        .collect()
}

/// The most of a debug name the hover label shows.
const MAX_NAME: usize = 40;

/// The hover label's text: the app function that made the node (when the SDK said),
/// the node's type and id, its size, and its classes.
fn label_text(scene: &Scene, apps: &Apps, target: NodeId, rect: Rect) -> String {
    let Some(node) = scene.node(target) else { return String::new() };
    let kind =
        serde_json::to_value(node.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let (id, system) = own_id(scene, apps, target);
    // The app function that made the node, which the SDK sends as `debug`.
    let name = match node.props.get("debug").and_then(Value::as_str) {
        Some(name) if name.chars().count() > MAX_NAME => {
            format!("{}…: ", name.chars().take(MAX_NAME).collect::<String>())
        }
        Some(name) => format!("{name}: "),
        None => String::new(),
    };
    let mut text = format!(
        "{name}{kind} {}{id} · {}×{}",
        if system { "sys " } else { "#" },
        rect.w.round(),
        rect.h.round()
    );
    if let Some(class) = node.props.get("class").and_then(Value::as_str) {
        for c in class.split_whitespace() {
            text.push_str(&format!(" .{c}"));
        }
    }
    text
}

/// A line of text on a dark chip, `rect` with room for the text and its padding.
struct Label {
    text: String,
    rect: Rect,
}

impl Label {
    /// Just above `rect`, or below it when there's no room above, kept on screen.
    fn near(text: String, rect: Rect, screen: (f32, f32), width: &mut dyn FnMut(&str) -> f32) -> Label {
        let w = width(&text);
        let above = rect.y - LABEL_H - 2.0;
        let y = if above >= 0.0 { above } else { (rect.y + rect.h + 2.0).min(screen.1 - LABEL_H) };
        let x = rect.x.min(screen.0 - w).max(0.0);
        Label { text, rect: Rect { x, y, w, h: LABEL_H } }
    }

    /// What's on, and the keys, in the bottom right corner.
    fn corner(state: InspectOverlayState, screen: (f32, f32), width: &mut dyn FnMut(&str) -> f32) -> Label {
        let parts: Vec<&str> = [(state.hover, "hover"), (state.outlines, "outlines"), (state.flash, "flash")]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect();
        let text = format!("Inspector: {} — Ctrl+Alt+I / O / P", parts.join(" · "));
        let w = width(&text);
        Label { text, rect: Rect { x: screen.0 - w - 8.0, y: screen.1 - LABEL_H - 8.0, w, h: LABEL_H } }
    }
}
