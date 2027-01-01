//! The retained scene graph.
//!
//! Apps mutate it with [`SceneOp`]s; each frame the renderer asks for a flattened
//! [`DrawList`]. Nodes are positioned with `x`/`y`/`w`/`h` props in logical
//! pixels, except the children of containers, which [`crate::layout`] places.
//!
//! Each node also has a computed style ([`crate::style`]): the system style sheet,
//! light or dark, and inside an app's windows the app's own sheet. Styles are
//! computed top-down when something asks for them after a change, and kept until
//! the next one; drawing, layout and text measuring all read the same ones.
//!
//! Positions and colours can move instead of jumping ([`crate::anim`]): a node's
//! `transition` prop names the props that move when set, a style's colours fade
//! when they change (a hover, a theme switch), and the desktop can move things too.
//! Props always hold where things end up; drawing and placement read where they
//! are now.
//!
//! Whole windows animate too (opening, closing, minimizing): a window's layers then
//! carry an [`Effect`], an opacity and a rectangle to draw its frame into, which the
//! renderer applies to the window flattened into a texture, so its overlapping parts
//! never show through each other. Its nodes keep their real geometry, which input
//! goes by. A closed or minimized window leaves a ghost: its last layers, drawn
//! where it was in the stack until its animation ends, taking no input.

use std::cell::{Cell, RefCell};
// FxHash, not SipHash: these maps are keyed by node ids, looked up many times a
// layout pass, and nothing outside chooses the keys.
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::sync::Arc;

use protocol::{NodeId, NodeKind, Props, SceneOp};
use serde_json::Value;

use crate::anim::{self, Animator, Channel, Ease, StyleColor, Val};
use crate::style::{NodeInfo, Scope, Sheet, Style};
use crate::transform::Affine;

/// The implicit root every window is inserted under.
pub const ROOT: NodeId = 0;
/// A photo background, over the desktop's rect (see [`crate::background`]).
pub const DESKTOP_PHOTO: NodeId = 4;

#[derive(Debug, Clone)]
pub struct Node {
    pub kind: NodeKind,
    pub props: Props,
    pub children: Vec<NodeId>,
    pub parent: Option<NodeId>,
}

#[derive(Debug)]
pub struct Scene {
    nodes: HashMap<NodeId, Node>,
    /// Set by every mutation, cleared by the renderer. This is frame-level damage
    /// tracking: an idle desktop costs no GPU work. Region damage comes later.
    dirty: bool,
    /// What changed that layout depends on, since the last layout pass.
    layout_marks: LayoutMarks,
    /// Laid-out nodes' rectangles, relative to their parent (see [`crate::layout`]).
    layout: HashMap<NodeId, Rect>,
    /// For each layout root, the nodes the pass that last laid it out placed: what
    /// to forget when it's laid out again, or is a root no longer.
    laid: HashMap<NodeId, Vec<NodeId>>,
    /// How tall each open dialog was as it opened, which says where its top is.
    dialog_heights: HashMap<NodeId, f32>,
    /// The nodes the last layout pass placed.
    last_laid: Vec<NodeId>,
    /// Scroll views' content sizes.
    content: HashMap<NodeId, (f32, f32)>,
    /// `html` nodes' trees, parsed from their `doc` props when set (see
    /// [`crate::html`]).
    html_docs: HashMap<NodeId, Arc<simplehtml::Doc>>,
    /// A tree read already, on its way into `set_doc` ([`Scene::give_html_doc`]).
    given_doc: Option<simplehtml::Doc>,
    /// `html` nodes' trees as the last layout pass laid them out.
    html_laid: HashMap<NodeId, Arc<crate::html::Laid>>,
    styles: Styles,
    /// Every node's style as last computed: kept when things change, to fade colours
    /// from and to compute again only what changed (see [`StyleMarks`]).
    computed_styles: RefCell<Option<Arc<HashMap<NodeId, Style>>>>,
    /// What changed that styles depend on since they were last computed.
    style_marks: RefCell<StyleMarks>,
    /// How long the next style change fades for: `None` for a state change,
    /// which fades as each node's style says (see [`Scene::fade_style`]), or a
    /// time for every colour (a theme switch, a live sheet edit).
    fade: Cell<Option<std::time::Duration>>,
    anim: RefCell<Animator>,
    /// Props the layout inspector set on nodes, by node: each with the node's own
    /// value (null if it had none), kept here while the inspector's is shown.
    shadowed: HashMap<NodeId, Props>,
    /// Style computing since [`Scene::take_style_work`] last took it.
    style_work: Cell<crate::work::Work>,
    /// App windows and menus cast a soft shadow (the `display.window_shadows` setting).
    shadows: bool,
    /// How each animating window (or ghost) is: what it morphs toward
    /// ([`Channel::Morph`]), and whether it may on a plane.
    window_anims: HashMap<NodeId, WindowAnim>,
    /// Windows not drawn yet: opened, waiting for their app's first frame.
    held: HashSet<NodeId>,
    /// Closed and minimized windows' last layers, and zooming windows' snapshots,
    /// bottom to top, until their animations end.
    ghosts: Vec<Ghost>,
    /// Each root child's layers from the last draw list, and what changed since.
    draw_cache: RefCell<DrawCache>,
    /// Counts changes that could move a canvas's child, so a canvas's index
    /// knows when it's out of date (see [`Scene::canvas_children`]).
    generation: u64,
    /// Large canvases' children by where they are (see [`crate::canvas::Index`]).
    canvas_index: RefCell<HashMap<NodeId, crate::canvas::Index>>,
    /// The groups that blend with what's under them (see [`crate::groups`]).
    blending: HashSet<NodeId>,
    /// The nodes with each `object` name: what a canvas's user can edit (see
    /// [`crate::objects`]).
    objects: HashMap<String, Vec<NodeId>>,
    /// Scroll views may go on a display plane (see [`crate::scroll_plane`]): the
    /// one scrolled last is drawn as a picture too.
    scroll_plane: bool,
    /// The scroll view or list scrolled last, while that's on.
    scrolled: Option<NodeId>,
    /// Why that one can't go on a plane, as last drawn.
    scroll_why: Cell<Option<&'static str>>,
}

/// What's drawn alone, out of the window it's in (see [`Scene::layers_under`]).
enum Apart<'a> {
    /// All of a canvas, with the pictures of these sizes as loaded.
    Canvas(&'a crate::export::Sizes),
    /// What scrolls in a scroll view or list this wide, within this part of it,
    /// from the content's top left corner, over what this layer has already.
    Scroll(f32, Rect, Box<Layer>),
}

/// The draw list's layers kept from frame to frame, so a frame draws again only
/// the root children something changed in (see [`Scene::draw_list`]).
///
/// A layer is everything under one root child, so a change to any node in it
/// marks just that root child: a restyle starting at a node stays under the node,
/// and a layout tree stays under its root. Each kept layer is drawn as if its root
/// child were at (0, 0), and shifted to where it is now, so moving a window draws
/// nothing again.
#[derive(Debug)]
struct DrawCache {
    /// Each root child's layers, at (0, 0).
    layers: HashMap<NodeId, Kept>,
    /// Nodes changed in a way that changes what they or what's under them draw:
    /// the root child each is under draws again.
    touched: HashSet<NodeId>,
    /// Everything draws again: nothing drawn yet, or the sheets, the theme or the
    /// shadows changed.
    all: bool,
    /// The nodes moving (other than a root child's place) when the last draw list
    /// was made: drawn again in the next too, which shows where they end up.
    moving: HashSet<NodeId>,
    /// Items the last draw list drew, rather than kept.
    drawn: usize,
}

/// A root child's layers (more than one if it holds a dialog) and its frame, drawn
/// as if it were at (0, 0).
#[derive(Debug)]
struct Kept {
    layers: Vec<Layer>,
    /// Its rectangle, if it's shown: where a window animation's [`Effect`] maps from.
    frame: Option<Rect>,
}

impl Default for DrawCache {
    fn default() -> Self {
        DrawCache {
            layers: HashMap::default(),
            touched: HashSet::default(),
            all: true,
            moving: HashSet::default(),
            drawn: 0,
        }
    }
}

/// What a whole window's layers are drawn with while it animates: `opacity`, and
/// its frame's rectangle `from` (where its nodes are) drawn into `to`, everything in
/// it (its shadow too) scaled and moved alike; or, with a `warp`, bent instead
/// (see [`crate::winanim::genie`]), `to` then being `from`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Effect {
    pub opacity: f32,
    pub from: Rect,
    pub to: Rect,
    pub warp: Option<Genie>,
}

/// A window pouring into its entry in the top bar (the genie effect, see
/// [`crate::winanim::genie`]): `into` the entry, `t` how far along, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Genie {
    pub into: Rect,
    pub t: f32,
}

impl Effect {
    /// Where `r` (logical pixels, as the layer has it) is drawn: for a warp, the
    /// box around it bent.
    pub fn map(&self, r: Rect) -> Rect {
        if let Some(g) = self.warp {
            return crate::winanim::genie_bounds(self.from, g, r);
        }
        let sx = self.to.w / self.from.w.max(1e-3);
        let sy = self.to.h / self.from.h.max(1e-3);
        Rect {
            x: self.to.x + (r.x - self.from.x) * sx,
            y: self.to.y + (r.y - self.from.y) * sy,
            w: r.w * sx,
            h: r.h * sy,
        }
    }

    /// Drawn as without it.
    pub fn is_identity(&self) -> bool {
        self.opacity >= 1.0 && self.from == self.to && self.warp.is_none_or(|g| g.t <= 0.0)
    }

    /// Whether it's drawn other than pixel for pixel (scaled, moved or bent), so
    /// its buffer is sampled smoothly.
    pub fn resamples(&self) -> bool {
        self.from != self.to || self.warp.is_some()
    }
}

/// The rectangle a window morphs toward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Toward {
    /// Its frame scaled by this about its centre.
    Scale(f32),
    /// This rectangle (a minimized window's entry in the top bar).
    Rect(Rect),
    /// This rectangle (a minimized window's entry), pouring into it as the genie
    /// effect does rather than shrinking (see [`crate::winanim::genie`]).
    Genie(Rect),
}

impl Toward {
    fn rect(self, frame: Rect) -> Rect {
        match self {
            Toward::Scale(s) => Rect {
                x: frame.x + frame.w * (1.0 - s) / 2.0,
                y: frame.y + frame.h * (1.0 - s) / 2.0,
                w: frame.w * s,
                h: frame.h * s,
            },
            Toward::Rect(r) | Toward::Genie(r) => r,
        }
    }
}

/// A whole window's animation: opacity and morph (see [`Toward`]) from one value to
/// another, over `duration`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowAnim {
    pub opacity: (f32, f32),
    pub morph: (f32, f32),
    pub toward: Toward,
    pub duration: std::time::Duration,
    pub ease: Ease,
    /// Whether a display plane may show the window while it animates, moved, scaled
    /// and faded by the display (see [`crate::overlay::take_window`]).
    pub plane: bool,
}

/// The id a window `id`'s [`Scene::snapshot`] goes by: never a node's, since
/// nodes are numbered from 1 up (apps' from 2^32).
pub fn snapshot_id(id: NodeId) -> NodeId {
    id | (1 << 62)
}

/// A window gone from the scene (closed, or minimized) drawn from its last layers
/// while it animates away, or a window's [`Scene::snapshot`] from before it
/// changed size, crossfading into it.
#[derive(Debug, Clone)]
struct Ghost {
    /// The root child it was.
    id: NodeId,
    /// The root child it was above, if any: it's drawn just above it.
    below: Option<NodeId>,
    /// Its frame on screen.
    frame: Rect,
    layers: Vec<Layer>,
}

/// What changed since the last layout pass, so the next lays out again only the trees
/// it touches (see [`crate::layout`]). Each mark names a node; the pass lays out
/// again the tree the node is in, and for a deep mark every tree under the node too,
/// since a node's props can change what's under it (an inherited font, a size that
/// a tree below fills). Props that only change how things look mark nothing (see
/// [`VISUAL`]).
#[derive(Debug, Default)]
pub struct LayoutMarks {
    /// Everything: no pass yet, or the style sheets changed.
    pub all: bool,
    /// Nodes whose props changed, or that were put somewhere new.
    pub deep: HashSet<NodeId>,
    /// Nodes that gained or lost a child.
    pub shallow: HashSet<NodeId>,
    /// A node was made, moved or destroyed, or shown or hidden: which nodes are
    /// layout roots may have changed. Otherwise they're the last pass's.
    pub roots: bool,
    /// A node was made, moved (if only among its parent's children), destroyed,
    /// shown or hidden: some tree isn't the shape it was. Set whenever `roots` is.
    pub shape: bool,
    /// Nodes made: one made again under an id that was in use is another node,
    /// though nothing else says so.
    pub made: HashSet<NodeId>,
}

impl LayoutMarks {
    fn any(&self) -> bool {
        self.all || !self.deep.is_empty() || !self.shallow.is_empty()
    }
}

/// The style sheets in force, and the styles computed from them.
#[derive(Debug)]
struct Styles {
    /// The built-in system sheet ([`crate::style::SYSTEM`]).
    builtin: Arc<Sheet>,
    /// The system sheet in force: the built-in one with any edits after it.
    system: Arc<Sheet>,
    dark: bool,
    /// What text of weight 400 is drawn at ([`crate::style::Font::regular`]).
    font_weight: u16,
    /// The system sheet alone: everything outside apps' windows.
    scope: Scope,
    /// The built-in sheet alone, for [`Scene::pin_builtin`] nodes.
    builtin_scope: Scope,
    /// Nodes (and what's in them) styled by the built-in sheet only.
    pinned: HashSet<NodeId>,
    /// Apps' sheets, by the node they style with all that's in it: a window's
    /// content area, or a node inside one given a sheet of its own.
    apps: HashMap<NodeId, AppSheet>,
    /// Those of them inside a window ([`Scene::set_node_style`]), which may move to
    /// another scope. Most windows have none, so putting nodes in stays cheap.
    inner: HashSet<NodeId>,
}

/// An app's sheet on a node, and the scope it makes inside the scope around it.
#[derive(Debug)]
struct AppSheet {
    sheet: Arc<Sheet>,
    scope: Scope,
    /// The variables of the scope around it when `scope` was made, which tell one
    /// scope from another: made again only when the node is in a different one.
    within: Arc<crate::style::Vars>,
}

/// What changed since styles were last computed. A node's style comes from its
/// parent's, its kind, its class and state props (see [`crate::style::styles_with`])
/// and the sheets, so a node is marked when those props change or it's put
/// somewhere new; computing styles again starts from each marked node and goes on
/// down only past nodes whose styles came out different.
#[derive(Debug, Default)]
struct StyleMarks {
    /// Everything: nothing computed yet, or the sheets or theme changed.
    all: bool,
    nodes: HashSet<NodeId>,
    /// Nodes to style again with everything under them, however their own
    /// styles come out: the scope they're styled in changed (a window's sheet).
    deep: HashSet<NodeId>,
    /// Destroyed nodes, to forget.
    gone: Vec<NodeId>,
}

impl StyleMarks {
    fn any(&self) -> bool {
        self.all || !self.nodes.is_empty() || !self.deep.is_empty() || !self.gone.is_empty()
    }
}

/// Where a node's parent stands for styling: its style and the scope its children
/// are styled in, or why there's none.
enum Context<'s> {
    At(Box<Style>, &'s Scope),
    /// Not in the tree under the root: it has no style.
    Detached,
    /// In the tree, but its parent's style wasn't computed: compute everything.
    Unknown,
}

impl Styles {
    fn new(builtin: Arc<Sheet>, system: Arc<Sheet>, dark: bool, pinned: HashSet<NodeId>) -> Styles {
        let scope = Scope::system(system.clone(), dark);
        let builtin_scope = Scope::system(builtin.clone(), dark);
        Styles {
            builtin,
            system,
            dark,
            font_weight: 400,
            scope,
            builtin_scope,
            pinned,
            apps: HashMap::default(),
            inner: HashSet::default(),
        }
    }

    /// The style at the top of everything in `scope`, with the font weight.
    fn top(&self, scope: &Scope) -> Style {
        let mut style = scope.root(None);
        style.font.regular = self.font_weight;
        style
    }
}

/// Props that only change how a node looks, not the layout: setting just these
/// (as a window drag or a button press does) skips the next layout pass.
const VISUAL: &[&str] = &[
    "_link",
    "x",
    "y",
    "rotate",
    "scale",
    "scale_x",
    "scale_y",
    "skew_x",
    "skew_y",
    "origin_x",
    "origin_y",
    "pressed",
    "color",
    "border_color",
    "border_width",
    "radius",
    "gradient",
    "gradient_angle",
    "gradient_stops",
    "gradient_shape",
    "gradient_grain",
    "gradient_center",
    "gradient_size",
    "border_gradient",
    "border_gradient_angle",
    "border_gradient_stops",
    "border_gradient_shape",
    "border_gradient_center",
    "border_gradient_size",
    "border_gradient_slice",
    "text_color",
    "_scroll",
    "_view",
    "view",
    "page",
    "zoom_min",
    "zoom_max",
    "bounds",
    "link_x",
    "link_y",
    "_focus",
    "_caret",
    "_sel",
    "_marks",
    "_highlight",
    "_gutter",
    "_tasks",
    "_brackets",
    "_found",
    "_scroll_x",
    "_hover",
    "_thumb",
    "_active",
    "_content",
    "_divider",
    "_range",
    "_near_top",
    "_lines",
    "_cursor",
    "_cell",
    "_selected",
    "_anchor_row",
    "_cursor_row",
    "_hover_row",
    "_header_pressed",
    "_thumb_x",
    "context_menu",
    "app_menu",
    "actions",
    crate::style::FORCE_STATE,
    "opacity",
    "blend",
    "clip_path",
    "clip_rule",
    "mask",
    "object",
    "edit",
    "pan",
    "selected",
    "points",
    "_points",
    "_point",
    "_snap",
];

/// Whether setting `key` on a `kind` node only changes how it looks. Besides the
/// props that are visual on any node, a slider's value and range only move its
/// knob: a drag sets its value on every pointer movement, and an app playing music
/// sets a position slider's every second, so neither should lay out the scene.
/// Nor do a list's selection and sort arrow.
fn visual_only(kind: Option<NodeKind>, key: &str) -> bool {
    VISUAL.contains(&key)
        || (kind == Some(NodeKind::Slider) && matches!(key, "value" | "min" | "max" | "step"))
        || (kind == Some(NodeKind::Vlist)
            && matches!(key, "selected" | "selectable" | "sort" | "drag_out" | "drop_rows"))
}

/// sRGB color with alpha, as written in props (`"#rrggbb"` or `"#rrggbbaa"`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub [u8; 4]);

impl Rgba {
    pub const TRANSPARENT: Rgba = Rgba([0, 0, 0, 0]);
    pub const BLACK: Rgba = Rgba([0, 0, 0, 255]);

    pub fn parse(s: &str) -> Option<Rgba> {
        let hex = s.strip_prefix('#')?;
        let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        match hex.len() {
            6 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, 255])),
            8 => Some(Rgba([byte(0)?, byte(2)?, byte(4)?, byte(6)?])),
            _ => None,
        }
    }

    /// Linear-light floats for the GPU (the render target is an sRGB format).
    pub fn to_linear(self) -> [f32; 4] {
        let c = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        [c(self.0[0]), c(self.0[1]), c(self.0[2]), self.0[3] as f32 / 255.0]
    }
}

/// Axis-aligned rectangle in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const INFINITE: Rect = Rect { x: -1e6, y: -1e6, w: 2e6, h: 2e6 };
    /// From 0 to 1 both ways: the whole of a texture.
    pub const UNIT: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.x + self.w && py >= self.y && py < self.y + self.h
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let x0 = self.x.max(o.x);
        let y0 = self.y.max(o.y);
        let x1 = (self.x + self.w).min(o.x + o.w);
        let y1 = (self.y + self.h).min(o.y + o.h);
        Rect { x: x0, y: y0, w: (x1 - x0).max(0.0), h: (y1 - y0).max(0.0) }
    }

    /// The smallest rectangle holding both.
    pub fn union(&self, o: &Rect) -> Rect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }

    pub fn area(&self) -> f32 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    /// Grown by `by` on every side.
    pub fn expand(&self, by: f32) -> Rect {
        Rect { x: self.x - by, y: self.y - by, w: self.w + 2.0 * by, h: self.h + 2.0 * by }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QuadItem {
    pub rect: Rect,
    pub color: Rgba,
    pub border_color: Rgba,
    pub border_width: f32,
    pub radius: f32,
    pub clip: Rect,
    /// Fill with a gradient from `color` instead of `color` alone.
    pub gradient: Option<Gradient>,
    /// A soft shadow when above 0: the shape is `rect` inset by `blur` on every
    /// side, and its edge fades out over `blur` either side of that (logical px).
    /// `rect` is the whole of what it draws on. A shadow is never opaque, whatever
    /// its colour: see [`QuadItem::is_shadow`].
    pub blur: f32,
    /// Its border shaded with a gradient instead of `border_color`. Drawn only with
    /// a border (`border_width` above 0) and no blur.
    pub border_gradient: Option<BorderGradient>,
    /// Which corners are square, whatever the radius: bits 0 to 3 for the top
    /// left, top right, bottom right and bottom left ([`QuadItem::SQUARE_ALL`]).
    pub square: u8,
    /// An inset shadow: drawn inside `rect` (a padding box, `radius` and
    /// `square` its corners), in `color`, everywhere but a shape the rect's
    /// own inset by the spread and moved by the offset, whose edge fades over
    /// `blur` either side. No border. Never opaque: see [`QuadItem::is_shadow`].
    pub inset: Option<Inset>,
    /// Each corner's radii exactly, across and down (logical px): top left,
    /// top right, bottom right, bottom left. For corners `radius` and
    /// `square` can't say, elliptical or differing ones (an HTML page's):
    /// drawn by the quad shader's full path, as quad.wgsl's `sd_corners`.
    /// `radius` is then the largest of them, for what only needs to know
    /// where the quad is surely filled.
    pub corners: Option<Radii>,
    /// How its border is drawn: in one line, or in dashes or dots along
    /// it, as CSS's `border-style` (drawn by the quad shader's full path).
    pub dash: Dash,
}

/// A quad's border as CSS's `border-style` draws it: one line, dashes
/// three times its width long with gaps as long, or round dots its width
/// across, two widths apart, along the border's middle from the end of
/// its top-left corner, clockwise (as simplehtml's CPU painter does).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Dash {
    #[default]
    Solid,
    Dashed,
    Dotted,
}

/// Four corners' radii, each across and down, in sixteenths of a pixel (as
/// simplehtml keeps them), up to [`Radii::MOST`]: plain data, so a
/// [`QuadItem`] stays one to copy, with nothing to count or free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Radii([u16; 8]);

impl Radii {
    /// The largest radius kept, in pixels; one larger is kept as this.
    pub const MOST: f32 = u16::MAX as f32 / 16.0;

    pub fn new(c: [[f32; 2]; 4]) -> Radii {
        let mut r = [0; 8];
        for (i, v) in c.iter().flatten().enumerate() {
            r[i] = (v.clamp(0.0, Radii::MOST) * 16.0).round() as u16;
        }
        Radii(r)
    }

    /// Top left, top right, bottom right, bottom left; each across and down.
    pub fn get(&self) -> [[f32; 2]; 4] {
        let v = |i: usize| self.0[i] as f32 / 16.0;
        [[v(0), v(1)], [v(2), v(3)], [v(4), v(5)], [v(6), v(7)]]
    }

    /// These `s` times their size.
    pub fn scaled(&self, s: f32) -> Radii {
        Radii::new(self.get().map(|r| r.map(|v| v * s)))
    }
}

/// Where an inset shadow's clear middle is, from its quad's rect (logical px).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inset {
    pub dx: f32,
    pub dy: f32,
    pub spread: f32,
}

impl QuadItem {
    /// The bottom right and bottom left corners square.
    pub const SQUARE_BOTTOM: u8 = 0b1100;
    /// All four corners square.
    pub const SQUARE_ALL: u8 = 0b1111;

    /// A soft shadow, outer or inset: never opaque anywhere, so occlusion and
    /// buffers' opaque parts must skip it however solid its colour.
    pub fn is_shadow(&self) -> bool {
        self.blur > 0.0 || self.inset.is_some()
    }

    /// Whether it draws nothing.
    pub fn is_clear(&self) -> bool {
        self.gradient.is_none()
            && self.border_gradient.is_none()
            && self.inset.is_none()
            && self.color.0[3] == 0
            && (self.border_width <= 0.0 || self.border_color.0[3] == 0)
    }
}

/// A border's gradient, laid out across the whole rect (CSS's border box), and how
/// it fills the border.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderGradient {
    pub gradient: Gradient,
    pub mode: BorderMode,
}

impl BorderGradient {
    /// Every colour of it is opaque.
    pub fn is_opaque(&self) -> bool {
        self.gradient.is_opaque()
    }
}

/// How a [`BorderGradient`] fills a quad's border: the two ways CSS draws one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum BorderMode {
    /// As `background: <fill> padding-box, <gradient> border-box`: the gradient
    /// lies under the whole rect, the fill over it inside the border, so it shows in
    /// the border and through a translucent fill. The fill's own gradient is laid
    /// out across the inside of the border (CSS's padding box), the only part of it
    /// that shows. The border follows the radius.
    Layered,
    /// As `border-image: <gradient> <slice>`: the gradient is cut nine ways,
    /// `slice` in from each edge (of the rect's width across, its height down; at
    /// most all of it), and each piece stretched to its part of the border: the
    /// corners to the border's corners, the edges along it. Where the slices meet
    /// or cross there are no edge pieces, as in CSS. Its corners are square
    /// whatever the radius, as browsers draw it, and it lies over the fill, which
    /// keeps its radius.
    Image { slice: Length },
}

/// The most colours a gradient can have, once laid out (colour hints and other
/// colour spaces add stops: see [`Gradient::stops`]). Each one travels with its
/// quad to the GPU, which caps how many there can be.
pub const MAX_STOPS: usize = 16;

/// The colour space a gradient blends its colours in, as CSS's `in
/// <colorspace>` says: premultiplied sRGB unless it says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Interp {
    #[default]
    Srgb,
    Oklab,
    /// Oklch, its hues the shorter way round.
    Oklch,
}

/// Where one of a gradient's colours is along it, as CSS writes it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum StopAt {
    /// A fraction of its length: 0 at its start, 1 at its end (a CSS percentage
    /// over 100). Past either end is allowed: `red -50%`.
    Fraction(f32),
    /// Logical pixels from its start.
    Px(f32),
}

/// One of a gradient's colours, and where it is: `None` for wherever CSS puts a
/// stop without a position ([`Gradient::stops`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColorStop {
    pub color: Rgba,
    pub at: Option<StopAt>,
    /// A colour hint after it: where between it and the next stop their
    /// colours are half and half (CSS's `red, 20%, blue`).
    pub hint: Option<StopAt>,
}

impl ColorStop {
    /// `color` at `at`, with no hint after it.
    pub fn new(color: Rgba, at: Option<StopAt>) -> ColorStop {
        ColorStop { color, at, hint: None }
    }
}

/// One of a gradient's colours, and where along it the colour is once laid out
/// along a box: 0 at its start, 1 at its end, and maybe past either.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Stop {
    pub color: Rgba,
    pub at: f32,
}

/// A length along one side of a box, as CSS's `<length-percentage>` writes it: a
/// fraction of the side plus logical pixels (`right 10px` is 1, -10).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Length {
    pub fraction: f32,
    pub px: f32,
}

impl Length {
    /// A fraction of the side: a CSS percentage over 100.
    pub const fn fraction(fraction: f32) -> Length {
        Length { fraction, px: 0.0 }
    }

    /// Logical pixels.
    pub const fn px(px: f32) -> Length {
        Length { fraction: 0.0, px }
    }

    /// How long it is along a side `side` long.
    pub fn of(&self, side: f32) -> f32 {
        self.fraction * side + self.px
    }
}

/// How far a radial gradient reaches from its centre, as CSS's
/// `radial-gradient()` sizes its ending shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Extent {
    /// To the side of the box nearest the centre (for an ellipse, the nearest
    /// side on each axis).
    ClosestSide,
    /// To the side farthest from it.
    FarthestSide,
    /// Through the corner nearest the centre.
    ClosestCorner,
    /// Through the corner farthest from it: CSS's default.
    FarthestCorner,
    /// Radii in logical pixels: x and y for an ellipse; a circle takes the x.
    Px(f32, f32),
    /// An ellipse's radii as lengths: x of the box's width, y of its height.
    Lengths(Length, Length),
}

/// The shape a gradient's colours follow.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GradientShape {
    /// In straight bands across the box, running towards `angle`, in degrees as
    /// CSS reads them: 0 towards the top, 90 towards the right, 180 (a Rect's
    /// default) downwards.
    Linear { angle: f32 },
    /// In straight bands towards a corner, as CSS's `to top right`: the angle
    /// depends on the box, as the middle colour runs between the other two
    /// corners.
    ToCorner { right: bool, bottom: bool },
    /// In rings round `center` (along the box's width and height: fractions
    /// 0.5, 0.5 are its middle, and outside it is allowed), out to `size`:
    /// circles if `circle`, else ellipses.
    Radial { circle: bool, center: [Length; 2], size: Extent },
    /// Round `center`, clockwise from `from` degrees (0 straight up, as CSS's
    /// `conic-gradient(from 90deg at 30% 40%, ...)`): its stops are where in the
    /// turn they are, 0 to 1.
    Conic { from: f32, center: [Length; 2] },
}

/// A gradient laid out across a box, in the units the box was given in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Geometry {
    /// Straight bands: the direction they run in, as a unit vector (y down), and
    /// the line's length. A point `p` from the box's centre is
    /// `dot(p, dir) / len + 0.5` along.
    Line { dir: [f32; 2], len: f32 },
    /// Rings: their centre, from the box's top left, and the radii the last
    /// ring is at. A point `p` from the box's top left is
    /// `length((p - center) / radii)` along.
    Ellipse { center: [f32; 2], radii: [f32; 2] },
    /// Round a point: its centre, from the box's top left, and where the turn
    /// starts, in degrees clockwise from straight up. A point `p` is
    /// `(angle of p - center from straight up - from) / 360` along, 0 to 1.
    Conic { center: [f32; 2], from: f32 },
}

