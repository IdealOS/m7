//! Layout with taffy: flexbox and grid for the nodes apps build their windows from.
//!
//! Containers (`vstack`, `hstack`, `toolbar`, `grid`, `split`, `scroll`, `dialog`)
//! place their children; everything else is placed by its `x`/`y` props as before.
//! A container whose parent isn't one is a layout root, sized by its own `w`/`h` or
//! else by its parent's rectangle (a window's content area), so an app's top stack
//! fills its window and reflows when the window is resized.
//!
//! Leaves are measured from their content: text by shaping it with the same fonts
//! and metrics the renderer uses (so wrapping matches what's drawn), controls by
//! their label plus their style's padding. Results go into the scene as each node's
//! rectangle relative to its parent, which drawing and hit-testing both read.
//!
//! Props: `w`/`h` (a number of pixels, `"50%"`, or `"fill"` to take the free
//! space), `grow`, `min_w`/`min_h`/`max_w`/`max_h`, `padding` (one length, or
//! `[vertical, horizontal]`, or `[top, right, bottom, left]`), `gap` (a length:
//! a number of pixels, `"8px"` or `"0.5rem"`), `align`
//! (`start`, `center`, `end`, `stretch`) and `justify` (`start`, `center`, `end`,
//! `between`, `around`); `wrap` (true) on a `vstack`, `hstack` or `toolbar` puts
//! children that don't fit on further lines, as CSS `flex-wrap` does, the lines
//! placed as `align` places children (a row's centred, a column's stretched);
//! `grid` takes `columns`
//! (a count); `split` takes `ratio` and `vertical`.

use std::collections::hash_map::Entry;
// FxHash, not SipHash: these maps are keyed by node ids, looked up many times a
// layout pass, and nothing outside chooses the keys.
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};
use std::sync::Arc;

use glyphon::{Buffer, FontSystem, Metrics, Shaping};
use protocol::{NodeId, NodeKind, Props};
use serde_json::Value;
use taffy::prelude::*;

use crate::paragraphs::Paragraphs;
use crate::scene::{Rect, Scene, num};
use crate::style::Font;

/// Width of a split view's divider.
pub const DIVIDER: f32 = 6.0;

/// What a taffy leaf stands for, for measuring.
#[derive(Clone, Copy)]
struct Leaf(NodeId);

/// Every node's computed style (see [`Scene::styles`]).
type StyleMap = HashMap<NodeId, crate::style::Style>;

/// A text's measured size, by (text, font, width limit).
type Measured = HashMap<(String, FontKey, u32), (f32, f32)>;

/// What a font is, for caching: families, size, weights, slant, spacing.
type FontKey = (std::sync::Arc<[String]>, u32, [u16; 2], bool, Option<u32>, u32);

fn font_key(f: &Font) -> FontKey {
    let (gap, letters) = (f.icon_gap.map(f32::to_bits), f.letter_spacing.to_bits());
    (f.families.clone(), f.size.to_bits(), [f.weight, f.regular], f.italic, gap, letters)
}

/// Most text nodes whose shaping is kept; past it, it's all let go.
const SHAPED_MAX: usize = 4096;
/// Most sizes kept for a text node, by width limit: the latest ones.
const SIZES_MAX: usize = 16;

/// A text node's text, shaped once and kept, for measuring at whatever widths
/// layout asks for: a new width wraps the shaped text again (cosmic-text keeps a
/// line's shaping when only the width changes) rather than shaping it again, so
/// resizing a window doesn't shape its labels every frame.
struct Shaped {
    text: String,
    font: FontKey,
    /// Rich text's runs, which it was shaped with.
    runs: Option<crate::rich::Runs>,
    buffer: Buffer,
    /// The sizes found so far for this text and font, by width limit (as
    /// [`width_key`] has it), latest last.
    sizes: Vec<(u32, (f32, f32))>,
}

/// Text nodes' shaped text, by node: let go as nodes go (see [`Layout::forget`]).
type ShapedTexts = HashMap<NodeId, Shaped>;

/// A width limit, for caching: its bits, or -1's for none.
fn width_key(width: Option<f32>) -> u32 {
    width.unwrap_or(-1.0).to_bits()
}

pub struct Layout {
    fonts: FontSystem,
    measured: Measured,
    /// Labels' and texts' shaped text, measured at the widths layout tries.
    shaped: ShapedTexts,
    /// Text widgets' paragraphs, for carets, selections and clicks.
    paragraphs: HashMap<NodeId, Paragraphs>,
    /// Text areas' syntaxes (`syntax`), as of the last layout pass, so their
    /// paragraphs are styled, and sized, as the renderer draws them.
    syntaxes: HashMap<NodeId, crate::syntax::Syntax>,
    /// Text areas' documents (`rich`), laid out: where their text sits is asked of
    /// these, not of `paragraphs`.
    flows: HashMap<NodeId, crate::flow::Flow>,
    /// Layout passes since [`Layout::take_work`] last took them, styles left out.
    work: crate::work::Work,
    /// Of `work`: laying out html nodes' trees, since [`Layout::take_html_work`]
    /// last took it. What's left is the widgets' own layout.
    html_work: crate::work::Work,
    /// Html layout's time in the pass under way.
    html_time: std::time::Duration,
    /// Html nodes' trees laid out at the widths last asked for.
    html: HtmlKept,
    /// Words measured for html nodes.
    html_cache: crate::html::Cache,
    /// Threads that measure a new page's words, made the first time a page
    /// has enough of them (see [`crate::html::Cache::measure_ahead`]).
    word_pool: Option<crate::html::WordPool>,
    /// A new html page's words are measured on threads before its first
    /// layout (#1038). On unless turned off, as the scroll bench does: a
    /// single-threaded process that drops its layout, it would count the
    /// threads' cost to its allocator and the pool's freeing, which the
    /// compositor never pays.
    pub measure_ahead: bool,
    /// A window is being resized: html nodes are laid out only down to a
    /// screenful below what's on screen ([`html_until`]), and whole once
    /// this is off again ([`Layout::settle`]).
    pub live_resize: bool,
    /// Each layout root's tree as last laid out, so the next pass computes only
    /// what changed in it (see [`reuse`]).
    kept: HashMap<NodeId, Kept>,
    /// The layout roots as of the last pass, in the order they're laid out:
    /// found again only when the scene says they may have changed.
    roots: Option<Roots>,
    /// Trees are kept between passes. On unless turned off, to compare.
    pub keep_trees: bool,
    /// Leaves' sizes worked out since the start, a leaf at a width counting
    /// once a pass: what a pass costs, for tests.
    pub leaf_sizes: usize,
    /// Times the scene was searched for its layout roots, for tests.
    pub root_searches: usize,
    /// How the trees laid out since [`Layout::take_paths`] were come by.
    paths: Paths,
}

/// How layout came by the trees it laid out: the cheaper the better. For the
/// log, to see which path an app's updates take on a device (#1566).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Paths {
    /// Layout passes.
    pub passes: u32,
    /// Of them, passes that searched the scene for its layout roots.
    pub searches: u32,
    /// Trees kept and styled again in place: nothing built.
    pub in_place: u32,
    /// Trees built from the scene and found the same shape as the kept one.
    pub compared: u32,
    /// Trees built from the scene and laid out whole.
    pub built: u32,
}

impl Paths {
    /// e.g. `254 passes, 60 root searches; trees: 120 in place, 60 compared, 74 built`
    pub fn summary(&self) -> String {
        format!(
            "{} passes, {} root searches; trees: {} in place, {} compared, {} built",
            self.passes, self.searches, self.in_place, self.compared, self.built
        )
    }
}

/// The scene's layout roots: all of them, and split into those laid out first
/// and the rows and nested stacks laid out after them, outermost first.
#[derive(Clone, PartialEq, Debug)]
struct Roots {
    all: HashSet<NodeId>,
    others: Vec<NodeId>,
    rows: Vec<NodeId>,
}

impl Roots {
    fn find(scene: &Scene) -> Roots {
        let roots: Vec<NodeId> = scene
            .ids()
            .filter(|&id| {
                // Dialogs float over their parent, so each is a root even inside a
                // container (which leaves them out of its flow).
                let floats = scene.node(id).is_some_and(|n| n.kind == NodeKind::Dialog);
                is_container(scene, id)
                    && (floats || !scene.parent(id).is_some_and(|p| is_container(scene, p)))
                    && !hidden(scene, id)
            })
            .collect();
        let all: HashSet<NodeId> = roots.iter().copied().collect();
        // A virtual list's rows are roots sized by the list, so lay them out after
        // the trees that size the lists, and again whenever a list's tree is. A row
        // can hold a list too, so the outer rows go first. So too a stack in a
        // group (or another node placed by x and y) inside a laid-out tree: it
        // fills that node, which its tree sizes (a week view's day column).
        let (mut rows, others): (Vec<NodeId>, Vec<NodeId>) =
            roots.into_iter().partition(|&id| in_vlist(scene, id) || in_tree(scene, &all, id));
        rows.sort_by_key(|&id| depth(scene, id));
        Roots { all, others, rows }
    }
}

/// A tree's nodes, in the order [`build`] made them, each with its scene node.
#[cfg(any(test, feature = "checks"))]
type Ids<'a> = &'a [(taffy::NodeId, NodeId)];
/// A tree, its top node and its nodes.
#[cfg(any(test, feature = "checks"))]
type Built<'a> = (&'a TaffyTree<Leaf>, taffy::NodeId, Ids<'a>);

/// A layout root's tree, kept from one pass to the next with what taffy cached
/// in it: its top node, and its nodes in the order [`build`] made them.
struct Kept {
    tree: TaffyTree<Leaf>,
    top: taffy::NodeId,
    ids: Vec<(taffy::NodeId, NodeId)>,
    /// `ids`, by scene node.
    index: HashMap<NodeId, taffy::NodeId>,
}

// SAFETY: a `TaffyTree` isn't `Send` only because a style's lengths are stored in
// a pointer-sized word that holds a real pointer for a `calc()` length (a handle
// the caller resolves). `style_for` makes lengths, percentages and `auto` only,
// never `calc()`, so no tree here holds a pointer to anything.
unsafe impl Send for Kept {}

/// Each html node's tree, and it laid out at a few widths.
type HtmlKept = HashMap<NodeId, HtmlEntry>;

/// An html node's tree laid out at a few widths, latest last, with the
/// text's scale and the pictures' sizes (`_sizes`) it was laid out with and its nodes' intrinsic
/// widths, which hold at any width.
struct HtmlEntry {
    doc: Arc<simplehtml::Doc>,
    /// `doc` with its text at the node's `textScale`, if it has one.
    scaled: Option<Arc<simplehtml::Doc>>,
    pictures: Value,
    sizes: Vec<HtmlAt>,
    intrinsics: simplehtml::layout::Intrinsics,
    /// Its text as a page of its own, shown instead once laying the tree out
    /// panicked (see [`crate::html::plain_page`]).
    fallback: Option<Arc<simplehtml::Doc>>,
    /// A cut-off or truncation was logged already: once for each tree.
    logged: bool,
    /// Last laid out only down to a line, while its window was being
    /// resized or as a new page: to be laid out whole once the size settles,
    /// or in the next frame.
    partial: bool,
    /// A new page, not yet laid out whole: laid out only down to a screenful
    /// below its view, so its first frame comes sooner (#1045). The rest
    /// follows in the next frame ([`Layout::finish`]).
    fresh: bool,
    /// Its words were measured ahead, on threads, before its first layout.
    ahead: bool,
}

impl HtmlEntry {
    fn new(doc: Arc<simplehtml::Doc>, pictures: Value) -> HtmlEntry {
        HtmlEntry {
            doc,
            scaled: None,
            pictures,
            sizes: Vec::new(),
            intrinsics: Default::default(),
            fallback: None,
            logged: false,
            partial: false,
            fresh: true,
            ahead: false,
        }
    }
}

/// An html node's tree laid out at one width (in a view of one media query
/// band) at its own size, and as last shown smaller to fit a view, at that
/// zoom. A page wider than its view is laid out at its fitting width
/// whatever the view's width, so a window resized narrower lays it out once
/// and only shows it at another zoom.
struct HtmlAt {
    width: f32,
    band: usize,
    laid: crate::html::Laid,
    shown: Option<(f32, Arc<crate::html::Laid>)>,
}

/// Most widths an html node's layout is kept at.
const HTML_WIDTHS: usize = 4;

/// How far down html node `id` needs laying out while its window is being
/// resized, in the view's px from its top: to the bottom of the scroll view
/// it's in (or of a tall screen, if it's in none) and a screenful more, so
/// what scrolls into view next is there too.
fn html_until(scene: &Scene, id: NodeId) -> f32 {
    const SCREEN: f32 = 2160.0;
    let mut at = scene.parent(id);
    while let Some(n) = at {
        if scene.node(n).is_some_and(|n| n.kind == NodeKind::Scroll) {
            let scrolled = scene.node(n).map_or(0.0, |n| num(&n.props, "_scroll", 0.0));
            let view = scene.layout_rect(n).map_or(SCREEN, |r| r.h);
            return scrolled + 2.0 * view;
        }
        at = scene.parent(n);
    }
    2.0 * SCREEN
}

/// Html node `id`'s tree laid out for a node `width` wide (None for no limit),
/// from `kept` if it was laid out at that width lately. `live`, as while its
/// window is being resized, only what's on screen and a screenful more is
/// laid out (unless it was laid out whole at that width lately), and that
/// layout isn't kept: see [`Layout::settle`].
#[allow(clippy::too_many_arguments)]
fn html_laid(
    fonts: &mut FontSystem,
    cache: &mut crate::html::Cache,
    pool: Option<&mut Option<crate::html::WordPool>>,
    kept: &mut HtmlKept,
    scene: &Scene,
    id: NodeId,
    width: Option<f32>,
    live: bool,
) -> Option<Arc<crate::html::Laid>> {
    let doc = scene.html_doc(id)?;
    if cache.set_regular(scene.font_weight()) {
        kept.clear();
    }
    let w = crate::html::layout_width(width);
    let props = &scene.node(id)?.props;
    // What sizes its pictures: their own, and the large ones' boxes. And its text.
    let scale = crate::html::text_scale(props);
    let pictures = serde_json::json!([props.get("_sizes"), props.get("largeImages"), scale]);
    let entry = kept.entry(id).or_insert_with(|| HtmlEntry::new(doc.clone(), pictures.clone()));
    if !Arc::ptr_eq(&entry.doc, doc) {
        *entry = HtmlEntry::new(doc.clone(), pictures);
    } else if entry.pictures != pictures {
        // Pictures arriving for a page already shown: laid out whole again.
        let fresh = entry.fresh;
        *entry = HtmlEntry::new(doc.clone(), pictures);
        entry.fresh = fresh;
    }
    let doc = if scale == 1.0 {
        doc
    } else {
        &*entry.scaled.get_or_insert_with(|| Arc::new(doc.with_text_scale(scale)))
    };
    let size = |cid: &str| {
        crate::html::image_size(props, cid)
            .or_else(|| crate::html::large_label(props, cid).map(|_| crate::html::LARGE_BOX))
    };
    // What it came from (an app names it by `source`, such as a message's id),
    // for the log.
    let source = || match props.get("source").and_then(Value::as_str) {
        Some(s) if !s.is_empty() => format!("{s} (node {id})"),
        _ => format!("node {id}"),
    };
    // A new page's words, measured on threads first.
    if !entry.ahead {
        entry.ahead = true;
        if let Some(pool) = pool {
            cache.measure_ahead(pool, fonts, doc, w);
        }
    }
    let until = if live || entry.fresh { html_until(scene, id) } else { f32::INFINITY };
    let mut kept = loop {
        let shown = entry.fallback.clone().unwrap_or_else(|| doc.clone());
        let band = shown.band(w);
        let (sizes, intrinsics) = (&mut entry.sizes, &mut entry.intrinsics);
        // A bug in layout costs this page, not the desktop: caught, the page
        // shows its text instead.
        let laid = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let at = crate::html::fitting_width(&shown, w, &size, fonts, cache, intrinsics);
            match sizes.iter().position(|l| l.width == at && l.band == band) {
                Some(i) => sizes.remove(i),
                None => {
                    // At its own size: a page shown smaller to fit has more of
                    // itself on screen.
                    let until = until * at / w;
                    let laid =
                        crate::html::lay_out_until(&shown, at, w, until, &size, fonts, cache, intrinsics);
                    HtmlAt { width: at, band, laid, shown: None }
                }
            }
        }));
        match laid {
            Ok(laid) => break laid,
            Err(panic) => {
                let why = crate::html::panic_message(&panic);
                entry.sizes.clear();
                entry.intrinsics = Default::default();
                if entry.fallback.is_some() {
                    log::warn!("html: {} can't be laid out, even as text: {why}", source());
                    return None;
                }
                log::warn!("html: laying out {} panicked, showing its text instead: {why}", source());
                entry.fallback = Some(Arc::new(crate::html::plain_page(doc)));
            }
        }
    };
    if !entry.logged && (kept.laid.truncated || kept.laid.cut_offs > 0) {
        entry.logged = true;
        log::warn!(
            "html: {} {}{}",
            source(),
            if kept.laid.truncated { "ran out of layout fuel and was cut short" } else { "" },
            match (kept.laid.truncated, kept.laid.cut_offs) {
                (_, 0) => String::new(),
                (true, n) => format!(", and reached the depth limit {n} times"),
                (false, n) => format!("reached the depth limit {n} times"),
            }
        );
    }
    entry.partial = kept.laid.partial;
    if !kept.laid.partial {
        entry.fresh = false;
    }
    if kept.laid.partial {
        return Some(Arc::new(kept.laid.fitted(w)));
    }
    let sizes = &mut entry.sizes;
    if sizes.len() >= HTML_WIDTHS {
        sizes.remove(0);
    }
    let zoom = kept.laid.zoom_in(w);
    let shown = match &kept.shown {
        Some((z, l)) if *z == zoom => l.clone(),
        _ => {
            let l = Arc::new(kept.laid.clone().fitted(w));
            kept.shown = Some((zoom, l.clone()));
            l
        }
    };
    sizes.push(kept);
    Some(shown)
}

/// What a layout pass found, for the scene to keep.
#[derive(Debug, Default)]
pub struct Computed {
    /// Each laid-out node's rectangle, relative to its parent.
    pub rects: HashMap<NodeId, Rect>,
    /// Each scroll view's content size, for scrolling limits.
    pub content: HashMap<NodeId, (f32, f32)>,
    /// Each html node's tree, laid out at its width.
    pub html: HashMap<NodeId, Arc<crate::html::Laid>>,
    /// Every layout root in the scene now, laid out this pass or not.
    pub roots: HashSet<NodeId>,
    /// The roots laid out this pass, each with the nodes it placed.
    pub laid: Vec<(NodeId, Vec<NodeId>)>,
    /// Whether every root was laid out, so nothing earlier passes found still holds.
    pub all: bool,
}

impl Layout {
    /// The fonts it shapes with.
    pub fn fonts(&self) -> &FontSystem {
        &self.fonts
    }

    pub fn new(fonts: FontSystem) -> Layout {
        Layout {
            fonts,
            measured: HashMap::default(),
            shaped: HashMap::default(),
            paragraphs: HashMap::default(),
            syntaxes: HashMap::default(),
            flows: HashMap::default(),
            work: crate::work::Work::default(),
            html_work: crate::work::Work::default(),
            html_time: std::time::Duration::ZERO,
            html: HashMap::default(),
            html_cache: crate::html::Cache::default(),
            word_pool: None,
            measure_ahead: true,
            live_resize: false,
            kept: HashMap::default(),
            roots: None,
            keep_trees: true,
            leaf_sizes: 0,
            root_searches: 0,
            paths: Paths::default(),
        }
    }

    /// Lay out `scene` if anything layout depends on changed since last time.
    /// A window's resize ended: lay out whole, in the next pass, each html node
    /// laid out only in part while it went on.
    pub fn settle(&mut self, scene: &mut Scene) {
        self.live_resize = false;
        self.finish(scene);
    }

    /// Lay out whole, in the next pass, each html node laid out only in part:
    /// a new page's first screen (see `HtmlEntry::fresh`), or one laid out
    /// while its window was being resized. Not while a resize goes on.
    pub fn finish(&mut self, scene: &mut Scene) {
        if self.live_resize {
            return;
        }
        for (&id, entry) in &mut self.html {
            if entry.partial {
                entry.fresh = false;
                scene.relayout_node(id);
            }
        }
    }

    pub fn run(&mut self, scene: &mut Scene) {
        if !scene.needs_layout() {
            return;
        }
        let started = std::time::Instant::now();
        let styles_before = scene.style_work().time;
        self.html_time = std::time::Duration::ZERO;
        let computed = self.compute(scene);
        self.paths.passes += 1;
        let nodes = computed.rects.len();
        if !computed.html.is_empty() {
            self.html_work.add(std::mem::take(&mut self.html_time), computed.html.len());
        }
        scene.set_layout(computed);
        // Text areas' syntaxes, for those just laid out; the rest haven't changed.
        self.syntaxes.retain(|id, _| scene.node(*id).is_some_and(|n| n.kind == NodeKind::TextArea));
        for &id in scene.last_laid() {
            let Some(node) = scene.node(id).filter(|n| n.kind == NodeKind::TextArea) else { continue };
            match crate::syntax::Syntax::of(&node.props) {
                Some(s) => self.syntaxes.insert(id, s),
                None => self.syntaxes.remove(&id),
            };
        }
        // Keep the cache from growing without bound as text changes.
        if self.measured.len() > 4096 {
            self.measured.clear();
        }
        if self.shaped.len() > SHAPED_MAX {
            self.shaped.clear();
        }
        let styles = scene.style_work().time.saturating_sub(styles_before);
        self.work.add(started.elapsed().saturating_sub(styles), nodes);
    }

    /// How trees were come by since this was last called.
    pub fn take_paths(&mut self) -> Paths {
        std::mem::take(&mut self.paths)
    }

    /// The layout passes since [`Layout::take_work`] last took them.
    pub fn work(&self) -> crate::work::Work {
        self.work
    }

    /// The layout passes since this was last called (see [`crate::work::Work`]).
    pub fn take_work(&mut self) -> crate::work::Work {
        std::mem::take(&mut self.work)
    }

    /// Of [`Layout::take_work`]'s passes, the html nodes' layout since this was
    /// last called: its time, and the html nodes laid out.
    pub fn take_html_work(&mut self) -> crate::work::Work {
        std::mem::take(&mut self.html_work)
    }

    /// Lay out the layout roots in `scene` that what changed since the last pass
    /// touches (see [`crate::scene::LayoutMarks`]): all of them the first time.
    pub fn compute(&mut self, scene: &Scene) -> Computed {
        let mut out = Computed::default();
        let marks = scene.layout_marks();
        // The roots are the last pass's unless a node was made, moved, destroyed,
        // shown or hidden since: finding them walks every node of every window.
        let roots = match self.roots.take() {
            Some(roots) if !marks.all && !marks.roots => {
                #[cfg(any(test, feature = "checks"))]
                assert_eq!(roots, Roots::find(scene), "the kept layout roots are out of date");
                roots
            }
            _ => {
                self.root_searches += 1;
                self.paths.searches += 1;
                Roots::find(scene)
            }
        };
        let Roots { all, others, rows } = roots.clone();
        self.roots = Some(roots);
        out.roots = all;
        out.all = marks.all;
        let mut dirty = if marks.all { out.roots.clone() } else { touched(scene, &out.roots, marks) };
        // Everything may measure differently (the sheets changed): keep no tree.
        if marks.all {
            self.kept.clear();
        }
        let changed = changed_under(scene, marks);
        // Rows and nested stacks are laid out again whenever the tree that sizes
        // them is.
        for &row in &rows {
            let parent = scene.parent(row).expect("in a list or a tree");
            if root_of(scene, &out.roots, parent).is_some_and(|r| dirty.contains(&r)) {
                dirty.insert(row);
            }
        }
        for root in others.into_iter().chain(rows).filter(|r| dirty.contains(r)) {
            let ids =
                self.lay_out_root(scene, root, &mut out, None, &changed, Some(marks).filter(|m| !m.all));
            out.laid.push((root, ids));
        }
        self.kept.retain(|root, _| out.roots.contains(root));
        out
    }

    /// Whether what's in window content area `content` takes up more height when
    /// there's more: its trees laid out again as if it were `extra` taller (nothing
    /// kept), and whether anything in them grew or moved. A tree's top node always
    /// fills the area, so only what's inside it counts. None for an empty area.
    pub fn follows_height(&mut self, scene: &Scene, content: NodeId, extra: f32) -> Option<bool> {
        let area = scene.local_rect(content)?;
        let roots: Vec<NodeId> = (scene.node(content)?.children.iter().copied())
            .filter(|&id| {
                is_container(scene, id)
                    && !hidden(scene, id)
                    && scene.node(id).is_some_and(|n| n.kind != NodeKind::Dialog)
            })
            .collect();
        if roots.is_empty() {
            return None;
        }
        let mut out = Computed::default();
        let taller = Rect { h: area.h + extra, ..area };
        for &root in &roots {
            let _ = self.lay_out_root(scene, root, &mut out, Some(taller), &HashSet::default(), None);
        }
        let changed = |id: &NodeId, after: &Rect| {
            !roots.contains(id)
                && scene
                    .layout_rect(*id)
                    .is_some_and(|b| (after.h - b.h).abs() > 0.5 || (after.y - b.y).abs() > 0.5)
        };
        Some(out.rects.iter().any(|(id, after)| changed(id, after)))
    }

    /// Lay out the tree under `root`, a layout root, into `out`: in its parent's
    /// area, or in `area` if given (a what-if, which keeps nothing). Returns the
    /// nodes it placed. `changed` are the nodes that may measure differently than
    /// in the last pass.
    fn lay_out_root(
        &mut self,
        scene: &Scene,
        root: NodeId,
        out: &mut Computed,
        area: Option<Rect>,
        changed: &HashSet<NodeId>,
        marks: Option<&crate::scene::LayoutMarks>,
    ) -> Vec<NodeId> {
        // The tree as it was last pass. With no node made, moved, destroyed, shown
        // or hidden since (`same_shape`), it's the same tree: only the nodes that
        // changed are styled again, in place. Otherwise it's built from the scene.
        let keep = self.keep_trees && area.is_none();
        let mut kept = if keep { self.kept.remove(&root) } else { None };
        let patched = match (marks, kept.as_mut()) {
            (Some(m), Some(k)) => (!m.shape || patch(scene, k, root, m)) && restyle(scene, k, changed),
            _ => false,
        };
        // A tree half changed is no tree to compare with.
        if !patched && marks.is_some_and(|m| m.shape) {
            kept = None;
        }
        let (mut tree, top, ids) = match kept.take_if(|_| patched) {
            Some(k) => {
                self.paths.in_place += 1;
                (k.tree, k.top, k.ids)
            }
            None => {
                let mut tree: TaffyTree<Leaf> = TaffyTree::new();
                let mut ids: Vec<(taffy::NodeId, NodeId)> = Vec::new();
                let Some(top) = build(scene, &mut tree, root, &mut ids, true) else { return Vec::new() };
                (tree, top, ids)
            }
        };
        // A root fills its parent (a window's content area) unless it has a size; a
        // dialog keeps its own size, since it floats over its parent.
        let floats = scene.node(root).is_some_and(|n| n.kind == NodeKind::Dialog);
        // An app's widget in a page's host element fills the host's box. One
        // whose host has no box (the page hides it, as a narrow page hides
        // its search field, or isn't laid out yet) takes no room at all: it
        // mustn't fall back to filling the page.
        let host = match host_box(scene, out, root) {
            Hosted::No => None,
            Hosted::At(rect) => Some(rect),
            Hosted::Nowhere => {
                let nowhere = Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
                out.rects.extend(ids.iter().map(|&(_, id)| (id, nowhere)));
                return ids.into_iter().map(|(_, id)| id).collect();
            }
        };
        let parent = if let Some(host) = host {
            Some(host)
        } else if in_vlist(scene, root) {
            // A row: as wide as its list (laid out just now), one row high.
            let list = scene.parent(root).expect("in a list");
            let lp = &scene.node(list).expect("exists").props;
            let row = num(lp, "row_height", 28.0).max(1.0);
            // A table's rows are as wide as its columns, which may be wider than it.
            out.rects.get(&list).or(scene.layout_rect(list).as_ref()).map(|r| Rect {
                h: row,
                w: crate::table::content_width(lp, r.w),
                ..*r
            })
        } else {
            // Its parent as laid out just now if it was (a node in another
            // root's tree), else as it is.
            area.or_else(|| {
                scene.parent(root).and_then(|p| out.rects.get(&p).copied().or_else(|| scene.local_rect(p)))
            })
        }
        .filter(|r| r.w > 0.0 && r.h > 0.0 && !floats);
        fit_top(scene, &mut tree, top, &ids, root, parent);
        let (mut tree, top, ids) = if patched {
            #[cfg(any(test, feature = "checks"))]
            {
                let mut fresh: TaffyTree<Leaf> = TaffyTree::new();
                let mut fresh_ids = Vec::new();
                let fresh_top = build(scene, &mut fresh, root, &mut fresh_ids, true).expect("kept, so built");
                fit_top(scene, &mut fresh, fresh_top, &fresh_ids, root, parent);
                assert_eq!(ids.len(), fresh_ids.len(), "the kept tree under {root} has other nodes");
                for (&(k, id), &(f, fid)) in ids.iter().zip(&fresh_ids) {
                    assert_eq!(id, fid, "the kept tree under {root} is in another order");
                    assert_eq!(
                        tree.style(k).ok(),
                        fresh.style(f).ok(),
                        "node {id}'s kept style is out of date"
                    );
                    assert_eq!(tree.get_node_context(k).is_some(), fresh.get_node_context(f).is_some());
                }
                self.same_as_fresh(scene, (&tree, top, &ids), (fresh, fresh_top), &fresh_ids);
            }
            (tree, top, ids)
        } else {
            // Built from the scene: made the kept tree, if it's the same shape
            // after all, so taffy lays out again only what changed.
            match kept.take_if(|k| reuse(k, &tree, &ids, changed)) {
                Some(k) => {
                    #[cfg(any(test, feature = "checks"))]
                    self.same_as_fresh(scene, (&k.tree, k.top, &k.ids), (tree, top), &ids);
                    self.paths.compared += 1;
                    (k.tree, k.top, k.ids)
                }
                None => {
                    self.paths.built += u32::from(area.is_none());
                    (tree, top, ids)
                }
            }
        };
        if !self.lay_out_tree(scene, &mut tree, top) {
            return Vec::new();
        }
        for &(tid, id) in &ids {
            let l = tree.layout(tid).expect("computed");
            let rect = if id == root {
                // The root keeps its own position (a host widget, its host's).
                let own = host.or_else(|| scene.local_rect(root)).unwrap_or(Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                });
                Rect { x: own.x, y: own.y, w: l.size.width, h: l.size.height }
            } else {
                Rect { x: l.location.x, y: l.location.y, w: l.size.width, h: l.size.height }
            };
            out.rects.insert(id, rect);
            if scene.node(id).is_some_and(|n| n.kind == NodeKind::Html) {
                let started = std::time::Instant::now();
                let laid = html_laid(
                    &mut self.fonts,
                    &mut self.html_cache,
                    self.measure_ahead.then_some(&mut self.word_pool),
                    &mut self.html,
                    scene,
                    id,
                    Some(rect.w),
                    self.live_resize,
                );
                self.html_time += started.elapsed();
                if let Some(laid) = laid {
                    out.html.insert(id, laid);
                }
            }
        }
        // A scroll view's content extends to its lowest child, plus its padding.
        for (_, id) in
            ids.iter().copied().filter(|(_, id)| scene.node(*id).is_some_and(|n| n.kind == NodeKind::Scroll))
        {
            let node = scene.node(id).expect("listed");
            let pad = padding(node.props.get("padding")).map_or(0.0, |p| p.0[2]);
            let (mut w, mut h) = (0.0_f32, 0.0_f32);
            for c in &node.children {
                if let Some(r) = out.rects.get(c) {
                    w = w.max(r.x + r.w);
                    h = h.max(r.y + r.h);
                }
            }
            out.content.insert(id, (w, h + pad));
        }
        let placed = ids.iter().map(|&(_, id)| id).collect();
        if keep {
            let index = ids.iter().map(|&(tid, id)| (id, tid)).collect();
            self.kept.insert(root, Kept { tree, top, ids, index });
        }
        placed
    }

    /// Have taffy lay out `tree` from `top`, measuring its leaves. False if it
    /// couldn't.
    fn lay_out_tree(&mut self, scene: &Scene, tree: &mut TaffyTree<Leaf>, top: taffy::NodeId) -> bool {
        let available = Size { width: AvailableSpace::MaxContent, height: AvailableSpace::MaxContent };
        let fonts = &mut self.fonts;
        let measured = &mut self.measured;
        let shaped = &mut self.shaped;
        let html = &mut self.html;
        let html_cache = &mut self.html_cache;
        let mut word_pool = self.measure_ahead.then_some(&mut self.word_pool);
        let live = self.live_resize;
        let html_time = &mut self.html_time;
        let leaf_sizes = &mut self.leaf_sizes;
        let styles = scene.styles();
        let mut sizes: HashMap<(NodeId, u32), (f32, f32)> = HashMap::default();
        let result = tree.compute_layout_with_measure(top, available, |inputs, _, leaf, style| {
            let leaf = leaf.copied();
            taffy::compute_leaf_layout(
                inputs,
                style,
                |_, _| 0.0,
                |known, available| {
                    let Some(Leaf(id)) = leaf else { return Size::ZERO };
                    let width = known.width.or(match available.width {
                        AvailableSpace::Definite(w) => Some(w),
                        AvailableSpace::MinContent => Some(1.0),
                        AvailableSpace::MaxContent => None,
                    });
                    // Taffy asks for a leaf's size at the same width several times a
                    // pass (sizing its line, then placing it): answered once.
                    let (w, h) = *sizes.entry((id, width_key(width))).or_insert_with(|| {
                        *leaf_sizes += 1;
                        if scene.node(id).is_some_and(|n| n.kind == NodeKind::Html) {
                            // As wide as it's let be, and as tall as its tree is then.
                            let started = std::time::Instant::now();
                            let laid = html_laid(
                                fonts,
                                html_cache,
                                word_pool.as_deref_mut(),
                                html,
                                scene,
                                id,
                                width,
                                live,
                            );
                            *html_time += started.elapsed();
                            (crate::html::layout_width(width), laid.map_or(0.0, |l| l.height.ceil()))
                        } else {
                            measure(fonts, measured, shaped, scene, &styles, id, width)
                        }
                    });
                    Size { width: known.width.unwrap_or(w), height: known.height.unwrap_or(h) }
                },
            )
        });
        if let Err(e) = &result {
            log::warn!("layout: {e}");
        }
        result.is_ok()
    }

    /// In tests, every pass that reuses a kept tree is checked against the tree
    /// built from nothing: they must place every node alike.
    #[cfg(any(test, feature = "checks"))]
    fn same_as_fresh(
        &mut self,
        scene: &Scene,
        kept: Built<'_>,
        fresh: (TaffyTree<Leaf>, taffy::NodeId),
        ids: Ids<'_>,
    ) {
        let (kept, kept_top, kept_ids) = kept;
        let (mut fresh, top) = fresh;
        let (leaf_sizes, html_time) = (self.leaf_sizes, self.html_time);
        let mut again = kept.clone();
        assert!(self.lay_out_tree(scene, &mut again, kept_top) && self.lay_out_tree(scene, &mut fresh, top));
        (self.leaf_sizes, self.html_time) = (leaf_sizes, html_time);
        for (&(k, id), &(f, _)) in kept_ids.iter().zip(ids) {
            let (k, f) = (again.layout(k).expect("laid out"), fresh.layout(f).expect("laid out"));
            assert_eq!(
                (k.location, k.size),
                (f.location, f.size),
                "node {id} ({:?}): the kept tree places it differently than a fresh one",
                scene.node(id).map(|n| n.kind)
            );
        }
    }
}

/// Give the top of `root`'s tree its size, `parent`'s where it fills it, and a
/// table row's cells their columns. Styles are set only where they differ, so a
/// kept tree keeps what taffy worked out.
fn fit_top(
    scene: &Scene,
    tree: &mut TaffyTree<Leaf>,
    top: taffy::NodeId,
    ids: &[(taffy::NodeId, NodeId)],
    root: NodeId,
    parent: Option<Rect>,
) {
    let props = &scene.node(root).expect("root exists").props;
    let Some((mut style, _)) = node_style(scene, root, true) else { return };
    // A table's row: its children go into the columns, edge to edge.
    if let Some(p) = parent
        && in_vlist(scene, root)
        && is_container(scene, root)
    {
        let list = scene.parent(root).expect("in a list");
        let columns = crate::table::columns(&scene.node(list).expect("exists").props);
        if !columns.is_empty() {
            style.padding = Rect4::uniform(0.0).into();
            style.gap = Size { width: length(0.0), height: length(0.0) };
            fit_cells(scene, tree, root, ids, &crate::table::spans(&columns, p.w));
        }
    }
    // A root with no size, or `"fill"`, takes its parent's: there's no
    // stack around it to fill.
    let fills = |key: &str| matches!(dim(props.get(key)), None | Some(Dim::Fill));
    if fills("w")
        && let Some(p) = parent
    {
        style.size.width = Dimension::length(p.w);
    }
    if fills("h")
        && let Some(p) = parent
    {
        style.size.height = Dimension::length(p.h);
    }
    set_style(tree, top, style);
}