impl Geometry {
    /// How long the line its stops are placed along is: for rings, the x radius,
    /// as CSS's gradient ray runs to the right.
    pub fn len(&self) -> f32 {
        match *self {
            Geometry::Line { len, .. } => len,
            Geometry::Ellipse { radii, .. } => radii[0],
            // Its stops are fractions of a turn, never lengths.
            Geometry::Conic { .. } => 1.0,
        }
    }
}

/// A gradient across a quad, through two to [`MAX_STOPS`] colours, in `shape`.
/// As in CSS, colours blend in premultiplied sRGB ([`mix_premultiplied`]),
/// unless `space` says Oklab or Oklch.
///
/// Its size, and where stops placed by lengths are, depend on the box: it's what
/// was asked for, laid out for each box by [`Gradient::geometry`] and
/// [`Gradient::stops`].
///
/// A `repeating` one, as CSS's `repeating-linear-gradient()`, starts over past its
/// last stop and before its first: the run from first to last tiles the line.
///
/// Its stops are shared, so cloning one (a style's into a quad) copies none.
#[derive(Debug, Clone, PartialEq)]
pub struct Gradient {
    stops: Arc<[ColorStop]>,
    pub shape: GradientShape,
    pub repeating: bool,
    /// How much still grain (film-like noise) to add over it, 0 for none to 1 for
    /// the most: a rect's `gradient_grain` prop, or a sheet's `background-grain`.
    /// The backdrop ([`crate::backdrop`]) keys it to the screen's physical pixels;
    /// a quad (quad.wgsl) to its own, from its corner, so it moves with the quad.
    /// Either way a still one never shimmers.
    pub grain: f32,
    /// The colour space its colours blend in.
    pub space: Interp,
}

impl Gradient {
    /// Through `stops` in `shape`; ones past [`MAX_STOPS`] are left out. `None`
    /// for fewer than two.
    pub fn from_stops(stops: &[ColorStop], shape: GradientShape) -> Option<Gradient> {
        let stops = &stops[..stops.len().min(MAX_STOPS)];
        if stops.len() < 2 {
            return None;
        }
        Some(Gradient { stops: stops.into(), shape, repeating: false, grain: 0.0, space: Interp::Srgb })
    }

    /// The same, blending in `space`.
    pub fn with_space(self, space: Interp) -> Gradient {
        Gradient { space, ..self }
    }

    /// The same, repeating or not (see [`Gradient`]).
    pub fn with_repeating(self, repeating: bool) -> Gradient {
        Gradient { repeating, ..self }
    }

    /// The same stops in `colors` instead, as many as it has (a transition
    /// moves them).
    pub fn with_colors(self, colors: &[Rgba]) -> Gradient {
        if colors.len() < self.stops.len() {
            return self;
        }
        let stops: Vec<ColorStop> =
            self.color_stops().iter().zip(colors).map(|(s, &color)| ColorStop { color, ..*s }).collect();
        Gradient { stops: stops.into(), ..self }
    }

    /// The same with `grain` (see [`Gradient::grain`]), kept between 0 and 1.
    pub fn with_grain(self, grain: f32) -> Gradient {
        Gradient { grain: if grain.is_finite() { grain.clamp(0.0, 1.0) } else { 0.0 }, ..self }
    }

    /// The same colours in `shape` instead.
    pub fn with_shape(self, shape: GradientShape) -> Gradient {
        Gradient { shape, ..self }
    }

    /// Linear, towards `angle`, through `colors`, at the fractions `at` gives
    /// when it gives one for each; one that isn't a number, or no `at`, leaves
    /// where they go to CSS's rules ([`Gradient::stops`]).
    pub fn new(colors: &[Rgba], at: Option<&[f32]>, angle: f32) -> Option<Gradient> {
        let at = at.filter(|at| at.len() == colors.len());
        let stops: Vec<ColorStop> = colors
            .iter()
            .enumerate()
            .map(|(i, &color)| {
                ColorStop::new(color, at.map(|at| at[i]).filter(|a| a.is_finite()).map(StopAt::Fraction))
            })
            .collect();
        Gradient::from_stops(&stops, GradientShape::Linear { angle })
    }

    /// Its stops as asked for, in order.
    pub fn color_stops(&self) -> &[ColorStop] {
        &self.stops
    }

    /// Its colours, in order.
    pub fn colors(&self) -> impl Iterator<Item = Rgba> + '_ {
        self.color_stops().iter().map(|s| s.color)
    }

    /// Whether every colour is opaque, so it covers what's under it.
    pub fn is_opaque(&self) -> bool {
        self.colors().all(|c| c.0[3] == 255)
    }

    /// Drawn over `under`, as CSS paints `background-color` under
    /// `background-image`: each colour composited over it. That's exact, not an
    /// approximation: compositing over one colour is linear in the premultiplied
    /// colour, so it can be done to the stops before they're blended.
    pub fn over(self, under: Rgba) -> Gradient {
        if under.0[3] == 0 {
            return self;
        }
        let stops: Vec<ColorStop> =
            self.stops.iter().map(|s| ColorStop { color: composite(s.color, under), ..*s }).collect();
        Gradient { stops: stops.into(), ..self }
    }

    /// With `top` over each of its colours, as CSS paints a border over a
    /// `border-box` background. Exact, as "over" is linear in premultiplied
    /// colour, which is what the stops blend in.
    pub fn under(self, top: Rgba) -> Gradient {
        if top.0[3] == 0 {
            return self;
        }
        let stops: Vec<ColorStop> =
            self.stops.iter().map(|s| ColorStop { color: composite(top, s.color), ..*s }).collect();
        Gradient { stops: stops.into(), ..self }
    }

    /// Laid out across a `w` by `h` box, as CSS lays it out.
    ///
    /// A line's length is how far apart along it the corners it starts and ends
    /// at are, so those corners get its first and last colours exactly.
    ///
    /// Rings reach as far as their [`Extent`] says. A corner-sized ellipse keeps
    /// the shape the side-sized one would have and grows until it passes through
    /// the corner, which is `√2 ×` on each axis.
    pub fn geometry(&self, w: f32, h: f32) -> Geometry {
        let line = |angle: f32| {
            let (sin, cos) = angle.to_radians().sin_cos();
            Geometry::Line { dir: [sin, -cos], len: (w * sin).abs() + (h * cos).abs() }
        };
        match self.shape {
            GradientShape::Linear { angle } => line(angle),
            GradientShape::ToCorner { right, bottom } => {
                // At right angles to the diagonal between the other two corners.
                let (x, y) = (if right { 1.0 } else { -1.0 }, if bottom { 1.0 } else { -1.0 });
                line(f32::atan2(x * h, -y * w).to_degrees())
            }
            GradientShape::Radial { circle, center, size } => {
                let c = [center[0].of(w), center[1].of(h)];
                // How far the centre is from the box's sides, nearest and farthest,
                // on each axis.
                let (dl, dr, dt, db) = (c[0].abs(), (w - c[0]).abs(), c[1].abs(), (h - c[1]).abs());
                let near = [dl.min(dr), dt.min(db)];
                let far = [dl.max(dr), dt.max(db)];
                let radii = match (size, circle) {
                    (Extent::Px(rx, ry), false) => [rx, ry],
                    (Extent::Px(r, _), true) => [r, r],
                    (Extent::Lengths(x, y), false) => [x.of(w), y.of(h)],
                    (Extent::Lengths(x, _), true) => [x.of(w); 2],
                    (Extent::ClosestSide, false) => near,
                    (Extent::FarthestSide, false) => far,
                    (Extent::ClosestCorner, false) => near.map(|d| d * std::f32::consts::SQRT_2),
                    (Extent::FarthestCorner, false) => far.map(|d| d * std::f32::consts::SQRT_2),
                    (Extent::ClosestSide, true) => [near[0].min(near[1]); 2],
                    (Extent::FarthestSide, true) => [far[0].max(far[1]); 2],
                    (Extent::ClosestCorner, true) => [near[0].hypot(near[1]); 2],
                    (Extent::FarthestCorner, true) => [far[0].hypot(far[1]); 2],
                };
                Geometry::Ellipse { center: c, radii: radii.map(|r| r.max(0.0)) }
            }
            GradientShape::Conic { from, center } => {
                Geometry::Conic { center: [center[0].of(w), center[1].of(h)], from }
            }
        }
    }

    /// The gradient that, laid out across a `w` by `taller` box, looks over its
    /// top `h` as this one does laid out across a `w` by `h` box.
    pub fn in_taller(&self, w: f32, h: f32, taller: f32) -> Gradient {
        self.in_box((w, h), (0.0, 0.0), (w, taller))
    }

    /// The gradient that, laid out across a box of size `outer`, looks as this one
    /// does laid out across a `w` by `h` box that's `x`, `y` from that one's corner.
    pub fn in_box(&self, (w, h): (f32, f32), (x, y): (f32, f32), outer: (f32, f32)) -> Gradient {
        let moved = |[cx, cy]: [f32; 2]| [cx + x, cy + y].map(|px| Length { fraction: 0.0, px });
        match self.geometry(w, h) {
            Geometry::Line { dir, len } => {
                // Its angle, the same in both boxes, and where its line starts
                // in the outer one: a line goes through the middle of its box.
                let shape = GradientShape::Linear { angle: f32::atan2(dir[0], -dir[1]).to_degrees() };
                let long = (outer.0 * dir[0]).abs() + (outer.1 * dir[1]).abs();
                let middle = [x + (w - outer.0) / 2.0, y + (h - outer.1) / 2.0];
                let start = (long - len) / 2.0 + middle[0] * dir[0] + middle[1] * dir[1];
                let stops: Vec<ColorStop> = self
                    .stops(len)
                    .iter()
                    .map(|s| ColorStop::new(s.color, Some(StopAt::Px(start + s.at * len))))
                    .collect();
                // Its hints and colour space are in those stops already.
                Gradient { stops: stops.into(), shape, space: Interp::Srgb, ..self.clone() }
            }
            Geometry::Ellipse { center, radii: [rx, ry] } => {
                let circle = matches!(self.shape, GradientShape::Radial { circle: true, .. });
                let shape = GradientShape::Radial { circle, center: moved(center), size: Extent::Px(rx, ry) };
                self.clone().with_shape(shape)
            }
            Geometry::Conic { center, from } => {
                self.clone().with_shape(GradientShape::Conic { from, center: moved(center) })
            }
        }
    }

    /// Where its colours are along a line `len` logical pixels long, by CSS's
    /// rules (CSS Images 3, "color stop fixup"): the first, if it has no position,
    /// is at the start and the last at the end; one before a stop ahead of it moves
    /// up to it, which makes a hard edge; and a run without positions is spread
    /// evenly between the stops either side of it. Positions aren't held within
    /// the line: one past an end shades as if the line went on.
    pub fn stops(&self, len: f32) -> Vec<Stop> {
        let given = self.color_stops();
        let mut at: Vec<Option<f32>> = given
            .iter()
            .map(|s| match s.at? {
                StopAt::Fraction(f) => Some(f),
                StopAt::Px(px) if len > 0.0 => Some(px / len),
                StopAt::Px(_) => Some(0.0),
            })
            .map(|a| a.filter(|a| a.is_finite()))
            .collect();
        let n = at.len();
        at[0] = at[0].or(Some(0.0));
        at[n - 1] = at[n - 1].or(Some(1.0));
        let mut most = f32::NEG_INFINITY;
        for a in at.iter_mut().flatten() {
            most = most.max(*a);
            *a = most;
        }
        let mut from = 0;
        for i in 1..n {
            if let Some(b) = at[i] {
                let a = at[from].unwrap_or(b);
                for (k, slot) in at.iter_mut().enumerate().take(i).skip(from + 1) {
                    *slot = Some(a + (b - a) * (k - from) as f32 / (i - from) as f32);
                }
                from = i;
            }
        }
        let placed: Vec<Stop> =
            given.iter().zip(at).map(|(s, a)| Stop { color: s.color, at: a.unwrap_or(0.0) }).collect();
        // Each hint where it is, held between its stops.
        let hints: Vec<Option<f32>> = given
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let h = match s.hint? {
                    StopAt::Fraction(f) => f,
                    StopAt::Px(px) if len > 0.0 => px / len,
                    StopAt::Px(_) => 0.0,
                };
                let next = placed.get(i + 1)?;
                h.is_finite().then(|| h.clamp(placed[i].at, next.at.max(placed[i].at)))
            })
            .collect();
        expand(placed, &hints, self.space)
    }
}

/// `stops` with stops added between them where a segment's colours don't
/// blend straight across in premultiplied sRGB, as the GPU blends them: where
/// it has a colour hint (`hints[i]`, between stop `i` and the next), or its
/// colours blend in Oklab or Oklch. Each such segment gets an even share of
/// the room left under [`MAX_STOPS`], placed so the GPU's straight blends
/// between them follow the curve. With no room, a segment blends straight, as
/// in sRGB with no hint. A hard edge (two stops at one place) needs none.
fn expand(stops: Vec<Stop>, hints: &[Option<f32>], space: Interp) -> Vec<Stop> {
    let n = stops.len();
    let curved = |i: usize| {
        let (a, b) = (stops[i], stops[i + 1]);
        b.at > a.at && (hints[i].is_some() || (space != Interp::Srgb && a.color != b.color))
    };
    let bent: Vec<usize> = (0..n - 1).filter(|&i| curved(i)).collect();
    if bent.is_empty() || n >= MAX_STOPS {
        return stops;
    }
    let room = MAX_STOPS - n;
    let mut out = Vec::with_capacity(MAX_STOPS);
    for i in 0..n - 1 {
        let (a, b) = (stops[i], stops[i + 1]);
        out.push(a);
        let Some(rank) = bent.iter().position(|&j| j == i) else { continue };
        let mut more = room / bent.len() + usize::from(rank < room % bent.len());
        // An odd number, for a hint, so the middle one is half and half.
        if hints[i].is_some() && more.is_multiple_of(2) {
            more = more.saturating_sub(1);
        }
        // The hint's exponent, as CSS curves a hinted blend: how far along the
        // segment a point is, raised to it, is how much of the next colour it
        // has (half at the hint).
        let exponent = hints[i].map(|h| {
            let h = ((h - a.at) / (b.at - a.at)).clamp(1e-4, 1.0 - 1e-4);
            0.5f32.ln() / h.ln()
        });
        for k in 1..=more {
            // Evenly in how much of the next colour there is, so one stop
            // lands right on a hint's half and half.
            let w = k as f32 / (more + 1) as f32;
            let p = exponent.map_or(w, |e| w.powf(1.0 / e));
            out.push(Stop { color: blend(a.color, b.color, w, space), at: a.at + (b.at - a.at) * p });
        }
    }
    out.push(stops[n - 1]);
    out
}

/// `k` of the way from `a` to `b`, blended in `space` with alpha premultiplied,
/// as CSS blends a gradient's colours.
pub fn blend(a: Rgba, b: Rgba, k: f32, space: Interp) -> Rgba {
    let alpha = |c: Rgba| c.0[3] as f32 / 255.0;
    let (aa, ab) = (alpha(a), alpha(b));
    let al = aa + (ab - aa) * k;
    if al <= 0.0 {
        return Rgba::TRANSPARENT;
    }
    let mixed = |x: [f32; 3], y: [f32; 3]| -> [f32; 3] {
        std::array::from_fn(|i| (x[i] * aa + (y[i] * ab - x[i] * aa) * k) / al)
    };
    let a8 = (al * 255.0).round().clamp(0.0, 255.0) as u8;
    match space {
        Interp::Srgb => {
            let rgb = |c: Rgba| [c.0[0] as f32, c.0[1] as f32, c.0[2] as f32];
            let m = mixed(rgb(a), rgb(b)).map(|v| v.round().clamp(0.0, 255.0) as u8);
            Rgba([m[0], m[1], m[2], a8])
        }
        Interp::Oklab => crate::anim::from_oklab(mixed(crate::anim::oklab(a), crate::anim::oklab(b)), a8),
        Interp::Oklch => {
            let lch = |c: Rgba| {
                let [l, x, y] = crate::anim::oklab(c);
                [l, x.hypot(y), y.atan2(x).to_degrees()]
            };
            let (mut x, mut y) = (lch(a), lch(b));
            // A grey has no hue: it takes the other's, as CSS's missing hue.
            const GREY: f32 = 2e-4;
            if x[1] < GREY {
                x[2] = y[2];
            }
            if y[1] < GREY {
                y[2] = x[2];
            }
            // The shorter way round.
            if y[2] - x[2] > 180.0 {
                y[2] -= 360.0;
            } else if x[2] - y[2] > 180.0 {
                y[2] += 360.0;
            }
            // Lightness and chroma premultiplied; the hue not.
            let [l, c, _] = mixed(x, y);
            let h = (x[2] + (y[2] - x[2]) * k).to_radians();
            crate::anim::from_oklab([l, c * h.cos(), c * h.sin()], a8)
        }
    }
}

/// `top` over `under`, in premultiplied sRGB as browsers composite.
fn composite(top: Rgba, under: Rgba) -> Rgba {
    let (t, u) = (premultiplied(top), premultiplied(under));
    let a = t[3] + u[3] * (1.0 - t[3]);
    if a <= 0.0 {
        return Rgba::TRANSPARENT;
    }
    let channel = |i: usize| ((t[i] + u[i] * (1.0 - t[3])) / a * 255.0).round().clamp(0.0, 255.0) as u8;
    Rgba([channel(0), channel(1), channel(2), (a * 255.0).round() as u8])
}

/// `c` as premultiplied sRGB, 0 to 1: the space CSS blends a gradient's colours in.
pub fn premultiplied(c: Rgba) -> [f32; 4] {
    let a = c.0[3] as f32 / 255.0;
    let v = |i: usize| c.0[i] as f32 / 255.0 * a;
    [v(0), v(1), v(2), a]
}

/// Premultiplied sRGB `c` as linear light, not premultiplied: what the quad
/// shaders draw. A colour with no alpha has none to show.
pub fn premultiplied_to_linear(c: [f32; 4]) -> [f32; 4] {
    if c[3] <= 0.0 {
        return [0.0; 4];
    }
    let lin = |v: f32| {
        let v = (v / c[3]).clamp(0.0, 1.0);
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    [lin(c[0]), lin(c[1]), lin(c[2]), c[3]]
}

/// `k` of the way from `a` to `b` (0 to 1) as CSS blends a gradient: in
/// premultiplied sRGB. Linear light, not premultiplied, as the GPU takes it.
pub fn mix_premultiplied(a: Rgba, b: Rgba, k: f32) -> [f32; 4] {
    let (a, b) = (premultiplied(a), premultiplied(b));
    premultiplied_to_linear(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k))
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextItem {
    pub node: NodeId,
    /// Which of the node's texts this is (a checkbox draws its label and its check;
    /// a terminal, one per run of cells).
    pub slot: u32,
    pub text: String,
    /// Its family, size, weight and slant, from the node's style and props.
    pub font: crate::style::Font,
    pub color: Rgba,
    /// Where each row sits across `rect` (button labels are centered).
    pub align: Align,
    /// An icon (its character in the icon font) drawn before the text, at the
    /// text's size and colour, as one line with it: a button's icon.
    pub icon: Option<char>,
    /// One line, ended with "…" where it doesn't fit `rect`'s width.
    pub truncate: bool,
    /// Styled as its syntax says, in these colours (a text area's `syntax`).
    pub highlight: Option<crate::syntax::Highlight>,
    /// Its text in runs of their own font, size and colour (a label's `runs`).
    pub runs: Option<crate::rich::Runs>,
    /// An outline round each glyph, in this colour (a label's `stroke`): drawn
    /// from its curves, over the glyphs.
    pub stroke: Option<(Rgba, Arc<crate::paths::Stroke>)>,
    /// Outlines and a shadow behind its glyphs (a label's `outlines` and
    /// `shadow`), in logical px: drawn from its curves.
    pub effects: Option<Arc<Effects>>,
    /// A gradient its glyphs are filled with, under its colour (a label's
    /// `background-clip: text`). Its outlines, shadow and stroke stay their own
    /// colours.
    pub fill: Option<Arc<TextFill>>,
    pub rect: Rect,
    pub clip: Rect,
}

/// A gradient text is filled with: laid out across `rect`, the box of the node
/// whose background it is, as CSS's `background-clip: text` lays it out.
#[derive(Debug, Clone, PartialEq)]
pub struct TextFill {
    pub gradient: Gradient,
    pub rect: Rect,
}

impl TextItem {
    /// How far its outline, outlines or shadow draw past its glyphs, at most.
    pub fn reach(&self) -> f32 {
        let stroke = self.stroke.as_ref().map_or(0.0, |(_, s)| s.reach());
        stroke.max(self.effects.as_ref().map_or(0.0, |e| e.reach()))
    }
}

/// Where text's rows sit across its rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    /// At the start of the text's own direction: the right edge for
    /// right-to-left text.
    #[default]
    Left,
    Center,
    Right,
    /// At the left edge whatever the text's direction, for text placed run
    /// by run where it starts (HTML), in a rectangle with room to spare.
    FlushLeft,
    /// Spread to both edges, but for a paragraph's last row.
    Justified,
}

/// A path node's shape, filled, drawn by the GPU from its curves (see
/// [`crate::paths`] and [`crate::curves`]).
#[derive(Debug, Clone)]
pub struct PathItem {
    pub node: NodeId,
    /// Its curves, parsed and checked.
    pub geometry: Arc<crate::paths::Geometry>,
    /// Where path (0, 0) lands, and logical px per path unit.
    pub origin: (f32, f32),
    pub scale: f32,
    pub color: Rgba,
    /// A gradient under its colour, which is then transparent: laid out across
    /// its geometry's bounds in path units, its lengths path units too, so it
    /// scales with the shape. A stroke's is across the same box, not the
    /// stroke's own.
    pub gradient: Option<Arc<Gradient>>,
    /// Filled, or stroked.
    pub paint: Paint,
    /// Where it draws: its curves' box, placed (and a stroke's reach round it).
    pub rect: Rect,
    pub clip: Rect,
}

impl PartialEq for PathItem {
    fn eq(&self, o: &Self) -> bool {
        self.node == o.node
            && self.geometry.key == o.geometry.key
            && self.origin == o.origin
            && self.scale == o.scale
            && self.color == o.color
            && self.gradient == o.gradient
            && self.paint == o.paint
            && self.rect == o.rect
            && self.clip == o.clip
    }
}

/// How a path is drawn.
#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    /// Filled, by the even-odd rule or nonzero.
    Fill { even_odd: bool },
    /// Its outline drawn along (see [`crate::paths::Stroke`]).
    Stroke(Arc<crate::paths::Stroke>),
    /// Its shape grown `by` path units all round (an outline behind it, or its
    /// shadow; see [`crate::paths::spread`]), its edge faded over `blur` path
    /// units each way.
    Spread { by: f32, even_odd: bool, blur: f32 },
}

/// Outlines round a shape and shadows under it: a label's or path's
/// `outlines` and `shadow`, or a label's `text-outline` and `text-shadow`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Effects {
    /// Bands round the shape, innermost first: each one's colour and how far
    /// its outer edge reaches out (each band's width added to those inside).
    pub outlines: Vec<(Rgba, f32)>,
    /// Copies under it all, the first on top.
    pub shadows: Vec<Shadow>,
}

/// A copy of a shape and its outlines, moved and softened, drawn under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shadow {
    pub dx: f32,
    pub dy: f32,
    /// How far its edge fades, each way, as CSS's blur radius: 0 is hard.
    pub blur: f32,
    /// How much bigger than the shape it is, all round, before it's blurred
    /// (CSS's spread): a glow round thin text.
    pub spread: f32,
    pub color: Rgba,
}

impl Effects {
    /// How far the outermost outline reaches out (0 with none).
    pub fn spread(&self) -> f32 {
        self.outlines.last().map_or(0.0, |o| o.1)
    }

    /// How far it draws past the shape, at most, each way.
    pub fn reach(&self) -> f32 {
        let s = self.spread();
        let shadow = |h: &Shadow| s + h.spread + h.dx.abs().max(h.dy.abs()) + h.blur;
        self.shadows.iter().map(shadow).fold(s, f32::max)
    }
}

impl PathItem {
    /// The same shape moved by (`dx`, `dy`).
    pub fn shifted(&self, dx: f32, dy: f32) -> PathItem {
        let mut out = self.clone();
        out.origin = (out.origin.0 + dx, out.origin.1 + dy);
        out.rect.x += dx;
        out.rect.y += dy;
        if out.clip != Rect::INFINITE {
            out.clip.x += dx;
            out.clip.y += dy;
        }
        out
    }
}

/// A blob image, drawn over the layer's rects and under its text.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageItem {
    pub node: NodeId,
    /// The blob's SHA-256.
    pub blob: String,
    /// The decoded pixels, once loaded (the desktop fills these in).
    pub pixels: Option<std::sync::Arc<crate::image::Image>>,
    /// Or a surface's frame in a dma-buf on the GPU, drawn in place, rows bottom
    /// first (the desktop fills this in).
    pub shared: Option<std::sync::Arc<crate::surface::SharedBuffer>>,
    pub rect: Rect,
    pub clip: Rect,
    pub radius: f32,
    /// The part of the picture drawn over `rect`, in fractions of its width and
    /// height: all of it ([`Rect::UNIT`]) unless `fit: cover` crops it.
    pub uv: Rect,
    /// Quarter turns clockwise, 0 to 3, the picture is drawn turned by: an
    /// image node's `turn`. `uv` is a part of the turned picture.
    pub turn: u8,
    /// Or a shader node's effect, rendered for the node first (see
    /// [`crate::shader`]); `blob` then only names its texture.
    pub shader: Option<std::sync::Arc<crate::effects::ShaderSpec>>,
    /// Or a group with effects, drawn into a texture first (see
    /// [`crate::groups`]); `blob` then only names it.
    pub group: Option<Arc<crate::groups::Group>>,
}

/// Everything under one child of the root draws as one layer: its rects, then its
/// text. Windows are root children, so a window on top covers the text of the
/// windows beneath it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Layer {
    /// Which layer this is from frame to frame: the root child it was drawn from, and
    /// which part of it (a dialog starts a new part). Damage tracking matches layers by
    /// it ([`crate::damage`]).
    pub key: (NodeId, u32),
    pub quads: Vec<QuadItem>,
    pub texts: Vec<TextItem>,
    pub images: Vec<ImageItem>,
    /// Vector shapes (path nodes), drawn over the layer's rects and images and
    /// under its text.
    pub paths: Vec<PathItem>,
    /// Drawn faded or moved as a whole: a window animating.
    pub effect: Option<Effect>,
    /// Its items are where they'd be untransformed, and drawn through this
    /// (logical px): what's inside a rotated, scaled or skewed group (see
    /// [`crate::transform`]). A group with a transform starts a layer part of
    /// its own, and what follows it in the window another.
    pub transform: Option<crate::transform::Affine>,
    /// What a canvas with many children draws through its view: set on each part
    /// of the window holding the canvas's children, so the canvas can go on a
    /// display plane of its own (see [`crate::canvas_plane`]). It changes nothing
    /// drawn. Boxed, as `scroll` is, for the layer's size.
    pub canvas: Option<Box<CanvasPart>>,
    /// Drawn through a canvas being zoomed: its curves may be drawn soft, from
    /// what was kept at another zoom (see [`crate::stills`]), until it settles.
    /// 0 if not. Once the view stops, it counts the frames its curves are drawn
    /// sharp over, so each differs from the last and is drawn.
    pub zooming: u32,
    /// The scroll view being scrolled, if it's in this window and could go on a
    /// display plane of its own (see [`crate::scroll_plane`]): on the window's last
    /// layer. It changes nothing drawn.
    pub scroll: Option<Box<crate::scroll_plane::ScrollPart>>,
    /// Where a document's links are, and the address of each, for a PDF of it. They change
    /// nothing drawn.
    pub links: Option<Box<Vec<(Rect, String)>>>,
}

/// Each window drawn makes a list of layers, which starts with room for four. glibc
/// hands out up to 1032 bytes from a cache for each thread, and looks further for
/// more: with 264-byte layers, drawing a scrolled mail took 3% more instructions.
/// Box what few layers have.
const _: () = assert!(size_of::<Layer>() * 4 <= 1032);

/// The canvas a layer part draws the children of (see [`Layer::canvas`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CanvasPart {
    /// The canvas node.
    pub node: NodeId,
    /// Where the canvas shows (its rectangle within what clips it), as the
    /// layer's own transform places it: logical px, moved as the layer is.
    pub shown: Rect,
    /// The same in its children's coordinates: what they may draw in, as the
    /// walk clips them (see [`crate::canvas::child_clip`]).
    pub clip: Rect,
    /// A pinch or zoom is under way: the view may change again soon.
    pub zooming: bool,
}

/// Snow over the desktop, for the renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particles {
    /// Animation seconds, already scaled by the speed.
    pub time: f32,
    /// Flakes per million logical pixels.
    pub per_megapixel: f32,
}

impl Particles {
    /// How many flakes cover a screen of `w` by `h` logical pixels.
    pub fn count(&self, w: f32, h: f32) -> u32 {
        (self.per_megapixel * w * h / 1e6).round().clamp(0.0, 20_000.0) as u32
    }
}

pub fn text_bounds(t: &TextItem) -> Rect {
    let area = if t.rect.w > 0.0 { t.rect } else { Rect { x: t.clip.x, w: t.clip.w, ..t.rect } };
    // A stroke reaches out past the glyphs.
    let reach = t.reach();
    area.expand(reach).intersect(&t.clip)
}