/// Set a node's style if it isn't that already: setting it has taffy lay the
/// node out again.
fn set_style(tree: &mut TaffyTree<Leaf>, node: taffy::NodeId, style: Style) {
    if tree.style(node).ok() != Some(&style) {
        tree.set_style(node, style).expect("in the tree");
    }
}

/// Style again, in kept tree `kept`, the nodes in `changed`, and have those of
/// them that are measured measured again. For a tree the same shape as the
/// scene's; false if it turns out not to be (a leaf that was measured has a
/// size now, or the other way round).
fn restyle(scene: &Scene, kept: &mut Kept, changed: &HashSet<NodeId>) -> bool {
    for &id in changed {
        let Some(&node) = kept.index.get(&id) else { continue };
        let Some((style, measured)) = node_style(scene, id, node == kept.top) else { return false };
        if measured != kept.tree.get_node_context(node).is_some() {
            return false;
        }
        if node == kept.top {
            // Its size comes from around it: see `fit_top`.
        } else if kept.tree.style(node).ok() != Some(&style) {
            kept.tree.set_style(node, style).expect("kept");
        } else if measured {
            kept.tree.mark_dirty(node).expect("kept");
        }
    }
    true
}

/// Make kept tree `kept` the same as `fresh` (just built from the scene, `ids` its
/// nodes in the order built), keeping what taffy worked out in it wherever
/// nothing changed. False, and nothing kept, if they aren't the same shape.
fn reuse(
    kept: &mut Kept,
    fresh: &TaffyTree<Leaf>,
    ids: &[(taffy::NodeId, NodeId)],
    changed: &HashSet<NodeId>,
) -> bool {
    // Built in the same order, children before their parent: the same nodes
    // with as many children each are the same tree.
    let alike = |&(k, kid): &(taffy::NodeId, NodeId), &(f, fid): &(taffy::NodeId, NodeId)| {
        kid == fid
            && kept.tree.child_count(k) == fresh.child_count(f)
            && kept.tree.get_node_context(k).is_some() == fresh.get_node_context(f).is_some()
    };
    if kept.ids.len() != ids.len() || !kept.ids.iter().zip(ids).all(|(k, f)| alike(k, f)) {
        return false;
    }
    for (&(k, id), &(f, _)) in kept.ids.iter().zip(ids) {
        let style = fresh.style(f).expect("built");
        if kept.tree.style(k).expect("kept") != style {
            kept.tree.set_style(k, style.clone()).expect("kept");
        } else if changed.contains(&id) && fresh.get_node_context(f).is_some() {
            kept.tree.mark_dirty(k).expect("kept");
        }
    }
    true
}

/// Whether `build` puts node `id` in its parent's tree: not if it's hidden, or
/// a dialog (a root of its own).
fn in_flow(scene: &Scene, id: NodeId) -> bool {
    !hidden(scene, id) && scene.node(id).is_some_and(|n| n.kind != NodeKind::Dialog)
}

/// Make kept tree `kept`, under `root`, the shape the scene is now, after nodes
/// were made, moved, destroyed, shown or hidden: the parents `marks` name get
/// their children again, those already in the tree as they are and new ones
/// built, and what's no longer in the tree is taken out of it. Styles are
/// [`restyle`]'s to bring up to date. False if it can't be done (the tree is
/// then no use).
fn patch(scene: &Scene, kept: &mut Kept, root: NodeId, marks: &crate::scene::LayoutMarks) -> bool {
    // A node made again is another node: out with the old one.
    for id in &marks.made {
        if let Some(old) = kept.index.remove(id) {
            let _ = kept.tree.remove(old);
        }
    }
    if !kept.index.contains_key(&root) {
        return false;
    }
    // A node's children may be others if it gained or lost one, or one of them
    // changed (it may be shown or hidden now).
    let parents: HashSet<NodeId> =
        marks.shallow.iter().copied().chain(marks.deep.iter().filter_map(|&id| scene.parent(id))).collect();
    for parent in parents {
        let (Some(&at), Some(node)) = (kept.index.get(&parent), scene.node(parent)) else { continue };
        if !container_kind(node.kind) {
            continue;
        }
        let mut children = Vec::with_capacity(node.children.len());
        for &child in node.children.iter().filter(|&&c| in_flow(scene, c)) {
            if let Some(&there) = kept.index.get(&child) {
                children.push(there);
                continue;
            }
            let mut built = Vec::new();
            let Some(new) = build(scene, &mut kept.tree, child, &mut built, false) else { return false };
            for (node, id) in built {
                // One that was in the tree elsewhere, and is under a new node now.
                if let Some(old) = kept.index.insert(id, node) {
                    let _ = kept.tree.remove(old);
                }
            }
            children.push(new);
        }
        if kept.tree.children(at).ok().as_ref() != Some(&children)
            && kept.tree.set_children(at, &children).is_err()
        {
            return false;
        }
        // Where a child is among the others is part of its style (a split's panes).
        for &child in &node.children {
            let Some(&there) = kept.index.get(&child) else { continue };
            let Some((style, _)) = node_style(scene, child, false) else { return false };
            set_style(&mut kept.tree, there, style);
        }
    }
    // The tree's nodes again, in the order `build` makes them. What's left over
    // is gone from the scene, hidden, or in another tree now.
    let mut ids = Vec::with_capacity(kept.ids.len());
    if !listed(scene, &kept.index, root, true, &mut ids) {
        return false;
    }
    if ids.len() != kept.index.len() {
        let live: HashSet<NodeId> = ids.iter().map(|&(_, id)| id).collect();
        let Kept { tree, index, .. } = kept;
        index.retain(|id, node| {
            live.contains(id) || {
                let _ = tree.remove(*node);
                false
            }
        });
    }
    kept.ids = ids;
    true
}

/// The nodes of the tree under `id` in the order [`build`] makes them, each
/// with its node in a kept tree, from `index`. False if one isn't in it.
fn listed(
    scene: &Scene,
    index: &HashMap<NodeId, taffy::NodeId>,
    id: NodeId,
    root: bool,
    out: &mut Vec<(taffy::NodeId, NodeId)>,
) -> bool {
    let Some(node) = scene.node(id) else { return true };
    if hidden(scene, id) || (node.kind == NodeKind::Dialog && !root) {
        return true;
    }
    if container_kind(node.kind) && !node.children.iter().all(|&c| listed(scene, index, c, false, out)) {
        return false;
    }
    let Some(&at) = index.get(&id) else { return false };
    out.push((at, id));
    true
}

/// The nodes that may measure differently since the last pass: those `marks`
/// says changed or were made, and everything under them (a font is inherited).
fn changed_under(scene: &Scene, marks: &crate::scene::LayoutMarks) -> HashSet<NodeId> {
    let mut out = HashSet::default();
    let mut stack: Vec<NodeId> = marks.deep.iter().chain(&marks.made).copied().collect();
    while let Some(id) = stack.pop() {
        if out.insert(id)
            && let Some(node) = scene.node(id)
        {
            stack.extend(&node.children);
        }
    }
    out
}

/// The layout roots in `roots` whose trees `marks` touch: the tree each marked node
/// is in, and for a deep mark every tree under the node as well.
fn touched(scene: &Scene, roots: &HashSet<NodeId>, marks: &crate::scene::LayoutMarks) -> HashSet<NodeId> {
    let mut out = HashSet::default();
    for &id in marks.deep.iter().chain(&marks.shallow) {
        out.extend(root_of(scene, roots, id));
    }
    // Each node under a deep mark is visited once, from the nearest mark above it.
    for &id in &marks.deep {
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(node) = scene.node(n) else { continue };
            if roots.contains(&n) {
                out.insert(n);
            }
            stack.extend(node.children.iter().filter(|c| !marks.deep.contains(c)));
        }
    }
    out
}

/// The layout root of the tree `id` is in: `id` itself or its nearest ancestor in
/// `roots`. None for a node in no tree.
fn root_of(scene: &Scene, roots: &HashSet<NodeId>, mut id: NodeId) -> Option<NodeId> {
    loop {
        if roots.contains(&id) {
            return Some(id);
        }
        id = scene.parent(id)?;
    }
}

/// How many ancestors `id` has.
fn depth(scene: &Scene, mut id: NodeId) -> usize {
    let mut n = 0;
    while let Some(p) = scene.parent(id) {
        n += 1;
        id = p;
    }
    n
}

/// Size table row `row`'s children to the column `spans` (left edges and
/// widths), in order, each inset by the table's cell padding either side (see
/// [`crate::table::Metrics`]). Children past the last column keep their own size.
fn fit_cells(
    scene: &Scene,
    tree: &mut TaffyTree<Leaf>,
    row: NodeId,
    ids: &[(taffy::NodeId, NodeId)],
    spans: &[(f32, f32)],
) {
    let pad = scene.parent(row).map_or(crate::table::CELL_PAD, |table| scene.table_metrics(table).pad);
    let children = &scene.node(row).expect("exists").children;
    for (&child, &(_, w)) in children.iter().zip(spans) {
        let Some(&(tid, _)) = ids.iter().find(|(_, id)| *id == child) else { continue };
        let mut cs = tree.style(tid).expect("built").clone();
        let inner = (w - 2.0 * pad).max(0.0);
        cs.size.width = Dimension::length(inner);
        cs.min_size.width = length(inner);
        cs.max_size.width = length(inner);
        cs.margin = taffy::Rect { left: length(pad), right: length(pad), top: zero(), bottom: zero() };
        cs.flex_grow = 0.0;
        cs.flex_shrink = 0.0;
        cs.flex_basis = Dimension::auto();
        set_style(tree, tid, cs);
    }
}

/// Whether `id` lays out its children.
pub fn is_container(scene: &Scene, id: NodeId) -> bool {
    scene.node(id).is_some_and(|n| container_kind(n.kind))
}

pub fn container_kind(kind: NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Vstack
            | NodeKind::Hstack
            | NodeKind::Toolbar
            | NodeKind::Grid
            | NodeKind::Split
            | NodeKind::Scroll
            | NodeKind::Dialog
    )
}

/// Whether `id` is a row of a virtual list.
/// Whether root `id`'s parent is a node of another root's tree (not a
/// container itself, or `id` wouldn't be a root): a stack in a group in a stack.
fn in_tree(scene: &Scene, roots: &HashSet<NodeId>, id: NodeId) -> bool {
    scene.parent(id).and_then(|p| scene.parent(p)).is_some_and(|g| root_of(scene, roots, g).is_some())
        && scene.node(id).is_some_and(|n| n.kind != NodeKind::Dialog)
}

/// Where a node goes that may be an app's widget in a page's host element.
enum Hosted {
    /// It isn't one: laid out as any node is.
    No,
    /// In its host's box, in the html node's coordinates.
    At(Rect),
    /// It is one, but its host has no box: the page doesn't show that
    /// element (`display: none`), has no such host, or isn't laid out yet.
    Nowhere,
}

/// Where `id`, a child of an html node naming one of its page's hosts by its
/// `host` prop, goes. The nth child naming a host takes the nth host of that
/// name in the page, counting the ones the page doesn't show, so a hidden
/// one doesn't hand its widget's place to the next.
fn host_box(scene: &Scene, out: &Computed, id: NodeId) -> Hosted {
    let named = |id: NodeId| scene.node(id).and_then(|n| n.props.get("host")).and_then(Value::as_str);
    let (Some(name), Some(page)) = (named(id), scene.parent(id)) else { return Hosted::No };
    let Some(siblings) = scene.node(page).filter(|n| n.kind == NodeKind::Html).map(|n| &n.children) else {
        return Hosted::No;
    };
    let nth = siblings.iter().take_while(|&&c| c != id).filter(|&&c| named(c) == Some(name)).count();
    let Some(laid) = out.html.get(&page).or_else(|| scene.html_laid(page)) else { return Hosted::Nowhere };
    let host = laid.doc.hosts.iter().filter(|h| h.name == name).nth(nth);
    match host.and_then(|h| laid.hosts.iter().find(|b| b.node == h.node)) {
        Some(b) => Hosted::At(Rect { x: b.rect.x, y: b.rect.y, w: b.rect.w, h: b.rect.h }),
        None => Hosted::Nowhere,
    }
}

fn in_vlist(scene: &Scene, id: NodeId) -> bool {
    scene.parent(id).and_then(|p| scene.node(p)).is_some_and(|n| n.kind == NodeKind::Vlist)
}

fn hidden(scene: &Scene, id: NodeId) -> bool {
    scene.node(id).and_then(|n| n.props.get("hidden")).and_then(Value::as_bool) == Some(true)
}

/// Add `id` (and, for a container, its children) to `tree`.
fn build(
    scene: &Scene,
    tree: &mut TaffyTree<Leaf>,
    id: NodeId,
    ids: &mut Vec<(taffy::NodeId, NodeId)>,
    root: bool,
) -> Option<taffy::NodeId> {
    let node = scene.node(id)?;
    if hidden(scene, id) {
        return None;
    }
    // A dialog floats over its parent: a root of its own, not part of the flow.
    if node.kind == NodeKind::Dialog && !root {
        return None;
    }
    let (style, measured) = node_style(scene, id, root)?;
    let tid = if container_kind(node.kind) {
        let children: Vec<taffy::NodeId> =
            node.children.iter().filter_map(|&c| build(scene, tree, c, ids, false)).collect();
        tree.new_with_children(style, &children).ok()?
    } else if measured {
        tree.new_leaf_with_context(style, Leaf(id)).ok()?
    } else {
        // Fully sized: nothing to measure.
        tree.new_leaf(style).ok()?
    };
    ids.push((tid, id));
    Some(tid)
}

/// Node `id`'s style in its tree, and whether it's a leaf to be measured: from
/// its own kind and props, and (unless it's the tree's `root`) its parent's.
fn node_style(scene: &Scene, id: NodeId, root: bool) -> Option<(Style, bool)> {
    let node = scene.node(id)?;
    let mut style = style_for(node.kind, &node.props);
    let mut measured = false;
    if container_kind(node.kind) {
        if node.kind == NodeKind::Scroll {
            // Content may be taller than the view; that's what scrolling is for.
            style.overflow = taffy::Point { x: taffy::Overflow::Hidden, y: taffy::Overflow::Hidden };
        }
    } else if dim(node.props.get("w")).is_none() || dim(node.props.get("h")).is_none() {
        if node.kind == NodeKind::Vlist && dim(node.props.get("h")).is_none() {
            style.flex_grow = 1.0;
            style.min_size.height = length(80.0);
        }
        style.flex_shrink = if matches!(node.kind, NodeKind::Label | NodeKind::Text) { 1.0 } else { 0.0 };
        measured = true;
    }
    let parent = scene.parent(id).and_then(|p| scene.node(p)).filter(|p| !root && container_kind(p.kind));
    let Some(parent) = parent else { return Some((style, measured)) };
    if parent.kind == NodeKind::Split {
        // The first pane takes `ratio` of the space; the second the rest.
        let ratio = num(&parent.props, "ratio", 0.5).clamp(0.05, 0.95);
        if parent.children.first() == Some(&id) {
            style.flex_basis = Dimension::percent(ratio);
            style.flex_grow = 0.0;
        } else {
            style.flex_basis = Dimension::length(0.0);
            style.flex_grow = 1.0;
        }
        style.flex_shrink = 1.0;
        // A pane keeps to its share, and to the split's size the other
        // way, even when what's in it is bigger: a wide heading runs off
        // its edge, and a table or a long message in it scrolls, rather
        // than the pane pushing the split (and the window) out.
        style.min_size.height = length(0.0);
        style.min_size.width = length(0.0);
    } else if let Some(cross) = cross_axis(parent.kind) {
        let cp = &node.props;
        let main = if cross == "w" { "h" } else { "w" };
        // A child that grows along a stack takes the room it's given, not
        // its content's size: what it holds scrolls (a scroll view in it)
        // rather than pushing the stack, and everything beside it, out.
        // In a flexbox an item's least size is its content's, unless set;
        // a scroll view's content is the one place that size is wanted.
        if parent.kind != NodeKind::Scroll && num(cp, "grow", 0.0) > 0.0 && dim(cp.get(main)).is_none() {
            let least = if main == "h" { &mut style.min_size.height } else { &mut style.min_size.width };
            if *least == taffy::style_helpers::auto() {
                *least = length(0.0);
            }
        }
        // "fill" across a stack (a column's width, a row's height) stretches
        // the child across it, rather than growing it along the stack.
        if matches!(dim(cp.get(cross)), Some(Dim::Fill)) && !matches!(dim(cp.get(main)), Some(Dim::Fill)) {
            style.flex_grow = num(cp, "grow", 0.0);
            style.flex_basis = Dimension::auto();
            style.align_self = Some(AlignItems::STRETCH);
        }
    }
    Some((style, measured))
}

/// The size prop across a stack's direction (`w` in a column, `h` in a row).
fn cross_axis(kind: NodeKind) -> Option<&'static str> {
    match kind {
        NodeKind::Vstack | NodeKind::Scroll | NodeKind::Dialog => Some("w"),
        NodeKind::Hstack | NodeKind::Toolbar => Some("h"),
        _ => None,
    }
}

/// A number, a `"N%"` string, or `"fill"`.
enum Dim {
    Px(f32),
    Percent(f32),
    Fill,
}

fn dim(v: Option<&Value>) -> Option<Dim> {
    match v? {
        Value::Number(n) => n.as_f64().map(|n| Dim::Px(n as f32)),
        Value::String(s) if s == "fill" => Some(Dim::Fill),
        Value::String(s) => s.strip_suffix('%')?.trim().parse::<f32>().ok().map(|p| Dim::Percent(p / 100.0)),
        _ => None,
    }
}