/// Everything a layer can draw on (logical pixels), as damage tracking sees it.
pub fn layer_bounds(l: &Layer) -> Option<Rect> {
    let mut acc: Option<Rect> = None;
    let mut add = |r: Rect| {
        if !r.is_empty() {
            acc = Some(acc.map_or(r, |a| a.union(&r)));
        }
    };
    l.quads.iter().for_each(|q| add(q.rect.expand(2.0).intersect(&q.clip)));
    l.texts.iter().for_each(|t| add(text_bounds(t).expand(2.0)));
    l.images.iter().for_each(|i| add(i.rect.expand(2.0).intersect(&i.clip)));
    l.paths.iter().for_each(|p| add(p.rect.expand(2.0).intersect(&p.clip)));
    // Inside a transform, the box round where it's drawn.
    match l.transform {
        Some(t) => acc.map(|r| t.bounds(r).expand(2.0)),
        None => acc,
    }
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct DrawList {
    pub layers: Vec<Layer>,
    /// Snow over the desktop (see [`crate::background`]), drawn over the backdrop and
    /// under every layer.
    pub particles: Option<Particles>,
    /// While the background animates: where the desktop shows, logical pixels. A
    /// change to the first layer (the desktop's own) or to `particles` damages only
    /// these, not the screen under the windows ([`crate::damage`]).
    pub backdrop_damage: Option<Vec<Rect>>,
}

impl Default for Scene {
    fn default() -> Self {
        Self::new()
    }
}

impl Scene {
    pub fn new() -> Self {
        let mut nodes = HashMap::default();
        nodes.insert(
            ROOT,
            Node { kind: NodeKind::Group, props: Props::new(), children: Vec::new(), parent: None },
        );
        Scene {
            nodes,
            dirty: true,
            layout_marks: LayoutMarks { all: true, ..LayoutMarks::default() },
            layout: HashMap::default(),
            laid: HashMap::default(),
            dialog_heights: HashMap::default(),
            last_laid: Vec::new(),
            content: HashMap::default(),
            html_docs: HashMap::default(),
            given_doc: None,
            html_laid: HashMap::default(),
            styles: {
                let builtin = Arc::new(Sheet::system());
                Styles::new(builtin.clone(), builtin, false, HashSet::default())
            },
            computed_styles: RefCell::new(None),
            style_marks: RefCell::new(StyleMarks { all: true, ..StyleMarks::default() }),
            fade: Cell::new(None),
            anim: RefCell::new(Animator::default()),
            shadowed: HashMap::default(),
            style_work: Cell::new(crate::work::Work::default()),
            shadows: true,
            draw_cache: RefCell::new(DrawCache::default()),
            window_anims: HashMap::default(),
            held: HashSet::default(),
            ghosts: Vec::new(),
            generation: 0,
            canvas_index: RefCell::new(HashMap::default()),
            blending: HashSet::default(),
            objects: HashMap::default(),
            scroll_plane: false,
            scrolled: None,
            scroll_why: Cell::new(None),
        }
    }

    // --- Scrolling on a display plane ------------------------------------------------

    /// Draw the scroll view scrolled last as a picture too, for a display plane to
    /// show (see [`crate::scroll_plane`]), or not.
    pub fn set_scroll_plane(&mut self, on: bool) {
        self.scroll_plane = on;
        self.scrolled = None;
    }

    /// Nothing has been scrolled for a while: the frame draws it all again, until
    /// something is.
    pub fn rest_scroll(&mut self) {
        if self.scrolled.take().is_some() {
            self.dirty = true;
        }
    }

    /// The scroll view or list scrolled last, if it may go on a plane, and why it
    /// can't, if so.
    pub fn scrolled(&self) -> Option<(NodeId, Option<&'static str>)> {
        self.scrolled.filter(|id| self.nodes.contains_key(id)).map(|id| (id, self.scroll_why.get()))
    }

    /// Note what `op`, about to be applied, scrolls: the plane goes to what moved
    /// last, a scroll view or a canvas.
    fn note_scroll(&mut self, op: &SceneOp) {
        let SceneOp::Set { id, props } = op else { return };
        if !self.scroll_plane {
            return;
        }
        match self.nodes.get(id).map(|n| n.kind) {
            Some(NodeKind::Scroll | NodeKind::Vlist) if props.contains_key("_scroll") => {
                self.scrolled = Some(*id);
            }
            Some(NodeKind::Canvas) if props.contains_key("_view") => self.scrolled = None,
            _ => {}
        }
    }

    // --- Window shadows ------------------------------------------------------------

    /// Whether app windows cast shadows.
    pub fn shadows(&self) -> bool {
        self.shadows
    }

    /// Draw app windows' shadows, or not, from the next frame.
    pub fn set_shadows(&mut self, on: bool) {
        if on != self.shadows {
            self.shadows = on;
            self.dirty = true;
            self.draw_cache.get_mut().all = true;
        }
    }

    /// The node whose style says what shadow root child `node` casts: its first
    /// child, the surface it's drawn on (`.window`, `.menu-surface`), if it's
    /// an app window or a menu. Shell chrome (the top bar, the dock) has none.
    /// The surface's own outer shadows are cast here rather than drawn with it,
    /// as the frame clips what's in it.
    fn shadow_surface(&self, node: &Node) -> Option<NodeId> {
        let flag = |key: &str| node.props.get(key).and_then(Value::as_bool) == Some(true);
        (flag("window") || flag("_menu")).then(|| node.children.first().copied()).flatten()
    }

    /// Inside the border of root child `node`, drawn at `rect`, if it's an app
    /// window with a surface (not a desktop widget's) and rounded corners, all
    /// alike.
    fn window_inside(
        &self,
        node: &Node,
        rect: Rect,
        styles: &HashMap<NodeId, Style>,
    ) -> Option<crate::draw::Inside> {
        let flag = |n: &Node, key: &str| n.props.get(key).and_then(Value::as_bool) == Some(true);
        let surface = self.shadow_surface(node).filter(|_| flag(node, "window"))?;
        let (style, surface) = (styles.get(&surface)?, self.nodes.get(&surface)?);
        if flag(surface, "hidden") || style.corners != [None; 4] {
            return None;
        }
        crate::draw::Inside::of(rect, crate::draw::radius(&surface.props, style, 0.0))
    }

    /// The shadows root child `node`, drawn at `rect`, casts: the outer
    /// `box-shadow`s of its surface ([`Scene::shadow_surface`]), which only the
    /// system sheet styles, as apps' sheets style only what's inside a window's
    /// content. None under a maximized window (`_maximized`), where they would
    /// only darken the shell's edges, or while shadows are off. They aren't
    /// nodes, so they're never hit.
    fn cast_shadow(&self, node: &Node, rect: Rect, styles: &HashMap<NodeId, Style>) -> Vec<QuadItem> {
        let flag = |key: &str| node.props.get(key).and_then(Value::as_bool) == Some(true);
        if !self.shadows || rect.is_empty() || flag("_maximized") {
            return Vec::new();
        }
        let Some(surface) = self.shadow_surface(node) else { return Vec::new() };
        let (Some(style), Some(props)) = (styles.get(&surface), self.nodes.get(&surface).map(|n| &n.props))
        else {
            return Vec::new();
        };
        // A fading shadow (the active window's changing) as it is now.
        let moving = self.anim.borrow().moving(surface).then(|| self.moving_style(surface, style));
        let style = moving.as_ref().unwrap_or(style);
        let mut quads =
            crate::draw::outer_shadows(rect, style, crate::draw::radius(props, style, 0.0), Rect::INFINITE);
        // A menu fades in by its colours; its shadows follow its background's.
        if flag("_menu")
            && let Some(Val::Color(c)) = self.anim.borrow().value(surface, Channel::Prop("color"))
        {
            for q in &mut quads {
                q.color.0[3] = (q.color.0[3] as u32 * c.0[3] as u32 / 255) as u8;
            }
        }
        quads
    }

    // --- Transitions ---------------------------------------------------------------

    /// Advance transitions to `now`: when the frame being drawn will reach the
    /// screen. Returns whether any still run. A frame is due while any do, and
    /// once more when the last ends.
    pub fn tick(&mut self, now: std::time::Instant) -> bool {
        let anim = self.anim.get_mut();
        let was = anim.is_animating();
        let running = anim.tick(now);
        if was {
            self.dirty = true;
        }
        // Ghosts and morph targets go when their animations end.
        let anim = self.anim.get_mut();
        self.ghosts.retain(|g| anim.moving(g.id));
        self.window_anims.retain(|id, _| anim.moving(*id));
        running
    }

    /// Whether anything is moving.
    pub fn animating(&self) -> bool {
        self.anim.borrow().is_animating()
    }

    /// With reduce motion on, everything changes at once.
    pub fn set_reduce_motion(&mut self, on: bool) {
        let anim = self.anim.get_mut();
        anim.reduce_motion = on;
        if on {
            anim.clear();
            self.ghosts.clear();
            self.window_anims.clear();
        }
        self.dirty = true;
        self.draw_cache.get_mut().all = true;
    }

    /// Whether reduce motion is on.
    pub fn reduce_motion(&self) -> bool {
        self.anim.borrow().reduce_motion
    }

    /// Animate root child `id` as a whole window (or the ghost it left): see
    /// [`WindowAnim`].
    pub fn animate_window(&mut self, id: NodeId, a: WindowAnim) {
        let anim = self.anim.get_mut();
        anim.start_window(id, Channel::Opacity, a.opacity.0, a.opacity.1, a.duration, a.ease);
        anim.start_window(id, Channel::Morph, a.morph.0, a.morph.1, a.duration, a.ease);
        if anim.moving(id) {
            self.window_anims.insert(id, a);
        }
        self.dirty = true;
    }

    /// End root child `id`'s whole-window animation at once, as if it had run, and
    /// drop any ghost it left.
    pub fn end_window_animation(&mut self, id: NodeId) {
        let anim = self.anim.get_mut();
        anim.stop(id, Channel::Opacity);
        anim.stop(id, Channel::Morph);
        self.window_anims.remove(&id);
        self.drop_ghost(id);
        self.dirty = true;
    }

    /// Whether any window (or ghost) is opening, closing, minimizing or restoring.
    pub fn windows_animating(&self) -> bool {
        !self.window_anims.is_empty()
    }

    /// Whether root child `id` (or its ghost) is in an animation a display plane may
    /// show: opening or closing (see [`WindowAnim::plane`]).
    pub fn animates_on_plane(&self, id: NodeId) -> bool {
        self.window_anims.get(&id).is_some_and(|a| a.plane)
    }

    /// Whether root child `id` is at the first, still invisible, frame of growing in on
    /// a display plane: time to draw it into the plane's buffer (see
    /// [`crate::overlay::take_ahead`]). Not a crossfade in place (reduce motion).
    pub fn about_to_open(&self, id: NodeId) -> bool {
        self.window_anims.get(&id).is_some_and(|a| a.plane && a.opacity.0 <= 0.0 && a.morph.0 != a.morph.1)
            && self.anim.borrow().starting(id, Channel::Opacity)
    }

    /// Root child `id`, [about to open](Scene::about_to_open), was drawn into the
    /// plane's buffer: see [`Animator::drawn_ahead`].
    pub fn drawn_ahead(&mut self, id: NodeId, frame: std::time::Duration, most: std::time::Duration) {
        self.anim.get_mut().drawn_ahead(id, frame, most);
    }

    /// Whether root child `id` (or its ghost) is animating as a whole window.
    pub fn window_animating(&self, id: NodeId) -> bool {
        let anim = self.anim.borrow();
        anim.value(id, Channel::Opacity).is_some() || anim.value(id, Channel::Morph).is_some()
    }

    /// Don't draw root child `id` until [`Scene::reveal`]: a window waiting for its
    /// app's first frame.
    pub fn hold(&mut self, id: NodeId) {
        self.held.insert(id);
        self.dirty = true;
    }

    /// Draw root child `id` again. Returns whether it was held.
    pub fn reveal(&mut self, id: NodeId) -> bool {
        self.dirty = true;
        self.held.remove(&id)
    }

    /// Whether root child `id` is held back ([`Scene::hold`]).
    pub fn is_held(&self, id: NodeId) -> bool {
        self.held.contains(&id)
    }

    /// Keep root child `id`'s layers as they're drawn now, as a ghost drawn in its
    /// place in the stack once it's gone (destroyed or hidden), until an animation
    /// started on it with [`Scene::animate_window`] ends. Returns whether there was
    /// anything to keep. Any ghost it already had is replaced.
    pub fn ghost(&mut self, id: NodeId) -> bool {
        self.ghosts.retain(|g| g.id != id);
        if self.held.contains(&id) {
            return false;
        }
        let styles = self.styles();
        let mut layers = Vec::new();
        let frame = self.child_layers(id, (0.0, 0.0), &styles, &mut layers);
        let Some(frame) = frame.filter(|_| layers.iter().any(|l| !l.quads.is_empty())) else {
            return false;
        };
        let top = self.top_level();
        let below = top.iter().position(|c| *c == id).and_then(|i| i.checked_sub(1)).map(|i| top[i]);
        self.ghosts.push(Ghost { id, below, frame, layers });
        self.dirty = true;
        true
    }

    /// Keep root child `id`'s layers as they're drawn now as a ghost drawn just
    /// above it while it stays shown, under [`snapshot_id`]`(id)` (its layers'
    /// keys and its animations): what a window looked like before it changed
    /// size, crossfading into how it looks after. Returns the snapshot's id and
    /// the window's frame on screen, if there was anything to keep. Any snapshot
    /// it already had is replaced.
    pub fn snapshot(&mut self, id: NodeId) -> Option<(NodeId, Rect)> {
        let snap = snapshot_id(id);
        self.end_window_animation(snap);
        if self.held.contains(&id) || self.has_ghost(id) {
            return None;
        }
        let styles = self.styles();
        let mut layers = Vec::new();
        let frame = self.child_layers(id, (0.0, 0.0), &styles, &mut layers);
        let frame = frame.filter(|_| layers.iter().any(|l| !l.quads.is_empty()))?;
        for l in &mut layers {
            l.key.0 = snap;
        }
        self.ghosts.push(Ghost { id: snap, below: Some(id), frame, layers });
        self.dirty = true;
        Some((snap, frame))
    }

    /// Drop root child `id`'s ghost, if it has one.
    pub fn drop_ghost(&mut self, id: NodeId) {
        let before = self.ghosts.len();
        self.ghosts.retain(|g| g.id != id);
        if self.ghosts.len() != before {
            self.dirty = true;
        }
    }

    /// Whether root child `id` left a ghost that's still drawn.
    pub fn has_ghost(&self, id: NodeId) -> bool {
        self.ghosts.iter().any(|g| g.id == id)
    }

    /// The effect root child (or ghost) `id`, whose frame is at `frame`, is drawn
    /// with now, if it's animating as a whole window.
    fn effect_of(&self, id: NodeId, frame: Rect) -> Option<Effect> {
        let anim = self.anim.borrow();
        let num = |c| match anim.value(id, c) {
            Some(Val::Num(n)) => Some(n),
            _ => None,
        };
        let (opacity, morph) = (num(Channel::Opacity), num(Channel::Morph));
        if opacity.is_none() && morph.is_none() {
            return None;
        }
        let morph = morph.unwrap_or(0.0);
        let mut opacity = opacity.unwrap_or(1.0);
        let (to, warp) = match self.window_anims.get(&id).map(|a| a.toward) {
            Some(Toward::Genie(into)) if morph != 0.0 => {
                opacity *= crate::winanim::genie_opacity(morph);
                (frame, Some(Genie { into, t: morph }))
            }
            Some(t) if morph != 0.0 => (lerp_rect(frame, t.rect(frame), morph), None),
            _ => (frame, None),
        };
        let effect = Effect { opacity: opacity.clamp(0.0, 1.0), from: frame, to, warp };
        (!effect.is_identity()).then_some(effect)
    }

    /// Move node `id`'s prop `prop` (one of [`anim::PROPS`]) from `from` to the
    /// value it has now.
    pub fn animate_from(
        &mut self,
        id: NodeId,
        prop: &'static str,
        from: Val,
        duration: std::time::Duration,
        ease: Ease,
    ) {
        let Some(to) = self.prop_value(id, prop, self.nodes.get(&id).and_then(|n| n.props.get(prop))) else {
            return;
        };
        self.anim.get_mut().start(id, Channel::Prop(prop), from, to, duration, ease);
        self.dirty = true;
    }

    /// A prop's value as a transition moves it: a number for `x` and `y`, a
    /// colour (in node `id`'s style) for the rest, or a list of them for a
    /// gradient's colours.
    fn prop_value(&self, id: NodeId, prop: &str, v: Option<&Value>) -> Option<Val> {
        // A transform prop that isn't set is where it does nothing, so a group
        // can turn from upright.
        if v.is_none() && prop == "opacity" {
            return Some(Val::Num(1.0));
        }
        if v.is_none() && crate::transform::PROPS.contains(&prop) {
            let rest = if prop.starts_with("scale") {
                1.0
            } else if prop.starts_with("origin") {
                0.5
            } else {
                0.0
            };
            return Some(Val::Num(rest));
        }
        let v = v?;
        match (prop, v) {
            ("x" | "y" | "opacity", _) => v.as_f64().map(|n| Val::Num(n as f32)),
            (p, _) if crate::transform::PROPS.contains(&p) => v.as_f64().map(|n| Val::Num(n as f32)),
            ("gradient" | "border_gradient", Value::Array(_)) => {
                crate::draw::gradient_colors(v, &self.style(id)).map(|c| Val::colors(&c))
            }
            _ => self.style(id).resolve(v.as_str()?).map(Val::Color),
        }
    }

    /// The transitions a `set` of `props` on `id` starts: each prop its
    /// `transition` names, from where it is now to its new value.
    fn transitions(&self, id: NodeId, props: &Props) -> Vec<(&'static str, Val, Val, anim::Spec)> {
        let Some(node) = self.nodes.get(&id) else { return Vec::new() };
        let mut out = Vec::new();
        for prop in anim::PROPS {
            let Some(new) = props.get(prop) else { continue };
            let spec = anim::spec(props, prop).or_else(|| anim::spec(&node.props, prop));
            let Some(spec) = spec else { continue };
            let shown = self.anim.borrow().value(id, Channel::Prop(prop));
            let (Some(from), Some(to)) = (
                shown.or_else(|| self.prop_value(id, prop, node.props.get(prop))),
                self.prop_value(id, prop, Some(new)),
            ) else {
                continue;
            };
            out.push((prop, from, to, spec));
        }
        out
    }

    /// Node `id` as it's drawn now: its moving props at their current values.
    fn moving_node(&self, id: NodeId, node: &Node) -> Node {
        let anim = self.anim.borrow();
        let mut node = node.clone();
        for prop in anim::PROPS {
            match anim.value(id, Channel::Prop(prop)) {
                Some(Val::Num(n)) => {
                    node.props.insert(prop.into(), n.into());
                }
                Some(Val::Color(c)) => {
                    node.props.insert(prop.into(), anim::hex(c).into());
                }
                Some(Val::Colors(list, len)) => {
                    node.props.insert(prop.into(), list[..len].iter().map(|&c| anim::hex(c)).collect());
                }
                Some(Val::Shadow(_)) | None => {}
            }
        }
        if let Some(Val::Num(t)) = anim.value(id, Channel::Appear) {
            node.props.insert("_appear".into(), t.into());
        }
        node
    }

    /// Node `id`'s style as it's drawn now: its fading colours at their current values.
    fn moving_style(&self, id: NodeId, style: &Style) -> Style {
        let anim = self.anim.borrow();
        let mut style = style.clone();
        let at = |c: StyleColor| match anim.value(id, Channel::Style(c)) {
            Some(Val::Color(c)) => Some(c),
            _ => None,
        };
        if let Some(c) = at(StyleColor::Color) {
            style.color = c;
        }
        if let Some(c) = at(StyleColor::Accent) {
            style.accent = c;
        }
        if let Some(c) = at(StyleColor::Background) {
            style.background = Some(c);
        }
        if let Some(c) = at(StyleColor::Border) {
            style.border = Some(c);
        }
        // A fading shadow, there while it fades, even into none; text's too.
        if let Some(Val::Shadow(s)) = anim.value(id, Channel::Style(StyleColor::Shadow)) {
            style.shadow = Some(s);
        }
        if let Some(Val::Shadow(s)) = anim.value(id, Channel::Style(StyleColor::TextShadow)) {
            style.text_shadow = Some(s);
        }
        if let Some(Val::Shadow(s)) = anim.value(id, Channel::Style(StyleColor::TextOutline)) {
            style.text_outline = Some(s);
        }
        if let (Some(Val::Colors(colors, len)), Some(g)) =
            (anim.value(id, Channel::Style(StyleColor::Image)), style.background_image.as_deref())
        {
            style.background_image = Some(Arc::new(g.clone().with_colors(&colors[..len])));
        }
        if let (Some(Val::Colors(colors, len)), Some(b)) =
            (anim.value(id, Channel::Style(StyleColor::BorderImage)), style.border_gradient.as_deref())
        {
            let gradient = b.gradient.clone().with_colors(&colors[..len]);
            style.border_gradient = Some(Arc::new(BorderGradient { gradient, mode: b.mode }));
        }
        style
    }

    /// Fade the colours that changed between each node's last style and its new
    /// one.
    fn fade_styles(&self, before: &HashMap<NodeId, Style>, after: &HashMap<NodeId, Style>) {
        let fade = self.fade.take();
        for (id, new) in after {
            let Some(old) = before.get(id) else { continue };
            self.fade_style(*id, old, new, fade);
        }
    }

    /// Fade node `id`'s colours from `old`'s to `new`'s: over `fade` if it's
    /// given, otherwise as a state change does. That takes `new`'s
    /// `transition` where a sheet sets one (as in CSS, the style it changes
    /// to says how), and [`anim::STATE_FADE`] where none does. A press shows at
    /// once, as feedback should, unless a `:pressed` rule asks for a transition;
    /// letting go fades.
    fn fade_style(&self, id: NodeId, old: &Style, new: &Style, fade: Option<std::time::Duration>) {
        let mut anim = self.anim.borrow_mut();
        {
            let pressed =
                self.nodes.get(&id).and_then(|n| n.props.get("pressed")) == Some(&Value::Bool(true));
            let how = |channel: StyleColor| match (fade, &new.transition) {
                (Some(d), _) => (d, Ease::Out),
                (None, Some(t)) if !pressed || t.on_press => {
                    t.fade(channel).unwrap_or((std::time::Duration::ZERO, Ease::Out))
                }
                (None, _) if pressed => (std::time::Duration::ZERO, Ease::Out),
                (None, _) => (anim::STATE_FADE, Ease::Out),
            };
            let pairs = [
                (StyleColor::Color, Some(old.color), Some(new.color)),
                (StyleColor::Accent, Some(old.accent), Some(new.accent)),
                (StyleColor::Background, old.background, new.background),
                (StyleColor::Border, old.border, new.border),
            ];
            for (channel, from, to) in pairs {
                if let (Some(from), Some(to)) = (from, to)
                    && from != to
                {
                    let (duration, ease) = how(channel);
                    anim.start(id, Channel::Style(channel), Val::Color(from), Val::Color(to), duration, ease);
                }
            }
            // A shadow's sizes and colour move together, shadow by shadow. One
            // that comes or goes fades in or out from a clear copy of itself.
            // Text's shadows and outlines (an outline a shadow spread by its
            // width) the same way.
            let lists = [
                (StyleColor::Shadow, old.shadow, new.shadow),
                (StyleColor::TextShadow, old.text_shadow, new.text_shadow),
                (StyleColor::TextOutline, old.text_outline, new.text_outline),
            ];
            for (channel, old, new) in lists {
                if let Some((from, to)) = anim::shadow_pair(old, new) {
                    let (duration, ease) = how(channel);
                    anim.start(
                        id,
                        Channel::Style(channel),
                        Val::Shadow(from),
                        Val::Shadow(to),
                        duration,
                        ease,
                    );
                }
            }
            // A gradient's colours fade too (the theme's, say), when it's the same
            // gradient in other colours; any other change shows at once.
            let borders = (old.border_gradient.as_deref(), new.border_gradient.as_deref());
            let pairs = [
                (
                    StyleColor::Image,
                    old.background_image.as_deref().cloned(),
                    new.background_image.as_deref().cloned(),
                ),
                (
                    StyleColor::BorderImage,
                    borders
                        .0
                        .filter(|b| borders.1.is_some_and(|n| n.mode == b.mode))
                        .map(|b| b.gradient.clone()),
                    borders.1.map(|b| b.gradient.clone()),
                ),
            ];
            for (channel, from, to) in pairs {
                if let (Some(from), Some(to)) = (from, to)
                    && from != to
                    && from.clone().with_colors(&to.colors().collect::<Vec<_>>()) == to
                {
                    let colors = |g: Gradient| Val::colors(&g.colors().collect::<Vec<_>>());
                    let (duration, ease) = how(channel);
                    anim.start(id, Channel::Style(channel), colors(from), colors(to), duration, ease);
                }
            }
        }
    }

    // --- Styles --------------------------------------------------------------------

    /// Whether the dark theme is on.
    pub fn dark(&self) -> bool {
        self.styles.dark
    }

    /// Switch between the light and dark themes. Everything restyles at once.
    pub fn set_dark(&mut self, dark: bool) {
        if dark == self.styles.dark {
            return;
        }
        // Colour props that name a variable ($surface, ...), or a gradient's list
        // naming one, change with the theme too: note them as they are, to fade from.
        let names_var = |v: &Value| v.as_str().is_some_and(|s| s.starts_with('$') || s.starts_with("var("));
        let mut before = Vec::new();
        for (&id, node) in &self.nodes {
            for prop in ["color", "text_color", "border_color", "gradient", "border_gradient"] {
                let Some(v) = node.props.get(prop) else { continue };
                let themed = names_var(v) || v.as_array().is_some_and(|list| list.iter().any(names_var));
                if themed && let Some(was) = self.prop_value(id, prop, Some(v)) {
                    before.push((id, prop, was));
                }
            }
        }
        self.rebuild(self.styles.system.clone(), dark);
        self.fade.set(Some(anim::THEME_FADE));
        for (id, prop, was) in before {
            self.animate_from(id, prop, was, anim::THEME_FADE, Ease::Out);
        }
    }

    /// What text of weight 400 is drawn at in the UI's fonts.
    pub fn font_weight(&self) -> u16 {
        self.styles.font_weight
    }

    /// Draw text of weight 400 at `weight`, and other weights as much heavier or
    /// lighter. Everything is styled and laid out again, in the next frame: however
    /// many times it changes before then, once.
    pub fn set_font_weight(&mut self, weight: u16) {
        if weight != self.styles.font_weight {
            self.styles.font_weight = weight;
            self.style_marks.get_mut().all = true;
            self.restyled();
        }
    }

    /// Edits to the system style sheet (`None` for none): rules that come after the
    /// built-in sheet's. Things restyle at once, without fading, so editing a sheet
    /// live shows each change as it's typed.
    pub fn set_system_edits(&mut self, edits: Option<Arc<Sheet>>) {
        let system = match edits {
            Some(e) => Arc::new(self.styles.builtin.then(&e)),
            None => self.styles.builtin.clone(),
        };
        self.rebuild(system, self.styles.dark);
        self.fade.set(Some(std::time::Duration::ZERO));
    }

    /// Style node `id` and everything in it with the built-in system sheet only,
    /// ignoring edits: the permission prompt, which must stay readable whatever a
    /// style does.
    pub fn pin_builtin(&mut self, id: NodeId) {
        self.styles.pinned.insert(id);
        self.restyled_under(id);
    }

    /// Replace the system sheet and the theme, keeping apps' sheets.
    fn rebuild(&mut self, system: Arc<Sheet>, dark: bool) {
        let apps = std::mem::take(&mut self.styles.apps);
        let inner = std::mem::take(&mut self.styles.inner);
        let pinned = std::mem::take(&mut self.styles.pinned);
        let font_weight = self.styles.font_weight;
        self.styles = Styles::new(self.styles.builtin.clone(), system, dark, pinned);
        self.styles.font_weight = font_weight;
        (self.styles.apps, self.styles.inner) = (apps, inner);
        self.rescope(self.styles.apps.keys().copied().collect());
        self.style_marks.get_mut().all = true;
        self.restyled();
    }

    /// Style node `id` and everything in it with an app's sheet as well as those
    /// around it, or (with `None`) with those alone. Around a window's content area
    /// is the system's sheet; around a node in a window, the window's too, and that
    /// of any node it's in with a sheet of its own.
    pub fn set_app_style(&mut self, id: NodeId, sheet: Option<Arc<Sheet>>) {
        match sheet {
            Some(sheet) => {
                let around = self.scope_around(id);
                let (scope, within) = (around.with_app(sheet.clone()), around.vars.clone());
                self.styles.apps.insert(id, AppSheet { sheet, scope, within });
            }
            None => {
                self.styles.apps.remove(&id);
            }
        }
        self.rescope_in(id);
        self.restyled_under(id);
    }

    /// [`Scene::set_app_style`] for a node inside a window: its `style` prop.
    pub fn set_node_style(&mut self, id: NodeId, sheet: Option<Arc<Sheet>>) {
        match sheet {
            Some(_) => self.styles.inner.insert(id),
            None => self.styles.inner.remove(&id),
        };
        self.set_app_style(id, sheet);
    }

    /// Whether node `id`, inside a window, has a sheet of its own.
    pub fn has_node_style(&self, id: NodeId) -> bool {
        self.styles.inner.contains(&id)
    }

    /// The scope node `id` is in, whatever sheet it has itself.
    fn scope_around(&self, id: NodeId) -> &Scope {
        self.parent(id).map_or(&self.styles.scope, |p| self.scope_of(p))
    }

    /// Node `id` moved, or its scope changed: make again the scopes of the nodes
    /// inside windows with sheets of their own that are it or in it.
    fn rescope_in(&mut self, id: NodeId) {
        let within = |mut at: NodeId| loop {
            if at == id {
                return true;
            }
            match self.parent(at) {
                Some(p) => at = p,
                None => return false,
            }
        };
        let ids: Vec<NodeId> = self.styles.inner.iter().copied().filter(|&n| within(n)).collect();
        self.rescope(ids);
    }

    /// Make again the scopes of those of nodes `ids` that are in a different scope
    /// than theirs were made in, outermost first, as one is made from the other.
    fn rescope(&mut self, mut ids: Vec<NodeId>) {
        ids.sort_unstable_by_key(|&id| self.depth(id));
        for id in ids {
            let around = self.scope_around(id);
            let Some(app) = self.styles.apps.get(&id) else { continue };
            if Arc::ptr_eq(&around.vars, &app.within) {
                continue;
            }
            let (scope, within) = (around.with_app(app.sheet.clone()), around.vars.clone());
            let sheet = app.sheet.clone();
            self.styles.apps.insert(id, AppSheet { sheet, scope, within });
            self.restyled_under(id);
        }
    }

    /// Lay node `id` out again in the next layout pass, though nothing about
    /// it changed: for an html node laid out only in part while its window
    /// was being resized (see [`crate::layout::Layout::settle`]).
    pub fn relayout_node(&mut self, id: NodeId) {
        if self.nodes.contains_key(&id) {
            self.layout_marks.deep.insert(id);
            self.dirty = true;
        }
    }

    /// The sheets for node `id` and what's in it changed: style them again, draw
    /// again, and lay them out again, as fonts may have changed.
    fn restyled_under(&mut self, id: NodeId) {
        self.style_marks.get_mut().deep.insert(id);
        self.layout_marks.deep.insert(id);
        self.touch(id);
        self.dirty = true;
    }

    /// The sheets or the theme changed: style everything again, draw again, and lay
    /// everything out again, as fonts may have changed.
    fn restyled(&mut self) {
        self.dirty = true;
        self.layout_marks.all = true;
        self.draw_cache.get_mut().all = true;
    }

    /// Every node's computed style (nodes in the tree under the root).
    pub fn styles(&self) -> Arc<HashMap<NodeId, Style>> {
        if !self.style_marks.borrow().any()
            && let Some(s) = self.computed_styles.borrow().as_ref()
        {
            return s.clone();
        }
        let started = std::time::Instant::now();
        let marks = self.style_marks.take();
        let before = self.computed_styles.take();
        let (out, nodes) = match before {
            Some(mut map) if !marks.all => match self.restyle(Arc::make_mut(&mut map), &marks) {
                Some(n) => (map, n),
                None => self.compute_styles(Some(&map)),
            },
            before => self.compute_styles(before.as_deref()),
        };
        self.computed_styles.replace(Some(out.clone()));
        let mut work = self.style_work.get();
        work.add(started.elapsed(), nodes);
        self.style_work.set(work);
        out
    }

    /// Compute every node's style, fading colours that differ from `before`. Returns
    /// them, and how many there are.
    fn compute_styles(
        &self,
        before: Option<&HashMap<NodeId, Style>>,
    ) -> (Arc<HashMap<NodeId, Style>>, usize) {
        let mut out = HashMap::with_capacity_and_hasher(self.nodes.len(), Default::default());
        let scope = &self.styles.scope;
        let root = self.styles.top(scope);
        out.insert(ROOT, root.clone());
        let mut stack: Vec<(NodeId, Style, &Scope)> = Vec::new();
        for &c in self.nodes[&ROOT].children.iter().rev() {
            stack.push((c, root.clone(), scope));
        }
        while let Some((id, parent, scope)) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else { continue };
            let (scope, parent) = match self.styles.apps.get(&id) {
                _ if self.styles.pinned.contains(&id) => {
                    (&self.styles.builtin_scope, self.styles.top(&self.styles.builtin_scope))
                }
                Some(app) => (&app.scope, app.scope.root(Some(&parent))),
                None => (scope, parent),
            };
            let style = scope.compute(&parent, &self.node_info(id, node));
            for &c in node.children.iter().rev() {
                stack.push((c, style.clone(), scope));
            }
            out.insert(id, style);
        }
        if let Some(before) = before {
            self.fade_styles(before, &out);
        }
        let n = out.len();
        (Arc::new(out), n)
    }

    /// Compute again, in `map`, the styles of the nodes `marks` names, and of what's
    /// under each as far down as styles come out different; forget the styles of
    /// nodes destroyed or no longer under the root. Returns how many styles were
    /// computed, or None if everything must be.
    fn restyle(&self, map: &mut HashMap<NodeId, Style>, marks: &StyleMarks) -> Option<usize> {
        for id in &marks.gone {
            map.remove(id);
        }
        // Top down, so each is computed from its parent's new style.
        let mut order: Vec<(usize, NodeId)> = marks
            .nodes
            .iter()
            .chain(&marks.deep)
            .filter(|id| self.nodes.contains_key(id))
            .map(|&id| (self.depth(id), id))
            .collect();
        order.sort_unstable();
        let fade = self.fade.take();
        let mut done = HashSet::default();
        for (_, id) in order {
            if done.contains(&id) {
                continue;
            }
            let (parent, scope) = match self.parent_context(id, map) {
                Context::At(style, scope) => (*style, scope),
                Context::Detached => {
                    self.forget_styles(id, map);
                    continue;
                }
                Context::Unknown => return None,
            };
            // Under a deep mark, everything: the scope changed, so a style that
            // comes out the same doesn't mean what's under it does.
            let mut stack = vec![(id, parent, scope, marks.deep.contains(&id))];
            while let Some((id, parent, scope, deep)) = stack.pop() {
                let Some(node) = self.nodes.get(&id) else { continue };
                let (scope, parent) = match self.styles.apps.get(&id) {
                    _ if self.styles.pinned.contains(&id) => {
                        (&self.styles.builtin_scope, self.styles.top(&self.styles.builtin_scope))
                    }
                    Some(app) => (&app.scope, app.scope.root(Some(&parent))),
                    None => (scope, parent),
                };
                let style = scope.compute(&parent, &self.node_info(id, node));
                done.insert(id);
                let old = map.get(&id);
                if !deep && old.is_some_and(|old| old.same(&style)) {
                    // What's under it is styled from the same style as before.
                    continue;
                }
                if let Some(old) = old {
                    self.fade_style(id, old, &style, fade);
                }
                for &c in node.children.iter().rev() {
                    stack.push((c, style.clone(), scope, deep));
                }
                map.insert(id, style);
            }
        }
        Some(done.len())
    }

    /// Node `id`'s parent's style in `map`, and the scope the parent's children are
    /// styled in: the nearest pinned or app-styled node over it, else the system's.
    fn parent_context<'s>(&'s self, id: NodeId, map: &HashMap<NodeId, Style>) -> Context<'s> {
        let Some(parent) = self.parent(id) else { return Context::Detached };
        let mut scope = None;
        let mut at = parent;
        loop {
            if scope.is_none() {
                if self.styles.pinned.contains(&at) {
                    scope = Some(&self.styles.builtin_scope);
                } else if let Some(app) = self.styles.apps.get(&at) {
                    scope = Some(&app.scope);
                }
            }
            if at == ROOT {
                break;
            }
            match self.parent(at) {
                Some(p) => at = p,
                None => return Context::Detached,
            }
        }
        match map.get(&parent) {
            Some(style) => Context::At(Box::new(style.clone()), scope.unwrap_or(&self.styles.scope)),
            None => Context::Unknown,
        }
    }

    /// Forget the styles of `id` and everything in it.
    fn forget_styles(&self, id: NodeId, map: &mut HashMap<NodeId, Style>) {
        let mut stack = vec![id];
        while let Some(id) = stack.pop() {
            map.remove(&id);
            stack.extend(self.nodes.get(&id).into_iter().flat_map(|n| n.children.iter().copied()));
        }
    }

    /// How many ancestors `id` has.
    fn depth(&self, mut id: NodeId) -> usize {
        let mut n = 0;
        while let Some(p) = self.parent(id) {
            n += 1;
            id = p;
        }
        n
    }

    /// The style computing done so far (see [`crate::work::Work`]).
    pub fn style_work(&self) -> crate::work::Work {
        self.style_work.get()
    }

    /// The style computing done since this was last called, and start again.
    pub fn take_style_work(&self) -> crate::work::Work {
        self.style_work.take()
    }

    /// The style of a part the compositor draws inside node `id` (a table's
    /// header, say): as if it were a rect of class `class` inside the node, so a
    /// sheet styles it with `.class`, in the node's app's sheet or the system's.
    pub fn part_style(&self, id: NodeId, class: &str) -> Style {
        self.part_style_in(id, class, Vec::new())
    }

    /// [`Scene::part_style`] in `states`.
    pub fn part_style_in(&self, id: NodeId, class: &str, states: Vec<crate::style::State>) -> Style {
        let info = crate::style::NodeInfo { kind: NodeKind::Rect, classes: vec![class], states };
        self.scope_of(id).compute(&self.style(id), &info)
    }

    /// The scope that styles node `id`: the built-in sheet's, an app's, or the
    /// system sheet's.
    fn scope_of(&self, id: NodeId) -> &crate::style::Scope {
        let mut scope = &self.styles.scope;
        let mut at = Some(id);
        while let Some(n) = at {
            if self.styles.pinned.contains(&n) {
                scope = &self.styles.builtin_scope;
                break;
            }
            if let Some(app) = self.styles.apps.get(&n) {
                scope = &app.scope;
                break;
            }
            at = self.parent(n);
        }
        scope
    }

    /// The styles of the parts of node `id` that the compositor draws, if it
    /// has any: a list's rows and header, a slider's or toggle's thumb.
    fn parts(&self, id: NodeId, node: &Node) -> Option<crate::draw::Parts> {
        use crate::draw::Parts;
        // A thumb is in the states its slider or toggle is.
        let states = || NodeInfo::of(node.kind, &node.props).states;
        match node.kind {
            NodeKind::Vlist => Some(Parts::List(Box::new(self.list_parts(id, node)))),
            NodeKind::Scroll => Some(Parts::Scroll(self.scrollbar_metrics(id, None))),
            NodeKind::Slider => Some(Parts::Thumb {
                thumb: Box::new(self.part_style_in(id, "slider-thumb", states())),
                track: Some(Box::new(self.part_style(id, "slider-track"))),
            }),
            NodeKind::Toggle => Some(Parts::Thumb {
                thumb: Box::new(self.part_style_in(id, "toggle-thumb", states())),
                track: None,
            }),
            NodeKind::Progress => Some(Parts::Fill(Box::new(self.part_style(id, "progress-fill")))),
            _ => None,
        }
    }

    /// The styles of the parts of list `id` that the compositor draws.
    fn list_parts(&self, id: NodeId, node: &Node) -> crate::draw::ListParts {
        use crate::style::State;
        let header = crate::table::is_table(&node.props).then(|| self.part_style(id, "table-header"));
        crate::draw::ListParts {
            metrics: self.scrollbar_metrics(id, header.as_ref()),
            header,
            grid: crate::table::is_table(&node.props).then(|| self.part_style(id, "table-grid")),
            odd: self.part_style_in(id, "list-row", vec![State::Odd]),
            hover: self.part_style_in(id, "list-row", vec![State::Hover]),
            selected: self.part_style_in(id, "list-row", vec![State::Selected]),
        }
    }

    /// What styles match node `id` on: [`NodeInfo::of`] its props, and for a
    /// list's row, the class `list-row`, `:odd` by its `index`, and `:selected`
    /// while it's selected in a list with the focus.
    fn node_info<'a>(&self, id: NodeId, node: &'a Node) -> NodeInfo<'a> {
        let mut info = NodeInfo::of(node.kind, &node.props);
        let Some(list) =
            self.parent(id).and_then(|p| self.nodes.get(&p)).filter(|l| l.kind == NodeKind::Vlist)
        else {
            return info;
        };
        info.classes.push("list-row");
        if let Some(i) = node.props.get("index").and_then(Value::as_u64).map(|i| i as usize) {
            if i % 2 == 1 {
                info.states.push(crate::style::State::Odd);
            }
            let lp = &list.props;
            if lp.get("_focus").and_then(Value::as_bool) == Some(true)
                && crate::selection::ranges_from(lp.get("_selected").or(lp.get("selected")))
                    .iter()
                    .any(|&(a, b)| a <= i && i <= b)
            {
                info.states.push(crate::style::State::Selected);
            }
        }
        info
    }

    /// The nodes whose styles setting (or removing) props `keys` on node `id`
    /// changes: its own for a class or state prop (see
    /// [`crate::style::styles_with`]) or a row's `index`, and a list's rows for its
    /// selection or focus.
    fn restyled_by<'k>(&self, id: NodeId, mut keys: impl Iterator<Item = &'k String>) -> Vec<NodeId> {
        let kind = |n: NodeId| self.nodes.get(&n).map(|n| n.kind);
        let in_list = self.parent(id).and_then(kind) == Some(NodeKind::Vlist);
        let list = kind(id) == Some(NodeKind::Vlist);
        let (mut own, mut rows) = (false, false);
        for k in keys.by_ref() {
            own |= crate::style::styles_with(k) || (in_list && k == "index");
            rows |= list && matches!(k.as_str(), "_selected" | "selected" | "_focus");
        }
        let mut out = Vec::new();
        if own {
            out.push(id);
        }
        if rows && let Some(n) = self.nodes.get(&id) {
            out.extend(&n.children);
        }
        out
    }

    /// What the system sheet gives a node of `kind` and class `class` at the top
    /// of the tree, in no state, without working out any node's style: for the
    /// window chrome, which is the same in every window.
    pub fn sheet_style(&self, kind: NodeKind, class: &str) -> Style {
        let scope = &self.styles.scope;
        let info =
            crate::style::NodeInfo { kind, classes: class.split_whitespace().collect(), states: Vec::new() };
        scope.compute(&self.styles.top(scope), &info)
    }

    /// The header height and cell padding of table `id`, and the scrollbar
    /// sizes of list or scroll view `id` (see [`crate::table::Metrics`]).
    pub fn table_metrics(&self, id: NodeId) -> crate::table::Metrics {
        self.scrollbar_metrics(id, Some(&self.part_style(id, "table-header")))
    }

    /// The metrics of `header` (a table's `.table-header` part; the defaults
    /// without one), with the scrollbar sizes of node `id`'s scope.
    fn scrollbar_metrics(&self, id: NodeId, header: Option<&Style>) -> crate::table::Metrics {
        let m = header.map(crate::table::Metrics::of).unwrap_or_default();
        m.with_scrollbar(self.scope_of(id).scrollbar())
    }

    /// Node `id`'s computed style (the root's, for a node outside the tree).
    pub fn style(&self, id: NodeId) -> Style {
        let all = self.styles();
        all.get(&id).or_else(|| all.get(&ROOT)).cloned().expect("the root has a style")
    }

    pub fn node(&self, id: NodeId) -> Option<&Node> {
        self.nodes.get(&id)
    }

    /// Every node id, in no particular order.
    pub fn ids(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.keys().copied()
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(&id)?.parent
    }

    /// Whether something layout depends on changed since the last layout pass.
    pub fn needs_layout(&self) -> bool {
        self.layout_marks.any()
    }

    /// What changed since the last layout pass, for the next to lay out again.
    pub fn layout_marks(&self) -> &LayoutMarks {
        &self.layout_marks
    }

    /// Keep a layout pass's results: the trees it laid out replace what they had
    /// before, and trees whose roots are roots no longer are forgotten; every other
    /// tree keeps where it was.
    pub fn set_layout(&mut self, computed: crate::layout::Computed) {
        let crate::layout::Computed { rects, content, html, roots, laid, all } = computed;
        if all {
            self.layout.clear();
            self.content.clear();
            self.laid.clear();
        }
        self.html_laid.extend(html);
        let again: HashSet<NodeId> = laid.iter().map(|(root, _)| *root).collect();
        let stale: Vec<NodeId> =
            self.laid.keys().copied().filter(|r| again.contains(r) || !roots.contains(r)).collect();
        // Each tree laid out, or forgotten, is under one root child, which draws again.
        let cache = self.draw_cache.get_mut();
        cache.all |= all;
        cache.touched.extend(again.iter().chain(&stale).copied());
        // Forget them all before keeping any: a node can move from one tree to another.
        for root in stale {
            for id in self.laid.remove(&root).unwrap_or_default() {
                self.layout.remove(&id);
                self.content.remove(&id);
            }
        }
        self.layout.extend(rects);
        self.dialog_heights.retain(|id, _| roots.contains(id));
        for (id, _) in &laid {
            if self.nodes.get(id).is_some_and(|n| n.kind == NodeKind::Dialog)
                && let Some(r) = self.layout.get(id)
            {
                self.dialog_heights.entry(*id).or_insert(r.h);
            }
        }
        self.content.extend(content);
        self.last_laid = laid.iter().flat_map(|(_, ids)| ids.iter().copied()).collect();
        self.laid.extend(laid);
        self.layout_marks = LayoutMarks::default();
        self.dirty = true;
        self.generation += 1;
    }

    /// Compute every style again the next time they're asked for, as from scratch.
    #[cfg(any(test, feature = "checks"))]
    pub fn restyle_all(&mut self) {
        self.style_marks.get_mut().all = true;
    }

    /// Lay out everything again in the next pass, as from scratch.
    #[cfg(any(test, feature = "checks"))]
    pub fn relayout_all(&mut self) {
        self.layout_marks.all = true;
    }

    /// The nodes the last layout pass placed.
    pub fn last_laid(&self) -> &[NodeId] {
        &self.last_laid
    }

    /// Where the last layout pass put `id`, relative to its parent.
    pub fn layout_rect(&self, id: NodeId) -> Option<Rect> {
        self.layout.get(&id).copied()
    }

    /// Html node `id`'s tree, if its `doc` was a valid one.
    pub fn html_doc(&self, id: NodeId) -> Option<&Arc<simplehtml::Doc>> {
        self.html_docs.get(&id)
    }

    /// Html node `id`'s tree as the last layout pass laid it out.
    pub fn html_laid(&self, id: NodeId) -> Option<&Arc<crate::html::Laid>> {
        self.html_laid.get(&id)
    }

    /// Gives html node `id` a tree without checking it, as no app can: for
    /// tests of what a tree that breaks layout does.
    #[cfg(any(test, feature = "checks"))]
    pub fn set_html_doc_unchecked(&mut self, id: NodeId, doc: Arc<simplehtml::Doc>) {
        self.html_laid.remove(&id);
        self.html_docs.insert(id, doc);
    }

    /// Gives html node `id` a page whose tree has been read already (one a
    /// service held for it, `docFrom`): checked and kept as a `doc` set by
    /// the app is.
    pub fn give_html_doc(&mut self, id: NodeId, doc: simplehtml::Doc) {
        self.given_doc = Some(doc);
        self.apply(SceneOp::Set { id, props: Props::from_iter([("doc".to_owned(), Value::Bool(true))]) });
        self.given_doc = None;
    }

    /// Take an html node's `doc` out of `props` and keep it parsed: the tree
    /// can be large, and only layout reads it. One that isn't valid is
    /// dropped, and the node draws nothing. It's first-party only if the node
    /// says `firstParty`, and a web page only if it says `webPage`, as set with
    /// the doc or before it.
    fn set_doc(&mut self, id: NodeId, props: &mut Props) {
        let Some(doc) = props.remove("doc") else { return };
        let given = self.given_doc.take();
        self.html_laid.remove(&id);
        let before = self.html_docs.get(&id).cloned();
        if doc.is_null() && given.is_none() {
            // No page (yet): nothing to draw, and nothing wrong.
            self.html_docs.remove(&id);
            props.insert("_link".into(), Value::Null);
            return;
        }
        let says = |name: &str| {
            props
                .get(name)
                .or_else(|| self.nodes.get(&id).and_then(|n| n.props.get(name)))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        let asked = match (says("webPage"), says("firstParty")) {
            (true, _) => simplehtml::Profile::Web,
            (false, true) => simplehtml::Profile::FirstParty,
            (false, false) => simplehtml::Profile::Untrusted,
        };
        let api = props.get("api").or_else(|| self.nodes.get(&id).and_then(|n| n.props.get("api")));
        let newer = crate::html::newer_api(api);
        let asked = if newer.is_some() { simplehtml::Profile::Untrusted } else { asked };
        let parsed = match given {
            Some(doc) => crate::html::check_as(doc, asked),
            None => crate::html::parse_as(doc, asked),
        };
        match parsed {
            Ok(doc) => {
                let doc = match newer {
                    Some(v) => {
                        log::warn!(
                            "node {id}: html api {v} (this compositor has {}): shown as text",
                            crate::html::API
                        );
                        Arc::new(crate::html::plain_page(&doc))
                    }
                    None => doc,
                };
                // The keyboard's link is an index into the page's: in a page
                // with other links it would be another link.
                if before.is_some_and(|b| b.links != doc.links) {
                    props.insert("_link".into(), Value::Null);
                }
                self.html_docs.insert(id, doc);
            }
            Err(e) => {
                log::warn!("node {id}: {e}");
                self.html_docs.remove(&id);
            }
        }
    }

    /// Changes html node `id`'s page with `change`, which says whether it
    /// changed anything: if so, the page is laid out again. The page's tree
    /// is the app's, so this changes a copy; setting the doc again starts
    /// from the app's tree.
    fn change_html(&mut self, id: NodeId, change: impl FnOnce(&mut simplehtml::Doc) -> bool) {
        let Some(doc) = self.html_docs.get_mut(&id) else { return };
        let mut copy = (**doc).clone();
        if change(&mut copy) {
            *doc = Arc::new(copy);
            self.html_laid.remove(&id);
        }
    }

    /// Tells html node `id`'s page which of its hosts the app draws its own
    /// widgets in (#1042): one for each of its children that names a host by
    /// its `host` prop, in the page's order, so three children named
    /// `rating` take the first three. Their fallback isn't drawn.
    fn rehost(&mut self, id: NodeId) {
        let Some(node) = self.nodes.get(&id).filter(|n| n.kind == NodeKind::Html) else { return };
        let mut wanted: HashMap<&str, usize> = HashMap::default();
        for c in &node.children {
            if let Some(name) = self.nodes.get(c).and_then(|n| n.props.get("host")).and_then(Value::as_str) {
                *wanted.entry(name).or_default() += 1;
            }
        }
        let Some(doc) = self.html_docs.get(&id) else { return };
        let hosted: Vec<simplehtml::NodeId> = doc
            .hosts
            .iter()
            .filter(|h| {
                wanted.get_mut(h.name.as_str()).is_some_and(|n| {
                    let left = *n > 0;
                    *n = n.saturating_sub(1);
                    left
                })
            })
            .map(|h| h.node)
            .collect();
        if hosted != doc.hosted {
            self.change_html(id, |doc| {
                doc.set_hosted(hosted);
                true
            });
        }
    }

    /// Opens or closes `<details>` node `details` of html node `id`'s page,
    /// as choosing its summary does. The page's tree is the app's, so this
    /// changes a copy, which the page is laid out again from; setting the
    /// doc again starts from the app's tree.
    fn toggle_details(&mut self, id: NodeId, details: u64) {
        let Some(doc) = self.html_docs.get_mut(&id) else { return };
        let Ok(i) = usize::try_from(details) else { return };
        if !matches!(doc.nodes.get(i).map(|n| &n.kind), Some(simplehtml::Kind::Details { .. })) {
            return;
        }
        if let simplehtml::Kind::Details { open } = &mut Arc::make_mut(doc).nodes[i].kind {
            *open = !*open;
        }
        self.html_laid.remove(&id);
    }

    /// A scroll view's content size, from the last layout pass.
    pub fn scroll_content(&self, id: NodeId) -> Option<(f32, f32)> {
        self.content.get(&id).copied()
    }

    /// `root` and its visible descendants in paint order, with each one's rectangle
    /// on screen and its clip (from the last layout). `root` may be any node, a
    /// window's dialog say: the walk starts from its root child, so it's placed
    /// where it's drawn.
    pub fn paint_order(&self, root: NodeId) -> Vec<(NodeId, Rect, Rect)> {
        self.paint_order_through(root).into_iter().map(|(id, rect, clip, _)| (id, rect, clip)).collect()
    }

    /// [`Scene::paint_order`] with what each node is drawn through: inside a
    /// transformed group or a canvas, its rect and clip are in the coordinates
    /// that transform maps onto the screen.
    pub fn paint_order_through(&self, root: NodeId) -> Vec<(NodeId, Rect, Rect, Affine)> {
        self.paint_order_near(root, None)
    }

    /// [`Scene::paint_order_through`], leaving out what can't be under (`x`, `y`)
    /// on screen: no node there is missing, but some not there may be listed. Far
    /// cheaper over a window of thousands of nodes, for a hover.
    pub fn paint_order_at(&self, root: NodeId, x: f32, y: f32) -> Vec<(NodeId, Rect, Rect, Affine)> {
        self.paint_order_near(root, Some((x, y)))
    }

    fn paint_order_near(&self, root: NodeId, at: Option<(f32, f32)>) -> Vec<(NodeId, Rect, Rect, Affine)> {
        let mut top = root;
        while let Some(p) = self.parent(top).filter(|&p| p != ROOT) {
            top = p;
        }
        let mut out = Vec::new();
        self.walk_at(
            top,
            SCREEN,
            None,
            Rect::INFINITE,
            Affine::IDENTITY,
            false,
            at,
            &mut |id, _, rect, clip, xf| {
                if top == root || self.is_within(id, root) {
                    out.push((id, rect, clip, *xf));
                }
            },
        );
        out
    }

    /// What node `id` is drawn through (see [`Scene::paint_order_through`]):
    /// the identity unless it's in a transformed group or a canvas, or is a
    /// transformed group.
    pub fn transform_of(&self, id: NodeId) -> Affine {
        let mut xf = None;
        let mut top = id;
        while let Some(p) = self.parent(top).filter(|&p| p != ROOT) {
            top = p;
        }
        self.walk(top, SCREEN, None, Rect::INFINITE, Affine::IDENTITY, false, &mut |n, _, _, _, t| {
            if n == id {
                xf = Some(*t);
            }
        });
        xf.unwrap_or(Affine::IDENTITY)
    }

    /// Whether `id` is `ancestor` or inside it.
    pub fn is_within(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.parent(id) {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Every visible node's rectangle on screen and its clip, from the last layout.
    /// Inside a transformed group, where they'd be untransformed: see
    /// [`Scene::transforms`].
    pub fn screen_rects(&self) -> HashMap<NodeId, (Rect, Rect)> {
        let mut out = HashMap::default();
        for &child in self.top_level() {
            self.walk(
                child,
                SCREEN,
                None,
                Rect::INFINITE,
                Affine::IDENTITY,
                false,
                &mut |id, _, rect, clip, _| {
                    out.insert(id, (rect, clip));
                },
            );
        }
        out
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.len() == 1
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    pub fn apply_all(&mut self, ops: impl IntoIterator<Item = SceneOp>) {
        for op in ops {
            self.apply(op);
        }
    }

    /// Apply one op. Invalid ops (unknown ids, cycles) are logged and ignored:
    /// a buggy app must never be able to crash the compositor.
    ///
    /// Props the layout inspector set stay: a new value for one is kept aside,
    /// for when the inspector's is reset (see [`Scene::override_props`]).
    pub fn apply(&mut self, mut op: SceneOp) {
        if let SceneOp::Set { id, props } = &mut op
            && let Some(held) = self.shadowed.get_mut(id)
        {
            props.retain(|k, v| match held.get_mut(k) {
                Some(own) => {
                    *own = std::mem::take(v);
                    false
                }
                None => true,
            });
            if props.is_empty() {
                return;
            }
        }
        self.apply_op(op);
    }

    // --- The layout inspector's overrides ------------------------------------------

    /// Show `props` on node `id` over its own, for the layout inspector, until
    /// [`Scene::reset_overrides`]. Returns false if there's no such node.
    pub fn override_props(&mut self, id: NodeId, props: Props) -> bool {
        let Some(node) = self.nodes.get(&id) else { return false };
        let held = self.shadowed.entry(id).or_default();
        for k in props.keys() {
            if !held.contains_key(k) {
                held.insert(k.clone(), node.props.get(k).cloned().unwrap_or(Value::Null));
            }
        }
        self.set_or_remove(id, props);
        true
    }

    /// Put back node `id`'s own values of the props in `keys` the inspector set,
    /// or of all of them if `keys` is empty. Returns how many went back.
    pub fn reset_overrides(&mut self, id: NodeId, keys: &[String]) -> usize {
        let Some(held) = self.shadowed.get_mut(&id) else { return 0 };
        let back: Props = if keys.is_empty() {
            std::mem::take(held)
        } else {
            keys.iter().filter_map(|k| held.remove_entry(k)).collect()
        };
        if held.is_empty() {
            self.shadowed.remove(&id);
        }
        let n = back.len();
        if n > 0 {
            self.set_or_remove(id, back);
        }
        n
    }

    /// Set `props` on node `id`, removing those that are null (none of its own).
    fn set_or_remove(&mut self, id: NodeId, props: Props) {
        let (gone, set): (Props, Props) = props.into_iter().partition(|(_, v)| v.is_null());
        if !gone.is_empty()
            && let Some(node) = self.nodes.get_mut(&id)
        {
            for k in gone.keys() {
                node.props.remove(k);
            }
            self.note_blend(id);
            self.layout_marks.deep.insert(id);
            self.layout_marks.roots |= gone.contains_key("hidden");
            self.layout_marks.shape |= self.layout_marks.roots;
            self.touch(id);
            let restyled = self.restyled_by(id, gone.keys());
            self.style_marks.get_mut().nodes.extend(restyled);
        }
        self.apply_op(SceneOp::Set { id, props: set });
    }

    /// The props the inspector set on node `id`, each with the node's own value.
    pub fn overridden(&self, id: NodeId) -> Option<&Props> {
        self.shadowed.get(&id)
    }

    /// The nodes the inspector has set props on.
    pub fn overridden_nodes(&self) -> Vec<NodeId> {
        self.shadowed.keys().copied().collect()
    }

    fn apply_op(&mut self, op: SceneOp) {
        self.dirty = true;
        // What could move a canvas's child: setting props on one (on anything
        // else, only through layout, which counts too), or changing the tree.
        let moves = match &op {
            SceneOp::Set { id, .. } => self
                .nodes
                .get(id)
                .and_then(|n| n.parent)
                .and_then(|p| self.nodes.get(&p))
                .is_some_and(|p| p.kind == NodeKind::Canvas),
            SceneOp::Listen { .. } => false,
            _ => true,
        };
        if moves {
            self.generation += 1;
        }
        // Transitions start from the old values, so find them before the change.
        let starts = match &op {
            SceneOp::Set { id, props } => self.transitions(*id, props),
            _ => Vec::new(),
        };
        let appears = matches!(&op, SceneOp::Set { id, props }
            if props.get("hidden") == Some(&Value::Bool(false))
                && self.nodes.get(id).is_some_and(|n| n.kind == NodeKind::Dialog
                    && n.props.get("hidden").and_then(Value::as_bool) == Some(true)));
        if let SceneOp::Set { id, .. } = &op {
            let anim = self.anim.get_mut();
            for (prop, from, to, spec) in starts {
                anim.start(*id, Channel::Prop(prop), from, to, spec.duration, spec.ease);
            }
            if appears {
                anim.start(*id, Channel::Appear, Val::Num(0.0), Val::Num(1.0), anim::STATE_FADE, Ease::Out);
            }
        }
        self.mark_styles(&op);
        self.mark_drawing(&op);
        let visual = match &op {
            SceneOp::Set { id, props } => {
                let kind = self.nodes.get(id).map(|n| n.kind);
                props.keys().all(|k| visual_only(kind, k))
            }
            _ => false,
        };
        if !visual {
            self.mark_layout(&op);
        }
        self.note_name(&op);
        self.note_scroll(&op);
        match op {
            SceneOp::Create { id, kind, mut props } => {
                if id == ROOT {
                    log::warn!("create: node 0 is the root and cannot be replaced");
                    return;
                }
                if self.nodes.contains_key(&id) {
                    self.destroy(id);
                }
                if kind == NodeKind::Html {
                    self.set_doc(id, &mut props);
                }
                self.nodes.insert(id, Node { kind, props, children: Vec::new(), parent: None });
                self.note_blend(id);
            }
            SceneOp::Set { id, mut props } => {
                if self.nodes.get(&id).is_some_and(|n| n.kind == NodeKind::Html) {
                    self.set_doc(id, &mut props);
                    if let Some(details) = props.remove("_toggle").and_then(|v| v.as_u64()) {
                        self.toggle_details(id, details);
                    }
                    // A first-party page's dialogs and popovers (#1043): a
                    // built-in command chosen, Escape, or a click outside.
                    if let Some(button) = props.remove("_command").and_then(|v| v.as_u64()) {
                        let viewport = props.remove("_viewport").and_then(|v| serde_json::from_value(v).ok());
                        self.change_html(id, |doc| {
                            doc.viewport = viewport.or(doc.viewport);
                            u32::try_from(button).is_ok_and(|b| doc.run_command(b))
                        });
                    }
                    if props.remove("_dismiss").is_some() {
                        self.change_html(id, simplehtml::Doc::dismiss);
                    }
                    if props.remove("_hide_popovers").is_some() {
                        self.change_html(id, simplehtml::Doc::hide_popovers);
                    }
                    self.rehost(id);
                }
                let group = match self.nodes.get_mut(&id) {
                    Some(node) => {
                        node.props.extend(props);
                        node.kind == NodeKind::Group
                    }
                    None => {
                        log::warn!("set: unknown node {id}");
                        false
                    }
                };
                if group {
                    self.note_blend(id);
                }
            }
            SceneOp::Insert { parent, child, index } => {
                self.insert(parent, child, index);
                self.rescope_in(child);
                self.rehost(parent);
            }
            SceneOp::Remove { parent, child } => {
                if let Some(p) = self.nodes.get_mut(&parent) {
                    p.children.retain(|c| *c != child);
                }
                if let Some(c) = self.nodes.get_mut(&child) {
                    c.parent = None;
                }
                self.rehost(parent);
            }
            SceneOp::Destroy { id } => {
                let parent = self.nodes.get(&id).and_then(|n| n.parent);
                self.destroy(id);
                if let Some(parent) = parent {
                    self.rehost(parent);
                }
            }
            SceneOp::Listen { .. } => {
                // Event routing back over the bus arrives with the bus in M2.
            }
        }
    }

    /// Note what `op`, about to be applied, changes that styles depend on.
    fn mark_styles(&mut self, op: &SceneOp) {
        let restyled = match op {
            SceneOp::Set { id, props } => self.restyled_by(*id, props.keys()),
            _ => Vec::new(),
        };
        let marks = self.style_marks.get_mut();
        marks.nodes.extend(restyled);
        match op {
            // Put somewhere new, or taken out (and then forgotten, if not put back).
            SceneOp::Insert { child: id, .. } | SceneOp::Remove { child: id, .. } => {
                marks.nodes.insert(*id);
            }
            _ => {}
        }
    }

    /// Note what `op`, about to be applied, changes what's drawn under (see
    /// [`DrawCache`]). Setting a root child's place alone changes nothing drawn in
    /// it: its layer just moves.
    fn mark_drawing(&mut self, op: &SceneOp) {
        let parent_of = |id: &NodeId| self.nodes.get(id).and_then(|n| n.parent);
        let mut touched = Vec::new();
        match op {
            SceneOp::Set { id, props } => {
                let placed = parent_of(id) == Some(ROOT) && props.keys().all(|k| k == "x" || k == "y");
                if !placed {
                    touched.push(*id);
                }
            }
            // The root's children are the layers themselves: which there are and
            // their order come from the root each frame, so it isn't touched.
            SceneOp::Insert { parent, child, .. } => {
                touched.push(*child);
                touched.extend(parent_of(child));
                touched.push(*parent);
            }
            SceneOp::Remove { parent, .. } => touched.push(*parent),
            SceneOp::Destroy { id } | SceneOp::Create { id, .. } => touched.extend(parent_of(id)),
            SceneOp::Listen { .. } => {}
        }
        for id in touched.into_iter().filter(|&id| id != ROOT) {
            self.draw_cache.get_mut().touched.insert(id);
        }
        if let SceneOp::Set { id: ROOT, .. } = op {
            self.draw_cache.get_mut().all = true;
        }
    }

    /// Draw again what's under the root child `id` is under (everything, for the root).
    fn touch(&mut self, id: NodeId) {
        let cache = self.draw_cache.get_mut();
        if id == ROOT {
            cache.all = true;
        } else {
            cache.touched.insert(id);
        }
    }

    /// The root child `id` is under (or is), if it's in the tree under the root.
    fn root_child_of(&self, mut id: NodeId) -> Option<NodeId> {
        loop {
            match self.parent(id)? {
                ROOT => return Some(id),
                p => id = p,
            }
        }
    }

    /// Note what `op`, about to be applied, changes that layout depends on.
    fn mark_layout(&mut self, op: &SceneOp) {
        let parent_of = |id: &NodeId| self.nodes.get(id).and_then(|n| n.parent);
        let marks = &mut self.layout_marks;
        match op {
            SceneOp::Set { id, props } => {
                marks.deep.insert(*id);
                marks.roots |= props.contains_key("hidden");
                marks.shape |= marks.roots;
            }
            SceneOp::Insert { parent, child, index } => {
                let children = self.nodes.get(parent).map(|p| &p.children);
                match children.filter(|_| parent_of(child) == Some(*parent)) {
                    // Put where it is already: apps put every row of a list in
                    // again, in order, when any of them moved.
                    Some(c) if c.get((*index).min(c.len() - 1)) == Some(child) => {}
                    // Moved among its parent's children: the parent's tree is
                    // another shape, but nothing in the child is any different,
                    // and the same nodes are layout roots.
                    Some(_) => {
                        marks.shape = true;
                        marks.shallow.insert(*parent);
                    }
                    None => {
                        (marks.roots, marks.shape) = (true, true);
                        marks.shallow.insert(*parent);
                        marks.deep.insert(*child);
                        // It leaves where it was.
                        marks.shallow.extend(parent_of(child));
                    }
                }
            }
            SceneOp::Remove { parent, .. } => {
                (marks.roots, marks.shape) = (true, true);
                marks.shallow.insert(*parent);
            }
            // Destroyed, or created again (which destroys the old one first).
            SceneOp::Destroy { id } | SceneOp::Create { id, .. } => {
                (marks.roots, marks.shape) = (true, true);
                if matches!(op, SceneOp::Create { .. }) {
                    marks.made.insert(*id);
                }
                marks.shallow.extend(parent_of(id));
            }
            // Which events go to the app changes nothing on screen.
            SceneOp::Listen { .. } => {}
        }
    }

    fn insert(&mut self, parent: NodeId, child: NodeId, index: usize) {
        if !self.nodes.contains_key(&parent) || !self.nodes.contains_key(&child) || child == ROOT {
            log::warn!("insert: bad ids parent={parent} child={child}");
            return;
        }
        // Refuse cycles: the child may not be an ancestor of the parent.
        let mut cursor = Some(parent);
        while let Some(id) = cursor {
            if id == child {
                log::warn!("insert: {child} is an ancestor of {parent}");
                return;
            }
            cursor = self.nodes[&id].parent;
        }
        if let Some(old) = self.nodes[&child].parent
            && let Some(p) = self.nodes.get_mut(&old)
        {
            p.children.retain(|c| *c != child);
        }
        let p = self.nodes.get_mut(&parent).expect("checked above");
        let index = index.min(p.children.len());
        p.children.insert(index, child);
        self.nodes.get_mut(&child).expect("checked above").parent = Some(parent);
    }

    fn destroy(&mut self, id: NodeId) {
        if id == ROOT {
            return;
        }
        let Some(node) = self.nodes.remove(&id) else { return };
        self.canvas_index.get_mut().remove(&id);
        self.blending.remove(&id);
        if let Some(name) = node.props.get("object").and_then(Value::as_str) {
            self.unname(id, name);
        }
        self.html_docs.remove(&id);
        self.html_laid.remove(&id);
        self.style_marks.get_mut().gone.push(id);
        self.styles.apps.remove(&id);
        self.styles.inner.remove(&id);
        self.shadowed.remove(&id);
        self.anim.get_mut().forget(id);
        self.window_anims.remove(&id);
        self.held.remove(&id);
        if let Some(parent) = node.parent
            && let Some(p) = self.nodes.get_mut(&parent)
        {
            p.children.retain(|c| *c != id);
        }
        for child in node.children {
            if let Some(c) = self.nodes.get_mut(&child) {
                c.parent = None;
            }
            self.destroy(child);
        }
    }

    /// Move a root child to the top of the stack.
    pub fn raise(&mut self, id: NodeId) {
        let root = self.nodes.get_mut(&ROOT).expect("root always exists");
        if let Some(pos) = root.children.iter().position(|c| *c == id)
            && pos + 1 != root.children.len()
        {
            root.children.remove(pos);
            root.children.push(id);
            self.dirty = true;
        }
    }

    /// Move root child `id` to the bottom, under every other.
    pub fn sink(&mut self, id: NodeId) {
        let root = self.nodes.get_mut(&ROOT).expect("root always exists");
        if let Some(pos) = root.children.iter().position(|c| *c == id)
            && pos != 0
        {
            root.children.remove(pos);
            root.children.insert(0, id);
            self.dirty = true;
        }
    }

    /// Move root child `id` to just under root child `below`.
    pub fn lower(&mut self, id: NodeId, below: NodeId) {
        let children = &mut self.nodes.get_mut(&ROOT).expect("root always exists").children;
        if id == below || !children.contains(&below) {
            return;
        }
        if let Some(from) = children.iter().position(|c| *c == id) {
            children.remove(from);
            let to = children.iter().position(|c| *c == below).expect("it's there");
            children.insert(to, id);
            self.dirty = true;
        }
    }

    /// Root children, bottom to top.
    pub fn top_level(&self) -> &[NodeId] {
        &self.nodes[&ROOT].children
    }

    /// The node's rectangle from its own props (not offset by ancestors).
    pub fn local_rect(&self, id: NodeId) -> Option<Rect> {
        self.nodes.get(&id).map(|n| rect_of(&n.props))
    }

    /// Everything drawn, as one layer per root child (and per dialog in one), and
    /// the ghosts of windows animating away, bottom to top. Layers whose root child
    /// nothing changed in since the last call are kept from it, moved to where their
    /// root child is now (see [`DrawCache`]); a window's [`Effect`] is worked out
    /// afresh each frame. [`Scene::drawn`] says how many items were drawn again.
    pub fn draw_list(&self) -> DrawList {
        let styles = self.styles();
        let mut cache = self.draw_cache.borrow_mut();
        let cache = &mut *cache;
        // What's moving draws again each frame, and once more when it stops; a
        // root child sliding into place, fading or morphing as a whole only moves
        // or takes a new effect.
        let moving: HashSet<NodeId> = {
            let anim = self.anim.borrow();
            anim.nodes().filter(|&id| self.parent(id) != Some(ROOT) || !anim.only_whole(id)).collect()
        };
        let mut touched = std::mem::take(&mut cache.touched);
        touched.extend(std::mem::replace(&mut cache.moving, moving));
        touched.extend(cache.moving.iter().copied());
        let top = self.top_level();
        if std::mem::take(&mut cache.all) {
            cache.layers.clear();
        } else {
            for id in touched {
                if let Some(child) = self.root_child_of(id) {
                    cache.layers.remove(&child);
                }
            }
            cache.layers.retain(|id, _| top.contains(id));
        }
        cache.drawn = 0;
        self.compose(&mut |child, out| {
            let (x, y) = self.origin(child);
            let kept = cache.layers.entry(child).or_insert_with(|| {
                let mut layers = Vec::new();
                let frame = self.child_layers(child, (x, y), &styles, &mut layers);
                cache.drawn += layers.iter().map(Layer::items).sum::<usize>();
                Kept { layers, frame }
            });
            out.extend(kept.layers.iter().map(|l| l.shifted(x, y)));
            kept.frame.map(|f| Rect { x: f.x + x, y: f.y + y, ..f })
        })
    }

    /// The draw list drawn whole, each layer in place, keeping nothing and
    /// leaving what's kept alone: what [`Scene::draw_list`] must come to.
    #[cfg(any(test, feature = "checks"))]
    pub fn draw_list_from_scratch(&self) -> DrawList {
        let styles = self.styles();
        self.compose(&mut |child, out| self.child_layers(child, (0.0, 0.0), &styles, out))
    }

    /// The draw list as it is with no scroll view made ready for a plane.
    #[cfg(any(test, feature = "checks"))]
    pub fn draw_list_without_plane(&mut self) -> DrawList {
        let scrolled = self.scrolled.take();
        let list = self.draw_list_from_scratch();
        self.scrolled = scrolled;
        list
    }

    /// How many items the last [`Scene::draw_list`] drew, rather than kept.
    pub fn drawn(&self) -> usize {
        self.draw_cache.borrow().drawn
    }

    /// Stack the draw list: ghosts at the bottom, then each root child, drawn by
    /// `layers_of` (which returns its frame on screen, if it's shown) and given its
    /// effect, with the ghosts just above it, then ghosts whose neighbour is gone too.
    fn compose(&self, layers_of: &mut dyn FnMut(NodeId, &mut Vec<Layer>) -> Option<Rect>) -> DrawList {
        let mut list = DrawList::default();
        let top = self.top_level();
        let ghost = |g: &Ghost, list: &mut DrawList| {
            let effect = self.effect_of(g.id, g.frame);
            list.layers.extend(g.layers.iter().map(|l| Layer { effect, ..l.clone() }));
        };
        for g in self.ghosts.iter().filter(|g| g.below.is_none()) {
            ghost(g, &mut list);
        }
        for &child in top {
            // A window with a ghost is hidden or gone and draws nothing, but would
            // still give an empty layer under its ghost's key, and damage can't tell
            // two layers with one key apart: it would redraw the whole screen.
            if !self.held.contains(&child) && !self.has_ghost(child) {
                let from = list.layers.len();
                if let Some(frame) = layers_of(child, &mut list.layers)
                    && let Some(effect) = self.effect_of(child, frame)
                {
                    list.layers[from..].iter_mut().for_each(|l| l.effect = Some(effect));
                }
            }
            for g in self.ghosts.iter().filter(|g| g.below == Some(child)) {
                ghost(g, &mut list);
            }
        }
        for g in self.ghosts.iter().filter(|g| g.below.is_some_and(|b| !top.contains(&b))) {
            ghost(g, &mut list);
        }
        list
    }

    /// Where root child `id` is drawn: its own place, or a floating dialog's.
    fn origin(&self, id: NodeId) -> (f32, f32) {
        let Some(node) = self.nodes.get(&id) else { return (0.0, 0.0) };
        let moving;
        let node = if self.anim.borrow().moving(id) {
            moving = self.moving_node(id, node);
            &moving
        } else {
            node
        };
        let local = self.place(id, node, SCREEN, None);
        (SCREEN.x + local.x, SCREEN.y + local.y)
    }

    /// Draw root child `child` as layers onto `out`, as if it were at (0, 0) rather
    /// than at `origin`, where it is ((0, 0) draws it in place). Returns its
    /// rectangle so drawn, if it's shown.
    fn child_layers(
        &self,
        child: NodeId,
        origin: (f32, f32),
        styles: &HashMap<NodeId, Style>,
        out: &mut Vec<Layer>,
    ) -> Option<Rect> {
        self.layers_under(child, origin, styles, out, None)
    }

    /// All that's on canvas `canvas`, drawn at its own size: not only what its view
    /// shows, and nothing over it (see [`crate::export`]).
    pub fn canvas_layers(&self, canvas: NodeId, sizes: &crate::export::Sizes) -> Vec<Layer> {
        let mut out = Vec::new();
        self.layers_under(canvas, (0.0, 0.0), &self.styles(), &mut out, Some(Apart::Canvas(sizes)));
        out
    }

    /// What scrolls in scroll view or list `id`, `width` wide, that reaches into
    /// `wide`, both from the content's top left corner: where it's scrolled to
    /// changes nothing in it. Before it, how many of the first layer's items a list
    /// draws of its rows itself. `None` if it holds what a plane can't show.
    pub fn scroll_layers(
        &self,
        id: NodeId,
        width: f32,
        wide: Rect,
        styles: &HashMap<NodeId, Style>,
    ) -> Option<([usize; 4], Vec<Layer>)> {
        let mut out = Vec::new();
        // A list draws its rows' stripes and selection itself, under the rows.
        let mut rows = Layer::default();
        if let Some(node) = self.nodes.get(&id).filter(|n| n.kind == NodeKind::Vlist) {
            let style = styles.get(&id).unwrap_or(&styles[&ROOT]);
            let parts = self.parts(id, node);
            crate::draw::rows_apart(id, node, width, wide, style, parts.as_ref(), &mut rows);
        }
        let counts = rows.counts();
        self.layers_under(
            id,
            (0.0, 0.0),
            styles,
            &mut out,
            Some(Apart::Scroll(width, wide, Box::new(rows))),
        )?;
        Some((counts, out))
    }

    /// [`Scene::child_layers`], or with `apart`, what's in `child`, alone (for a
    /// scroll view, `None` if there's a dialog in it, which covers the view).
    fn layers_under(
        &self,
        child: NodeId,
        origin: (f32, f32),
        styles: &HashMap<NodeId, Style>,
        out: &mut Vec<Layer>,
        mut apart: Option<Apart>,
    ) -> Option<Rect> {
        let root = &styles[&ROOT];
        // The screen, moved so the child's place lands on (0, 0).
        let screen = Rect { x: SCREEN.x - origin.0, y: SCREEN.y - origin.1, ..SCREEN };
        let mut frame = None;
        let mut drawing = Drawing::new(child);
        let isolated = self.isolated(child);
        // A window's or menu's surface, whose outer shadows the frame casts.
        let surface = self.nodes.get(&child).and_then(|n| self.shadow_surface(n));
        // Inside a window's border, once its frame is placed.
        let mut inside: Option<crate::draw::Inside> = None;
        // Canvases whose children the renderer may keep the pixels of, with the
        // transform their children draw through (see [`CanvasPart`]).
        let mut canvases: HashMap<NodeId, (CanvasPart, Affine)> = HashMap::default();
        // The canvas being edited that's being drawn, and what's to go over it.
        let mut editing: Option<(NodeId, Vec<Layer>)> = None;
        // The scroll view that may go on a plane, once drawn, and what was drawn
        // by the time everything in it was: what comes after may cover it.
        let lifting = self.scrolled.filter(|_| apart.is_none());
        let mut scroll: Option<crate::scroll_plane::ScrollPart> = None;
        let mut scroll_end: Option<(usize, [usize; 4])> = None;
        // What's in it, for the frame, once it's drawn itself.
        let (mut scrolls, mut in_scroll): (Vec<Layer>, bool) = (Vec::new(), false);
        let mut dialog = false;
        if let Some(Apart::Scroll(.., rows)) = &mut apart {
            drawing.layer = Layer { key: drawing.layer.key, ..std::mem::take(&mut **rows) };
        }
        // The scroll views being drawn that have a scrollbar, innermost last:
        // each bar goes over what its view holds, once that's drawn.
        let mut bars: Vec<Bar> = Vec::new();
        let mut visit = |id: NodeId, node: &Node, rect: Rect, clip: Rect, xf: &Affine| {
            let ready = match &apart {
                Some(Apart::Canvas(sizes)) => crate::export::loaded(node, sizes),
                _ => None,
            };
            dialog |= node.kind == NodeKind::Dialog;
            let node = ready.as_ref().unwrap_or(node);
            // Drawn already, with the picture for the plane.
            if scroll.is_some() && scroll_end.is_none() && lifting.is_some_and(|s| self.within(id, s)) {
                return;
            }
            if let Some((_, over)) = editing.take_if(|(of, _)| !self.within(id, *of)) {
                drawing.over(over);
            }
            while let Some(bar) = bars.pop_if(|b| !self.within(id, b.view)) {
                self.draw_bar(&mut drawing, &bar, styles);
            }
            if id == child {
                frame = Some(rect);
                // A window's or menu's shadow goes under everything in it: its
                // layer's first quad. Its rect takes the layer's extent out past the
                // frame, so damage, buffers and window animations cover it with no
                // more said.
                drawing.layer.quads.extend(self.cast_shadow(node, rect, styles));
                inside = self.window_inside(node, rect, styles);
            }
            // Out of the groups with effects it isn't in, and into the mask it is.
            if !drawing.frames.is_empty() {
                drawing.leave(|group| self.within(id, group));
                let parent = self.parent(id).filter(|p| self.nodes[p].children.first() == Some(&id));
                if parent.is_some_and(|p| drawing.masked_by(p)) {
                    drawing.enter(id, None, rect, clip, xf);
                }
            }
            if scroll.is_some() && scroll_end.is_none() {
                scroll_end = Some((drawing.done.len(), drawing.layer.counts()));
            }
            let (xf0, within) = (xf, drawing.through(xf));
            let xf = &within;
            // A layer's text draws over all its quads, so a dialog, which must
            // cover its window's text too, starts a layer of its own.
            // Likewise what a transformed group holds, which draws through its
            // transform, and what comes after it, which doesn't.
            let transform = (!xf.is_identity()).then_some(*xf);
            // A canvas's children start a part of their own, marked with it, so
            // long as they draw through its view alone (not a turned group).
            let canvas = self
                .canvas_of(id)
                .and_then(|c| canvases.get(&c))
                .filter(|(_, through)| *through == *xf0)
                .map(|(part, _)| *part)
                .filter(|_| drawing.frames.is_empty());
            let layer = &mut drawing.layer;
            if node.kind == NodeKind::Dialog
                || transform != layer.transform
                || canvas.map(|c| c.node) != layer.canvas.as_ref().map(|c| c.node)
            {
                drawing.part(transform, canvas);
            }
            if transform.is_some()
                && let Some(c) = self.canvas_of(id).and_then(|c| self.nodes.get(&c))
            {
                drawing.layer.zooming = zooming_of(&c.props);
            }
            // A group with effects draws into a texture of its own, and so does
            // what a group that blends with what's under it is in.
            let spec = if node.kind == NodeKind::Group { crate::groups::Spec::of(&node.props) } else { None };
            if let Some(spec) =
                spec.or_else(|| isolated.contains(&id).then_some(crate::groups::Spec::ISOLATED))
            {
                drawing.enter(id, Some(spec), rect, clip, xf0);
            }
            if Some(id) == lifting {
                let plain = xf0.is_identity() && drawing.frames.is_empty();
                let part = if plain {
                    let under = drawing.done.iter().chain([&drawing.layer]);
                    self.scroll_part(id, node, rect, clip, styles, under)
                } else {
                    Err("it's in a turned or faded group")
                };
                self.scroll_why.set(part.as_ref().err().copied());
                let part = part.ok().map(|(mut part, frame)| {
                    part.inner = inside.map_or(part.inner, |i| i.clear(part.inner));
                    (part, frame)
                });
                in_scroll = part.is_some();
                scroll = part.map(|(part, frame)| {
                    scrolls = frame;
                    part
                });
            }
            let layer = &mut drawing.layer;
            let style = styles.get(&id).unwrap_or(root);
            let mut moving = self.anim.borrow().moving(id).then(|| self.moving_style(id, style));
            if Some(id) == surface {
                let mut own = moving.take().unwrap_or_else(|| style.clone());
                own.shadow = own.shadow.map(|l| l.inset_only()).filter(|l| !l.is_empty());
                moving = Some(own);
            }
            let style = moving.as_ref().unwrap_or(style);
            let before = (layer.quads.len(), layer.texts.len(), layer.images.len(), layer.paths.len());
            // The last canvas on a document's pages holds what's in front of its words.
            if let Some(area) = self.on_document(id).filter(|_| apart.is_none())
                && let Some(n) = self.nodes.get(&area).filter(|n| n.children.last() == Some(&id))
            {
                let style = styles.get(&area).unwrap_or(root);
                crate::draw::document_words(area, n, rect, clip, style, layer);
            }
            if node.kind == NodeKind::Html {
                let laid = self.html_laid.get(&id).map(|l| l.for_theme(&node.props, style));
                crate::html::draw(id, &node.props, laid, rect, clip, style, layer)
            } else {
                let parts = self.parts(id, node);
                // Words in what's exported are without what's selected or found in them.
                let plain = (node.kind == NodeKind::TextArea && matches!(apart, Some(Apart::Canvas(_))))
                    .then(|| unmarked(node));
                let node = plain.as_ref().unwrap_or(node);
                crate::draw::draw(id, node, rect, clip, style, parts.as_ref(), layer)
            }
            // A layer draws its rects and images, then its paths, then its text.
            // So a path over text drawn before it, or rects or images over a
            // path, start a layer part of their own, holding what this node drew.
            let (q, t, i, p) = before;
            let over_text = layer.paths.len() > p && t > 0;
            let over_path = (layer.quads.len() > q || layer.images.len() > i) && p > 0;
            // Likewise rects over a group drawn as an image.
            let over_group = layer.quads.len() > q && layer.images[..i].iter().any(|i| i.group.is_some());
            // And rects over a surface, as a layer's images go over its rects: a box
            // over a video. Pictures' are left as they are, to keep layers few.
            let over_surface = drawing.over_surface(&drawing.layer.quads[q..]);
            let layer = &mut drawing.layer;
            if over_text || over_path || over_group || over_surface {
                let next = Layer {
                    key: (layer.key.0, layer.key.1 + 1),
                    transform: layer.transform,
                    canvas: layer.canvas.clone(),
                    zooming: layer.zooming,
                    quads: layer.quads.split_off(q),
                    texts: layer.texts.split_off(t),
                    images: layer.images.split_off(i),
                    paths: layer.paths.split_off(p),
                    ..Layer::default()
                };
                drawing.done.push(std::mem::replace(layer, next));
            }
            if node.kind == NodeKind::Surface {
                drawing.surfaces.push((drawing.layer.key, rect.intersect(&clip)));
            }
            if std::mem::take(&mut in_scroll) {
                drawing.append(std::mem::take(&mut scrolls));
            }
            if node.kind == NodeKind::Scroll && !matches!(apart, Some(Apart::Canvas(_))) {
                let parts = self.parts(id, node);
                let m = crate::draw::scroll_metrics(parts.as_ref());
                if crate::draw::scroll_thumb(rect, &node.props, m).is_some() {
                    let layer = &drawing.layer;
                    bars.push(Bar {
                        view: id,
                        rect,
                        clip,
                        transform: layer.transform,
                        canvas: layer.canvas.clone(),
                    });
                }
            }
            if node.kind == NodeKind::Canvas
                && apart.is_none()
                && let Some(part) = self.canvas_part(id, node, rect, clip, xf0)
            {
                canvases.insert(id, part);
            }
            if node.kind == NodeKind::Canvas && apart.is_none() && node.props.contains_key("edit") {
                let mut over = self.draw_editing(id, style, origin, xf0.bounds(rect.intersect(&clip)));
                // The handles of what's behind a document's words go over them too.
                let of = self.on_document(id).unwrap_or(id);
                if let Some((_, under)) = editing.take_if(|(was, _)| *was == of) {
                    over.splice(0..0, under);
                }
                editing = Some((of, over));
            }
        };
        let all = Rect::INFINITE;
        let children = || self.nodes.get(&child).map_or(&[][..], |n| &n.children);
        match apart {
            Some(Apart::Canvas(_)) => {
                for &c in children() {
                    let none = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
                    self.walk(c, none, None, all, Affine::IDENTITY, false, &mut visit);
                }
            }
            Some(Apart::Scroll(width, wide, _)) => {
                let content = Rect { x: 0.0, y: 0.0, w: width, h: wide.h };
                for &c in children() {
                    let row = self.nodes.get(&child).and_then(|list| self.row_rect(list, c, width));
                    self.walk(c, content, row, wide, Affine::IDENTITY, false, &mut visit);
                }
            }
            None => self.walk(child, screen, None, all, Affine::IDENTITY, false, &mut visit),
        }
        if dialog && matches!(apart, Some(Apart::Scroll(..))) {
            return None;
        }
        if let Some((_, over)) = editing {
            drawing.over(over);
        }
        while let Some(bar) = bars.pop() {
            self.draw_bar(&mut drawing, &bar, styles);
        }
        drawing.leave(|_| false);
        if let Some(part) = scroll {
            let after = scroll_end.map_or(Vec::new(), |(n, counts)| {
                let mut after: Vec<Layer> = drawing.done.iter().skip(n).cloned().collect();
                after.push(drawing.layer.clone());
                after[0].drop_first(counts);
                after
            });
            if after.iter().any(|l| crate::scroll_plane::paints_over(l, part.inner)) {
                self.scroll_why.set(Some("something in its window is drawn over it"));
            } else {
                drawing.layer.scroll = Some(Box::new(part));
            }
        }
        // What the app fills keeps to its window's rounded corners. Not what's in a
        // turned or scaled group, nor a video, which has to stay square to be shown
        // on a display plane (see [`crate::overlay`]).
        if let Some(inside) = inside {
            let layers = drawing.done.iter_mut().chain([&mut drawing.layer]);
            let video = |id: NodeId| {
                self.nodes.get(&id).is_some_and(|n| {
                    n.kind == NodeKind::Surface
                        && n.props.get("service").and_then(Value::as_str) == Some("video")
                })
            };
            for layer in layers.filter(|l| l.transform.is_none()) {
                layer.quads.iter_mut().for_each(|q| inside.round(q));
                layer.images.iter_mut().filter(|i| !video(i.node)).for_each(|i| inside.round_image(i));
            }
        }
        out.append(&mut drawing.done);
        out.push(drawing.layer);
        if matches!(apart, Some(Apart::Scroll(..))) {
            return Some(Rect::INFINITE);
        }
        frame
    }

    /// Where row `c` of virtual list `list` goes in its content, `width` wide.
    /// `None` for what a scroll view holds, which layout places.
    fn row_rect(&self, list: &Node, c: NodeId, width: f32) -> Option<Rect> {
        (list.kind == NodeKind::Vlist).then(|| {
            let h = num(&list.props, "row_height", 28.0).max(1.0);
            let index = self.nodes.get(&c).map_or(0.0, |n| num(&n.props, "index", 0.0));
            Rect { x: 0.0, y: index * h, w: width, h }
        })
    }

    /// Draw scroll view `bar.view`'s scrollbar over what's drawn so far, in a
    /// part of the layer of its own: a layer's text goes over all its rects,
    /// and the bar goes over the view's text too.
    fn draw_bar(&self, drawing: &mut Drawing, bar: &Bar, styles: &HashMap<NodeId, Style>) {
        let Some(node) = self.nodes.get(&bar.view) else { return };
        let style = styles.get(&bar.view).unwrap_or(&styles[&ROOT]);
        let parts = self.parts(bar.view, node);
        drawing.part(bar.transform, bar.canvas.as_deref().cloned());
        crate::draw::scroll_bar(
            bar.view,
            node,
            bar.rect,
            bar.clip,
            style,
            parts.as_ref(),
            &mut drawing.layer,
        );
    }

    /// Whether `id` is `group` or in it.
    fn within(&self, mut id: NodeId, group: NodeId) -> bool {
        while id != group {
            match self.parent(id) {
                Some(p) => id = p,
                None => return false,
            }
        }
        true
    }

    /// Note whether node `id` blends with what's under it.
    fn note_blend(&mut self, id: NodeId) {
        let blends = self.nodes.get(&id).is_some_and(|n| {
            n.kind == NodeKind::Group && crate::groups::blend_of(&n.props) != crate::groups::Blend::Normal
        });
        if blends {
            self.blending.insert(id);
        } else if !self.blending.is_empty() {
            self.blending.remove(&id);
        }
    }

    /// Note the `object` name `op`, about to be applied, gives a node.
    fn note_name(&mut self, op: &SceneOp) {
        let (SceneOp::Create { id, props, .. } | SceneOp::Set { id, props }) = op else { return };
        let Some(name) = props.get("object") else { return };
        // One made again under its old id is destroyed first, and unnamed with it.
        if let Some(was) = self.nodes.get(id).and_then(|n| n.props.get("object")).and_then(Value::as_str) {
            let was = was.to_owned();
            self.unname(*id, &was);
            if let Some(n) = self.nodes.get_mut(id) {
                n.props.remove("object");
            }
        }
        if let Some(name) = name.as_str() {
            self.objects.entry(name.to_owned()).or_default().push(*id);
        }
    }

    fn unname(&mut self, id: NodeId, name: &str) {
        if let Some(ids) = self.objects.get_mut(name) {
            ids.retain(|i| *i != id);
            if ids.is_empty() {
                self.objects.remove(name);
            }
        }
    }

    /// Whether anything on canvas `canvas`, or pinned on it, is an object.
    pub fn holds_objects(&self, canvas: NodeId) -> bool {
        let named = |id: &NodeId| self.nodes.get(id).is_some_and(|n| n.props.contains_key("object"));
        let children = |id: &NodeId| self.nodes.get(id).map_or(&[][..], |n| &n.children);
        children(&canvas).iter().any(|c| named(c) || children(c).iter().any(named))
    }

    /// The object named `name` on canvas `canvas`.
    pub fn object_named(&self, canvas: NodeId, name: &str) -> Option<NodeId> {
        self.objects.get(name)?.iter().copied().find(|&id| self.canvas_of(id) == Some(canvas))
    }

    /// Where node `id` is placed (its parent's space: see [`Placed`]), or `None`
    /// if it isn't in the scene or isn't shown. Found from the node up, not by
    /// walking the scene.
    pub fn placed(&self, id: NodeId) -> Option<Placed> {
        let node = self.nodes.get(&id)?;
        let moving;
        let node = if self.anim.borrow().moving(id) {
            moving = self.moving_node(id, node);
            &moving
        } else {
            node
        };
        if node.props.get("hidden").and_then(Value::as_bool) == Some(true) {
            return None;
        }
        let parent = node.parent?;
        let (inner, xf, forced) = if parent == ROOT {
            (SCREEN, Affine::IDENTITY, None)
        } else {
            let up = self.placed(parent)?;
            let p = self.nodes.get(&parent)?;
            let r = up.rect;
            let xf = up.through();
            match p.kind {
                NodeKind::TextArea => (r, xf, Some(Rect { x: 0.0, y: 0.0, ..r })),
                NodeKind::Canvas => {
                    let view = crate::canvas::view(&p.props, r.w, r.h);
                    (r, crate::canvas::transform(view, r).then(&xf), None)
                }
                // A virtual list places its rows itself.
                NodeKind::Vlist => {
                    let body = crate::table::body(r, &p.props, self.table_metrics(parent));
                    let h = num(&p.props, "row_height", 28.0).max(1.0);
                    let row = Rect {
                        x: 0.0,
                        y: num(&node.props, "index", 0.0) * h,
                        w: crate::table::content_width(&p.props, r.w),
                        h,
                    };
                    let (sx, sy) = (crate::table::scroll_x(&p.props, r), num(&p.props, "_scroll", 0.0));
                    (Rect { x: body.x - sx, y: body.y - sy, ..body }, xf, Some(row))
                }
                _ => (Rect { y: r.y - num(&p.props, "_scroll", 0.0), ..r }, xf, None),
            }
        };
        let local = self.place(id, node, inner, forced);
        let rect = Rect { x: inner.x + local.x, y: inner.y + local.y, ..local };
        let own = if node.kind == NodeKind::Group { Affine::of(&node.props, rect) } else { None };
        Some(Placed { rect, corner: (inner.x, inner.y), own: own.unwrap_or(Affine::IDENTITY), outer: xf })
    }

    /// Object `id`'s pose, and where it is.
    pub fn pose(&self, id: NodeId) -> Option<(crate::objects::Pose, Placed)> {
        let (n, at) = (self.nodes.get(&id)?, self.placed(id)?);
        Some((crate::objects::Pose::of(n.kind, &n.props, at.rect), at))
    }

    /// The path whose points object `id` is edited by: itself, or the first path
    /// in it with its data in `d`; its shape, and what maps it onto the screen.
    pub fn shape_of(&self, id: NodeId) -> Option<(NodeId, Arc<crate::paths::Geometry>, Affine)> {
        let n = self.nodes.get(&id)?;
        let d = (n.kind == NodeKind::Path).then(|| n.props.get("d")).flatten();
        let Some(d) = d.and_then(Value::as_str) else {
            return n.children.iter().find_map(|&c| self.shape_of(c));
        };
        let at = self.placed(id)?;
        let (s, (ox, oy)) = crate::paths::placement(crate::draw::view_box(&n.props), at.rect);
        let map = Affine::scale(s, s).then(&Affine::translate(ox, oy)).then(&at.through());
        Some((id, crate::paths::inline(d).ok()?, map))
    }

    /// Whether screen point (`x`, `y`), in node `id`'s box, is on what it draws: a
    /// path only by its shape, its lines `slop` screen px wider each side. Anything
    /// else is on all its box.
    pub fn on_shape(&self, id: NodeId, x: f32, y: f32, slop: f32) -> bool {
        let Some(n) = self.nodes.get(&id) else { return false };
        if n.kind != NodeKind::Path {
            return true;
        }
        let p = &n.props;
        let (Some(g), Some(at)) = (crate::draw::path_geometry(p), self.placed(id)) else { return false };
        let (s, (ox, oy)) = crate::paths::placement(crate::draw::view_box(p), at.rect);
        let map = Affine::scale(s, s).then(&Affine::translate(ox, oy)).then(&at.through());
        let Some((px, py)) = map.inverse().map(|i| i.apply(x, y)) else { return false };
        let given = |k: &str| p.get(k).and_then(Value::as_str);
        let stroked = given("stroke").is_some_and(|s| s != "none");
        let filled = given("fill") != Some("none") && (given("fill").is_some() || !stroked);
        if filled && g.covers(px, py, given("fill_rule") == Some("evenodd")) {
            return true;
        }
        let width = if stroked { crate::draw::stroke_of(p).width / 2.0 } else { 0.0 };
        let slop = slop / map.stretch().0.max(1e-6);
        (stroked || slop > 0.0) && g.within(px, py, width + slop)
    }

    /// Whether a group node `id` is in, or is, is clipped to a path (`clip_path`)
    /// that leaves out screen point (`x`, `y`).
    pub fn clipped_out(&self, id: NodeId, x: f32, y: f32) -> bool {
        let mut at = Some(id);
        while let Some(i) = at {
            let Some(n) = self.nodes.get(&i) else { return false };
            if n.kind == NodeKind::Group
                && let Some(d) = n.props.get("clip_path").and_then(Value::as_str)
                && let (Ok(g), Some(placed)) = (crate::paths::inline(d), self.placed(i))
            {
                let r = placed.rect;
                let even_odd = n.props.get("clip_rule").and_then(Value::as_str) == Some("evenodd");
                let inside = placed.through().inverse().is_some_and(|inv| {
                    let (x, y) = inv.apply(x, y);
                    g.covers(x - r.x, y - r.y, even_odd)
                });
                if !inside {
                    return true;
                }
            }
            at = n.parent;
        }
        false
    }

    /// What's selected on canvas `id`, as names and nodes: those still there.
    pub fn selected_objects(&self, id: NodeId) -> Vec<(String, NodeId)> {
        let p = self.nodes.get(&id).map(|n| &n.props);
        let list = p.and_then(|p| p.get("_selected").or_else(|| p.get("selected"))).and_then(Value::as_array);
        list.into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|name| Some((name.to_owned(), self.object_named(id, name)?)))
            .collect()
    }

    /// The object on canvas `id` whose points are being edited.
    pub fn points_object(&self, id: NodeId) -> Option<(String, NodeId)> {
        let p = &self.nodes.get(&id)?.props;
        let name = p.get("_points").or_else(|| p.get("points"))?.as_str()?;
        Some((name.to_owned(), self.object_named(id, name)?))
    }

    /// Draw what editing canvas `id` shows over it: guides, what's snapped to, the
    /// boxes and handles of what's selected, or a path's points. `shown` is where
    /// the canvas is on screen, less `origin`, which everything is drawn less too.
    fn draw_editing(&self, id: NodeId, style: &Style, origin: (f32, f32), shown: Rect) -> Vec<Layer> {
        use crate::objects::{Frame, Handle, Ink, Knob, Options};
        let Some(p) = self.nodes.get(&id).map(|n| &n.props) else { return Vec::new() };
        let Some(options) = Options::of(p) else { return Vec::new() };
        let Some(at) = self.placed(id) else { return Vec::new() };
        let accent = style.resolve("$accent").unwrap_or(Rgba([0x2f, 0x80, 0xed, 255]));
        let less = Affine::translate(-origin.0, -origin.1);
        let mut ink = Ink::new(shown);
        // The document, from its corner, on screen.
        let doc = crate::objects::document(p, &at).then(&less);
        // As far as it's shown: lines longer than that would lose their places.
        let Some(view) = doc.inverse().map(|i| i.bounds(shown)) else { return Vec::new() };
        let (l, t, r, b) = (view.x, view.y, view.x + view.w, view.y + view.h);
        let rule = |ink: &mut Ink, x: Option<f32>, y: Option<f32>, color| {
            if let Some(x) = x {
                ink.line(doc.apply(x, t), doc.apply(x, b), 1.0, color);
            }
            if let Some(y) = y {
                ink.line(doc.apply(l, y), doc.apply(r, y), 1.0, color);
            }
        };
        let faint = Rgba([accent.0[0], accent.0[1], accent.0[2], 110]);
        options.guides.0.iter().for_each(|&x| rule(&mut ink, Some(x), None, faint));
        options.guides.1.iter().for_each(|&y| rule(&mut ink, None, Some(y), faint));
        if let Some(s) = p.get("_snap").and_then(Value::as_array) {
            let n = |i: usize| s.get(i).and_then(Value::as_f64).map(|v| v as f32);
            rule(&mut ink, n(0), n(1), SNAP_LINE);
        }
        let white = Rgba([255, 255, 255, 255]);
        let mut paths = Vec::new();
        if let Some((path, geometry, map)) =
            self.points_object(id).and_then(|(_, object)| self.shape_of(object))
        {
            let map = map.then(&less);
            // Its line, a pixel wide, then the picked point's arms, then its points.
            if let Some(clip) = map.inverse().map(|i| i.bounds(shown)) {
                paths.push(PathItem {
                    node: path,
                    rect: geometry.bounds.expand(1.0),
                    origin: (0.0, 0.0),
                    scale: 1.0,
                    color: accent,
                    gradient: None,
                    paint: Paint::Stroke(Arc::new(crate::paths::Stroke {
                        width: 0.0,
                        ..crate::paths::Stroke::default()
                    })),
                    clip,
                    geometry: geometry.clone(),
                });
            }
            let place = |v: kurbo::Point| map.apply(v.x as f32, v.y as f32);
            let nodes = crate::objects::nodes(&geometry.path);
            let picked = p.get("_point").and_then(Value::as_u64).and_then(|i| nodes.get(i as usize));
            let arms = picked.map(|n| crate::objects::shown_arms(&geometry.path, n)).unwrap_or_default();
            for (n, hub) in &arms {
                ink.line(place(n.at), place(*hub), 1.0, accent);
            }
            let above = ink.above();
            let on = |n: &crate::objects::Node| picked.is_some_and(|p| (p.el, p.part) == (n.el, n.part));
            for n in nodes.iter().filter(|n| n.on_curve()).take(crate::objects::MAX_POINTS) {
                let fill = if on(n) { accent } else { white };
                ink.knob(place(n.at), 0.0, Knob::square(fill, accent), above);
            }
            for (n, _) in &arms {
                let fill = if on(n) { accent } else { white };
                ink.knob(place(n.at), 0.0, Knob::circle(fill, accent, 8.0), above);
            }
            let layer = Layer { transform: Some(map), paths, ..Layer::default() };
            return std::iter::once(layer).chain(ink.layers().map(ink_layer)).collect();
        }
        let selected = self.selected_objects(id);
        let mut frames = Vec::new();
        let mut turns = true;
        for (_, node) in &selected {
            let Some((pose, at)) = self.pose(*node) else { continue };
            turns &= pose.group;
            let out = at.outer.then(&less);
            frames.push(Frame(pose.corners().map(|(x, y)| out.apply(x, y))));
        }
        let several = frames.len() > 1;
        for f in &frames {
            ink.sides(f, if several { 1.0 } else { 1.5 }, accent);
        }
        let whole = match &frames[..] {
            [] => return ink.layers().map(ink_layer).collect(),
            [one] => *one,
            _ => {
                let all = Frame::upright(crate::objects::bounds(frames.iter().flat_map(|f| f.0)));
                ink.sides(&all, 1.5, accent);
                all
            }
        };
        let handles = whole.handles(turns, several);
        let turn = whole.handle(Handle::Turn);
        if turns {
            let [a, b, ..] = whole.0;
            ink.line(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), turn, 1.0, accent);
        }
        let above = ink.above();
        let [a, b, ..] = whole.0;
        let angle = (b.1 - a.1).atan2(b.0 - a.0).to_degrees();
        for h in handles {
            let knob = match h {
                Handle::Turn => Knob::circle(white, accent, 10.0),
                Handle::Scale(..) => Knob::square(white, accent),
            };
            ink.knob(whole.handle(h), angle, knob, above);
        }
        ink.layers().map(ink_layer).collect()
    }

    /// What each blending group in root child `child` blends within: the nearest
    /// group with an effect or canvas it's in, or `child` itself. That's drawn into
    /// a texture, which the group can be blended with (see [`crate::groups`]).
    fn isolated(&self, child: NodeId) -> HashSet<NodeId> {
        let mut out = HashSet::default();
        for &id in self.blending.iter().filter(|&&id| id != child && self.within(id, child)) {
            let mut at = self.parent(id);
            while let Some(p) = at {
                let Some(n) = self.nodes.get(&p) else { break };
                let holds = n.kind == NodeKind::Canvas
                    || (n.kind == NodeKind::Group && crate::groups::Spec::of(&n.props).is_some());
                if holds || p == child {
                    out.insert(p);
                    break;
                }
                at = n.parent;
            }
        }
        out
    }

    /// The text area whose document's pages canvas `id` holds things on: the one it's in.
    pub fn on_document(&self, id: NodeId) -> Option<NodeId> {
        let n = self.nodes.get(&id).filter(|n| n.kind == NodeKind::Canvas)?;
        n.parent.filter(|p| self.nodes.get(p).is_some_and(|p| p.kind == NodeKind::TextArea))
    }

    /// The canvas whose children `id` is among, or under: the nearest canvas
    /// above it, unless a window or other root child comes first.
    pub fn canvas_of(&self, id: NodeId) -> Option<NodeId> {
        let mut at = self.nodes.get(&id)?.parent;
        while let Some(p) = at {
            let n = self.nodes.get(&p)?;
            if n.kind == NodeKind::Canvas {
                return Some(p);
            }
            if p == ROOT {
                return None;
            }
            at = n.parent;
        }
        None
    }

    /// For canvas `id`, drawn at `rect` within `clip` through `xf`: what marks its
    /// children's layer part, and the transform they draw through. `None` for a
    /// canvas whose pixels aren't worth keeping: one with few children, or one
    /// showing a page, which doesn't pan or zoom.
    fn canvas_part(
        &self,
        id: NodeId,
        node: &Node,
        rect: Rect,
        clip: Rect,
        xf: &Affine,
    ) -> Option<(CanvasPart, Affine)> {
        let p = &node.props;
        let plain = crate::canvas::page(p).is_none() && self.on_document(id).is_none();
        if !plain || !self.has_descendants(node, crate::canvas::PLANE_MIN) {
            return None;
        }
        let view = crate::canvas::transform(crate::canvas::view(p, rect.w, rect.h), rect).then(xf);
        let part = CanvasPart {
            node: id,
            shown: xf.bounds(rect.intersect(&clip)),
            clip: crate::canvas::child_clip(p, rect, clip, &view),
            zooming: zooming_of(p) > 0,
        };
        Some((part, view))
    }

    /// Whether `node` has at least `n` nodes under it, children's children too (a
    /// canvas's children are often in a list: `each` makes a column of them).
    /// Stops counting at `n`.
    fn has_descendants(&self, node: &Node, n: usize) -> bool {
        let mut count = 0;
        let mut stack: Vec<NodeId> = node.children.clone();
        while let Some(id) = stack.pop() {
            count += 1;
            if count >= n {
                return true;
            }
            if let Some(child) = self.nodes.get(&id) {
                stack.extend_from_slice(&child.children);
            }
        }
        false
    }

    /// The topmost node in `root` (a root child, such as a window) under (`x`, `y`)
    /// for which `wanted` is true, by where it's drawn (stack layout and clipping
    /// count, and a path is only where its shape is). Pass the topmost window under the point, so covered nodes can't be hit.
    pub fn hit(&self, root: NodeId, x: f32, y: f32, wanted: impl Fn(NodeId) -> bool) -> Option<NodeId> {
        let mut found = None;
        self.walk_at(
            root,
            SCREEN,
            None,
            Rect::INFINITE,
            Affine::IDENTITY,
            false,
            Some((x, y)),
            &mut |id, _, rect, clip, xf| {
                // Inside a transformed group, the point where it lands untransformed.
                let (sx, sy) = (x, y);
                let (x, y) = if xf.is_identity() {
                    (x, y)
                } else {
                    xf.inverse().map_or((f32::NAN, 0.0), |i| i.apply(x, y))
                };
                if wanted(id)
                    && rect.intersect(&clip).contains(x, y)
                    && self.on_shape(id, sx, sy, 0.0)
                    && !self.clipped_out(id, sx, sy)
                {
                    found = Some(id);
                }
            },
        );
        found
    }

    /// The transform each visible node inside a transformed group is drawn
    /// through (logical px, from where [`Scene::screen_rects`] puts it to the
    /// screen). Nodes with none aren't listed.
    pub fn transforms(&self) -> HashMap<NodeId, Affine> {
        let mut out = HashMap::default();
        for &child in self.top_level() {
            self.walk(
                child,
                SCREEN,
                None,
                Rect::INFINITE,
                Affine::IDENTITY,
                false,
                &mut |id, _, _, _, xf| {
                    if !xf.is_identity() {
                        out.insert(id, *xf);
                    }
                },
            );
        }
        out
    }

    /// Visit `id` and its descendants in paint order with each one's rectangle on
    /// screen and its clip. `parent` is the parent's rectangle on screen (shifted by
    /// its scroll offset, for a scroll view's children); `forced` places the node
    /// itself (a virtual list's rows). `xf` is what it's drawn through, and
    /// `in_canvas` says it's a canvas's child, which isn't drawn out of view.
    #[allow(clippy::too_many_arguments)]
    fn walk(
        &self,
        id: NodeId,
        parent: Rect,
        forced: Option<Rect>,
        clip: Rect,
        xf: Affine,
        in_canvas: bool,
        visit: &mut dyn FnMut(NodeId, &Node, Rect, Rect, &Affine),
    ) {
        self.walk_at(id, parent, forced, clip, xf, in_canvas, None, visit);
    }

    /// [`Scene::walk`], looking only for what's under point `at` on screen, if
    /// given: children whose clip leaves the point out aren't visited, and the
    /// clip passed down shrinks to the pixel round it, so a canvas looks up only
    /// the children near it. A hit test over a window of thousands of nodes
    /// visits a few dozen.
    #[allow(clippy::too_many_arguments)]
    fn walk_at(
        &self,
        id: NodeId,
        parent: Rect,
        forced: Option<Rect>,
        clip: Rect,
        xf: Affine,
        in_canvas: bool,
        at: Option<(f32, f32)>,
        visit: &mut dyn FnMut(NodeId, &Node, Rect, Rect, &Affine),
    ) {
        let Some(node) = self.nodes.get(&id) else { return };
        let moving;
        let node = if self.anim.borrow().moving(id) {
            moving = self.moving_node(id, node);
            &moving
        } else {
            node
        };
        let p = &node.props;
        if p.get("hidden").and_then(Value::as_bool) == Some(true) {
            return;
        }
        let local = self.place(id, node, parent, forced);
        let rect = Rect { x: parent.x + local.x, y: parent.y + local.y, ..local };
        // A group's own transform, about its rectangle, then those above it.
        // Clips are in the coordinates of what they clip, so the clip from above
        // is mapped back through it (to the box round it, if it turns).
        let own = if node.kind == NodeKind::Group { Affine::of(p, rect) } else { None };
        let outer_clip = clip;
        let (xf, clip) = match own {
            Some(own) => {
                (own.then(&xf), own.inverse().map_or(Rect { w: 0.0, h: 0.0, ..rect }, |i| i.bounds(clip)))
            }
            None => (xf, clip),
        };
        // A canvas's children are wholly out of view: not drawn at all. Where a
        // turned group shows is in the canvas's coordinates, so it's checked
        // against the clip there, not the clip mapped into the group.
        if in_canvas {
            let shown = own.map_or(rect, |o| o.bounds(rect)).expand(crate::canvas::CULL_MARGIN);
            // What's pinned to a page isn't, only where it's measured from.
            if shown.intersect(&outer_clip).is_empty() && !p.contains_key("anchor") {
                return;
            }
        }
        visit(id, node, rect, clip, &xf);
        // The canvases of things placed on a document's pages lie over all of it: their
        // view follows its scrolling (see `Desktop::place_things`).
        if node.kind == NodeKind::TextArea {
            for &c in &node.children {
                self.walk_at(c, rect, Some(Rect { x: 0.0, y: 0.0, ..rect }), clip, xf, false, at, visit);
            }
            return;
        }
        if node.kind == NodeKind::Canvas {
            // Its children, placed from its corner, drawn through its view.
            let view = crate::canvas::transform(crate::canvas::view(p, rect.w, rect.h), rect);
            let child_clip = crate::canvas::child_clip(p, rect, clip, &view);
            let xf = view.then(&xf);
            let Some(child_clip) = near(child_clip, &xf, at) else { return };
            match self.canvas_children(id, node, rect, child_clip) {
                Some(shown) => {
                    for i in shown {
                        self.walk_at(node.children[i as usize], rect, None, child_clip, xf, true, at, visit);
                    }
                }
                None => {
                    for &c in &node.children {
                        self.walk_at(c, rect, None, child_clip, xf, true, at, visit);
                    }
                }
            }
            return;
        }
        // Groups with `clip: true` clip their children; scrolling views always do,
        // and so do a split view's panes, which keep to their share even when
        // what's in them is wider (see layout).
        let in_split =
            node.parent.and_then(|p| self.nodes.get(&p)).is_some_and(|p| p.kind == NodeKind::Split);
        let clips = p.get("clip").and_then(Value::as_bool) == Some(true)
            || in_split
            || matches!(node.kind, NodeKind::Scroll | NodeKind::Vlist | NodeKind::Dialog);
        // A table's rows show below its header.
        let shown = if node.kind == NodeKind::Vlist {
            crate::table::body(rect, p, self.table_metrics(id))
        } else {
            rect
        };
        let child_clip = if clips { clip.intersect(&shown) } else { clip };
        let Some(child_clip) = near(child_clip, &xf, at) else { return };
        let scrolled = num(p, "_scroll", 0.0);
        // A table whose columns don't fit scrolls sideways too.
        let (scrolled_x, row_w) = if node.kind == NodeKind::Vlist {
            (crate::table::scroll_x(p, rect), crate::table::content_width(p, rect.w))
        } else {
            (0.0, rect.w)
        };
        let inner = Rect { x: shown.x - scrolled_x, y: shown.y - scrolled, ..shown };
        for &c in &node.children {
            let forced = self.row_rect(node, c, row_w);
            let pinned = in_canvas && p.contains_key("anchor");
            self.walk_at(c, inner, forced, child_clip, xf, pinned, at, visit);
        }
    }
}

/// Where a node is (see [`Scene::placed`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// Its box in its parent's space: the screen's, but for the transforms above.
    pub rect: Rect,
    /// Where its `x` 0, `y` 0 is there.
    pub corner: (f32, f32),
    /// Its own transform, and those above it, from its parent's space to the screen.
    pub own: Affine,
    pub outer: Affine,
}

impl Placed {
    /// From its own space to the screen.
    pub fn through(&self) -> Affine {
        self.own.then(&self.outer)
    }
}

/// The line showing what's snapped to: not the accent, so it isn't taken for a guide.
const SNAP_LINE: Rgba = Rgba([0xe6, 0x3e, 0x8f, 255]);

fn ink_layer((xf, quads): (Affine, Vec<QuadItem>)) -> Layer {
    Layer { transform: (!xf.is_identity()).then_some(xf), quads, ..Layer::default() }
}

/// The layers of a root child as they're drawn: the parts done, the one being
/// drawn, and the groups with effects it's in, each drawing parts of its own.
struct Drawing {
    layer: Layer,
    done: Vec<Layer>,
    frames: Vec<GroupFrame>,
    /// The surfaces drawn, each with the layer part it's in and where it shows.
    surfaces: Vec<((NodeId, u32), Rect)>,
}

/// A group with effects being drawn (see [`crate::groups`]), or a mask.
struct GroupFrame {
    id: NodeId,
    /// `None` for the first child of a group with a mask, which is the mask.
    spec: Option<crate::groups::Spec>,
    rect: Rect,
    clip: Rect,
    /// What it's drawn through on screen, and back.
    xf: Affine,
    back: Affine,
    /// What its mask drew, once it has.
    mask: Option<Vec<Layer>>,
    /// What's around it: the part being drawn, and those done.
    layer: Layer,
    done: Vec<Layer>,
}