fn style_for(kind: NodeKind, p: &Props) -> Style {
    let mut s = Style { display: Display::Flex, ..Style::default() };
    match kind {
        NodeKind::Vstack | NodeKind::Scroll | NodeKind::Dialog => s.flex_direction = FlexDirection::Column,
        NodeKind::Hstack | NodeKind::Toolbar => {
            s.flex_direction = FlexDirection::Row;
            s.align_items = AlignItems::CENTER;
        }
        NodeKind::Split => {
            let vertical = p.get("vertical").and_then(Value::as_bool) == Some(true);
            s.flex_direction = if vertical { FlexDirection::Column } else { FlexDirection::Row };
        }
        NodeKind::Grid => {
            s.display = Display::Grid;
            let columns = num(p, "columns", 2.0).clamp(1.0, 64.0) as u16;
            // Equal shares of the grid's width, whatever is in them: CSS's
            // `repeat(n, minmax(0, 1fr))`. A bare `1fr` has a floor of its
            // content's width, so one long title widened its column.
            s.grid_template_columns = vec![repeat(columns, vec![minmax(length(0.0), fr(1.0))])];
        }
        _ => {}
    }
    match kind {
        NodeKind::Toolbar => {
            s.padding = Rect4::uniform(8.0).into();
            s.gap = Size { width: length(8.0), height: length(8.0) };
        }
        NodeKind::Split => s.gap = Size { width: length(DIVIDER), height: length(DIVIDER) },
        NodeKind::Dialog => {
            s.padding = Rect4::uniform(20.0).into();
            s.gap = Size { width: length(12.0), height: length(12.0) };
            s.size.width = Dimension::length(340.0);
        }
        _ => {}
    }
    for (key, axis) in [("w", 0), ("h", 1)] {
        match dim(p.get(key)) {
            Some(Dim::Px(v)) => set_size(&mut s, axis, Dimension::length(v)),
            Some(Dim::Percent(v)) => set_size(&mut s, axis, Dimension::percent(v)),
            Some(Dim::Fill) => {
                s.flex_grow = 1.0;
                s.flex_basis = Dimension::length(0.0);
            }
            None => {}
        }
    }
    if let Some(g) = p.get("grow").and_then(Value::as_f64) {
        s.flex_grow = g as f32;
    }
    if let Some(v) = p.get("min_w").and_then(Value::as_f64) {
        s.min_size.width = length(v as f32);
    }
    if let Some(v) = p.get("min_h").and_then(Value::as_f64) {
        s.min_size.height = length(v as f32);
    }
    if let Some(v) = p.get("max_w").and_then(Value::as_f64) {
        s.max_size.width = length(v as f32);
    }
    if let Some(v) = p.get("max_h").and_then(Value::as_f64) {
        s.max_size.height = length(v as f32);
    }
    if let Some(pad) = padding(p.get("padding")) {
        s.padding = pad.into();
    }
    if let Some(g) = p.get("gap").and_then(px) {
        s.gap = Size { width: length(g), height: length(g) };
    }
    if let Some(a) = p.get("align").and_then(Value::as_str) {
        s.align_items = match a {
            "start" => AlignItems::FLEX_START,
            "center" => AlignItems::CENTER,
            "end" => AlignItems::FLEX_END,
            _ => AlignItems::STRETCH,
        };
    }
    if let Some(j) = p.get("justify").and_then(Value::as_str) {
        s.justify_content = match j {
            "center" => JustifyContent::CENTER,
            "end" => JustifyContent::FLEX_END,
            "between" => JustifyContent::SPACE_BETWEEN,
            "around" => JustifyContent::SPACE_AROUND,
            _ => JustifyContent::FLEX_START,
        };
    }
    if matches!(kind, NodeKind::Vstack | NodeKind::Hstack | NodeKind::Toolbar)
        && p.get("wrap").and_then(Value::as_bool) == Some(true)
    {
        s.flex_wrap = FlexWrap::Wrap;
        // The lines go where `align` puts each child within its line, the stack's
        // default included (a row centres, a column stretches), so a stack that
        // fits on one line looks the same wrapping or not.
        let a = s.align_items;
        s.align_content = if a == AlignItems::FLEX_START {
            AlignContent::FLEX_START
        } else if a == AlignItems::CENTER {
            AlignContent::CENTER
        } else if a == AlignItems::FLEX_END {
            AlignContent::FLEX_END
        } else {
            AlignContent::STRETCH
        };
    }
    s
}

fn set_size(s: &mut Style, axis: usize, d: Dimension) {
    if axis == 0 {
        s.size.width = d;
    } else {
        s.size.height = d;
    }
}

/// Padding as top, right, bottom, left.
struct Rect4([f32; 4]);

impl Rect4 {
    fn uniform(v: f32) -> Rect4 {
        Rect4([v; 4])
    }
}

impl From<Rect4> for taffy::Rect<LengthPercentage> {
    fn from(r: Rect4) -> Self {
        let [t, rt, b, l] = r.0;
        taffy::Rect { top: length(t), right: length(rt), bottom: length(b), left: length(l) }
    }
}

/// A `padding` prop as top, right, bottom, left, as layout reads it.
pub fn padding_sides(v: Option<&Value>) -> Option<[f32; 4]> {
    padding(v).map(|p| p.0)
}

/// A `gap`, or one length of a `padding`, in pixels: a number of them, `"8px"`
/// or `"0.5rem"`.
pub fn px(v: &Value) -> Option<f32> {
    match v {
        Value::Number(n) => n.as_f64().map(|n| n as f32),
        Value::String(s) => {
            let s = s.trim();
            let (n, unit) = match s.strip_suffix("rem") {
                Some(n) => (n, crate::style::REM),
                None => (s.strip_suffix("px")?, 1.0),
            };
            let n = n.parse::<f32>().ok()? * unit;
            (n.is_finite() && n >= 0.0).then_some(n)
        }
        _ => None,
    }
}

fn padding(v: Option<&Value>) -> Option<Rect4> {
    let n = px;
    Some(match v? {
        v @ (Value::Number(_) | Value::String(_)) => Rect4::uniform(n(v)?),
        Value::Array(a) => match a.len() {
            2 => {
                let (vert, horiz) = (n(&a[0])?, n(&a[1])?);
                Rect4([vert, horiz, vert, horiz])
            }
            4 => Rect4([n(&a[0])?, n(&a[1])?, n(&a[2])?, n(&a[3])?]),
            _ => return None,
        },
        _ => return None,
    })
}

/// The room above and below the text of a button, select, menu or text field
/// where no rule sets `padding`.
pub const CONTROL_PAD_Y: f32 = 7.5;
/// The room either side of a button's label where no rule sets `padding`.
pub const BUTTON_PAD: f32 = 14.0;
/// A progress bar's thickness where no rule sets `height`.
pub const PROGRESS_HEIGHT: f32 = 6.0;

/// A leaf's size: its `w` and `h` if it has them, else what its content needs,
/// `width` limiting text (None for no limit).
fn measure(
    fonts: &mut FontSystem,
    cache: &mut Measured,
    shaped: &mut ShapedTexts,
    scene: &Scene,
    styles: &StyleMap,
    id: NodeId,
    width: Option<f32>,
) -> (f32, f32) {
    let (w, h) = natural(fonts, cache, shaped, scene, styles, id, width);
    let explicit = |key: &str| scene.node(id)?.props.get(key).and_then(Value::as_f64).map(|v| v as f32);
    (explicit("w").unwrap_or(w), explicit("h").unwrap_or(h))
}

/// A slider's or toggle's thumb's size: its part's `height`, as drawn.
fn thumb_size(scene: &Scene, id: NodeId, part: &str) -> f32 {
    scene.part_style(id, part).height.unwrap_or(16.0).clamp(4.0, 64.0)
}

/// The size a leaf's content needs, whatever `w` and `h` it's given, `width`
/// limiting text (None for no limit).
fn natural(
    fonts: &mut FontSystem,
    cache: &mut Measured,
    shaped: &mut ShapedTexts,
    scene: &Scene,
    styles: &StyleMap,
    id: NodeId,
    width: Option<f32>,
) -> (f32, f32) {
    let Some(node) = scene.node(id) else { return (0.0, 0.0) };
    let p = &node.props;
    // As [`Scene::style`] gives it, without cloning it.
    let style = styles.get(&id).or_else(|| styles.get(&crate::scene::ROOT)).expect("the root has a style");
    let font = crate::draw::text_font(style, p);
    // A control is as tall as a line of its text and the padding above and
    // below it, unless the sheet gives it a `height`. Its border is drawn inside
    // the padding, so a focused field's thicker one doesn't make it taller.
    let tall = style.height.unwrap_or_else(|| {
        (font.size * 1.3).ceil() + style.pad(0, CONTROL_PAD_Y) + style.pad(2, CONTROL_PAD_Y)
    });
    let s = |key: &str| p.get(key).and_then(Value::as_str).unwrap_or_default().to_owned();
    let icon = crate::draw::icon_of(p, style);
    let mut text = |t: &str, width: Option<f32>| text_size(fonts, cache, t, &font, width);
    let explicit = |key: &str| p.get(key).and_then(Value::as_f64).map(|v| v as f32);
    let own = p.get("text").and_then(Value::as_str).unwrap_or_default();
    match node.kind {
        NodeKind::Text | NodeKind::Label if p.get("truncate").and_then(Value::as_bool) == Some(true) => {
            // One line, as wide as its text, but willing to shrink: the rest
            // becomes "…".
            let own = crate::draw::label_text(p);
            let (w, h) = node_text_size(fonts, shaped, id, &own, &font, None, None);
            (width.map_or(w, |limit| w.min(limit)), h)
        }
        NodeKind::Text | NodeKind::Label => match p.get("runs").and_then(|v| crate::rich::parse(v, |_| None))
        {
            // Rich text, measured as it's drawn, its colours aside.
            Some((text, runs)) => node_text_size(fonts, shaped, id, &text, &font, width, Some(runs)),
            None => node_text_size(fonts, shaped, id, own, &font, width, None),
        },
        NodeKind::Button => {
            let label = s("label");
            let (tw, _) = label_size(fonts, cache, icon, &label, &font);
            // The padding either side; an icon alone has half as much by
            // default, and is at least square.
            if icon.is_some() && label.is_empty() {
                ((tw + style.pad(3, BUTTON_PAD / 2.0) + style.pad(1, BUTTON_PAD / 2.0)).max(tall), tall)
            } else {
                (tw + style.pad(3, BUTTON_PAD) + style.pad(1, BUTTON_PAD), tall)
            }
        }
        NodeKind::Icon => {
            let name = p.get("name").and_then(Value::as_str).and_then(|n| crate::draw::icon_named(n, style));
            let font = crate::fonts::icon_font(font.size);
            let (w, h) = text_size(fonts, cache, &name.map(String::from).unwrap_or_default(), &font, None);
            (w.max(font.size), h)
        }
        NodeKind::Checkbox | NodeKind::Toggle => {
            // A toggle's track is as big as `.toggle-thumb` makes it (see
            // `crate::draw`): the thumb's height, 2px round it, and room to move.
            let (control, tall) = match node.kind {
                NodeKind::Toggle => {
                    let k = thumb_size(scene, id, "toggle-thumb");
                    (2.0 * k + 2.0, k + 4.0)
                }
                _ => (18.0, 18.0),
            };
            let (tw, th) = text(&s("label"), None);
            (control + if tw > 0.0 { 8.0 + tw } else { 0.0 }, th.max(22.0).max(tall))
        }
        // As tall as its thumb, at least.
        NodeKind::Slider => (160.0, thumb_size(scene, id, "slider-thumb").max(24.0)),
        NodeKind::TextField => (200.0, tall),
        NodeKind::TextArea => (280.0, 120.0),
        NodeKind::Select => {
            let longest = p
                .get("options")
                .and_then(Value::as_array)
                .map(|o| o.iter().filter_map(Value::as_str).map(|t| text(t, None).0).fold(0.0, f32::max))
                .unwrap_or(0.0);
            (longest.max(60.0) + style.pad(3, crate::draw::SELECT_PAD) + crate::draw::CARET_ROOM, tall)
        }
        NodeKind::Menu if icon.is_some() && s("label").is_empty() => {
            let w = label_size(fonts, cache, icon, "", &font).0;
            ((w + style.pad(3, BUTTON_PAD / 2.0) + style.pad(1, BUTTON_PAD / 2.0)).max(tall), tall)
        }
        NodeKind::Menu => (
            label_size(fonts, cache, icon, &s("label"), &font).0.max(40.0)
                + style.pad(3, crate::draw::SELECT_PAD)
                + crate::draw::CARET_ROOM,
            tall,
        ),
        // Its own size, shrunk to fit `max_w`, `max_h` and the width it has,
        // keeping its shape: a photo previews whole.
        NodeKind::Image => {
            // Turned a quarter, it's as wide as it was tall.
            let (iw, ih) = crate::draw::turned_size(p, 64.0);
            fit_within((iw, ih), [explicit("max_w"), explicit("max_h").map(|h| h * iw / ih.max(1.0)), width])
        }
        // Its view box's size, or the path's, from path (0, 0).
        NodeKind::Path => match crate::draw::view_box(p) {
            Some([_, _, w, h]) => (w, h),
            None => crate::draw::path_geometry(p).map_or((0.0, 0.0), |g| {
                ((g.bounds.x + g.bounds.w).max(0.0), (g.bounds.y + g.bounds.h).max(0.0))
            }),
        },
        NodeKind::Vlist => (200.0, 160.0),
        NodeKind::Graph => (120.0, 40.0),
        // As wide as a slider; as thick as the sheet says.
        NodeKind::Progress => (160.0, style.height.unwrap_or(PROGRESS_HEIGHT)),
        NodeKind::Shader | NodeKind::Magnifier => (320.0, 200.0),
        NodeKind::Terminal | NodeKind::Surface => (480.0, 300.0),
        _ => (0.0, 0.0),
    }
}

/// `natural` scaled down, keeping its shape, to be no wider than any of
/// `widths`; never scaled up.
fn fit_within(natural: (f32, f32), widths: [Option<f32>; 3]) -> (f32, f32) {
    let (w, h) = natural;
    let limit = widths.into_iter().flatten().fold(w, f32::min).max(1.0);
    if w <= limit {
        return natural;
    }
    (limit, h * limit / w)
}

/// The size an icon and a label take on one line, as buttons draw them (see
/// [`crate::fonts::set_label`]).
fn label_size(
    fonts: &mut FontSystem,
    cache: &mut Measured,
    icon: Option<char>,
    text: &str,
    font: &Font,
) -> (f32, f32) {
    let Some(icon) = icon else { return text_size(fonts, cache, text, font, None) };
    // Cached apart from plain text by the icon and a separator no text has.
    let key = (format!("{icon}\u{0}{text}"), font_key(font), (-1.0_f32).to_bits());
    if let Some(&found) = cache.get(&key) {
        return found;
    }
    let line = font.size * 1.3;
    let mut buffer = Buffer::new(fonts, Metrics::new(font.size, line));
    buffer.set_size(None, None);
    crate::fonts::set_label(&mut buffer, fonts.db(), Some(icon), text, font, None, false);
    buffer.shape_until_scroll(fonts, false);
    let w = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max);
    let found = (w.ceil(), line.ceil());
    cache.insert(key, found);
    found
}

/// The size `text` takes in `font`, wrapped at `width` if given, with the
/// renderer's metrics (line height 1.3 × size).
pub fn text_size(
    fonts: &mut FontSystem,
    cache: &mut Measured,
    text: &str,
    font: &Font,
    width: Option<f32>,
) -> (f32, f32) {
    let key = (text.to_owned(), font_key(font), width_key(width));
    if let Some(&found) = cache.get(&key) {
        return found;
    }
    let mut buffer = shaped_buffer(fonts, text, font);
    let found = wrapped_size(fonts, &mut buffer, font, width);
    cache.insert(key, found);
    found
}

/// `text` in `font` in a buffer, with the renderer's metrics (line height 1.3 ×
/// size), to be shaped when it's first laid out.
fn shaped_buffer(fonts: &mut FontSystem, text: &str, font: &Font) -> Buffer {
    let mut buffer = Buffer::new(fonts, Metrics::new(font.size, font.size * 1.3));
    let attrs = crate::fonts::attrs(fonts.db(), font);
    crate::fonts::set_text(&mut buffer, text, &attrs, None);
    buffer
}

/// The size `buffer`'s text, in `font`, takes wrapped at `width` (None for no
/// limit): shaped if it isn't yet, and laid out again if the width changed.
fn wrapped_size(fonts: &mut FontSystem, buffer: &mut Buffer, font: &Font, width: Option<f32>) -> (f32, f32) {
    buffer.set_size(width, None);
    buffer.shape_until_scroll(fonts, false);
    let (mut w, mut lines) = (0.0_f32, 0);
    for run in buffer.layout_runs() {
        w = w.max(run.line_w);
        lines += 1;
    }
    (w.ceil(), (font.size * 1.3).ceil() * lines.max(1) as f32)
}

/// [`text_size`] for text node `id`, whose text is `text`: its shaping kept
/// between calls and passes while its text and font stay the same, so only
/// the first width shapes it and later ones just wrap it.
fn node_text_size(
    fonts: &mut FontSystem,
    shaped: &mut ShapedTexts,
    id: NodeId,
    text: &str,
    font: &Font,
    width: Option<f32>,
    runs: Option<crate::rich::Runs>,
) -> (f32, f32) {
    let key = font_key(font);
    let fresh = |fonts: &mut FontSystem| {
        let mut buffer = shaped_buffer(fonts, text, font);
        if let Some(r) = &runs {
            crate::rich::apply(&mut buffer, fonts.db(), font, r);
        }
        Shaped { text: text.to_owned(), font: key.clone(), runs: runs.clone(), buffer, sizes: Vec::new() }
    };
    let entry = match shaped.entry(id) {
        Entry::Occupied(e) if e.get().text == text && e.get().font == key && e.get().runs == runs => {
            e.into_mut()
        }
        Entry::Occupied(mut e) => {
            e.insert(fresh(fonts));
            e.into_mut()
        }
        Entry::Vacant(e) => e.insert(fresh(fonts)),
    };
    let limit = width_key(width);
    if let Some(&(_, found)) = entry.sizes.iter().find(|(w, _)| *w == limit) {
        return found;
    }
    let mut found = wrapped_size(fonts, &mut entry.buffer, font, width);
    if entry.runs.is_some() {
        // Rows as tall as their largest runs.
        found.1 = crate::rich::height(&entry.buffer).ceil();
    }
    if entry.sizes.len() >= SIZES_MAX {
        entry.sizes.remove(0);
    }
    entry.sizes.push((limit, found));
    found
}

/// Where text sits, for carets, selections and clicks: shaped with the layout
/// fonts and the renderer's metrics, so it lines up with what's drawn.
impl Layout {
    /// The font families installed, by name.
    pub fn font_families(&self) -> Vec<String> {
        crate::fonts::installed(self.fonts.db())
    }

    /// How wide `text` is on one line in `font`.
    pub fn text_width(&mut self, text: &str, font: &Font) -> f32 {
        text_size(&mut self.fonts, &mut self.measured, text, font, None).0
    }

    /// The size node `id`'s text needs, laid out `width` wide: a label's text
    /// wrapped at that width (on one line, if it truncates), or a button's or
    /// control's size with nothing limiting it, label and padding included. None
    /// for a node without text. Set against where the node was drawn, it says
    /// whether the text fits.
    pub fn content_size(&mut self, scene: &Scene, id: NodeId, width: f32) -> Option<(f32, f32)> {
        let node = scene.node(id)?;
        match node.kind {
            NodeKind::Text | NodeKind::Label => {
                let truncates = node.props.get("truncate").and_then(Value::as_bool) == Some(true);
                let font = crate::draw::text_font(&scene.style(id), &node.props);
                // A hair over its width, so rounding doesn't wrap text that fitted.
                let limit = (!truncates).then_some(width + 0.5);
                let rich = node.props.get("runs").filter(|_| !truncates);
                let (text, runs) = match rich.and_then(|v| crate::rich::parse(v, |_| None)) {
                    Some((text, runs)) => (text, Some(runs)),
                    None => (crate::draw::label_text(&node.props), None),
                };
                Some(node_text_size(&mut self.fonts, &mut self.shaped, id, &text, &font, limit, runs))
            }
            NodeKind::Button | NodeKind::Checkbox | NodeKind::Toggle | NodeKind::Select | NodeKind::Menu => {
                Some(natural(
                    &mut self.fonts,
                    &mut self.measured,
                    &mut self.shaped,
                    scene,
                    &scene.styles(),
                    id,
                    None,
                ))
            }
            _ => None,
        }
    }