/// A scroll view whose scrollbar is still to draw, over what it holds: where
/// it was drawn, and through what.
struct Bar {
    view: NodeId,
    rect: Rect,
    clip: Rect,
    transform: Option<Affine>,
    canvas: Option<Box<CanvasPart>>,
}

impl Drawing {
    fn new(child: NodeId) -> Drawing {
        Drawing {
            layer: Layer { key: (child, 0), ..Layer::default() },
            done: Vec::new(),
            frames: Vec::new(),
            surfaces: Vec::new(),
        }
    }

    /// Whether any of `quads` shows over a surface in the part being drawn.
    fn over_surface(&self, quads: &[QuadItem]) -> bool {
        let mut here = self.surfaces.iter().filter(|(part, _)| *part == self.layer.key);
        let over =
            |q: &QuadItem, s: &Rect| !q.is_clear() && !q.rect.intersect(&q.clip).intersect(s).is_empty();
        here.any(|(_, s)| quads.iter().any(|q| over(q, s)))
    }

    /// Start a part of the layer drawn through `transform`.
    fn part(&mut self, transform: Option<Affine>, canvas: Option<CanvasPart>) {
        let key = (self.layer.key.0, self.layer.key.1 + 1);
        let zooming = if self.layer.transform == transform { self.layer.zooming } else { 0 };
        let canvas = canvas.map(Box::new);
        let next = Layer { key, transform, canvas, zooming, ..Layer::default() };
        let done = std::mem::replace(&mut self.layer, next);
        if done.items() > 0 || done.key.1 == 0 {
            self.done.push(done);
        } else {
            // Nothing in it: the next part takes its number.
            self.layer.key.1 = done.key.1;
        }
    }