    /// A terminal cell's width and height in `font` (a monospace one): its
    /// advance, and the renderer's line height.
    pub fn cell(&mut self, font: &Font) -> (f32, f32) {
        let size = font.size;
        let mut buffer = Buffer::new(&mut self.fonts, Metrics::new(size, size * 1.3));
        buffer.set_size(None, None);
        let attrs = crate::fonts::attrs(self.fonts.db(), font);
        buffer.set_text(&"M".repeat(20), &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        let w = buffer.layout_runs().map(|r| r.line_w).fold(0.0, f32::max) / 20.0;
        (if w > 0.0 { w } else { size * 0.6 }, (size * 1.3).ceil())
    }

    /// Text widget `node`'s paragraphs, holding `text` in `font` wrapped at
    /// `width`: kept from the last call when they can be, so only what changed
    /// is shaped again.
    fn paragraphs(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
    ) -> (&mut FontSystem, &mut Paragraphs) {
        let fonts = &mut self.fonts;
        // Only the layout matters here, so the colours are any.
        let highlight = self
            .syntaxes
            .get(&node)
            .map(|&syntax| crate::syntax::Highlight { syntax, palette: Default::default() });
        let p = match self.paragraphs.entry(node) {
            Entry::Occupied(e) if e.get().fits(font, None, highlight.as_ref(), None) => {
                let p = e.into_mut();
                p.set_width(width);
                p.set_text(fonts, text);
                p
            }
            Entry::Occupied(mut e) => {
                e.insert(Paragraphs::styled(fonts, text, font, width, None, highlight));
                e.into_mut()
            }
            Entry::Vacant(e) => e.insert(Paragraphs::styled(fonts, text, font, width, None, highlight)),
        };
        (fonts, p)
    }

    /// Forget the paragraphs of text widgets, and the shaped text of text nodes,
    /// that `gone` says no longer exist.
    pub fn forget(&mut self, gone: impl Fn(NodeId) -> bool) {
        self.paragraphs.retain(|n, _| !gone(*n));
        self.flows.retain(|n, _| !gone(*n));
        self.shaped.retain(|n, _| !gone(*n));
        self.html.retain(|n, _| !gone(*n));
        self.kept.retain(|n, _| !gone(*n));
    }

    /// Text area `node`'s document, if it has one.
    pub fn flow(&self, node: NodeId) -> Option<&crate::flow::Flow> {
        self.flows.get(&node)
    }

    pub fn flow_mut(&mut self, node: NodeId) -> Option<&mut crate::flow::Flow> {
        self.flows.get_mut(&node)
    }

    /// The same, a new one if it had none.
    pub fn flow_or_new(&mut self, node: NodeId) -> &mut crate::flow::Flow {
        self.flows.entry(node).or_default()
    }

    /// The same, as it was last laid out, and the fonts to ask it with.
    pub fn flow_and_fonts(&mut self, node: NodeId) -> Option<(&mut FontSystem, &mut crate::flow::Flow)> {
        Some((&mut self.fonts, self.flows.get_mut(&node)?))
    }

    /// `node`'s document, laid out in `font` at `width`, and the fonts to ask it with.
    pub fn laid_flow(
        &mut self,
        node: NodeId,
        font: &Font,
        width: Option<f32>,
    ) -> Option<(&mut FontSystem, &mut crate::flow::Flow)> {
        let flow = self.flows.get_mut(&node)?;
        flow.lay_out(&mut self.fonts, font, width.unwrap_or(600.0));
        Some((&mut self.fonts, flow))
    }

    /// The caret for character `index` of `text` in text widget `node`: (x, y,
    /// height), from the text's top left. `width` wraps (a text area); `None`
    /// is one long line.
    pub fn caret_at(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
        index: usize,
    ) -> (f32, f32, f32) {
        if let Some((fonts, flow)) = self.laid_flow(node, font, width) {
            return flow.caret(fonts, index);
        }
        let (line, offset) = line_and_byte(text, index);
        let (fonts, p) = self.paragraphs(node, text, font, width);
        let (top, rows) = p.rows(fonts, line, line);
        let mut last = (0.0, top, (font.size * 1.3).ceil());
        for run in rows {
            let end = run.glyphs.last().map_or(0, |g| g.end);
            for g in run.glyphs {
                if offset <= g.start {
                    return (g.x, top + run.line_top, run.line_height);
                }
                if offset < g.end {
                    // Inside a glyph cluster: its trailing edge.
                    return (g.x + g.w, top + run.line_top, run.line_height);
                }
            }
            last = (run.glyphs.last().map_or(0.0, |g| g.x + g.w), top + run.line_top, run.line_height);
            if offset < end {
                return last;
            }
        }
        last
    }

    /// The character index nearest (`x`, `y`) in text widget `node`, measured
    /// from the text's top left.
    pub fn index_at(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
        x: f32,
        y: f32,
    ) -> usize {
        if let Some((fonts, flow)) = self.laid_flow(node, font, width) {
            return flow.index_at(fonts, x, y);
        }
        let (fonts, p) = self.paragraphs(node, text, font, width);
        hit_index(fonts, p, text, x, y)
    }

    /// The highlight rectangles for characters `a..b` of `text` in text widget
    /// `node`, one per row.
    #[allow(clippy::too_many_arguments)]
    pub fn selection_rects(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
        a: usize,
        b: usize,
    ) -> Vec<Rect> {
        if a >= b {
            return Vec::new();
        }
        if let Some((fonts, flow)) = self.laid_flow(node, font, width) {
            return flow.selection(fonts, a, b);
        }
        let (fonts, p) = self.paragraphs(node, text, font, width);
        rects_between(fonts, p, text, a, b)
    }

    /// The character nearest (`x`, `y`) in read-only text `drawn`, measured
    /// from where it's drawn.
    pub fn drawn_index_at(&mut self, drawn: &Drawn, x: f32, y: f32) -> usize {
        let mut p = drawn.paragraphs(&mut self.fonts);
        hit_index(&mut self.fonts, &mut p, &drawn.text, x, y)
    }

    /// The highlight rectangles for characters `a..b` of read-only text
    /// `drawn`, one per row, measured from where it's drawn.
    pub fn drawn_rects(&mut self, drawn: &Drawn, a: usize, b: usize) -> Vec<Rect> {
        if a >= b {
            return Vec::new();
        }
        let mut p = drawn.paragraphs(&mut self.fonts);
        rects_between(&mut self.fonts, &mut p, &drawn.text, a, b)
    }

    /// The paragraphs of `text` in text widget `node`, wrapped at `width`, that
    /// show between `from` and `to` from its top: each one's index and top.
    pub fn paragraph_tops(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
        from: f32,
        to: f32,
    ) -> Vec<(usize, f32)> {
        let (fonts, p) = self.paragraphs(node, text, font, width);
        p.tops_between(fonts, from, to)
    }

    /// The boxes of the tasks (Markdown's `- [ ]`) that show between `from` and `to`
    /// from the top of `text` in text widget `node`: where each `[ ]` is, the
    /// character it starts at, and whether it's checked.
    pub fn tasks(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
        (from, to): (f32, f32),
    ) -> Vec<(Rect, usize, bool)> {
        let (fonts, p) = self.paragraphs(node, text, font, width);
        let tasks = p.tasks_between(fonts, from, to);
        let mut lines = text.split('\n').scan(0, |at, line| {
            let start = *at;
            *at += line.chars().count() + 1;
            Some(start)
        });
        // Each line is found going on from the one before.
        let mut next = 0;
        let mut found = Vec::new();
        for (line, byte, checked) in tasks {
            let Some(start) = lines.nth(line - next) else { break };
            next = line + 1;
            // What's before a box is a line's indent and marker: a byte a character.
            let at = start + byte;
            if let Some(&r) = rects_between(fonts, p, text, at, at + 3).first() {
                found.push((r, at, checked));
            }
        }
        found
    }

    /// The height of `text` in text widget `node`, wrapped at `width`: exact
    /// through `through` from its top, estimated below (see
    /// [`Paragraphs::height_through`]).
    pub fn text_height(
        &mut self,
        node: NodeId,
        text: &str,
        font: &Font,
        width: Option<f32>,
        through: f32,
    ) -> f32 {
        if let Some((_, flow)) = self.laid_flow(node, font, width) {
            return flow.height();
        }
        let (fonts, p) = self.paragraphs(node, text, font, width);
        p.height_through(fonts, through).ceil().max((font.size * 1.3).ceil())
    }
}

/// Read-only text as the renderer draws it (a label's, or a run of an html
/// page's), for selecting it: shaped the way `render.rs` shapes a text item
/// that isn't truncated and has no icon, so clicks and highlights line up with
/// the glyphs.
#[derive(Debug, Clone)]
pub struct Drawn {
    pub text: String,
    pub font: Font,
    /// Where lines wrap; `None` for one long line.
    pub width: Option<f32>,
    pub align: crate::scene::Align,
    /// Rich text's runs.
    pub runs: Option<crate::rich::Runs>,
}

impl Drawn {
    fn paragraphs(&self, fonts: &mut FontSystem) -> Paragraphs {
        use glyphon::cosmic_text::Align;
        let align = match self.align {
            crate::scene::Align::Left => None,
            crate::scene::Align::FlushLeft => Some(Align::Left),
            crate::scene::Align::Center => Some(Align::Center),
            crate::scene::Align::Right => Some(Align::Right),
            crate::scene::Align::Justified => Some(Align::Justified),
        };
        match &self.runs {
            Some(runs) => Paragraphs::rich(fonts, &self.text, &self.font, self.width, align, runs.clone()),
            None => Paragraphs::new(fonts, &self.text, &self.font, self.width, align),
        }
    }
}

/// The character nearest (`x`, `y`) in `text`, laid out as `p`, measured from
/// its top left.
fn hit_index(fonts: &mut FontSystem, p: &mut Paragraphs, text: &str, x: f32, y: f32) -> usize {
    let Some(cursor) = p.hit(fonts, x.max(0.0), y.max(0.0)) else {
        return if y < 0.0 { 0 } else { text.chars().count() };
    };
    let mut chars = 0;
    for (i, line) in text.split('\n').enumerate() {
        if i == cursor.line {
            return chars + line[..cursor.index.min(line.len())].chars().count();
        }
        chars += line.chars().count() + 1;
    }
    text.chars().count()
}

/// The highlight rectangles for characters `a..b` of `text`, laid out as `p`,
/// one per row.
fn rects_between(fonts: &mut FontSystem, p: &mut Paragraphs, text: &str, a: usize, b: usize) -> Vec<Rect> {
    if a >= b {
        return Vec::new();
    }
    let (la, oa) = line_and_byte(text, a);
    let (lb, ob) = line_and_byte(text, b);
    let (top, rows) = p.rows(fonts, la, lb);
    let mut out = Vec::new();
    for run in rows {
        let from = if run.line_i == la { oa } else { 0 };
        let to = if run.line_i == lb { ob } else { usize::MAX };
        let mut x0 = f32::MAX;
        let mut x1 = f32::MIN;
        for g in run.glyphs.iter().filter(|g| g.end > from && g.start < to) {
            x0 = x0.min(g.x);
            x1 = x1.max(g.x + g.w);
        }
        // A selected line break shows as a sliver at the line's end.
        if run.line_i < lb && run.glyphs.last().is_none_or(|g| g.end <= to) {
            let end = run.glyphs.last().map_or(0.0, |g| g.x + g.w);
            x0 = x0.min(end);
            x1 = x1.max(end + 4.0);
        }
        if x1 > x0 {
            out.push(Rect { x: x0, y: top + run.line_top, w: x1 - x0, h: run.line_height });
        }
    }
    out
}

/// Character `index` of `text` as (line number, byte offset within that line).
fn line_and_byte(text: &str, index: usize) -> (usize, usize) {
    let mut left = index;
    for (i, line) in text.split('\n').enumerate() {
        let n = line.chars().count();
        if left <= n {
            let byte = line.char_indices().nth(left).map_or(line.len(), |(b, _)| b);
            return (i, byte);
        }
        left -= n + 1;
    }
    let lines = text.split('\n').count();
    (lines - 1, text.rsplit('\n').next().map_or(0, str::len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::ROOT;
    use protocol::SceneOp;
    use serde_json::json;

    fn op(v: Value) -> SceneOp {
        serde_json::from_value(v).unwrap()
    }

    /// A scene from ops, laid out with the bundled font.
    fn laid_out(ops: Value) -> Scene {
        let mut scene = Scene::new();
        for o in ops.as_array().unwrap() {
            scene.apply(op(o.clone()));
        }
        Layout::new(crate::fonts::ui_only()).run(&mut scene);
        scene
    }

    #[test]
    fn an_email_shown_smaller_to_fit_is_laid_out_once_as_its_view_narrows() {
        let html = "<body style='margin:0'><p>Having trouble reading this email? View it online.</p>\
                    <table width='600'><tr><td>A fixed-width table</td></tr></table></body>";
        let doc = serde_json::to_value(simplehtml::normalize(html)).unwrap();
        let mut scene = Scene::new();
        scene.apply(op(json!({"op": "create", "id": 1, "type": "html", "props": {"doc": doc}})));
        scene.apply(op(json!({"op": "insert", "parent": 0, "child": 1, "index": 0})));
        let mut layout = Layout::new(crate::fonts::ui_only());
        let mut at = |w: f32| {
            html_laid(
                &mut layout.fonts,
                &mut layout.html_cache,
                Some(&mut layout.word_pool),
                &mut layout.html,
                &scene,
                1,
                Some(w),
                false,
            )
            .unwrap()
        };
        let (a, b, c) = (at(430.0), at(429.0), at(400.0));
        assert!(Arc::ptr_eq(&a, &b), "a pixel narrower, the same zoom step: shown as it was");
        assert!(c.items.len() == a.items.len() && !Arc::ptr_eq(&a, &c), "smaller, from the same layout");
        let kept = &layout.html[&1].sizes;
        assert_eq!(kept.len(), 1, "laid out once, at its fitting width");
        assert_eq!(kept[0].width, 600.0);
    }

    /// While its window is being resized, a long page in a scroll view is
    /// laid out only down to a screenful below the view, and isn't kept; once
    /// the resize settles it's laid out whole, as a fresh layout has it.
    #[test]
    fn a_long_page_is_laid_out_in_part_while_its_window_resizes_and_whole_after() {
        let rows: String =
            (0..300).map(|i| format!("<tr><td>Story {i}</td><td>Some words about it.</td></tr>")).collect();
        let html = format!("<body style='margin:0'><table width='100%'>{rows}</table></body>");
        let doc = serde_json::to_value(simplehtml::normalize(&html)).unwrap();
        let mut scene = Scene::new();
        for o in [
            json!({"op": "create", "id": 1, "type": "scroll", "props": {"w": 500, "h": 300}}),
            json!({"op": "insert", "parent": 0, "child": 1, "index": 0}),
            json!({"op": "create", "id": 2, "type": "html", "props": {"doc": doc}}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        ] {
            scene.apply(op(o));
        }
        let mut layout = Layout::new(crate::fonts::ui_only());
        layout.run(&mut scene);
        layout.finish(&mut scene);
        layout.run(&mut scene);
        let whole = scene.html_laid(2).expect("laid out").clone();
        assert!(!whole.partial);

        // Live: narrower, so laid out again, but only so far.
        layout.live_resize = true;
        scene.apply(op(json!({"op": "set", "id": 1, "props": {"w": 480}})));
        layout.run(&mut scene);
        let live = scene.html_laid(2).expect("laid out").clone();
        assert!(live.partial, "a long page is laid out in part while its window resizes");
        assert!(
            live.items.len() * 3 < whole.items.len(),
            "{} items of {}",
            live.items.len(),
            whole.items.len()
        );
        assert_eq!(live.height, whole.height, "as tall as it was when last laid out whole");
        assert!(layout.html[&2].sizes.iter().all(|s| !s.laid.partial), "a part isn't kept");

        // Settled: laid out whole in the next pass, as a fresh layout has it.
        layout.settle(&mut scene);
        assert!(scene.needs_layout());
        layout.run(&mut scene);
        let settled = scene.html_laid(2).expect("laid out").clone();
        assert!(!settled.partial);
        let mut again = Layout::new(crate::fonts::ui_only());
        let lay = |again: &mut Layout| {
            html_laid(
                &mut again.fonts,
                &mut again.html_cache,
                Some(&mut again.word_pool),
                &mut again.html,
                &scene,
                2,
                Some(480.0),
                false,
            )
            .unwrap()
        };
        lay(&mut again);
        again.html.get_mut(&2).unwrap().fresh = false;
        let fresh = lay(&mut again);
        assert_eq!(settled.items, fresh.items);
        assert_eq!(settled.height, fresh.height);
    }

    /// A window's tree is kept between passes, so changing one label measures
    /// that label and lays out what's around it, not the window: the same
    /// places as laying it all out again, for a fraction of the work. A node
    /// made again under its old id is measured as the new one.
    #[test]
    fn a_changed_label_is_laid_out_again_without_the_rest_of_its_window() {
        let build = || {
            let mut scene = Scene::new();
            let mut ops = vec![
                json!({"op": "create", "id": 1, "type": "vstack", "props": {"w": 600, "h": 4000}}),
                json!({"op": "insert", "parent": 0, "child": 1, "index": 0}),
            ];
            for i in 0..200u64 {
                let (row, label, button) = (10 + i * 3, 11 + i * 3, 12 + i * 3);
                ops.extend([
                    json!({"op": "create", "id": row, "type": "hstack", "props": {}}),
                    json!({"op": "create", "id": label, "type": "label", "props": {"text": format!("Row {i}")}}),
                    json!({"op": "create", "id": button, "type": "button", "props": {"label": "Open"}}),
                    json!({"op": "insert", "parent": row, "child": label, "index": 0}),
                    json!({"op": "insert", "parent": row, "child": button, "index": 1}),
                    json!({"op": "insert", "parent": 1, "child": row, "index": i}),
                ]);
            }
            for o in ops {
                scene.apply(op(o));
            }
            scene
        };
        let changes = [
            vec![json!({"op": "set", "id": 311, "props": {"text": "A much longer name for this row"}})],
            vec![json!({"op": "set", "id": 312, "props": {"label": "Open it"}})],
            // Made again under the same id, in the same place.
            vec![
                json!({"op": "destroy", "id": 311}),
                json!({"op": "create", "id": 311, "type": "label", "props": {"text": "New"}}),
                json!({"op": "insert", "parent": 310, "child": 311, "index": 0}),
            ],
        ];
        let run = |keep: bool| {
            let mut scene = build();
            let mut layout = Layout::new(crate::fonts::ui_only());
            layout.keep_trees = keep;
            layout.run(&mut scene);
            let mut work = vec![std::mem::take(&mut layout.leaf_sizes)];
            let mut rects = Vec::new();
            for ops in &changes {
                for o in ops {
                    scene.apply(op(o.clone()));
                }
                layout.run(&mut scene);
                work.push(std::mem::take(&mut layout.leaf_sizes));
                rects.push((10..610).map(|id| scene.layout_rect(id)).collect::<Vec<_>>());
            }
            (work, rects)
        };
        let ((kept, kept_rects), (fresh, fresh_rects)) = (run(true), run(false));
        assert_eq!(kept_rects, fresh_rects, "the same places either way");
        assert_eq!(kept[0], fresh[0], "the first pass measures everything");
        assert!(fresh[0] >= 400, "{fresh:?}");
        for (i, (&kept, &fresh)) in kept.iter().zip(&fresh).enumerate().skip(1) {
            assert!(fresh >= 400, "change {i}: a fresh tree measures every leaf, {fresh}");
            // The label or the button, at the widths taffy tries; both of them
            // where one was made again.
            assert!((1..=8).contains(&kept), "change {i}: a kept tree measures what changed, {kept}");
        }
    }

    /// A kept tree's nodes are styled again in place when no node came or went:
    /// a split's ratio, a child that starts to grow, a label given a size (so
    /// no longer measured) and its size taken away again all land where a
    /// fresh layout puts them.
    #[test]
    fn a_kept_tree_is_styled_again_in_place_like_a_fresh_one() {
        let made = json!([
            {"op": "create", "id": 1, "type": "split", "props": {"w": 600, "h": 400, "ratio": 0.5}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "create", "id": 2, "type": "vstack", "props": {}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "create", "id": 4, "type": "label", "props": {"text": "A label"}},
            {"op": "create", "id": 5, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 2, "child": 4, "index": 0},
            {"op": "insert", "parent": 2, "child": 5, "index": 1},
        ]);
        let changes = [
            json!({"op": "set", "id": 1, "props": {"ratio": 0.3}}),
            json!({"op": "set", "id": 5, "props": {"grow": 1}}),
            json!({"op": "set", "id": 4, "props": {"w": 50, "h": 20}}),
            json!({"op": "set", "id": 4, "props": {"w": null, "h": null, "text": "Longer than before"}}),
            json!({"op": "set", "id": 5, "props": {"w": "fill", "grow": 0}}),
        ];
        let run = |keep: bool| {
            let mut scene = Scene::new();
            for o in made.as_array().unwrap() {
                scene.apply(op(o.clone()));
            }
            let mut layout = Layout::new(crate::fonts::ui_only());
            layout.keep_trees = keep;
            layout.run(&mut scene);
            let mut rects = Vec::new();
            for change in &changes {
                scene.apply(op(change.clone()));
                layout.run(&mut scene);
                rects.push((1..=5).map(|id| scene.layout_rect(id).expect("laid out")).collect::<Vec<_>>());
            }
            (rects, layout.root_searches)
        };
        let ((kept, searches), (fresh, _)) = (run(true), run(false));
        assert_eq!(kept, fresh);
        assert_eq!(searches, 1, "no node came or went, so each pass styled the kept tree in place");
        // And each change did move something.
        for pair in kept.windows(2) {
            assert_ne!(pair[0], pair[1]);
        }
        assert!(kept[0][1].w < kept[0][2].w / 2.0, "the first pane has 0.3 of the split: {:?}", kept[0]);
    }

    /// When rows are put in another order, added, taken away, hidden, shown,
    /// moved to another parent or made again as something else, the kept tree
    /// is changed to match, not built again: the rows that stayed aren't
    /// measured again, and everything lands where a fresh layout puts it.
    #[test]
    fn a_kept_tree_follows_nodes_that_come_go_and_move() {
        let build = || {
            let mut scene = Scene::new();
            let mut ops = vec![
                json!({"op": "create", "id": 1, "type": "vstack", "props": {"w": 600, "h": 4000}}),
                json!({"op": "insert", "parent": 0, "child": 1, "index": 0}),
                json!({"op": "create", "id": 2, "type": "vstack", "props": {}}),
                json!({"op": "create", "id": 3, "type": "vstack", "props": {}}),
                json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
                json!({"op": "insert", "parent": 1, "child": 3, "index": 1}),
            ];
            for i in 0..100u64 {
                let (row, label, button) = (10 + i * 3, 11 + i * 3, 12 + i * 3);
                ops.extend([
                    json!({"op": "create", "id": row, "type": "hstack", "props": {}}),
                    json!({"op": "create", "id": label, "type": "label", "props": {"text": format!("Row {i}")}}),
                    json!({"op": "create", "id": button, "type": "button", "props": {"label": "Open"}}),
                    json!({"op": "insert", "parent": row, "child": label, "index": 0}),
                    json!({"op": "insert", "parent": row, "child": button, "index": 1}),
                    json!({"op": "insert", "parent": 2, "child": row, "index": i}),
                ]);
            }
            for o in ops {
                scene.apply(op(o));
            }
            scene
        };
        // As an app's list does it: every row put in again, in the new order.
        let mut order: Vec<u64> = (0..100).map(|i| 10 + i * 3).collect();
        order.swap(0, 50);
        order.swap(1, 99);
        let reorder: Vec<Value> = (order.iter().enumerate())
            .map(|(i, row)| json!({"op": "insert", "parent": 2, "child": row, "index": i}))
            .collect();
        let changes = [
            // The 51st row changes places with the first, and the 2nd with the last.
            Value::Array(reorder),
            // A new row, in the middle.
            json!([{"op": "create", "id": 900, "type": "hstack", "props": {}},
                   {"op": "create", "id": 901, "type": "label", "props": {"text": "A new row"}},
                   {"op": "insert", "parent": 900, "child": 901, "index": 0},
                   {"op": "insert", "parent": 2, "child": 900, "index": 40}]),
            // One taken away, with what's in it.
            json!([{"op": "destroy", "id": 71}, {"op": "destroy", "id": 72}, {"op": "destroy", "id": 70}]),
            // One hidden, then shown again.
            json!([{"op": "set", "id": 100, "props": {"hidden": true}}]),
            json!([{"op": "set", "id": 100, "props": {"hidden": false}}]),
            // One moved to the other stack, and a label out of its row.
            json!([{"op": "insert", "parent": 3, "child": 130, "index": 0},
                   {"op": "insert", "parent": 3, "child": 41, "index": 1}]),
            // A label made again under its id, as a sized button; a row as a label.
            json!([{"op": "create", "id": 53, "type": "button", "props": {"label": "Was a label", "w": 90, "h": 30}},
                   {"op": "insert", "parent": 52, "child": 53, "index": 0},
                   {"op": "destroy", "id": 62}, {"op": "destroy", "id": 63},
                   {"op": "create", "id": 61, "type": "label", "props": {"text": "Was a row"}},
                   {"op": "insert", "parent": 2, "child": 61, "index": 5}]),
        ];
        let run = |keep: bool| {
            let mut scene = build();
            let mut layout = Layout::new(crate::fonts::ui_only());
            layout.keep_trees = keep;
            layout.run(&mut scene);
            layout.leaf_sizes = 0;
            let (mut work, mut rects) = (Vec::new(), Vec::new());
            for ops in &changes {
                for o in ops.as_array().unwrap() {
                    scene.apply(op(o.clone()));
                }
                layout.run(&mut scene);
                work.push(std::mem::take(&mut layout.leaf_sizes));
                rects.push((1..=901).map(|id| scene.layout_rect(id)).collect::<Vec<_>>());
            }
            (work, rects, layout.take_paths())
        };
        let ((kept, kept_rects, paths), (fresh, fresh_rects, _)) = (run(true), run(false));
        assert_eq!(kept_rects, fresh_rects, "the same places either way");
        for (i, (&kept, &fresh)) in kept.iter().zip(&fresh).enumerate() {
            assert!(fresh >= 190, "change {i}: a fresh tree measures every leaf, {fresh}");
            assert!(kept <= 12, "change {i}: a kept tree measures what came or changed, {kept}");
        }
        assert_eq!(
            (paths.in_place, paths.compared, paths.built),
            (7, 0, 1),
            "built once, then changed in place"
        );
        // And the changes did what they say.
        let y = |pass: usize, id: usize| kept_rects[pass][id - 1].expect("laid out").y;
        assert!(y(0, 160) < y(0, 10) && y(0, 13) > y(0, 307), "put in another order");
        assert_eq!(kept[0], 0, "rows in another order are the same rows: nothing to measure");
        // The first pass, and each change but the new order, which makes no node a root or not one.
        assert_eq!(paths.searches, 7);
        assert!(kept_rects[2][69].is_none() && kept_rects[3][99].is_none() && kept_rects[4][99].is_some());
        assert_eq!(kept_rects[6][52].map(|r| (r.w, r.h)), Some((90.0, 30.0)));
    }

    /// Which nodes are layout roots is found once, and again only after a node
    /// is made, moved, destroyed, shown or hidden: not for a changed label.
    #[test]
    fn layout_roots_are_found_again_only_when_they_may_have_changed() {
        let mut scene = Scene::new();
        let mut layout = Layout::new(crate::fonts::ui_only());
        let mut searched = |scene: &mut Scene, ops: Value| {
            for o in ops.as_array().unwrap() {
                scene.apply(op(o.clone()));
            }
            assert!(scene.needs_layout());
            layout.run(scene);
            std::mem::take(&mut layout.root_searches)
        };
        let made = json!([
            {"op": "create", "id": 1, "type": "vstack", "props": {"w": 300, "h": 200}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "create", "id": 2, "type": "label", "props": {"text": "One"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "create", "id": 3, "type": "vstack", "props": {"hidden": true}},
            {"op": "insert", "parent": 0, "child": 3, "index": 1},
        ]);
        assert_eq!(searched(&mut scene, made), 1);
        assert_eq!(searched(&mut scene, json!([{"op": "set", "id": 2, "props": {"text": "Two"}}])), 0);
        assert_eq!(searched(&mut scene, json!([{"op": "set", "id": 1, "props": {"w": 320}}])), 0);
        // Shown, hidden (by taking the prop away too), moved and destroyed.
        assert_eq!(searched(&mut scene, json!([{"op": "set", "id": 3, "props": {"hidden": false}}])), 1);
        assert!(scene.layout_rect(3).is_some());
        assert_eq!(searched(&mut scene, json!([{"op": "set", "id": 3, "props": {"hidden": true}}])), 1);
        assert_eq!(scene.layout_rect(3), None);
        assert_eq!(searched(&mut scene, json!([{"op": "insert", "parent": 1, "child": 3, "index": 1}])), 1);
        assert_eq!(searched(&mut scene, json!([{"op": "destroy", "id": 2}])), 1);
        // And how each tree was come by, for the log.
        assert_eq!(
            layout.take_paths().summary(),
            "7 passes, 5 root searches; trees: 4 in place, 0 compared, 2 built"
        );
    }

    /// A new long page's first layout goes only down to a screenful below its
    /// view, so its first frame comes sooner; the next pass, which that one
    /// asks for, lays it out whole. A short page is laid out whole at once,
    /// and pictures arriving later don't cut the page short again (#1045).
    #[test]
    fn a_new_long_page_shows_its_first_screen_then_the_rest_next_frame() {
        let rows: String =
            (0..300).map(|i| format!("<tr><td>Story {i}</td><td>Some words about it.</td></tr>")).collect();
        let long = serde_json::to_value(simplehtml::normalize(&format!(
            "<body style='margin:0'><table width='100%'>{rows}</table></body>"
        )))
        .unwrap();
        let short = serde_json::to_value(simplehtml::normalize("<p>A short note.</p>")).unwrap();
        let mut scene = Scene::new();
        for o in [
            json!({"op": "create", "id": 1, "type": "scroll", "props": {"w": 500, "h": 300}}),
            json!({"op": "insert", "parent": 0, "child": 1, "index": 0}),
            json!({"op": "create", "id": 4, "type": "scroll", "props": {"w": 500, "h": 300}}),
            json!({"op": "insert", "parent": 0, "child": 4, "index": 1}),
        ] {
            scene.apply(op(o));
        }
        // The views are laid out before a page comes, as a reading pane is.
        let mut layout = Layout::new(crate::fonts::ui_only());
        layout.run(&mut scene);
        for o in [
            json!({"op": "create", "id": 2, "type": "html", "props": {"doc": long}}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
            json!({"op": "create", "id": 3, "type": "html", "props": {"doc": short}}),
            json!({"op": "insert", "parent": 4, "child": 3, "index": 0}),
        ] {
            scene.apply(op(o));
        }
        layout.run(&mut scene);
        let first = scene.html_laid(2).expect("laid out").clone();
        assert!(first.partial, "only the first screen");
        assert!(!scene.html_laid(3).expect("laid out").partial, "a short page is whole at once");
        layout.finish(&mut scene);
        assert!(scene.needs_layout(), "the rest is asked for");
        layout.run(&mut scene);
        let whole = scene.html_laid(2).expect("laid out").clone();
        assert!(!whole.partial);
        assert!(first.items.len() * 3 < whole.items.len(), "{} of {}", first.items.len(), whole.items.len());
        assert!(first.height < whole.height);
        layout.finish(&mut scene);
        assert!(!scene.needs_layout(), "nothing more to finish");

        // A picture's size arriving: laid out again, whole.
        scene.apply(op(json!({"op": "set", "id": 2, "props": {"_sizes": {"a": [10, 10]}}})));
        layout.run(&mut scene);
        assert!(!scene.html_laid(2).expect("laid out").partial);
    }

    /// A tree that makes layout panic (a child that isn't there: no app can
    /// send one, `parse` checks, but a layout bug looks the same from here)
    /// costs that page, not the desktop: the page shows its text instead,
    /// and it isn't laid out again at the next width.
    #[test]
    fn a_page_whose_layout_panics_shows_its_text_and_the_desktop_goes_on() {
        let mut doc = simplehtml::normalize("<h1>Sale</h1><p>Everything must go.</p>");
        let last = doc.nodes.len() as u32;
        doc.nodes[0].children.push(last + 1000);
        let mut scene = Scene::new();
        scene.apply(op(json!({"op": "create", "id": 1, "type": "html", "props": {"source": "mail 42"}})));
        scene.apply(op(json!({"op": "insert", "parent": 0, "child": 1, "index": 0})));
        scene.set_html_doc_unchecked(1, Arc::new(doc));
        let mut layout = Layout::new(crate::fonts::ui_only());
        layout.run(&mut scene);
        let mut at = |w: f32| {
            html_laid(
                &mut layout.fonts,
                &mut layout.html_cache,
                Some(&mut layout.word_pool),
                &mut layout.html,
                &scene,
                1,
                Some(w),
                false,
            )
            .expect("something to show")
        };
        let texts = |l: &crate::html::Laid| -> Vec<String> {
            l.items
                .iter()
                .filter_map(|i| match i {
                    crate::html::Item::Text { text, .. } => Some(text.clone()),
                    _ => None,
                })
                .collect()
        };
        let laid = at(500.0);
        let shown = texts(&laid).join(" ");
        assert!(shown.contains(crate::html::AS_TEXT), "{shown}");
        assert!(shown.contains("Sale") && shown.contains("Everything must go."), "{shown}");
        assert!(texts(&at(400.0)).join(" ").contains("Everything must go."), "and at another width");
        assert!(layout.html[&1].fallback.is_some(), "kept as text, not laid out again");
    }

    #[test]
    fn a_long_scroll_in_one_pane_leaves_the_window_and_the_other_pane_alone() {
        // Mail's shape: a sidebar (a list that grows, then a status line) beside a
        // reader (a toolbar, then a scroll view holding a long message), in a
        // 400-high window. The message scrolls; nothing grows past the window.
        let tall = "line\n".repeat(200);
        let scene = laid_out(json!([
            {"op": "create", "id": 1, "type": "vstack", "props": {"w": 600, "h": 400}},
            {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.3, "grow": 1}},
            {"op": "create", "id": 3, "type": "vstack", "props": {"gap": 8}},
            {"op": "create", "id": 4, "type": "vlist", "props": {"count": 40, "row_height": 30, "grow": 1}},
            {"op": "create", "id": 5, "type": "label", "props": {"text": "Up to date"}},
            {"op": "create", "id": 6, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 7, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 8, "type": "button", "props": {"label": "Archive"}},
            {"op": "create", "id": 9, "type": "scroll", "props": {"grow": 1}},
            {"op": "create", "id": 10, "type": "label", "props": {"text": tall}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 3, "child": 5, "index": 1},
            {"op": "insert", "parent": 2, "child": 6, "index": 1},
            {"op": "insert", "parent": 6, "child": 7, "index": 0},
            {"op": "insert", "parent": 7, "child": 8, "index": 0},
            {"op": "insert", "parent": 7, "child": 9, "index": 1},
            {"op": "insert", "parent": 9, "child": 10, "index": 0}
        ]));
        let r = |id| scene.layout_rect(id).unwrap();
        assert_eq!(r(2).h, 400.0, "the split fits the window");
        let status = r(5);
        assert!(status.y + status.h <= 400.0, "the status line shows: {status:?}");
        assert!(r(4).h < 40.0 * 30.0, "the list scrolls rather than grows: {:?}", r(4));
        let scroll = r(9);
        assert!(scroll.y + scroll.h <= 400.0, "the message's view fits: {scroll:?}");
        assert!(scene.scroll_content(9).unwrap().1 > scroll.h, "and its content scrolls");
    }

    #[test]
    fn carets_in_a_styled_text_area_measure_the_styled_text() {
        // Monospaced code and a bigger heading move the caret as they're drawn.
        let text = "## Big\na `pier`.";
        let ops = |syntax: Value| {
            json!([
                {"op": "create", "id": 1, "type": "vstack", "props": {"w": 500, "h": 300}},
                {"op": "create", "id": 2, "type": "text_area", "props": {"value": text, "syntax": syntax, "grow": 1}},
                {"op": "insert", "parent": 0, "child": 1, "index": 0},
                {"op": "insert", "parent": 1, "child": 2, "index": 0}
            ])
        };
        let measure = |syntax: Value| {
            let mut scene = Scene::new();
            for o in ops(syntax).as_array().unwrap() {
                scene.apply(op(o.clone()));
            }
            let mut layout = Layout::new(crate::fonts::ui_only());
            layout.run(&mut scene);
            let font = Font::default();
            let end = text.chars().count();
            (
                layout.caret_at(2, text, &font, Some(400.0), end),
                layout.caret_at(2, text, &font, Some(400.0), 6),
            )
        };
        let (plain_end, plain_big) = measure(Value::Null);
        let (styled_end, styled_big) = measure(json!("markdown"));
        assert!(
            styled_end.0 > plain_end.0 + 4.0,
            "monospaced code is wider: {styled_end:?} vs {plain_end:?}"
        );
        assert!(
            styled_big.2 > plain_big.2 * 1.2,
            "the heading's row is taller: {styled_big:?} vs {plain_big:?}"
        );
    }

    fn rect(scene: &Scene, id: NodeId) -> Rect {
        scene.layout_rect(id).unwrap_or_else(|| panic!("node {id} wasn't laid out"))
    }

    #[test]
    fn a_stack_in_a_group_in_a_stack_fills_the_group_its_tree_sizes() {
        // A week view's day columns: groups sharing a row, each with stacks
        // placed by y that should be as wide as their column.
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "hstack", "props": {"w": 600, "h": 400, "gap": 0}},
            {"op": "create", "id": 2, "type": "group", "props": {"grow": 1, "w": 0, "h": 400}},
            {"op": "create", "id": 3, "type": "group", "props": {"grow": 1, "w": 0, "h": 400}},
            {"op": "create", "id": 4, "type": "hstack", "props": {"y": 40, "h": 30}},
            {"op": "create", "id": 5, "type": "button", "props": {"label": "", "grow": 1}},
            {"op": "create", "id": 6, "type": "vstack", "props": {"y": 100, "h": 20}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "insert", "parent": 2, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 3, "child": 6, "index": 0}
        ]));
        assert_eq!(rect(&s, 3).x, 300.0);
        let (slot, button, other) = (rect(&s, 4), rect(&s, 5), rect(&s, 6));
        assert_eq!((slot.y, slot.w, slot.h), (40.0, 300.0, 30.0), "the column's width, its own height");
        assert_eq!(button.w, 300.0, "and what grows in it fills it");
        assert_eq!((other.y, other.w), (100.0, 300.0));
    }

    #[test]
    fn a_split_pane_keeps_to_its_share_when_its_content_is_wider() {
        // As Music's album page has it: a heading too wide for the pane, and a
        // table that should scroll sideways inside it instead.
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 600, "h": 400}},
            {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.6}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 4, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 5, "type": "hstack", "props": {}},
            {"op": "create", "id": 6, "type": "button", "props": {"label": "A button far too wide for the pane it sits in"}},
            {"op": "create", "id": 7, "type": "vlist", "props": {"count": 3, "row_height": 20}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0},
            {"op": "insert", "parent": 5, "child": 6, "index": 0},
            {"op": "insert", "parent": 4, "child": 7, "index": 1}
        ]));
        let (pane, button, list) = (rect(&s, 4), rect(&s, 6), rect(&s, 7));
        assert_eq!(pane.x + pane.w, 600.0, "the second pane ends at the split's edge");
        assert!(button.w > pane.w, "the button keeps its width, running off the pane");
        assert_eq!(list.w, pane.w, "the list takes the pane's width, not the button's");
        // ...and the pane clips it, so it doesn't draw over its neighbour.
        let s2 = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 600, "h": 400}},
            {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.2}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 4, "type": "vstack", "props": {}},
            {"op": "create", "id": 5, "type": "hstack", "props": {}},
            {"op": "create", "id": 6, "type": "button", "props": {"label": "A button far too wide for the pane it sits in"}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 3, "child": 5, "index": 0},
            {"op": "insert", "parent": 5, "child": 6, "index": 0}
        ]));
        let first = rect(&s2, 3);
        let (button, clip) = s2.screen_rects()[&6];
        assert!(button.w > first.w, "{button:?} {first:?}");
        assert_eq!(clip.x + clip.w, first.x + first.w, "clipped at the first pane's edge");
    }

    #[test]
    fn a_sheets_padding_and_height_size_buttons_selects_and_fields() {
        let ops = json!([
            {"op": "create", "id": 1, "type": "vstack", "props": {"w": 500, "h": 400, "align": "start"}},
            {"op": "create", "id": 2, "type": "button", "props": {"label": "Shuffle"}},
            {"op": "create", "id": 3, "type": "button", "props": {"icon": "play"}},
            {"op": "create", "id": 4, "type": "select", "props": {"options": ["Apple"]}},
            {"op": "create", "id": 5, "type": "text_field", "props": {}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "insert", "parent": 1, "child": 4, "index": 2},
            {"op": "insert", "parent": 1, "child": 5, "index": 3}
        ]);
        let base = laid_out(ops.clone());
        let mut scene = Scene::new();
        for o in ops.as_array().unwrap() {
            scene.apply(op(o.clone()));
        }
        let sheet = "button, select, text_field { height: 40px } button { padding: 0 30px } \
                     select { padding-left: 20px }";
        scene.set_app_style(1, Some(Arc::new(crate::style::Sheet::parse(sheet).strict().unwrap())));
        Layout::new(crate::fonts::ui_only()).run(&mut scene);
        let (was, now) = (rect(&base, 2), rect(&scene, 2));
        assert_eq!(now.h, 40.0, "a button's height");
        assert_eq!(now.w - was.w, 60.0 - 14.0, "30px either side, for the sheet's 7px");
        let (icon, select, field) = (rect(&scene, 3), rect(&scene, 4), rect(&scene, 5));
        assert_eq!(icon.h, 40.0);
        assert!(icon.w > 60.0, "an icon alone takes the padding too: {icon:?}");
        assert_eq!(select.h, 40.0);
        assert_eq!(select.w - rect(&base, 4).w, 20.0 - 7.0, "the room left of its text");
        assert_eq!(field.h, 40.0, "a text field's height");
    }

    #[test]
    fn a_sheets_gap_spaces_a_buttons_icon_from_its_label() {
        let ops = |gap: &str| {
            let mut scene = Scene::new();
            for o in json!([
                {"op": "create", "id": 1, "type": "vstack", "props": {"w": 500, "h": 400, "align": "start"}},
                {"op": "create", "id": 2, "type": "button", "props": {"label": "Shuffle", "icon": "shuffle"}},
                {"op": "create", "id": 3, "type": "button", "props": {"icon": "play"}},
                {"op": "insert", "parent": 0, "child": 1, "index": 0},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 1, "child": 3, "index": 1}
            ])
            .as_array()
            .unwrap()
            {
                scene.apply(op(o.clone()));
            }
            let sheet = format!("button {{ gap: {gap} }}");
            scene.set_app_style(1, Some(Arc::new(crate::style::Sheet::parse(&sheet).strict().unwrap())));
            Layout::new(crate::fonts::ui_only()).run(&mut scene);
            (rect(&scene, 2).w, rect(&scene, 3).w)
        };
        let (narrow, icon) = ops("0px");
        let (wide, icon_too) = ops("20px");
        assert!((wide - narrow - 20.0).abs() < 0.5, "the gap is all that changes: {narrow} → {wide}");
        assert_eq!(icon, icon_too, "an icon with no label has no gap");
    }

    #[test]
    fn icon_buttons_fit_their_icon_and_truncated_labels_shrink_to_fit() {
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 500, "h": 400}},
            {"op": "create", "id": 2, "type": "vstack", "props": {"align": "start"}},
            {"op": "create", "id": 3, "type": "button", "props": {"icon": "play"}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "Shuffle"}},
            {"op": "create", "id": 5, "type": "button", "props": {"label": "Shuffle", "icon": "shuffle"}},
            {"op": "create", "id": 6, "type": "menu", "props": {"icon": "ellipsis", "options": ["Play next"]}},
            {"op": "create", "id": 7, "type": "icon", "props": {"name": "music", "size": 20}},
            {"op": "create", "id": 8, "type": "hstack", "props": {"w": 120}},
            {"op": "create", "id": 9, "type": "label", "props": {"text": "A title far too long for a narrow row", "truncate": true}},
            {"op": "create", "id": 10, "type": "label", "props": {"text": "A title far too long for a narrow row"}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 2, "child": 5, "index": 2},
            {"op": "insert", "parent": 2, "child": 6, "index": 3},
            {"op": "insert", "parent": 2, "child": 7, "index": 4},
            {"op": "insert", "parent": 2, "child": 8, "index": 5},
            {"op": "insert", "parent": 8, "child": 9, "index": 0},
            {"op": "insert", "parent": 2, "child": 10, "index": 6}
        ]));
        let (play, plain, with_icon, more, music) =
            (rect(&s, 3), rect(&s, 4), rect(&s, 5), rect(&s, 6), rect(&s, 7));
        assert_eq!(play.h, 26.0, "a line of text and the system sheet's padding");
        assert!(play.w >= play.h, "an icon alone is at least square: {play:?}");
        assert_eq!(
            (more.w, more.h),
            (play.w, play.h),
            "and a menu with just an icon matches, without its caret"
        );
        assert!(
            with_icon.w > plain.w + 16.0,
            "the icon and its space add to the label: {with_icon:?} {plain:?}"
        );
        assert!(music.w >= 20.0 && music.h >= 20.0, "{music:?}");
        let (cut, wrapped) = (rect(&s, 9), rect(&s, 10));
        assert!(cut.w <= 120.0, "a truncated label shrinks into its row: {cut:?}");
        assert_eq!(cut.h, (13.0_f32 * 1.3).ceil(), "on one line");
        assert!(wrapped.w > 120.0, "an ordinary label keeps its width where there's room");
    }

    #[test]
    fn images_shrink_to_fit_their_limits_and_room_keeping_their_shape() {
        // Loaded images: 4000 by 3000 and 300 by 200 pixels.
        let photo = |id: u64, extra: Value| {
            let mut props = json!({"blob": "ab".repeat(32), "_iw": 4000, "_ih": 3000});
            props.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            json!({"op": "create", "id": id, "type": "image", "props": props})
        };
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 500, "h": 900}},
            {"op": "create", "id": 2, "type": "vstack", "props": {"align": "start"}},
            photo(3, json!({"max_w": 360, "max_h": 360})),
            photo(4, json!({"max_h": 150})),
            photo(5, json!({})),
            {"op": "create", "id": 6, "type": "image", "props": {"blob": "cd".repeat(32), "_iw": 300, "_ih": 200, "max_w": 360}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 2, "child": 5, "index": 2},
            {"op": "insert", "parent": 2, "child": 6, "index": 3},
            photo(7, json!({"max_w": 360, "max_h": 360, "turn": 1})),
            {"op": "insert", "parent": 2, "child": 7, "index": 4},
            photo(8, json!({"max_w": 360, "max_h": 360, "turn": -2})),
            {"op": "insert", "parent": 2, "child": 8, "index": 5}
        ]));
        let size = |id| (rect(&s, id).w, rect(&s, id).h);
        assert_eq!(size(3), (360.0, 270.0), "the wider side meets its limit");
        assert_eq!(size(4), (200.0, 150.0), "a height limit keeps the shape too");
        assert_eq!(size(5), (500.0, 375.0), "no limit: as wide as the room");
        assert_eq!(size(6), (300.0, 200.0), "a small image isn't made bigger");
        assert_eq!(size(7), (270.0, 360.0), "turned a quarter, it's taller than wide");
        assert_eq!(size(8), (360.0, 270.0), "turned half way round, it isn't");
    }

    #[test]
    fn a_dialog_inside_a_container_is_laid_out_on_its_own() {
        // As the gallery has it: the dialog is the window's column's last child.
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 500, "h": 400}},
            {"op": "create", "id": 2, "type": "vstack", "props": {}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Open"}},
            {"op": "create", "id": 4, "type": "dialog", "props": {}},
            {"op": "create", "id": 5, "type": "label", "props": {"text": "A dialog"}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 4, "child": 5, "index": 0}
        ]));
        let d = rect(&s, 4);
        assert_eq!(d.w, 340.0, "its own width, not the column's");
        assert_eq!(d.h, 20.0 + (13.0f32 * 1.3).ceil() + 20.0, "its content and padding");
        assert_eq!(rect(&s, 5).w, 300.0, "its contents are laid out too");
        assert_eq!(rect(&s, 3).y, 0.0, "it takes no space in the column");
    }

    #[test]
    fn a_dialogs_top_stays_put_while_its_open() {
        let mut s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 500, "h": 700}},
            {"op": "create", "id": 2, "type": "dialog", "props": {"padding": 0}},
            {"op": "create", "id": 3, "type": "rect", "props": {"w": 100, "h": 100}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0}
        ]));
        let mut layout = Layout::new(crate::fonts::ui_only());
        let mut set = |id: NodeId, props: Value| {
            s.apply(op(json!({"op": "set", "id": id, "props": props})));
            layout.run(&mut s);
            let r = s.screen_rects().get(&2).map(|(r, _)| (r.y, r.h));
            r.filter(|_| !hidden(&s, 2))
        };
        assert_eq!(set(3, json!({"h": 100})), Some((200.0, 100.0)), "a third of the way down");
        assert_eq!(set(3, json!({"h": 400})), Some((200.0, 400.0)), "taller, from the same top");
        assert_eq!(set(3, json!({"h": 40})), Some((200.0, 40.0)), "and shorter");
        assert_eq!(set(3, json!({"h": 600})), Some((100.0, 600.0)), "up only as far as it must to fit");
        assert_eq!(set(3, json!({"h": 900})), Some((0.0, 900.0)), "its top always shows");
        assert_eq!(set(3, json!({"h": 400})), Some((200.0, 400.0)), "and back");
        assert_eq!(set(1, json!({"h": 1000})), Some((300.0, 400.0)), "it follows its window's size");
        assert_eq!(set(2, json!({"hidden": true})), None);
        assert_eq!(
            set(2, json!({"hidden": false})),
            Some((200.0, 400.0)),
            "opened again, it's placed afresh"
        );
    }

    #[test]
    fn filling_across_a_stack_stretches_rather_than_grows() {
        // Settings' section buttons: a column of buttons as wide as the column.
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 200, "h": 400}},
            {"op": "create", "id": 2, "type": "vstack", "props": {"h": 400, "w": 200, "gap": 4}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Network", "w": "fill"}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "About", "w": "fill"}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]));
        assert_eq!(
            (rect(&s, 3).w, rect(&s, 3).h),
            (200.0, 26.0),
            "a line of text and the system sheet's padding"
        );
        assert_eq!(rect(&s, 4).y, 30.0);
    }

    /// The Style Editor's shape: a split whose panes hold labels that wrap, one
    /// long and in paragraphs, one truncating, in a column `w` wide.
    fn wrapping_labels(w: f32) -> Vec<Value> {
        let prose = "The light over the harbour was thin and grey when she walked down to the boats. "
            .repeat(6)
            + "\n\nA gull cried somewhere beyond the breakwater, and nobody answered it.";
        vec![
            json!({"op": "create", "id": 1, "type": "vstack", "props": {"w": w, "h": 500}}),
            json!({"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.62, "grow": 1}}),
            json!({"op": "create", "id": 3, "type": "vstack", "props": {"gap": 8, "padding": 12}}),
            json!({"op": "create", "id": 4, "type": "label", "props": {"text": prose}}),
            json!({"op": "create", "id": 5, "type": "label", "props": {"text": "Applied", "size": 13}}),
            json!({"op": "create", "id": 6, "type": "scroll", "props": {"padding": 16, "gap": 12}}),
            json!({"op": "create", "id": 7, "type": "label", "props": {"text": "Preview", "size": 16, "weight": "bold"}}),
            json!({"op": "create", "id": 8, "type": "label", "props": {"text": "Body text, and a muted line below it."}}),
            json!({"op": "create", "id": 9, "type": "label", "props": {"text": "A long name that truncates when it doesn't fit", "truncate": true}}),
            json!({"op": "insert", "parent": 0, "child": 1, "index": 0}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
            json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
            json!({"op": "insert", "parent": 3, "child": 4, "index": 0}),
            json!({"op": "insert", "parent": 3, "child": 5, "index": 1}),
            json!({"op": "insert", "parent": 2, "child": 6, "index": 1}),
            json!({"op": "insert", "parent": 6, "child": 7, "index": 0}),
            json!({"op": "insert", "parent": 6, "child": 8, "index": 1}),
            json!({"op": "insert", "parent": 6, "child": 9, "index": 2}),
        ]
    }

    #[test]
    fn a_resize_reflows_text_as_a_fresh_layout_does() {
        // One layout kept through a resize, its labels' shaping kept with it, puts
        // every node where a layout starting from nothing does, at every width:
        // narrowing, widening past where it began, and back, in fractions too.
        let mut ops = wrapping_labels(700.0);
        let mut scene = Scene::new();
        for o in &ops {
            scene.apply(op(o.clone()));
        }
        let mut kept = Layout::new(crate::fonts::ui_only());
        kept.run(&mut scene);
        let steps: Vec<Value> = [640.0, 523.5, 410.25, 300.0, 410.25, 777.75, 950.0, 700.0, 233.0]
            .into_iter()
            .map(|w| json!({"op": "set", "id": 1, "props": {"w": w}}))
            .chain([
                // New text, and a new size, are shaped afresh.
                json!({"op": "set", "id": 8, "props": {"text": "Other text, long enough that it wraps in a narrow pane."}}),
                json!({"op": "set", "id": 1, "props": {"w": 480.0}}),
                json!({"op": "set", "id": 4, "props": {"size": 19}}),
                json!({"op": "set", "id": 1, "props": {"w": 615.5}}),
            ])
            .collect();
        for step in steps {
            scene.apply(op(step.clone()));
            kept.run(&mut scene);
            ops.push(step.clone());
            let fresh = laid_out(Value::Array(ops.clone()));
            for id in 1..=9 {
                assert_eq!(rect(&scene, id), rect(&fresh, id), "node {id} after {step}");
            }
        }
        assert!(rect(&scene, 4).h > 60.0, "the long label wraps");
    }

    #[test]
    fn shaped_text_is_kept_per_node_within_bounds_and_let_go_with_it() {
        let mut scene = Scene::new();
        for o in wrapping_labels(700.0) {
            scene.apply(op(o));
        }
        let mut layout = Layout::new(crate::fonts::ui_only());
        layout.run(&mut scene);
        assert!(layout.shaped.contains_key(&4) && layout.shaped.contains_key(&9), "labels are kept shaped");
        // Each width asked for is kept, up to a limit, so a long drag can't grow it.
        for i in 0..(SIZES_MAX * 3) {
            scene.apply(op(json!({"op": "set", "id": 1, "props": {"w": 300.0 + i as f32 * 7.0}})));
            layout.run(&mut scene);
        }
        assert!(layout.shaped[&4].sizes.len() <= SIZES_MAX);
        // Its text, changed, replaces what was kept.
        scene.apply(op(json!({"op": "set", "id": 4, "props": {"text": "Short now"}})));
        layout.run(&mut scene);
        assert_eq!(layout.shaped[&4].text, "Short now");
        // A node gone takes its shaping with it.
        scene.apply(op(json!({"op": "destroy", "id": 8})));
        layout.forget(|n| scene.node(n).is_none());
        assert!(!layout.shaped.contains_key(&8));
        assert!(layout.shaped.contains_key(&4));
    }

    #[test]
    fn text_sizes_are_kept_within_bounds() {
        // An app asking for enormous text gets the largest size, not a glyph the
        // size of a building.
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "vstack", "props": {"w": 4000, "h": 4000}},
            {"op": "create", "id": 2, "type": "label", "props": {"text": "Hi", "size": 1e9}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Hi", "size": -5}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]));
        assert_eq!(rect(&s, 2).h, (crate::theme::size::MAX * 1.3).ceil());
        assert_eq!(rect(&s, 3).h, (crate::theme::size::MIN * 1.3).ceil());
    }

    /// A `kind` stack with `props` in a 200 by 300 group, holding five 60 by 20
    /// boxes (ids 3 to 7).
    fn five_boxes(kind: &str, props: Value) -> Vec<Value> {
        let mut ops = vec![
            json!({"op": "create", "id": 1, "type": "group", "props": {"w": 200, "h": 300}}),
            json!({"op": "create", "id": 2, "type": kind, "props": props}),
            json!({"op": "insert", "parent": 0, "child": 1, "index": 0}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        ];
        for (i, id) in (3..=7).enumerate() {
            ops.push(json!({"op": "create", "id": id, "type": "rect", "props": {"w": 60, "h": 20}}));
            ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
        }
        ops
    }

    fn places(s: &Scene) -> Vec<(f32, f32)> {
        (3..=7).map(|id| (rect(s, id).x, rect(s, id).y)).collect()
    }

    #[test]
    fn a_wrapping_row_puts_what_does_not_fit_on_further_lines() {
        // Three boxes and two gaps fill the 200 across; the rest go on a second
        // line, a gap below.
        let s =
            laid_out(Value::Array(five_boxes("hstack", json!({"gap": 10, "wrap": true, "align": "start"}))));
        assert_eq!(places(&s), [(0.0, 0.0), (70.0, 0.0), (140.0, 0.0), (0.0, 30.0), (70.0, 30.0)]);
        // Without `wrap`, one line, with the boxes squeezed to share it.
        let s = laid_out(Value::Array(five_boxes("hstack", json!({"gap": 10, "align": "start"}))));
        assert!(places(&s).iter().all(|&(_, y)| y == 0.0), "{:?}", places(&s));
        assert!(rect(&s, 3).w < 60.0);
        // A toolbar wraps the same way.
        let s = laid_out(Value::Array(five_boxes(
            "toolbar",
            json!({"gap": 10, "padding": 0, "wrap": true, "align": "start"}),
        )));
        assert_eq!(places(&s)[3], (0.0, 30.0));
    }

    #[test]
    fn a_wrapping_column_goes_on_in_a_further_column() {
        let s = laid_out(Value::Array(five_boxes(
            "vstack",
            json!({"gap": 10, "h": 60, "wrap": true, "align": "start"}),
        )));
        assert_eq!(places(&s), [(0.0, 0.0), (0.0, 30.0), (70.0, 0.0), (70.0, 30.0), (140.0, 0.0)]);
    }

    #[test]
    fn align_places_the_wrapped_lines_together() {
        // Two lines and a gap are 50 high: centred in 300 (a row's default), they
        // start at 125; at the end, at 250.
        let s = laid_out(Value::Array(five_boxes("hstack", json!({"gap": 10, "wrap": true}))));
        assert_eq!((rect(&s, 3).y, rect(&s, 6).y), (125.0, 155.0));
        let s =
            laid_out(Value::Array(five_boxes("hstack", json!({"gap": 10, "wrap": true, "align": "center"}))));
        assert_eq!((rect(&s, 3).y, rect(&s, 6).y), (125.0, 155.0));
        let s =
            laid_out(Value::Array(five_boxes("hstack", json!({"gap": 10, "wrap": true, "align": "end"}))));
        assert_eq!((rect(&s, 3).y, rect(&s, 6).y), (250.0, 280.0));
    }

    #[test]
    fn a_stack_that_fits_on_one_line_is_the_same_wrapping_or_not() {
        for (kind, props) in [
            ("hstack", json!({"gap": 2})),
            ("hstack", json!({"gap": 2, "align": "end"})),
            ("vstack", json!({"gap": 2})),
            ("vstack", json!({"gap": 2, "align": "center"})),
            ("toolbar", json!({"gap": 2})),
        ] {
            // Five 60-wide boxes don't fit across 200, so a row gets 400 to fit in.
            let fit = |ops: Vec<Value>| -> Vec<Value> {
                ops.into_iter()
                    .map(|o| {
                        if o["id"] == 1 && o["op"] == "create" {
                            json!({"op": "create", "id": 1, "type": "group", "props": {"w": 400, "h": 300}})
                        } else {
                            o
                        }
                    })
                    .collect()
            };
            let plain = laid_out(Value::Array(fit(five_boxes(kind, props.clone()))));
            let mut wrapping = props.clone();
            wrapping["wrap"] = json!(true);
            let wrapped = laid_out(Value::Array(fit(five_boxes(kind, wrapping))));
            for id in 2..=7 {
                assert_eq!(rect(&plain, id), rect(&wrapped, id), "{kind} {props}: node {id}");
            }
        }
    }

    #[test]
    fn turning_wrap_on_and_off_lays_out_again() {
        let mut scene = Scene::new();
        for o in five_boxes("hstack", json!({"gap": 10, "align": "start"})) {
            scene.apply(op(o));
        }
        let mut kept = Layout::new(crate::fonts::ui_only());
        kept.run(&mut scene);
        scene.apply(op(json!({"op": "set", "id": 2, "props": {"wrap": true}})));
        assert!(scene.needs_layout());
        kept.run(&mut scene);
        assert_eq!(places(&scene)[3], (0.0, 30.0));
        scene.apply(op(json!({"op": "set", "id": 2, "props": {"wrap": false}})));
        kept.run(&mut scene);
        assert_eq!(places(&scene)[3].1, 0.0);
    }

    #[test]
    fn a_column_fills_its_parent_and_stacks_children_with_gap_and_padding() {
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "group", "props": {"w": 300, "h": 200}},
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10, "gap": 6}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Hello"}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 0, "child": 1, "index": 0},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]));
        assert_eq!(rect(&s, 2), Rect { x: 0.0, y: 0.0, w: 300.0, h: 200.0 }, "fills the group");
        let label = rect(&s, 3);
        assert_eq!((label.x, label.y, label.w), (10.0, 10.0, 280.0), "stretched across, inside the padding");
        assert_eq!(label.h, (13.0f32 * 1.3).ceil(), "one line of text");
        let button = rect(&s, 4);
        assert_eq!((button.x, button.y, button.h), (10.0, 10.0 + label.h + 6.0, 26.0));
    }

    #[test]
    fn rows_center_and_fill_and_text_wraps_to_fit() {
        let s = laid_out(json!([
            {"op": "create", "id": 2, "type": "hstack", "props": {"w": 400, "h": 40, "gap": 10}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "A"}},
            {"op": "create", "id": 4, "type": "label", "props": {"text": "takes the rest", "w": "fill"}},
            {"op": "insert", "parent": 0, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]));
        let (a, rest) = (rect(&s, 3), rect(&s, 4));
        assert_eq!(a.y, 7.0, "centered: (40 - 26) / 2");
        assert_eq!(rest.x, a.w + 10.0);
        assert_eq!(rest.x + rest.w, 400.0, "fill takes the rest of the row");

        let narrow = laid_out(json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"w": 60}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "several words that wrap"}},
            {"op": "insert", "parent": 0, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0}
        ]));
        assert!(rect(&narrow, 3).h > 2.0 * 18.0, "wrapped onto more than two lines");
    }

    #[test]
    fn grids_splits_and_percentages() {
        let s = laid_out(json!([
            {"op": "create", "id": 2, "type": "grid", "props": {"w": 300, "columns": 3, "gap": 0}},
            {"op": "create", "id": 3, "type": "rect", "props": {"h": 20}},
            {"op": "create", "id": 4, "type": "rect", "props": {"h": 20}},
            {"op": "create", "id": 5, "type": "rect", "props": {"h": 20}},
            {"op": "create", "id": 6, "type": "rect", "props": {"h": 20}},
            {"op": "insert", "parent": 0, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 2, "child": 5, "index": 2},
            {"op": "insert", "parent": 2, "child": 6, "index": 3},
            {"op": "create", "id": 10, "type": "split", "props": {"w": 406, "h": 100, "ratio": 0.25}},
            {"op": "create", "id": 11, "type": "vstack", "props": {}},
            {"op": "create", "id": 12, "type": "vstack", "props": {}},
            {"op": "insert", "parent": 0, "child": 10, "index": 1},
            {"op": "insert", "parent": 10, "child": 11, "index": 0},
            {"op": "insert", "parent": 10, "child": 12, "index": 1},
            {"op": "create", "id": 20, "type": "hstack", "props": {"w": 200, "h": 10}},
            {"op": "create", "id": 21, "type": "rect", "props": {"w": "25%", "h": 10}},
            {"op": "insert", "parent": 0, "child": 20, "index": 2},
            {"op": "insert", "parent": 20, "child": 21, "index": 0}
        ]));
        assert_eq!((rect(&s, 4).x, rect(&s, 4).w), (100.0, 100.0));
        assert_eq!((rect(&s, 6).x, rect(&s, 6).y), (0.0, 20.0), "the fourth wraps to row two");
        // The ratio is of the whole width, divider included (as CSS resolves it):
        // a quarter of 406, rounded.
        assert_eq!(rect(&s, 11).w, 102.0);
        assert_eq!(rect(&s, 12).x, 102.0 + DIVIDER);
        assert_eq!(rect(&s, 21).w, 50.0);
    }

    #[test]
    fn a_grids_columns_are_equal_whatever_is_in_them() {
        // A day of a month view with a long event title: its column keeps
        // its share, and the button inside is cut to fit (its label ends in "…").
        let s = laid_out(json!([
            {"op": "create", "id": 2, "type": "grid", "props": {"w": 300, "columns": 3, "gap": 0}},
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "A very long event title that is far wider than a third"}},
            {"op": "create", "id": 5, "type": "vstack", "props": {}},
            {"op": "create", "id": 6, "type": "hstack", "props": {}},
            {"op": "create", "id": 7, "type": "label", "props": {"text": "Another long line of text in the middle", "truncate": true}},
            {"op": "create", "id": 8, "type": "rect", "props": {"h": 20}},
            {"op": "insert", "parent": 0, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 4, "index": 0},
            {"op": "insert", "parent": 2, "child": 5, "index": 1},
            {"op": "insert", "parent": 5, "child": 6, "index": 0},
            {"op": "insert", "parent": 6, "child": 7, "index": 0},
            {"op": "insert", "parent": 2, "child": 8, "index": 2}
        ]));
        for (id, x) in [(3, 0.0), (5, 100.0), (8, 200.0)] {
            assert_eq!((rect(&s, id).x, rect(&s, id).w), (x, 100.0), "cell {id}");
        }
        assert!(rect(&s, 4).w <= 100.0, "the button fits its day: {:?}", rect(&s, 4));
        assert!(rect(&s, 7).w <= 100.0, "the label fits its day: {:?}", rect(&s, 7));
    }

    #[test]
    fn carets_selections_and_clicks_line_up() {
        let mut l = Layout::new(crate::fonts::ui_only());
        let (x0, y0, h) = l.caret_at(1, "hello", &Font::default(), None, 0);
        assert_eq!((x0, y0), (0.0, 0.0));
        assert!(h >= 18.0);
        let (x5, _, _) = l.caret_at(1, "hello", &Font::default(), None, 5);
        let (x2, _, _) = l.caret_at(1, "hello", &Font::default(), None, 2);
        assert!(0.0 < x2 && x2 < x5, "{x2} {x5}");
        assert_eq!(l.index_at(1, "hello", &Font::default(), None, x2 + 0.5, 5.0), 2);
        assert_eq!(l.index_at(1, "hello", &Font::default(), None, 500.0, 5.0), 5);
        // Two lines: the caret after the break is on the second line.
        let (_, y, _) = l.caret_at(1, "ab\ncd", &Font::default(), None, 3);
        assert!(y > 10.0);
        assert_eq!(l.index_at(1, "ab\ncd", &Font::default(), None, 0.0, y + 2.0), 3);
        let rects = l.selection_rects(1, "ab\ncd", &Font::default(), None, 1, 4);
        assert_eq!(rects.len(), 2, "{rects:?}");
        // Multi-byte characters count as one.
        let (xe, _, _) = l.caret_at(1, "éé", &Font::default(), None, 1);
        assert!(xe > 0.0 && xe < l.caret_at(1, "éé", &Font::default(), None, 2).0);
        assert_eq!(line_and_byte("ab\ncd", 4), (1, 1));
        assert_eq!(line_and_byte("é", 1), (0, 2));
    }

    #[test]
    fn scroll_views_record_their_content_and_hidden_nodes_take_no_space() {
        let mut ops = vec![
            json!({"op": "create", "id": 2, "type": "scroll", "props": {"w": 100, "h": 50, "gap": 0}}),
            json!({"op": "insert", "parent": 0, "child": 2, "index": 0}),
        ];
        for i in 0..10u64 {
            ops.push(
                json!({"op": "create", "id": 10 + i, "type": "rect", "props": {"h": 20, "hidden": i == 9}}),
            );
            ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
        }
        let s = laid_out(Value::Array(ops));
        assert_eq!(rect(&s, 2).h, 50.0);
        assert_eq!(s.scroll_content(2).unwrap().1, 180.0, "nine visible rows of 20");
        assert_eq!(rect(&s, 18).y, 160.0);
        assert!(s.layout_rect(19).is_none(), "hidden");
        let _ = ROOT;
    }

    #[test]
    fn rich_text_rows_are_as_tall_as_their_largest_run() {
        let label =
            |id: u64, props: Value| json!({"op": "create", "id": id, "type": "label", "props": props});
        let s = laid_out(json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"w": 400, "gap": 0}},
            {"op": "insert", "parent": 0, "child": 2, "index": 0},
            label(3, json!({"size": 16, "runs": [{"text": "small "}, {"text": "BIG", "size": 48}]})),
            label(4, json!({"size": 16, "text": "small BIG"})),
            label(5, json!({"size": 16, "runs": [{"text": "one\n"}, {"text": "two", "size": 32}]})),
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 2, "child": 5, "index": 2}
        ]));
        assert_eq!(rect(&s, 3).h, (48.0_f32 * 1.3).ceil());
        assert_eq!(rect(&s, 5).h, ((16.0 + 32.0) * 1.3_f32).ceil(), "each row its own height");
    }

    /// The height of a control of `kind` with `props`, with `css` over the
    /// system's sheet.
    fn control_height(kind: &str, props: &Value, css: &str) -> f32 {
        let mut s = laid_out(json!([
            {"op": "create", "id": 1, "type": "vstack", "props": {"w": 400, "h": 300, "align": "start"}},
            {"op": "create", "id": 2, "type": kind, "props": props},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 0, "child": 1, "index": 0}
        ]));
        let edits = crate::style::Sheet::parse(css).strict().expect("no mistakes");
        s.set_system_edits(Some(Arc::new(edits)));
        Layout::new(crate::fonts::ui_only()).run(&mut s);
        rect(&s, 2).h
    }

    #[test]
    fn controls_are_as_tall_as_their_text_and_padding() {
        let line = |size: f32| (size * 1.3).ceil();
        for (kind, props) in [
            ("button", json!({"label": "Go"})),
            ("button", json!({"icon": "play"})),
            ("select", json!({"options": ["One"]})),
            ("menu", json!({"label": "More"})),
            ("text_field", json!({})),
        ] {
            let tall = |rule: &str| control_height(kind, &props, &format!("{kind} {{ {rule} }}"));
            assert_eq!(tall(""), 26.0, "{kind}: the system's padding");
            assert_eq!(tall("padding: 0.5rem 7px 2px"), line(13.0) + 10.0, "{kind}: top and bottom");
            assert_eq!(tall("font-size: 20px"), line(20.0) + 9.0, "{kind}: bigger text");
            assert_eq!(tall("border-width: 6px"), 26.0, "{kind}: a border is inside the padding");
            assert_eq!(tall("height: 40px"), 40.0, "{kind}: a rule's height wins");
        }
    }

    #[test]
    fn gap_and_padding_take_px_and_rem() {
        let good = [json!(6), json!("6px"), json!("0.5rem"), json!(" 1.5rem ")];
        assert_eq!(good.each_ref().map(px), [Some(6.0), Some(6.0), Some(8.0), Some(24.0)]);
        for bad in [json!("6"), json!("2em"), json!("-1px"), json!("rem"), json!("infpx"), json!(true)] {
            assert_eq!(px(&bad), None, "{bad}");
        }
        assert_eq!(padding_sides(Some(&json!("0.25rem"))), Some([4.0; 4]));
        assert_eq!(padding_sides(Some(&json!([4, "1rem"]))), Some([4.0, 16.0, 4.0, 16.0]));
        assert_eq!(padding_sides(Some(&json!(["1px", 2, "3px", "wide"]))), None);
        let s = laid_out(json!([
            {"op": "create", "id": 1, "type": "vstack",
             "props": {"w": 100, "h": 100, "padding": ["0.5rem", 3], "gap": "1rem"}},
            {"op": "create", "id": 2, "type": "rect", "props": {"h": 10}},
            {"op": "create", "id": 3, "type": "rect", "props": {"h": 10}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1},
            {"op": "insert", "parent": 0, "child": 1, "index": 0}
        ]));
        assert_eq!((rect(&s, 2).x, rect(&s, 2).y, rect(&s, 3).y), (3.0, 8.0, 34.0));
    }

    #[test]
    fn the_caret_and_selection_follow_the_font_weight() {
        let mut l = Layout::new(crate::fonts::ui_only());
        let normal = Font::default();
        let bold = Font { regular: 600, ..Font::default() };
        let (at_400, _, _) = l.caret_at(1, "harbour", &normal, None, 7);
        let (at_600, _, _) = l.caret_at(1, "harbour", &bold, None, 7);
        assert!(at_600 > at_400, "{at_600} after {at_400}");
        let mut drawn = shaped_buffer(&mut l.fonts, "harbour", &bold);
        let (width, _) = wrapped_size(&mut l.fonts, &mut drawn, &bold, None);
        assert!((at_600 - width).abs() <= 1.0, "{at_600} at the end of {width}");
        let selected = l.selection_rects(1, "harbour", &bold, None, 0, 7);
        assert!((selected[0].w - at_600).abs() <= 1.0, "{selected:?}");
        assert_eq!(l.index_at(1, "harbour", &bold, None, at_600 - 0.5, 5.0), 7);
    }
}