    /// Draw `layers`, in the screen's space, over what's drawn so far.
    fn over(&mut self, layers: Vec<Layer>) {
        for l in layers {
            let xf = self.through(&l.transform.unwrap_or(Affine::IDENTITY));
            self.part((!xf.is_identity()).then_some(xf), None);
            self.layer.quads = l.quads;
            self.layer.paths = l.paths;
        }
        // What comes next starts one of its own.
        if self.layer.items() > 0 {
            self.part(None, None);
        }
    }

    /// `xf`, from a node to the screen, as from it to the group being drawn.
    fn through(&self, xf: &Affine) -> Affine {
        match self.frames.last() {
            Some(f) if f.xf == *xf => Affine::IDENTITY,
            Some(f) => xf.then(&f.back),
            None => *xf,
        }
    }

    /// Whether the first child of `parent`, about to be drawn, is a mask: the group
    /// being drawn's.
    fn masked_by(&self, parent: NodeId) -> bool {
        self.frames.last().is_some_and(|f| {
            f.id == parent && f.mask.is_none() && f.spec.as_ref().is_some_and(|s| s.mask.is_some())
        })
    }

    /// Draw `layers`, plain ones with nothing between their items and this window's,
    /// next: in the layer being drawn where that keeps their order.
    fn append(&mut self, layers: Vec<Layer>) {
        for (i, mut l) in layers.into_iter().filter(|l| l.items() > 0).enumerate() {
            let at = &self.layer;
            // As the draw visit splits them: a layer draws its rects and images,
            // then its paths, then its text.
            let over_text = !l.paths.is_empty() && !at.texts.is_empty();
            let over_path = !at.paths.is_empty() && !(l.quads.is_empty() && l.images.is_empty());
            if i > 0 || over_text || over_path || self.over_surface(&l.quads) {
                self.part(None, None);
            }
            self.layer.quads.append(&mut l.quads);
            self.layer.images.append(&mut l.images);
            self.layer.paths.append(&mut l.paths);
            self.layer.texts.append(&mut l.texts);
        }
    }

    /// Draw what follows into group `id`, with effects `spec`, or as a mask.
    fn enter(&mut self, id: NodeId, spec: Option<crate::groups::Spec>, rect: Rect, clip: Rect, xf: &Affine) {
        let inside = Layer { key: (id, 0), ..Layer::default() };
        self.frames.push(GroupFrame {
            id,
            spec,
            rect,
            clip,
            xf: *xf,
            back: xf.inverse().unwrap_or(Affine::IDENTITY),
            mask: None,
            layer: std::mem::replace(&mut self.layer, inside),
            done: std::mem::take(&mut self.done),
        });
    }

    /// Finish the groups being drawn that `holds` says don't hold what's next.
    fn leave(&mut self, holds: impl Fn(NodeId) -> bool) {
        while self.frames.last().is_some_and(|f| !holds(f.id)) {
            let f = self.frames.pop().expect("there's one");
            let mut layers = std::mem::replace(&mut self.done, f.done);
            layers.push(std::mem::replace(&mut self.layer, f.layer));
            layers.retain(|l| l.items() > 0);
            let Some(spec) = f.spec else {
                if let Some(group) = self.frames.last_mut() {
                    group.mask = Some(layers);
                }
                continue;
            };
            let blends = spec.blend != crate::groups::Blend::Normal;
            let Some(item) = crate::groups::item(f.id, spec, f.rect, f.clip, layers, f.mask) else {
                continue;
            };
            // Over the paths and text before it; one that blends, alone.
            let (transform, canvas) = (self.layer.transform, self.layer.canvas.as_deref().copied());
            if blends || !self.layer.paths.is_empty() || !self.layer.texts.is_empty() {
                self.part(transform, canvas);
            }
            self.layer.images.push(item);
            if blends {
                self.part(transform, canvas);
            }
        }
    }
}

/// Text area `node` without what marks its words on screen: the selection, the caret
/// and what's pointed out.
fn unmarked(node: &Node) -> Node {
    let mut node = node.clone();
    node.props.retain(|k, _| !matches!(k.as_str(), "_focus" | "_caret" | "_sel" | "_highlight" | "_marks"));
    if let Some(d) = node.props.get_mut("_document").and_then(Value::as_object_mut) {
        d.remove("sel");
    }
    node
}

/// [`Layer::zooming`] of what's drawn through a canvas with props `p`.
fn zooming_of(p: &Props) -> u32 {
    p.get("_zooming").and_then(Value::as_u64).unwrap_or(0) as u32
}

/// The clip for the children of a node drawn through `xf`, when looking only for
/// what's under `at` on screen: `None` when they can't hold the point (so the walk
/// stops there), else the clip cut down to the pixel round it. Through a turned or
/// slanted transform the clip is a box round the true one, so it isn't cut.
fn near(clip: Rect, xf: &Affine, at: Option<(f32, f32)>) -> Option<Rect> {
    let Some((x, y)) = at else { return Some(clip) };
    if xf.b != 0.0 || xf.c != 0.0 {
        return Some(clip);
    }
    let Some((x, y)) = xf.inverse().map(|i| i.apply(x, y)) else { return Some(clip) };
    if !clip.contains(x, y) {
        return None;
    }
    Some(clip.intersect(&Rect { x: x - 0.5, y: y - 0.5, w: 1.0, h: 1.0 }))
}

impl Scene {
    /// The children of canvas `id` (`node`, at `rect` on screen) that could be
    /// in view through `clip` (in its children's coordinates), by position in
    /// order, found through its index: built again if anything could have
    /// moved a child since. Children animating are always in, as the index has
    /// where they were. `None` for a canvas with few children: visit them all.
    fn canvas_children(&self, id: NodeId, node: &Node, rect: Rect, clip: Rect) -> Option<Vec<u32>> {
        if node.children.len() < crate::canvas::INDEX_MIN || self.on_document(id).is_some() {
            return None;
        }
        #[cfg(any(test, feature = "checks"))]
        if crate::canvas::INDEX_OFF.with(std::cell::Cell::get) {
            return None;
        }
        let mut indexes = self.canvas_index.borrow_mut();
        let size = (rect.w, rect.h);
        let stale = indexes.get(&id).is_none_or(|i| i.generation != self.generation || i.size != size);
        if stale {
            // Each child's reach as the walk culls it, from the canvas's corner.
            let corner = Rect { x: 0.0, y: 0.0, ..rect };
            let reach = node
                .children
                .iter()
                .map(|c| match self.nodes.get(c) {
                    Some(n) => {
                        let local = self.place(*c, n, corner, None);
                        let own = if n.kind == NodeKind::Group { Affine::of(&n.props, local) } else { None };
                        own.map_or(local, |o| o.bounds(local)).expand(crate::canvas::CULL_MARGIN)
                    }
                    None => Rect::INFINITE,
                })
                .collect();
            indexes.insert(id, crate::canvas::Index::new(self.generation, size, &node.children, reach));
        }
        let index = &indexes[&id];
        let mut shown = Vec::new();
        index.query(Rect { x: clip.x - rect.x, y: clip.y - rect.y, ..clip }, &mut shown);
        let anim = self.anim.borrow();
        let before = shown.len();
        shown.extend(anim.nodes().filter_map(|n| index.position.get(&n).copied()));
        if shown.len() > before {
            shown.sort_unstable();
            shown.dedup();
        }
        Some(shown)
    }

    /// Where node `id` (as drawn now: `node`) goes, relative to its parent's
    /// rectangle on screen, `parent`. `forced` places it (a virtual list's rows).
    fn place(&self, id: NodeId, node: &Node, parent: Rect, forced: Option<Rect>) -> Rect {
        let own = rect_of(&node.props);
        let parent_kind = node.parent.and_then(|p| self.nodes.get(&p)).map(|p| p.kind);
        // An app's widget in a page's host element is placed by layout, in
        // the host's box (#1042).
        let hosted = parent_kind == Some(NodeKind::Html) && node.props.contains_key("host");
        let in_flow = hosted || parent_kind.is_some_and(crate::layout::container_kind);
        let mut local = match (forced, self.layout.get(&id)) {
            (Some(f), _) => f,
            // Laid out by its parent container.
            (None, Some(l)) if in_flow && node.kind != NodeKind::Dialog => *l,
            // A layout root: its own position, the computed size.
            (None, Some(l)) => Rect { x: own.x, y: own.y, w: l.w, h: l.h },
            (None, None) => own,
        };
        if node.kind == NodeKind::Dialog {
            // A dialog floats over its parent: centered across, a third of the way down
            // as it opened. Its top stays there as it grows or shrinks, so its buttons
            // don't move from under the pointer, unless its end would be past the parent's.
            let opened = self.dialog_heights.get(&id).copied().unwrap_or(local.h);
            local.x = ((parent.w - local.w) / 2.0).max(0.0);
            local.y = ((parent.h - opened) / 3.0).min(parent.h - local.h).max(0.0);
        }
        local
    }
}

impl Layer {
    /// How many quads, texts and images it draws.
    pub fn items(&self) -> usize {
        self.quads.len() + self.texts.len() + self.images.len() + self.paths.len()
    }

    /// How many of each kind of item it draws: quads, texts, images, paths.
    fn counts(&self) -> [usize; 4] {
        [self.quads.len(), self.texts.len(), self.images.len(), self.paths.len()]
    }

    /// Without the first so many of each ([`Layer::counts`]).
    pub fn drop_first(&mut self, [q, t, i, p]: [usize; 4]) {
        self.quads.drain(..q.min(self.quads.len()));
        self.texts.drain(..t.min(self.texts.len()));
        self.images.drain(..i.min(self.images.len()));
        self.paths.drain(..p.min(self.paths.len()));
    }

    /// A copy moved by (`dx`, `dy`). Clips that clip nothing ([`Rect::INFINITE`])
    /// stay as they are.
    pub fn shifted(&self, dx: f32, dy: f32) -> Layer {
        let mut out = self.clone();
        if dx == 0.0 && dy == 0.0 {
            return out;
        }
        if let Some(c) = &mut out.canvas {
            c.shown.x += dx;
            c.shown.y += dy;
        }
        if let Some(s) = &mut out.scroll {
            s.shift(dx, dy);
        }
        // Its items stay put inside its transform, which moves.
        if let Some(t) = &mut out.transform {
            *t = t.then(&Affine::translate(dx, dy));
            return out;
        }
        let shift = |r: &mut Rect| {
            r.x += dx;
            r.y += dy;
        };
        let shift_clip = |r: &mut Rect| {
            if *r != Rect::INFINITE {
                shift(r);
            }
        };
        for q in &mut out.quads {
            shift(&mut q.rect);
            shift_clip(&mut q.clip);
        }
        for t in &mut out.texts {
            shift(&mut t.rect);
            shift_clip(&mut t.clip);
        }
        for i in &mut out.images {
            shift(&mut i.rect);
            shift_clip(&mut i.clip);
        }
        for p in &mut out.paths {
            *p = p.shifted(dx, dy);
        }
        out
    }
}

/// The rectangle `k` of the way from `a` to `b`.
pub fn lerp_rect(a: Rect, b: Rect, k: f32) -> Rect {
    let l = |x: f32, y: f32| x + (y - x) * k;
    Rect { x: l(a.x, b.x), y: l(a.y, b.y), w: l(a.w, b.w), h: l(a.h, b.h) }
}

/// The screen as the parent of the root's children.
const SCREEN: Rect = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

pub fn num(p: &Props, key: &str, default: f32) -> f32 {
    p.get(key).and_then(Value::as_f64).map(|v| v as f32).unwrap_or(default)
}

/// A colour prop's value, or `default`: `#rrggbb`, `#rrggbbaa`, or a variable of
/// the node's style as `$accent` or `var(--accent)`.
pub fn color(p: &Props, key: &str, style: &Style, default: Rgba) -> Rgba {
    p.get(key).and_then(Value::as_str).and_then(|s| style.resolve(s)).unwrap_or(default)
}

fn rect_of(p: &Props) -> Rect {
    Rect { x: num(p, "x", 0.0), y: num(p, "y", 0.0), w: num(p, "w", 0.0), h: num(p, "h", 0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn props(v: Value) -> Props {
        v.as_object().unwrap().clone()
    }

    fn create(id: NodeId, kind: NodeKind, p: Value) -> SceneOp {
        SceneOp::Create { id, kind, props: props(p) }
    }

    fn insert(parent: NodeId, child: NodeId) -> SceneOp {
        SceneOp::Insert { parent, child, index: usize::MAX }
    }

    /// A canvas of `n` children scattered over a document 6000 px square: rects,
    /// every seventh a turned group with a rect in it, and one rect the size of
    /// the document.
    fn big_canvas(n: u64) -> Scene {
        let mut s = Scene::new();
        let mut ops = vec![
            create(
                1,
                NodeKind::Canvas,
                json!({"x": 10, "y": 20, "w": 800, "h": 600, "view": {"x": 0, "y": 0, "zoom": 1}}),
            ),
            insert(ROOT, 1),
            create(2, NodeKind::Rect, json!({"x": 0, "y": 0, "w": 6000, "h": 6000})),
            insert(1, 2),
        ];
        let mut seed = 12345u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as f32 / (1u64 << 31) as f32
        };
        for i in 0..n {
            let id = 10 + i * 2;
            let (x, y, w, h) =
                (next() * 6000.0, next() * 6000.0, 10.0 + next() * 200.0, 10.0 + next() * 200.0);
            if i % 7 == 0 {
                ops.push(create(id, NodeKind::Group, json!({"x": x, "y": y, "w": w, "h": h, "rotate": 40})));
                ops.push(create(id + 1, NodeKind::Rect, json!({"x": 0, "y": 0, "w": w, "h": h})));
                ops.push(insert(id, id + 1));
            } else {
                ops.push(create(id, NodeKind::Rect, json!({"x": x, "y": y, "w": w, "h": h})));
            }
            ops.push(insert(1, id));
        }
        s.apply_all(ops);
        s.set_layout(crate::layout::Computed::default());
        s
    }

    fn shown(s: &Scene, off: bool) -> Vec<(NodeId, Rect, Rect)> {
        crate::canvas::INDEX_OFF.with(|o| o.set(off));
        let out = s.paint_order(1);
        crate::canvas::INDEX_OFF.with(|o| o.set(false));
        out
    }

    #[test]
    fn a_large_canvas_finds_through_its_index_just_what_it_would_visiting_every_child() {
        let mut s = big_canvas(2000);
        let set = |s: &mut Scene, id: NodeId, p: Value| s.apply(SceneOp::Set { id, props: props(p) });
        let views = [
            (0.0, 0.0, 1.0),
            (2500.0, 3100.0, 1.0),
            (1000.0, 200.0, 0.1),
            (5900.0, 5900.0, 4.0),
            (-900.0, -900.0, 0.5),
        ];
        for (x, y, zoom) in views {
            set(&mut s, 1, json!({"_view": {"x": x, "y": y, "zoom": zoom}}));
            let (with, without) = (shown(&s, false), shown(&s, true));
            assert_eq!(with, without, "view at {x}, {y}, zoom {zoom}");
            assert!(with.len() < 2000 || zoom < 0.2, "{} shown at {x}, {y}", with.len());
        }
        // A child moved into view, a group moved and turned, and one added are
        // found too.
        set(&mut s, 1, json!({"_view": {"x": 2500, "y": 3100, "zoom": 1}}));
        set(&mut s, 10, json!({"x": 2700, "y": 3300}));
        set(&mut s, 24, json!({"x": 2400, "y": 3000, "rotate": 45, "scale": 3}));
        s.apply_all([create(9, NodeKind::Rect, json!({"x": 2600, "y": 3200, "w": 5, "h": 5})), insert(1, 9)]);
        let (with, without) = (shown(&s, false), shown(&s, true));
        assert_eq!(with, without);
        for id in [9, 10, 24] {
            assert!(with.iter().any(|(n, ..)| *n == id), "{id} in view");
        }
        // Hit-testing through it finds the topmost child under the point.
        let hit = |s: &Scene, off: bool| {
            crate::canvas::INDEX_OFF.with(|o| o.set(off));
            let h = s.hit(1, 300.0, 300.0, |id| id != 1);
            crate::canvas::INDEX_OFF.with(|o| o.set(false));
            h
        };
        assert_eq!(hit(&s, false), hit(&s, true));
    }

    #[test]
    fn a_hit_test_visits_only_whats_near_the_point_and_finds_what_visiting_everything_does() {
        let mut s = big_canvas(2000);
        s.apply(SceneOp::Set { id: 1, props: props(json!({"_view": {"x": 2500, "y": 3100, "zoom": 0.5}})) });
        // Every node, as an unhurried hit test would see it.
        crate::canvas::INDEX_OFF.with(|o| o.set(true));
        let all = s.paint_order_through(1);
        crate::canvas::INDEX_OFF.with(|o| o.set(false));
        let topmost = |x: f32, y: f32| {
            all.iter()
                .filter(|(id, rect, clip, xf)| {
                    let (x, y) = if xf.is_identity() {
                        (x, y)
                    } else {
                        xf.inverse().map_or((f32::NAN, 0.0), |i| i.apply(x, y))
                    };
                    *id != 1 && rect.intersect(clip).contains(x, y)
                })
                .map(|(id, ..)| *id)
                .next_back()
        };
        let mut found = 0;
        for i in 0..400 {
            let (x, y) = (10.0 + (i % 20) as f32 * 40.0 + 3.3, 20.0 + (i / 20) as f32 * 30.0 + 1.7);
            let hit = s.hit(1, x, y, |id| id != 1);
            assert_eq!(hit, topmost(x, y), "at {x}, {y}");
            found += usize::from(hit.is_some_and(|h| h != 2));
            let near = s.paint_order_at(1, x, y).len();
            assert!(near < 60, "{near} nodes visited at {x}, {y}, of {}", all.len());
        }
        assert!(found > 100, "the points land on children ({found})");
        // Outside the canvas nothing inside it is visited.
        assert_eq!(s.paint_order_at(1, 900.0, 700.0).len(), 1);
    }

    #[test]
    fn a_canvas_index_queries_only_the_cells_in_view() {
        let ids: Vec<u64> = (0..100).collect();
        let reach = (0..100)
            .map(|i| Rect { x: (i % 10) as f32 * 100.0, y: (i / 10) as f32 * 100.0, w: 50.0, h: 50.0 })
            .collect();
        let index = crate::canvas::Index::new(0, (0.0, 0.0), &ids, reach);
        let mut out = Vec::new();
        index.query(Rect { x: 90.0, y: 90.0, w: 120.0, h: 20.0 }, &mut out);
        assert_eq!(out, vec![11, 12]);
        index.query(Rect::INFINITE, &mut out);
        assert_eq!(out.len(), 100);
        index.query(Rect { x: 5000.0, y: 5000.0, w: 10.0, h: 10.0 }, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn scrollbar_sizes_follow_edits_to_the_system_sheet() {
        let mut s = Scene::new();
        s.apply_all([create(1, NodeKind::Scroll, json!({})), insert(ROOT, 1)]);
        assert_eq!((s.table_metrics(1).bar, s.table_metrics(1).bar_wide), (4.0, 8.0));
        let edits =
            Sheet::parse(".scrollbar { height: 10px } .scrollbar-wide { height: 12px }").strict().unwrap();
        s.set_system_edits(Some(Arc::new(edits)));
        assert_eq!((s.table_metrics(1).bar, s.table_metrics(1).bar_wide), (10.0, 12.0), "worked out again");
        s.set_system_edits(None);
        assert_eq!(s.table_metrics(1).bar, 4.0);
    }

    #[test]
    fn a_sliders_value_and_a_windows_place_skip_layout_but_text_does_not() {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Slider, json!({"min": 0, "max": 10, "value": 2, "w": 100})),
            create(2, NodeKind::Label, json!({"text": "0:00"})),
            create(3, NodeKind::TextField, json!({"value": "a"})),
            insert(ROOT, 1),
            insert(ROOT, 2),
            insert(ROOT, 3),
        ]);
        s.set_layout(crate::layout::Computed::default());
        let set = |s: &mut Scene, id: NodeId, p: Value| s.apply(SceneOp::Set { id, props: props(p) });

        set(&mut s, 1, json!({"value": 7}));
        set(&mut s, 1, json!({"max": 180, "step": 1}));
        set(&mut s, 2, json!({"x": 5, "color": "#ff0000"}));
        assert!(!s.needs_layout(), "only drawing changed");
        // A text field's value is its text: that can change its size.
        set(&mut s, 3, json!({"value": "a much longer value"}));
        assert!(s.needs_layout());
        s.set_layout(crate::layout::Computed::default());
        set(&mut s, 2, json!({"text": "0:01"}));
        assert!(s.needs_layout(), "new text can change a label's size");
    }

    #[test]
    fn groups_offset_and_clip_their_children() {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Group, json!({"x": 100, "y": 50, "w": 200, "h": 100, "clip": true})),
            create(2, NodeKind::Rect, json!({"x": 10, "y": 10, "w": 20, "h": 20, "color": "#ff0000"})),
            insert(ROOT, 1),
            insert(1, 2),
        ]);
        let list = s.draw_list();
        assert_eq!(list.layers.len(), 1);
        let q = &list.layers[0].quads[0];
        assert_eq!(q.rect, Rect { x: 110.0, y: 60.0, w: 20.0, h: 20.0 });
        assert_eq!(q.clip, Rect { x: 100.0, y: 50.0, w: 200.0, h: 100.0 });
        assert_eq!(q.color, Rgba([255, 0, 0, 255]));
    }

    #[test]
    fn each_root_child_is_a_layer_in_stacking_order() {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Rect, json!({})),
            create(2, NodeKind::Rect, json!({})),
            insert(ROOT, 1),
            insert(ROOT, 2),
        ]);
        assert_eq!(s.top_level(), &[1, 2]);
        s.raise(1);
        assert_eq!(s.top_level(), &[2, 1]);
        assert_eq!(s.draw_list().layers.len(), 2);
    }

    #[test]
    fn a_dialog_draws_over_its_windows_text() {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Group, json!({"w": 300, "h": 200})),
            create(2, NodeKind::Text, json!({"w": 100, "h": 20, "text": "behind"})),
            create(3, NodeKind::Dialog, json!({"w": 200, "h": 100})),
            create(4, NodeKind::Text, json!({"w": 100, "h": 20, "text": "in front"})),
            insert(ROOT, 1),
            insert(1, 2),
            insert(1, 3),
            insert(3, 4),
        ]);
        let list = s.draw_list();
        let layer_of = |text: &str| list.layers.iter().position(|l| l.texts.iter().any(|t| t.text == text));
        let panel = list.layers.iter().position(|l| l.quads.iter().any(|q| q.rect.w == 200.0)).unwrap();
        assert!(layer_of("behind").unwrap() < panel, "the window's text is under the panel");
        assert_eq!(layer_of("in front"), Some(panel), "the dialog's own text is on it");
    }

    /// A window holding text, a turned group with text in it, then more text.
    fn turned_group() -> Scene {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Group, json!({"w": 300, "h": 200})),
            create(2, NodeKind::Text, json!({"w": 100, "h": 20, "text": "before"})),
            create(5, NodeKind::Group, json!({"x": 100, "y": 50, "w": 100, "h": 20, "rotate": 90})),
            create(6, NodeKind::Rect, json!({"w": 100, "h": 20, "color": "#ff0000"})),
            create(7, NodeKind::Text, json!({"w": 100, "h": 20, "text": "inside"})),
            create(3, NodeKind::Text, json!({"y": 150, "w": 100, "h": 20, "text": "after"})),
            insert(ROOT, 1),
            insert(1, 2),
            insert(1, 5),
            insert(5, 6),
            insert(5, 7),
            insert(1, 3),
        ]);
        s
    }

    #[test]
    fn a_transformed_group_draws_as_a_layer_part_of_its_own() {
        let list = turned_group().draw_list();
        let layer_of =
            |text: &str| list.layers.iter().find(|l| l.texts.iter().any(|t| t.text == text)).unwrap();
        let (before, inside, after) = (layer_of("before"), layer_of("inside"), layer_of("after"));
        assert_eq!((before.key, inside.key, after.key), ((1, 0), (1, 1), (1, 2)));
        assert_eq!(before.transform, None);
        assert_eq!(after.transform, None, "what follows the group isn't turned");
        let t = inside.transform.expect("turned");
        // Its items are where they'd be upright; the transform turns them about the
        // group's middle (150, 60).
        assert_eq!(inside.quads[0].rect, Rect { x: 100.0, y: 50.0, w: 100.0, h: 20.0 });
        let (x, y) = t.apply(100.0, 50.0);
        assert!((x - 160.0).abs() < 1e-3 && (y - 10.0).abs() < 1e-3, "{x}, {y}");
    }

    #[test]
    fn clicks_land_where_a_turned_group_draws_its_children() {
        let s = turned_group();
        let is_bar = |id| id == 6;
        // Turned, the bar stands from (140, 10) to (160, 110).
        assert_eq!(s.hit(1, 150.0, 100.0, is_bar), Some(6), "where it's drawn");
        assert_eq!(s.hit(1, 190.0, 60.0, is_bar), None, "where it would be upright");
        assert!(s.transforms().contains_key(&6) && !s.transforms().contains_key(&2));
    }

    #[test]
    fn destroy_removes_descendants_and_detaches() {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Group, json!({})),
            create(2, NodeKind::Group, json!({})),
            create(3, NodeKind::Text, json!({"text": "hi"})),
            insert(ROOT, 1),
            insert(1, 2),
            insert(2, 3),
            SceneOp::Destroy { id: 1 },
        ]);
        assert!(s.is_empty());
        assert!(s.top_level().is_empty());
    }

    #[test]
    fn cycles_and_unknown_ids_are_ignored() {
        let mut s = Scene::new();
        s.apply_all([
            create(1, NodeKind::Group, json!({})),
            create(2, NodeKind::Group, json!({})),
            insert(ROOT, 1),
            insert(1, 2),
            insert(2, 1),  // would make a cycle
            insert(99, 1), // unknown parent
            SceneOp::Set { id: 42, props: Props::new() },
        ]);
        assert_eq!(s.node(1).unwrap().parent, Some(ROOT));
        assert_eq!(s.node(2).unwrap().parent, Some(1));
    }

    #[test]
    fn set_merges_props_and_marks_dirty() {
        let mut s = Scene::new();
        s.apply(create(1, NodeKind::Text, json!({"text": "a", "size": 12})));
        s.clear_dirty();
        s.apply(SceneOp::Set { id: 1, props: props(json!({"text": "b"})) });
        assert!(s.is_dirty());
        let n = s.node(1).unwrap();
        assert_eq!(n.props["text"], "b");
        assert_eq!(n.props["size"], 12);
    }

    #[test]
    fn a_gradient_runs_corner_to_corner_along_its_angle() {
        let line = |angle| match Gradient::new(&[Rgba::BLACK, Rgba::BLACK], None, angle)
            .unwrap()
            .geometry(400.0, 300.0)
        {
            Geometry::Line { dir, len } => (dir, len),
            g => panic!("a linear gradient lays out as a line, not {g:?}"),
        };
        let close = |(d, l): ([f32; 2], f32), (e, m): ([f32; 2], f32)| {
            (d[0] - e[0]).abs() < 1e-4 && (d[1] - e[1]).abs() < 1e-4 && (l - m).abs() < 1e-3
        };
        // Straight down a 400x300 rect, it's as long as the rect is tall.
        assert!(close(line(180.0), ([0.0, 1.0], 300.0)));
        // To the right, as wide.
        assert!(close(line(90.0), ([1.0, 0.0], 400.0)));
        // Diagonally, it reaches from one corner to the opposite one: the far corner
        // (400, 300) from the centre is half its length along it.
        let ([x, y], len) = line(135.0);
        assert!((200.0 * x + 150.0 * y - len / 2.0).abs() < 1e-3);
    }

    #[test]
    fn a_radial_gradient_reaches_as_far_as_its_extent_says() {
        let g = Gradient::new(&[Rgba::BLACK, Rgba::TRANSPARENT], None, 180.0).unwrap();
        let rings = |circle, center: [f32; 2], size| match g
            .clone()
            .with_shape(GradientShape::Radial { circle, center: center.map(Length::fraction), size })
            .geometry(400.0, 200.0)
        {
            Geometry::Ellipse { center, radii } => (center, radii),
            g => panic!("a radial gradient lays out as rings, not {g:?}"),
        };
        let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3;
        let r2 = std::f32::consts::SQRT_2;
        let mid = [0.5, 0.5];
        // Centred in a 400x200 box: the sides are 200 and 100 away.
        let (c, r) = rings(false, mid, Extent::FarthestCorner);
        assert!(close(c, [200.0, 100.0]));
        // CSS's default ellipse is √2 × the sides, so it passes through the corners.
        assert!(close(r, [200.0 * r2, 100.0 * r2]), "{r:?}");
        assert!(close(rings(false, mid, Extent::ClosestSide).1, [200.0, 100.0]));
        assert!(close(rings(false, mid, Extent::FarthestSide).1, [200.0, 100.0]));
        assert!(close(rings(false, mid, Extent::ClosestCorner).1, [200.0 * r2, 100.0 * r2]));
        // A circle takes one radius for both: the nearest side, the farthest, or
        // the distance to a corner.
        assert!(close(rings(true, mid, Extent::ClosestSide).1, [100.0, 100.0]));
        assert!(close(rings(true, mid, Extent::FarthestSide).1, [200.0, 200.0]));
        let corner = 200.0f32.hypot(100.0);
        assert!(close(rings(true, mid, Extent::FarthestCorner).1, [corner, corner]));
        assert!(close(rings(true, mid, Extent::ClosestCorner).1, [corner, corner]));
        // Explicit sizes are used as given; a circle takes the first.
        assert!(close(rings(false, mid, Extent::Px(30.0, 40.0)).1, [30.0, 40.0]));
        assert!(close(rings(true, mid, Extent::Px(30.0, 40.0)).1, [30.0, 30.0]));
        // Off centre, at (100, 50): the sides are 100 / 300 across and 50 / 150 down.
        let off = [0.25, 0.25];
        let (c, r) = rings(false, off, Extent::FarthestSide);
        assert!(close(c, [100.0, 50.0]) && close(r, [300.0, 150.0]), "{c:?} {r:?}");
        assert!(close(rings(false, off, Extent::ClosestSide).1, [100.0, 50.0]));
        assert!(close(rings(true, off, Extent::ClosestCorner).1, [100.0f32.hypot(50.0); 2]));
        assert!(close(rings(true, off, Extent::FarthestCorner).1, [300.0f32.hypot(150.0); 2]));
        // Outside the box, the sides are measured to where they are.
        let (c, r) = rings(true, [-0.25, 0.5], Extent::ClosestSide);
        assert!(close(c, [-100.0, 100.0]) && close(r, [100.0, 100.0]), "{c:?} {r:?}");
        // Stops are placed along the x radius, as CSS's gradient ray runs right.
        let (_, r) = rings(false, mid, Extent::FarthestSide);
        let ray = Geometry::Ellipse { center: [0.0; 2], radii: r }.len();
        assert_eq!(ray, 200.0);
    }

    #[test]
    fn hints_and_colour_spaces_add_stops_that_follow_their_curve() {
        let (red, blue) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]));
        let two = |hint: Option<StopAt>, space| {
            let stops = [ColorStop { hint, ..ColorStop::new(red, None) }, ColorStop::new(blue, None)];
            Gradient::from_stops(&stops, GradientShape::Linear { angle: 90.0 })
                .unwrap()
                .with_space(space)
                .stops(100.0)
        };
        // Plain sRGB with no hint: the two stops, blended straight by the GPU.
        assert_eq!(two(None, Interp::Srgb).len(), 2);
        // A hint at 20%: as many stops as there's room for, an odd number between
        // so one is half and half, at 20%.
        let hinted = two(Some(StopAt::Fraction(0.2)), Interp::Srgb);
        assert_eq!(hinted.len(), MAX_STOPS - 1);
        assert!(hinted.windows(2).all(|w| w[0].at <= w[1].at), "in order");
        let half = hinted.iter().find(|s| (s.at - 0.2).abs() < 1e-4).expect("a stop on the hint");
        assert!(half.color.0[0].abs_diff(128) <= 1 && half.color.0[2].abs_diff(128) <= 1, "{:?}", half.color);
        // A hint in px is placed along the line.
        let px = two(Some(StopAt::Px(80.0)), Interp::Srgb);
        assert!(px.iter().any(|s| (s.at - 0.8).abs() < 1e-4));
        // Oklab's middle of red and blue isn't sRGB's: it's lighter, and
        // Oklch's goes round the hue through magenta, more saturated still.
        let mid = |space| two(None, space)[MAX_STOPS / 2].color;
        let lab = mid(Interp::Oklab);
        assert!(lab.0[0] > 128 && lab.0[2] > 128, "{lab:?}");
        let lch = mid(Interp::Oklch);
        assert!(lch.0[1] < lab.0[1], "less green than Oklab's: {lch:?} vs {lab:?}");
        // The same colour either end needs no stops between, in any space.
        let same = [ColorStop::new(red, None), ColorStop::new(red, None)];
        let flat = Gradient::from_stops(&same, GradientShape::Linear { angle: 90.0 }).unwrap();
        assert_eq!(flat.with_space(Interp::Oklch).stops(1.0).len(), 2);
    }

    #[test]
    fn a_conic_gradient_lays_out_round_its_centre_from_its_angle() {
        let g = Gradient::new(&[Rgba::BLACK, Rgba::TRANSPARENT], None, 180.0).unwrap();
        let shape = GradientShape::Conic { from: 30.0, center: [Length::fraction(0.25), Length::px(10.0)] };
        assert_eq!(
            g.with_shape(shape).geometry(400.0, 200.0),
            Geometry::Conic { center: [100.0, 10.0], from: 30.0 }
        );
        // Its stops are fractions of the turn: a px one has no length to be along.
        assert_eq!(Geometry::Conic { center: [0.0; 2], from: 0.0 }.len(), 1.0);
    }

    #[test]
    fn a_gradients_stops_are_placed_by_the_css_rules() {
        let (a, b, c) = (Rgba([1, 0, 0, 255]), Rgba([2, 0, 0, 255]), Rgba([3, 0, 0, 255]));
        let at = |g: Option<Gradient>| g.map(|g| g.stops(1.0).iter().map(|s| s.at).collect::<Vec<_>>());
        assert_eq!(at(Gradient::new(&[a, b, c], None, 180.0)), Some(vec![0.0, 0.5, 1.0]));
        // Past the ends stays there, as in CSS; one before the stop ahead of it
        // moves up to it.
        assert_eq!(at(Gradient::new(&[a, b, c], Some(&[-1.0, 0.6, 0.2]), 180.0)), Some(vec![-1.0, 0.6, 0.6]));
        assert_eq!(at(Gradient::new(&[a, b], Some(&[0.0, 7.0]), 180.0)), Some(vec![0.0, 7.0]));
        // A position that isn't a number is left to the rules.
        let nan = Gradient::new(&[a, b, c], Some(&[0.0, f32::NAN, 1.0]), 180.0);
        assert_eq!(at(nan), Some(vec![0.0, 0.5, 1.0]));
        assert_eq!(Gradient::new(&[a], None, 180.0), None, "one colour is no gradient");
        let many = [a; MAX_STOPS + 1];
        assert_eq!(Gradient::new(&many, None, 180.0).map(|g| g.stops(1.0).len()), Some(MAX_STOPS));
    }

    #[test]
    fn unplaced_stops_spread_between_their_placed_neighbours() {
        let red = Rgba([255, 0, 0, 255]);
        let stop = |at: Option<StopAt>| ColorStop::new(red, at);
        let (f, px) = (|v| Some(StopAt::Fraction(v)), |v| Some(StopAt::Px(v)));
        let at = |stops: &[ColorStop], len: f32| {
            Gradient::from_stops(stops, GradientShape::Linear { angle: 180.0 })
                .unwrap()
                .stops(len)
                .iter()
                .map(|s| s.at)
                .collect::<Vec<_>>()
        };
        // red, red 20%, red, red, red 80%, red: the run between 20% and 80% is
        // spread evenly within it, not along the whole line; the ends take 0 and 1.
        let run = [stop(None), stop(f(0.2)), stop(None), stop(None), stop(f(0.8)), stop(None)];
        let got = at(&run, 100.0);
        let want = [0.0, 0.2, 0.4, 0.6, 0.8, 1.0];
        assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-6), "{got:?}");
        // Fixed up before spreading: red 50%, red, red 10% puts the last at 50%,
        // and the middle with it.
        assert_eq!(at(&[stop(f(0.5)), stop(None), stop(f(0.1))], 100.0), [0.5, 0.5, 0.5]);
        // Pixels are a share of the line: 25px along 100 is a quarter, and mixed
        // with fractions they are ordered together.
        assert_eq!(at(&[stop(px(25.0)), stop(f(0.1)), stop(px(150.0))], 100.0), [0.25, 0.25, 1.5]);
        // Eight stops, the most, all kept.
        let eight: Vec<ColorStop> = (0..8).map(|i| stop(f(i as f32 / 7.0))).collect();
        assert_eq!(at(&eight, 100.0).len(), 8);
    }

    #[test]
    fn colours_blend_premultiplied_in_srgb() {
        let (red, blue) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]));
        // Halfway is sRGB 0.5 in red and blue: linear 0.214.
        let mid = mix_premultiplied(red, blue, 0.5);
        assert!((mid[0] - 0.2140).abs() < 1e-3 && mid[1] == 0.0 && (mid[2] - 0.2140).abs() < 1e-3, "{mid:?}");
        // Towards transparent, the colour stays red and only fades.
        let fade = mix_premultiplied(red, Rgba::TRANSPARENT, 0.5);
        assert_eq!(fade, [1.0, 0.0, 0.0, 0.5]);
        assert_eq!(mix_premultiplied(Rgba::TRANSPARENT, Rgba::TRANSPARENT, 0.5), [0.0; 4]);
        // Either end is the colour itself.
        assert_eq!(mix_premultiplied(red, blue, 0.0), red.to_linear());
    }

    #[test]
    fn a_gradients_list_of_theme_colours_fades_with_the_theme() {
        let mut s = Scene::new();
        let list = json!({"w": 10, "h": 10, "gradient": ["$desktop", "#ff0000", "$desktop-end"]});
        s.apply_all([create(1, NodeKind::Rect, list), insert(ROOT, 1)]);
        let colours = |s: &Scene| -> Vec<Rgba> {
            let g = s.draw_list().layers[0].quads[0].gradient.clone().expect("a gradient");
            g.stops(1.0).iter().map(|st| st.color).collect()
        };
        let t0 = std::time::Instant::now();
        s.tick(t0);
        let light = colours(&s);
        s.set_dark(true);
        assert_eq!(colours(&s), light, "it starts from where it was");
        s.tick(t0 + anim::THEME_FADE / 2);
        let mid = colours(&s);
        s.tick(t0 + anim::THEME_FADE);
        let dark = colours(&s);
        assert_ne!(light[0], dark[0]);
        for i in [0, 2] {
            assert!(mid[i] != light[i] && mid[i] != dark[i], "colour {i} is on its way: {mid:?}");
        }
        assert_eq!(mid[1], Rgba([255, 0, 0, 255]), "a fixed colour stays put");
    }

    #[test]
    fn a_border_gradients_theme_colours_fade_with_the_theme_and_transition() {
        let mut s = Scene::new();
        let props = json!({"w": 10, "h": 10, "border_width": 2, "border_gradient": ["$desktop", "#ff0000"]});
        s.apply_all([create(1, NodeKind::Rect, props), insert(ROOT, 1)]);
        let first = |s: &Scene| -> Rgba {
            let b = s.draw_list().layers[0].quads[0].border_gradient.clone().expect("a border gradient");
            b.gradient.stops(1.0)[0].color
        };
        let t0 = std::time::Instant::now();
        s.tick(t0);
        let light = first(&s);
        s.set_dark(true);
        s.tick(t0 + anim::THEME_FADE / 2);
        let mid = first(&s);
        s.tick(t0 + anim::THEME_FADE);
        let dark = first(&s);
        assert!(light != dark && mid != light && mid != dark, "{light:?} {mid:?} {dark:?}");
        assert!(anim::PROPS.contains(&"border_gradient"), "a transition can name it");
    }

    #[test]
    fn a_sheets_gradient_border_is_drawn_and_a_rects_own_beats_it() {
        let css = ".ring { border: 4px solid transparent; border-image: linear-gradient(90deg, #ff0000, #0000ff) 1 }";
        let mode = |s: &Scene| s.draw_list().layers[0].quads[0].border_gradient.as_ref().map(|b| b.mode);
        let group = styled(css, NodeKind::Group, json!({"w": 40, "h": 20, "class": "ring"}));
        assert_eq!(mode(&group), Some(BorderMode::Image { slice: Length::px(1.0) }));
        assert_eq!(group.draw_list().layers[0].quads[0].border_width, 4.0);
        let rect = styled(css, NodeKind::Rect, json!({"w": 40, "h": 20, "class": "ring"}));
        assert_eq!(mode(&rect), Some(BorderMode::Image { slice: Length::px(1.0) }), "kept without its own");
        let own = json!({"w": 40, "h": 20, "class": "ring", "border_gradient": ["#00ff00", "#ffffff"]});
        assert_eq!(mode(&styled(css, NodeKind::Rect, own)), Some(BorderMode::Layered));
    }

    #[test]
    fn gradient_texts_colours_fade_with_the_theme() {
        let css = ":root { --a: #102030 } @dark { :root { --a: #a0b0c0 } }
                   .shine { background: linear-gradient(var(--a), #ff0000); background-clip: text; color: transparent }";
        let mut s =
            styled(css, NodeKind::Label, json!({"w": 80, "h": 20, "text": "Shine", "class": "shine"}));
        let first = |s: &Scene| {
            let t = &s.draw_list().layers[0].texts[0];
            t.fill.as_ref().expect("a gradient fill").gradient.stops(1.0)[0].color
        };
        let t0 = std::time::Instant::now();
        s.tick(t0);
        let light = first(&s);
        s.set_dark(true);
        assert_eq!(first(&s), light, "it starts from where it was");
        s.tick(t0 + anim::THEME_FADE / 2);
        let mid = first(&s);
        s.tick(t0 + anim::THEME_FADE);
        let dark = first(&s);
        assert_eq!((light, dark), (Rgba::parse("#102030").unwrap(), Rgba::parse("#a0b0c0").unwrap()));
        assert!(mid != light && mid != dark, "on its way: {mid:?}");
    }

    #[test]
    fn a_sheets_border_gradient_fades_with_the_theme() {
        let css = ":root { --a: #102030 } @dark { :root { --a: #a0b0c0 } }
                   .ring { border: 4px solid transparent; border-image: linear-gradient(var(--a), #ffffff) 1 }";
        let mut s = styled(css, NodeKind::Group, json!({"w": 40, "h": 20, "class": "ring"}));
        let first = |s: &Scene| {
            s.draw_list().layers[0].quads[0].border_gradient.clone().unwrap().gradient.stops(1.0)[0].color
        };
        let t0 = std::time::Instant::now();
        s.tick(t0);
        let light = first(&s);
        s.set_dark(true);
        assert_eq!(first(&s), light, "it starts from where it was");
        s.tick(t0 + anim::THEME_FADE / 2);
        let mid = first(&s);
        s.tick(t0 + anim::THEME_FADE);
        let dark = first(&s);
        assert_eq!((light, dark), (Rgba([0x10, 0x20, 0x30, 255]), Rgba([0xa0, 0xb0, 0xc0, 255])));
        assert!(mid != light && mid != dark, "on its way: {mid:?}");
    }

    /// A scene whose system sheet has `css` added, with node 1 of `kind` and
    /// `props` in it.
    fn styled(css: &str, kind: NodeKind, props: Value) -> Scene {
        let mut s = Scene::new();
        s.set_system_edits(Some(Arc::new(Sheet::parse(css).strict().unwrap())));
        s.apply_all([create(1, kind, props), insert(ROOT, 1)]);
        s
    }

    fn first_gradient(s: &Scene) -> (Rgba, Option<Vec<Rgba>>) {
        let q = &s.draw_list().layers[0].quads[0];
        (q.color, q.gradient.as_ref().map(|g| g.stops(1.0).iter().map(|st| st.color).collect()))
    }

    #[test]
    fn a_styles_gradient_draws_over_its_background_colour() {
        let (red, blue) = (Rgba([255, 0, 0, 255]), Rgba([0, 0, 255, 255]));
        // Over a colour: each stop composited on it, here half red over blue.
        let css = ".g { background: linear-gradient(#ff000080, #ff0000) #0000ff }";
        let s = styled(css, NodeKind::Group, json!({"w": 10, "h": 10, "class": "g"}));
        assert_eq!(first_gradient(&s), (blue, Some(vec![Rgba([128, 0, 127, 255]), red])));
        // Widgets draw it: a button, on hover too.
        let css = "button.primary { background: linear-gradient(#000000, #ffffff) }
                   button.primary:hover { background: linear-gradient(#ff0000, #0000ff) }";
        let mut s =
            styled(css, NodeKind::Button, json!({"w": 80, "h": 30, "class": "primary", "label": "Go"}));
        let black_white = vec![Rgba::BLACK, Rgba([255, 255, 255, 255])];
        assert_eq!(first_gradient(&s).1, Some(black_white));
        s.apply(SceneOp::Set { id: 1, props: props(json!({"_hover": true})) });
        s.tick(std::time::Instant::now() + anim::STATE_FADE * 2);
        assert_eq!(first_gradient(&s).1, Some(vec![red, blue]));
        // A Rect's `color` replaces the colour under it; its own `gradient` wins.
        let css = ".g { background: linear-gradient(#ff000000, #ff0000) #000000 }";
        let s = styled(css, NodeKind::Rect, json!({"w": 10, "h": 10, "class": "g", "color": "#0000ff"}));
        assert_eq!(first_gradient(&s), (blue, Some(vec![blue, red])));
        let own = json!({"w": 10, "h": 10, "class": "g", "gradient": ["#00ff00", "#ffffff"]});
        let s = styled(css, NodeKind::Rect, own);
        assert_eq!(first_gradient(&s).1, Some(vec![Rgba([0, 255, 0, 255]), Rgba([255, 255, 255, 255])]));
        // Nothing set, nothing drawn, as before.
        let s = styled(".g { color: #ff0000 }", NodeKind::Group, json!({"w": 10, "h": 10, "class": "g"}));
        assert!(s.draw_list().layers.iter().all(|l| l.quads.is_empty()));
    }

    #[test]
    fn a_styles_gradient_fades_with_the_theme() {
        let css = ":root { --a: #000000 } @dark { :root { --a: #ffffff } }
                   .g { background: linear-gradient(var(--a), #ff0000) }";
        let mut s = styled(css, NodeKind::Group, json!({"w": 10, "h": 10, "class": "g"}));
        let colours = |s: &Scene| first_gradient(s).1.expect("a gradient");
        let t0 = std::time::Instant::now();
        s.tick(t0);
        let light = colours(&s);
        s.set_dark(true);
        assert_eq!(colours(&s), light, "it starts from where it was");
        s.tick(t0 + anim::THEME_FADE / 2);
        let mid = colours(&s);
        s.tick(t0 + anim::THEME_FADE);
        let dark = colours(&s);
        assert_eq!((light[0], dark[0]), (Rgba::BLACK, Rgba([255, 255, 255, 255])));
        assert!(mid[0] != light[0] && mid[0] != dark[0], "on its way: {mid:?}");
        assert_eq!(mid[1], Rgba([255, 0, 0, 255]), "a fixed colour stays put");
    }

    #[test]
    fn hex_colors_parse() {
        assert_eq!(Rgba::parse("#0a0b0c"), Some(Rgba([10, 11, 12, 255])));
        assert_eq!(Rgba::parse("#0a0b0c80"), Some(Rgba([10, 11, 12, 128])));
        assert_eq!(Rgba::parse("0a0b0c"), None);
        assert_eq!(Rgba::parse("#zz0000"), None);
    }

    // --- Window animations ---------------------------------------------------------

    /// A scene with a window (root child 10, a group at 100, 100, 200 by 100 with a
    /// rect filling it) and another under it (20).
    fn windowed() -> Scene {
        let mut scene = Scene::new();
        for (id, x) in [(20, 0.0), (10, 100.0)] {
            scene.apply_all([
                create(id, NodeKind::Group, json!({"x": x, "y": 100, "w": 200, "h": 100})),
                create(id + 1, NodeKind::Rect, json!({"w": 200, "h": 100, "color": "#3b82f6"})),
                insert(id, id + 1),
                insert(ROOT, id),
            ]);
        }
        scene
    }

    fn effect(scene: &Scene, key: NodeId) -> Option<Effect> {
        scene.draw_list().layers.iter().find(|l| l.key == (key, 0)).expect("a layer").effect
    }

    const FRAME: Rect = Rect { x: 100.0, y: 100.0, w: 200.0, h: 100.0 };

    /// How much smaller than `FRAME` an effect draws it, about its centre.
    fn scale_of(e: &Effect) -> f32 {
        let (cx, cy) = (e.to.x + e.to.w / 2.0, e.to.y + e.to.h / 2.0);
        assert!((cx - 200.0).abs() < 1e-3 && (cy - 150.0).abs() < 1e-3, "about the centre: {e:?}");
        e.to.w / FRAME.w
    }

    #[test]
    fn an_opening_window_fades_and_grows_in_from_its_first_frame() {
        let mut scene = windowed();
        let ms = |n: u64| std::time::Duration::from_millis(n);
        scene.animate_window(10, crate::winanim::open(false));
        let t0 = std::time::Instant::now();
        // Its first frame starts it: transparent, at 95%.
        assert!(scene.tick(t0));
        let e = effect(&scene, 10).expect("animating");
        assert_eq!((e.opacity, e.from), (0.0, FRAME));
        assert!((scale_of(&e) - 0.95).abs() < 1e-5);
        // Halfway through its 200 ms, eased out: well along.
        scene.tick(t0 + ms(100));
        let e = effect(&scene, 10).unwrap();
        let k = Ease::Out.at(0.5);
        assert!((e.opacity - k).abs() < 1e-5, "{e:?}");
        assert!((scale_of(&e) - (0.95 + 0.05 * k)).abs() < 1e-5);
        scene.tick(t0 + ms(150));
        assert!(effect(&scene, 10).unwrap().opacity > k);
        // Then drawn as without it; the window under it never had one.
        assert!(!scene.tick(t0 + ms(200)));
        assert_eq!(effect(&scene, 10), None);
        assert_eq!(effect(&scene, 20), None);
    }

    #[test]
    fn a_window_fading_and_growing_keeps_its_layers() {
        let mut scene = windowed();
        let ms = |n: u64| std::time::Duration::from_millis(n);
        let t0 = std::time::Instant::now();
        scene.tick(t0);
        scene.draw_list();
        scene.animate_window(10, crate::winanim::open(false));
        scene.tick(t0 + ms(16));
        scene.tick(t0 + ms(100));
        let list = scene.draw_list();
        let window = list.layers.iter().find(|l| l.key == (10, 0)).expect("a layer");
        assert!(window.effect.is_some(), "animating");
        assert_eq!(scene.drawn(), 0, "only its effect changes: nothing in it draws again");
        // Moving it as it animates draws nothing again either.
        scene.apply(SceneOp::Set { id: 10, props: props(json!({"x": 140})) });
        scene.tick(t0 + ms(150));
        let list = scene.draw_list();
        assert_eq!(scene.drawn(), 0);
        let window = list.layers.iter().find(|l| l.key == (10, 0)).expect("a layer");
        assert_eq!(
            window.effect.expect("animating").from,
            Rect { x: 140.0, ..FRAME },
            "its effect follows it"
        );
        assert_eq!(list, scene.draw_list_from_scratch());
    }

    #[test]
    fn a_window_held_back_isnt_drawn_until_revealed() {
        let mut scene = windowed();
        scene.hold(10);
        assert!(scene.draw_list().layers.iter().all(|l| l.key.0 != 10));
        assert!(!scene.ghost(10), "nothing shown to keep");
        assert!(scene.reveal(10) && !scene.reveal(10));
        assert!(scene.draw_list().layers.iter().any(|l| l.key.0 == 10));
    }

    #[test]
    fn a_closed_windows_ghost_fades_and_shrinks_where_it_was_then_goes() {
        let mut scene = windowed();
        let before = scene.draw_list();
        let t0 = std::time::Instant::now();
        scene.tick(t0);
        assert!(scene.ghost(10));
        scene.apply(SceneOp::Destroy { id: 10 });
        scene.animate_window(10, crate::winanim::close(false));
        assert!(scene.has_ghost(10) && scene.node(10).is_none());
        scene.tick(t0 + std::time::Duration::from_millis(16));
        let list = scene.draw_list();
        // Its last layer, in its place in the stack (above window 20), faded.
        let at = list.layers.iter().position(|l| l.key == (10, 0)).expect("the ghost");
        assert_eq!(list.layers[at - 1].key, (20, 0));
        let ghost = &list.layers[at];
        assert_eq!(ghost.quads, before.layers.iter().find(|l| l.key == (10, 0)).unwrap().quads);
        assert_eq!(ghost.effect, None, "its first frame as it was");
        scene.tick(t0 + std::time::Duration::from_millis(91));
        let e = effect(&scene, 10).unwrap();
        assert!(e.opacity < 0.5 && scale_of(&e) < 0.98, "{e:?}");
        // Gone once it ends (150 ms).
        assert!(!scene.tick(t0 + std::time::Duration::from_millis(170)));
        assert!(!scene.has_ghost(10));
        assert!(scene.draw_list().layers.iter().all(|l| l.key.0 != 10));
    }

    #[test]
    fn a_minimized_windows_ghost_shrinks_into_its_entry_and_restoring_grows_back() {
        let mut scene = windowed();
        let entry = Rect { x: 600.0, y: 3.0, w: 120.0, h: 24.0 };
        let t0 = std::time::Instant::now();
        scene.tick(t0);
        assert!(scene.ghost(10));
        scene.apply(SceneOp::Set { id: 10, props: props(json!({"hidden": true})) });
        scene.animate_window(
            10,
            crate::winanim::minimize(false, crate::winanim::MinimizeEffect::Scale, Some(entry)),
        );
        scene.tick(t0 + std::time::Duration::from_millis(1));
        let before = scene.draw_list();
        scene.tick(t0 + std::time::Duration::from_millis(126));
        // Only the ghost has the window's key, so frames redraw only where it moved.
        let now = scene.draw_list();
        assert_eq!(now.layers.iter().filter(|l| l.key == (10, 0)).count(), 1);
        let damage = crate::damage::diff(&before, &now).expect("layers matched up");
        assert!(damage.iter().all(|r| r.w <= 300.0 && r.h <= 200.0), "{damage:?}");
        let e = effect(&scene, 10).expect("the ghost");
        let k = Ease::InOut.at(0.5);
        assert!((e.to.x - (100.0 + 500.0 * k)).abs() < 1e-3, "halfway to the entry: {e:?}");
        assert!((e.to.w - (200.0 - 80.0 * k)).abs() < 1e-3);
        // Restored: the ghost goes, the window grows back out of the entry.
        scene.drop_ghost(10);
        scene.apply(SceneOp::Set { id: 10, props: props(json!({"hidden": false})) });
        scene.animate_window(
            10,
            crate::winanim::restore(false, crate::winanim::MinimizeEffect::Scale, Some(entry)),
        );
        let e = effect(&scene, 10).expect("the window");
        assert!(e.to.x > 100.0 && e.to.x < 600.0, "from where the ghost was, not from the entry: {e:?}");
        assert_eq!(scene.draw_list().layers.iter().filter(|l| l.key == (10, 0)).count(), 1);
    }

    #[test]
    fn a_zooming_windows_snapshot_crossfades_into_it_both_drawn_in_the_same_place() {
        let mut scene = windowed();
        let before = scene.draw_list();
        let t0 = std::time::Instant::now();
        scene.tick(t0);
        let (snap, from) = scene.snapshot(10).expect("something to keep");
        assert_eq!((snap, from), (snapshot_id(10), FRAME));
        // Maximized: laid out bigger, somewhere else.
        let to = Rect { x: 0.0, y: 30.0, w: 800.0, h: 500.0 };
        scene.apply(SceneOp::Set { id: 10, props: props(json!({"x": 0, "y": 30, "w": 800, "h": 500})) });
        let (out, zoom) = crate::winanim::zoom(false, from, to);
        scene.animate_window(snap, out);
        scene.animate_window(10, zoom.unwrap());
        scene.tick(t0 + std::time::Duration::from_millis(1));
        let list = scene.draw_list();
        // The window, then just above it its snapshot, under a key of its own.
        let at = list.layers.iter().position(|l| l.key == (10, 0)).expect("the window, still shown");
        assert_eq!(list.layers[at + 1].key, (snap, 0));
        assert_eq!(list.layers[at + 1].quads, before.layers.iter().find(|l| l.key == (10, 0)).unwrap().quads);
        // Halfway, both are drawn into one rectangle, between the old and new.
        scene.tick(t0 + std::time::Duration::from_millis(101));
        let (w, s) = (effect(&scene, 10).unwrap(), effect(&scene, snap).unwrap());
        assert_eq!((w.from, s.from), (to, FRAME));
        for (a, b) in [(w.to.x, s.to.x), (w.to.y, s.to.y), (w.to.w, s.to.w), (w.to.h, s.to.h)] {
            assert!((a - b).abs() < 1e-3, "{w:?} {s:?}");
        }
        assert!(s.to.w > FRAME.w && s.to.w < to.w, "{s:?}");
        assert!(w.opacity == 1.0 && s.opacity > 0.0 && s.opacity < 1.0, "the snapshot fades: {s:?}");
        let damage = crate::damage::diff(&list, &scene.draw_list()).expect("layers matched up");
        assert!(!damage.is_empty());
        // Once it ends, the snapshot goes and the window is drawn as it is.
        assert!(!scene.tick(t0 + std::time::Duration::from_millis(220)));
        assert!(!scene.has_ghost(snap));
        assert_eq!(effect(&scene, 10), None);
        assert!(scene.draw_list().layers.iter().all(|l| l.key.0 != snap));
        assert_eq!(scene.draw_list(), scene.draw_list_from_scratch());
    }

    #[test]
    fn with_reduce_motion_window_animations_are_fades_in_place() {
        let mut scene = windowed();
        scene.set_reduce_motion(true);
        let t0 = std::time::Instant::now();
        let entry = Some(Rect { x: 600.0, y: 3.0, w: 120.0, h: 24.0 });
        for a in [
            crate::winanim::open(true),
            crate::winanim::close(true),
            crate::winanim::minimize(true, crate::winanim::MinimizeEffect::Genie, entry),
            crate::winanim::restore(true, crate::winanim::MinimizeEffect::Genie, entry),
        ] {
            scene.end_window_animation(10);
            scene.tick(t0);
            scene.animate_window(10, a);
            for ms in [0, 50, 100, 140] {
                scene.tick(t0 + std::time::Duration::from_millis(ms));
                match effect(&scene, 10) {
                    Some(e) => assert_eq!(e.to, FRAME, "no scaling or movement"),
                    None => assert!(ms == 0 && a.opacity.0 == 1.0, "fading at {ms} ms"),
                }
            }
            assert!(!scene.tick(t0 + std::time::Duration::from_millis(150)), "150 ms");
        }
        // Other transitions still change at once.
        scene.animate_from(10, "x", Val::Num(50.0), std::time::Duration::from_millis(100), Ease::Out);
        assert!(!scene.animating());
    }

    #[test]
    fn a_windows_ghost_keeps_its_shadow_which_scales_with_it() {
        let mut scene = windowed();
        // A window, on a surface the system sheet gives a shadow (`.window`).
        scene.apply(SceneOp::Set { id: 10, props: props(json!({"window": true})) });
        scene.apply(SceneOp::Set { id: 11, props: props(json!({"class": "window"})) });
        assert!(scene.ghost(10));
        scene.apply(SceneOp::Destroy { id: 10 });
        scene.animate_window(10, crate::winanim::close(false));
        let t0 = std::time::Instant::now();
        scene.tick(t0);
        scene.tick(t0 + std::time::Duration::from_millis(75));
        let list = scene.draw_list();
        let ghost = list.layers.iter().find(|l| l.key == (10, 0)).expect("the ghost");
        assert!(ghost.quads[0].is_shadow(), "the shadow comes along, under the rest");
        assert!(ghost.effect.is_some());
    }

    #[test]
    fn an_effect_maps_the_frame_onto_its_rectangle() {
        let e = Effect {
            opacity: 0.5,
            from: FRAME,
            to: Rect { x: 120.0, y: 110.0, w: 160.0, h: 80.0 },
            warp: None,
        };
        assert_eq!(e.map(FRAME), e.to);
        // A shadow outside the frame scales with it.
        let shadow = e.map(FRAME.expand(10.0));
        assert_eq!(shadow, Rect { x: 112.0, y: 102.0, w: 176.0, h: 96.0 });
        assert!(
            !e.is_identity() && Effect { opacity: 1.0, from: FRAME, to: FRAME, warp: None }.is_identity()
        );
    }
}
