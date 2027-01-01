//! Editing a canvas's objects (`edit`): selecting them, dragging them and their
//! handles, and the same from the keyboard. The geometry is `crate::objects`.
//!
//! While something's dragged the compositor overrides its props, so it follows
//! the pointer whatever the app is doing. When it's let go the app hears one
//! `edit` event with what changed, and answers by setting those props itself:
//! once they agree, or after [`EDIT_SETTLE`], the overrides go. So the app's
//! document is always what counts, and each `edit` event is one step to undo.

use kurbo::Point;

use super::focus::untransformed;
use super::*;
use crate::objects::{self, Frame, Handle, Node, Options, Pose, Targets};
use crate::paths::Geometry;
use crate::scene::Placed;
use crate::transform::Affine;

/// How often a `live` canvas's app hears where things are during a drag.
const LIVE: Duration = Duration::from_millis(50);
/// How long an edit's result stays while the app answers. Longer than a drop
/// waits, as an app may keep its document in the database.
const EDIT_SETTLE: Duration = Duration::from_millis(600);
/// How quickly a second click on a path opens it to edit its points.
const DOUBLE: Duration = Duration::from_millis(400);

/// An object being edited: where it was, and what its space is.
#[derive(Debug, Clone)]
struct Held {
    name: String,
    node: NodeId,
    pose: Pose,
    at: Placed,
    /// From its parent's space to the document.
    doc: Affine,
}

/// What a drag on a canvas has hold of.
#[derive(Debug, Clone)]
enum Grab {
    /// What's selected, moved.
    Objects,
    /// A handle of the box round it.
    Handle(Handle),
    /// Point `node` of the path node `path`, in object `name`: its shape as it was,
    /// and what maps that onto the document.
    Point { name: String, path: NodeId, was: std::sync::Arc<Geometry>, node: Node, map: Affine },
}

/// A press on a canvas being edited, and the drag it becomes.
#[derive(Debug, Clone)]
pub(super) struct CanvasDrag {
    pub canvas: NodeId,
    grab: Grab,
    /// Where the pointer went down, on screen and in the document.
    from: (f32, f32),
    start: (f32, f32),
    held: Vec<Held>,
    /// The box round what's held, in the document.
    bounds: Rect,
    targets: Targets,
    /// Moved far enough to be a drag.
    pub active: bool,
    /// What it does if it's let go without a drag.
    click: Option<Click>,
    /// It's a copy that moves (`duplicate`), and these stand where what's held was.
    copy: bool,
    stand_ins: Vec<NodeId>,
    told: Option<Instant>,
}

/// What a press on an object that's selected already does, unless it's dragged.
#[derive(Debug, Clone)]
enum Click {
    /// Of several, it's the only one.
    Alone(String),
    /// It's no longer selected.
    Remove(String),
}

/// What a change was made by, as the app hears it.
fn how(grab: &Grab) -> &'static str {
    match grab {
        Grab::Objects => "move",
        Grab::Handle(Handle::Turn) => "rotate",
        Grab::Handle(Handle::Scale(..)) => "scale",
        Grab::Point { .. } => "points",
    }
}

impl Desktop {
    pub(super) fn edits(&self, canvas: NodeId) -> Option<Options> {
        Options::of(&self.scene.node(canvas).filter(|n| n.kind == NodeKind::Canvas)?.props)
    }

    /// The canvas being edited under (`x`, `y`) in `root`, if nothing's over it: a
    /// toolbar floating on it still works.
    pub(super) fn editing_at(&self, root: NodeId, x: f32, y: f32) -> Option<NodeId> {
        self.canvas_at(root, x, y, |n| self.edits(n).is_some())
    }

    /// Whether canvas `canvas` has the hand tool (`pan`): a drag on it moves its view.
    pub(super) fn pans(&self, canvas: NodeId) -> bool {
        self.kind(canvas) == Some(NodeKind::Canvas) && self.prop(canvas, "pan") == Some(&Value::Bool(true))
    }

    /// The canvas with the hand tool under (`x`, `y`) in `root`, if nothing's over it.
    pub(super) fn panning_at(&self, root: NodeId, x: f32, y: f32) -> Option<NodeId> {
        self.canvas_at(root, x, y, |n| self.pans(n))
    }

    fn canvas_at(&self, root: NodeId, x: f32, y: f32, is: impl Fn(NodeId) -> bool) -> Option<NodeId> {
        if self.on_typed_in(x, y) {
            return None;
        }
        'under: for (id, rect, clip, xf) in self.scene.paint_order_at(root, x, y).into_iter().rev() {
            let (px, py) = untransformed(&xf, x, y);
            if !rect.intersect(&clip).contains(px, py) {
                continue;
            }
            let mut at = Some(id);
            while let Some(n) = at.filter(|&n| n != root) {
                if is(n) {
                    if self.takes_press(n, x, y) {
                        return Some(n);
                    }
                    // Nothing of its is there: on to what's under it.
                    continue 'under;
                }
                at = self.scene.parent(n);
            }
            // What only holds other things, and has no look of its own, isn't over it.
            let holds = matches!(
                self.kind(id),
                Some(NodeKind::Group | NodeKind::Vstack | NodeKind::Hstack | NodeKind::Grid)
            );
            if !holds || self.scene.style(id).has_background() {
                return None;
            }
        }
        None
    }

    /// The object on canvas `canvas` drawn at (`x`, `y`), topmost first: by its
    /// true shape, or within a few pixels of a line. It's the outermost named one,
    /// so what's in a group is picked as the group.
    pub(super) fn object_at(&self, canvas: NodeId, x: f32, y: f32) -> Option<(String, NodeId)> {
        // The nearest shape within reach, if none is right under the pointer.
        [0.0, objects::SLOP].into_iter().find_map(|slop| {
            let mut at = self.scene.paint_order_at(canvas, x, y).into_iter().rev();
            at.find_map(|(id, rect, clip, xf)| {
                let holds = matches!(
                    self.kind(id),
                    Some(NodeKind::Canvas | NodeKind::Group | NodeKind::Vstack | NodeKind::Hstack)
                );
                if holds && !(id != canvas && self.scene.style(id).has_background()) {
                    return None;
                }
                let (px, py) = untransformed(&xf, x, y);
                let reach = slop / xf.stretch().0.max(1e-6);
                if !clip.contains(px, py) || !rect.expand(reach).contains(px, py) {
                    // A path draws where its data says, which may be out of its box.
                    if self.kind(id) != Some(NodeKind::Path) || !clip.contains(px, py) {
                        return None;
                    }
                }
                if !self.scene.on_shape(id, x, y, slop) || self.scene.clipped_out(id, x, y) {
                    return None;
                }
                let mut found = None;
                let mut n = Some(id);
                while let Some(i) = n.filter(|&i| i != canvas) {
                    if let Some(name) = self.prop(i, "object").and_then(Value::as_str) {
                        found = Some((name.to_owned(), i));
                    }
                    n = self.scene.parent(i);
                }
                found
            })
        })
    }

    /// The object text area `node` holds the words of, and the canvas being edited
    /// that it's on.
    pub(super) fn words_of(&self, node: NodeId) -> Option<(NodeId, String)> {
        self.kind(node).filter(|k| *k == NodeKind::TextArea)?;
        let mut found = None;
        let mut at = self.scene.parent(node);
        while let Some(n) = at {
            if self.edits(n).is_some() {
                return found.map(|name| (n, name));
            }
            if let Some(name) = self.prop(n, "object").and_then(Value::as_str) {
                found = Some(name.to_owned());
            }
            at = self.scene.parent(n);
        }
        None
    }

    /// The text area with the words of `object`, if it holds any.
    fn words_in(&self, object: NodeId) -> Option<NodeId> {
        let mut nodes = vec![object];
        while let Some(id) = nodes.pop() {
            if self.kind(id) == Some(NodeKind::TextArea) {
                return Some(id);
            }
            nodes.extend(self.scene.node(id)?.children.iter().rev());
        }
        None
    }

    /// Whether (`x`, `y`) is in the words of an object being typed in, for them to take
    /// the press: not on a handle, nor on what's drawn over them.
    fn on_typed_in(&self, x: f32, y: f32) -> bool {
        let Some(node) = self.focus else { return false };
        let Some((canvas, name)) = self.words_of(node) else { return false };
        let Some(at) = self.scene.placed(node) else { return false };
        let (px, py) = untransformed(&at.through(), x, y);
        at.rect.contains(px, py)
            && !self.on_handle(canvas, x, y)
            && self.object_at(canvas, x, y).is_some_and(|(n, _)| n == name)
    }

    /// Type in the words of `object` on `canvas`: at (`x`, `y`), or after the last. False
    /// if it has none.
    fn open_words(&mut self, object: NodeId, at: Option<(f32, f32)>) -> bool {
        let Some(node) = self.words_in(object) else { return false };
        if let Some((x, y)) = at
            && let Some(placed) = self.scene.placed(node)
        {
            let (px, py) = untransformed(&placed.through(), x, y);
            self.press_text(node, placed.rect, px, py);
            return true;
        }
        let end = self.text_value(node).chars().count();
        self.set_focus(Some(node));
        self.edit(node, |e| {
            e.select_range(end, end);
            None
        });
        true
    }

    /// The words of object `name` on `canvas` are typed in now, or none are. The app
    /// hears, if that's news. (The keyboard may go to a toolbar meanwhile.)
    pub(super) fn tell_typing(&mut self, canvas: NodeId, name: Option<&str>) {
        let was = self.prop(canvas, "_typing").and_then(Value::as_str).map(str::to_owned);
        if was.as_deref() != name {
            // Those closed have nothing selected in them.
            let closed = was.and_then(|w| self.scene.object_named(canvas, &w));
            if let Some(words) = closed.and_then(|id| self.words_in(id)) {
                self.edit(words, |e| {
                    e.select_range(e.caret(), e.caret());
                    None
                });
            }
            self.set(canvas, json!({"_typing": name}));
            self.event(canvas, "typing", json!({"object": name}));
        }
    }

    /// Select the object `node` has the words of, as the focus goes to them.
    pub(super) fn enter_words(&mut self, node: NodeId) {
        let Some((canvas, name)) = self.words_of(node) else { return };
        self.select_objects(canvas, vec![name.clone()]);
        self.tell_typing(canvas, Some(&name));
    }

    /// Escape in the words of an object: the object is what's selected again. False if
    /// `node` is none.
    pub(super) fn leave_words(&mut self, node: NodeId) -> bool {
        let Some((canvas, _)) = self.words_of(node) else { return false };
        self.set_focus(Some(canvas));
        true
    }

    /// From canvas `canvas`'s document to the screen.
    fn document(&self, canvas: NodeId) -> Option<Affine> {
        Some(objects::document(&self.scene.node(canvas)?.props, &self.scene.placed(canvas)?))
    }

    /// What's selected on `canvas`, as it is now.
    fn held(&self, canvas: NodeId) -> Vec<Held> {
        let Some(back) = self.document(canvas).and_then(|d| d.inverse()) else { return Vec::new() };
        let held = |(name, node)| {
            let (pose, at) = self.scene.pose(node)?;
            Some(Held { name, node, pose, at, doc: at.outer.then(&back) })
        };
        self.scene.selected_objects(canvas).into_iter().filter_map(held).collect()
    }

    /// The box and handles of what's selected on `canvas`, on screen.
    fn selection_frame(&self, canvas: NodeId) -> Option<(Frame, Vec<Handle>)> {
        let held = self.held(canvas);
        let corners = |h: &Held| h.pose.corners().map(|(x, y)| h.at.outer.apply(x, y));
        let turns = held.iter().all(|h| h.pose.group);
        let frame = match &held[..] {
            [] => return None,
            [one] => Frame(corners(one)),
            _ => Frame::upright(objects::bounds(held.iter().flat_map(corners))),
        };
        Some((frame, frame.handles(turns, held.len() > 1)))
    }

    /// The handle of what's selected on `canvas` at (`x`, `y`), and its box.
    fn handle_at(&self, canvas: NodeId, x: f32, y: f32) -> Option<(Handle, Frame)> {
        if self.scene.points_object(canvas).is_some() {
            return None;
        }
        let (frame, handles) = self.selection_frame(canvas)?;
        Some((frame.hit(&handles, x, y)?, frame))
    }

    /// Whether (`x`, `y`) is on a handle of what's selected on `canvas`.
    pub(super) fn on_handle(&self, canvas: NodeId, x: f32, y: f32) -> bool {
        self.handle_at(canvas, x, y).is_some()
    }

    /// The cursor over canvas `canvas` at (`x`, `y`): a handle's, by which way it goes.
    pub(super) fn canvas_cursor(&self, canvas: NodeId, x: f32, y: f32) -> Shape {
        match self.handle_at(canvas, x, y) {
            Some((h @ Handle::Scale(..), frame)) => {
                let eighth = (frame.bearing(h).rem_euclid(180.0) / 45.0).round() as u32 % 4;
                [Shape::ResizeEw, Shape::ResizeNwse, Shape::ResizeNs, Shape::ResizeNesw][eighth as usize]
            }
            _ => Shape::Arrow,
        }
    }

    /// Select `names` on `canvas`, and tell its app if that's a change.
    fn select_objects(&mut self, canvas: NodeId, names: Vec<String>) {
        let now: Vec<String> = self.scene.selected_objects(canvas).into_iter().map(|(n, _)| n).collect();
        if now == names {
            return;
        }
        // Of what's on a document's pages, what's behind the words or in front.
        if let Some(area) = self.scene.on_document(canvas).filter(|_| !names.is_empty()) {
            for c in self.canvases_on(area).into_iter().filter(|&c| c != canvas) {
                self.select_objects(c, Vec::new());
            }
        }
        self.set(canvas, json!({"_selected": names}));
        self.apps.reported(canvas, json!(names));
        self.event(canvas, "objects", json!({"selected": names}));
        self.tell_typing(canvas, None);
        self.tell_places(canvas);
    }

    /// Select nothing on the pages of text area `node`'s document.
    pub(super) fn leave_things(&mut self, node: NodeId) {
        for c in self.canvases_on(node) {
            self.select_objects(c, Vec::new());
            self.tell_typing(c, None);
        }
    }

    /// Edit the points of the object named `name` on `canvas`, or stop.
    fn show_points(&mut self, canvas: NodeId, name: Option<String>) {
        if self.scene.points_object(canvas).map(|(n, _)| n) == name {
            return;
        }
        self.set(canvas, json!({"_points": name, "_point": Value::Null}));
        self.apps.reported(canvas, json!(name));
        self.event(canvas, "points", json!({"object": name}));
    }

    /// The path whose points `canvas` shows, and what maps it onto the screen.
    fn points_shape(&self, canvas: NodeId) -> Option<(String, NodeId, std::sync::Arc<Geometry>, Affine)> {
        let (name, object) = self.scene.points_object(canvas)?;
        let (path, shape, map) = self.scene.shape_of(object)?;
        Some((name, path, shape, map))
    }

    /// The point of the path being edited on `canvas` at (`x`, `y`): one of those
    /// shown, a control point first, as it can be over its curve's end.
    fn point_at(&self, canvas: NodeId, x: f32, y: f32) -> Option<(usize, Grab)> {
        let (name, path, was, map) = self.points_shape(canvas)?;
        let nodes = objects::nodes(&was.path);
        let picked = self.prop(canvas, "_point").and_then(Value::as_u64).and_then(|i| nodes.get(i as usize));
        let arms = picked.map(|n| objects::shown_arms(&was.path, n)).unwrap_or_default();
        let shown = |n: &Node| n.on_curve() || arms.iter().any(|(a, _)| (a.el, a.part) == (n.el, n.part));
        let far = |n: &Node| {
            let (px, py) = map.apply(n.at.x as f32, n.at.y as f32);
            (px - x).hypot(py - y)
        };
        let (i, node) =
            nodes.iter().enumerate().filter(|(_, n)| shown(n) && far(n) <= objects::REACH).min_by(
                |(_, a), (_, b)| (a.on_curve(), far(a)).partial_cmp(&(b.on_curve(), far(b))).expect("finite"),
            )?;
        let node = *node;
        let map = map.then(&self.document(canvas)?.inverse()?);
        Some((i, Grab::Point { name, path, was, node, map }))
    }

    /// Press at (`x`, `y`) on canvas `canvas`: takes a point or handle, selects what's
    /// there (`add-to-selection` adds or takes away), or on nothing, selects nothing.
    pub(super) fn press_canvas(&mut self, canvas: NodeId, x: f32, y: f32) {
        self.set_focus(Some(canvas));
        let add = self.pointer_mods().add_to_selection;
        let again = self.object_click.take();
        if let Some((i, grab)) = self.point_at(canvas, x, y) {
            self.set(canvas, json!({"_point": i}));
            self.hold(canvas, grab, x, y, None);
            return;
        }
        if let Some((h, _)) = self.handle_at(canvas, x, y) {
            self.hold(canvas, Grab::Handle(h), x, y, None);
            return;
        }
        let hit = self.object_at(canvas, x, y);
        if let Some((name, _)) = self.scene.points_object(canvas) {
            // On the path itself, no point; elsewhere, that's done with.
            if hit.as_ref().is_some_and(|(n, _)| *n == name) {
                self.set(canvas, json!({"_point": Value::Null}));
                return;
            }
            self.show_points(canvas, None);
        }
        let mut names: Vec<String> =
            self.scene.selected_objects(canvas).into_iter().map(|(n, _)| n).collect();
        let Some((name, node)) = hit else {
            if !add {
                self.select_objects(canvas, Vec::new());
            }
            return;
        };
        if again.is_some_and(|(n, when)| n == node && when.elapsed() <= DOUBLE)
            && self.words_in(node).is_some()
        {
            self.open_words(node, Some((x, y)));
            return;
        }
        if again.is_some_and(|(n, when)| n == node && when.elapsed() <= DOUBLE)
            && self.scene.shape_of(node).is_some()
        {
            self.select_objects(canvas, vec![name.clone()]);
            self.show_points(canvas, Some(name));
            return;
        }
        self.object_click = Some((node, Instant::now()));
        let selected = names.contains(&name);
        let mut click = None;
        match (add, selected) {
            // Once it's let go: the same key may constrain a drag.
            (true, true) => click = Some(Click::Remove(name)),
            (true, false) => {
                names.push(name);
                self.select_objects(canvas, names);
            }
            (false, true) => click = (names.len() > 1).then_some(Click::Alone(name)),
            (false, false) => self.select_objects(canvas, vec![name]),
        }
        self.hold(canvas, Grab::Objects, x, y, click);
    }

    /// Hold `grab` from (`x`, `y`), to drag it if the pointer moves.
    fn hold(&mut self, canvas: NodeId, grab: Grab, x: f32, y: f32, click: Option<Click>) {
        if let Some(d) = self.held_from(canvas, grab, (x, y), click) {
            self.drag = Some(Drag::Canvas(Box::new(d)));
        }
    }

    fn held_from(
        &self,
        canvas: NodeId,
        grab: Grab,
        from: (f32, f32),
        click: Option<Click>,
    ) -> Option<CanvasDrag> {
        let options = self.edits(canvas)?;
        let back = self.document(canvas)?.inverse()?;
        let held = self.held(canvas);
        let corners = |h: &Held| h.pose.corners().map(|(x, y)| h.doc.apply(x, y));
        let bounds = objects::bounds(held.iter().flat_map(corners));
        let mine: HashSet<NodeId> = match &grab {
            Grab::Point { .. } => self.scene.points_object(canvas).into_iter().map(|(_, n)| n).collect(),
            _ => held.iter().map(|h| h.node).collect(),
        };
        // The other objects in view, by the boxes they show.
        let mut others = Vec::new();
        if options.snap {
            // With what's behind a document's words, or in front, and its pages.
            let area = self.scene.on_document(canvas);
            if let Some(flow) = area.and_then(|a| self.layout.flow(a)) {
                let pages = (0..flow.pages()).filter_map(|i| flow.sheet(i));
                others.extend(pages.flat_map(|(paper, text)| [paper, text]));
            }
            for (id, _, _, _) in self.scene.paint_order_through(area.unwrap_or(canvas)) {
                if mine.contains(&id) || self.prop(id, "object").is_none() {
                    continue;
                }
                let Some((pose, at)) = self.scene.pose(id) else { continue };
                let doc = at.outer.then(&back);
                others.push(objects::bounds(pose.corners().map(|(x, y)| doc.apply(x, y))));
            }
        }
        Some(CanvasDrag {
            canvas,
            grab,
            from,
            start: back.apply(from.0, from.1),
            held,
            bounds,
            targets: Targets::new(&options, others),
            active: false,
            click,
            copy: false,
            stand_ins: Vec::new(),
            told: None,
        })
    }

    /// The pointer moved to (`x`, `y`) holding `d`.
    pub(super) fn drag_canvas(&mut self, mut d: CanvasDrag, x: f32, y: f32) -> Option<CanvasDrag> {
        if !d.active {
            if (x - d.from.0).hypot(y - d.from.1) <= objects::START {
                return Some(d);
            }
            d.active = true;
            self.object_click = None;
        }
        let gone = d.held.iter().any(|h| self.scene.node(h.node).is_none());
        let Some(doc) = self.document(d.canvas).filter(|_| !gone) else {
            self.let_go(d);
            return None;
        };
        let to = doc.inverse()?.apply(x, y);
        let mods = self.pointer_mods();
        // Mod or Sys held, nothing snaps.
        let reach =
            if self.command_held(self.seat.mods()) { 0.0 } else { objects::SNAP / doc.stretch().1.max(1e-6) };
        let (changes, snapped) = self.dragged(&d, to, mods.constrain, reach);
        let line = json!([snapped.0, snapped.1]);
        let line = if snapped == (None, None) { Value::Null } else { line };
        if self.prop(d.canvas, "_snap").unwrap_or(&Value::Null) != &line {
            self.set(d.canvas, json!({"_snap": line}));
        }
        d.copy = mods.duplicate && matches!(d.grab, Grab::Objects);
        if !d.copy {
            self.remove_stand_ins(&mut d.stand_ins);
        } else if d.stand_ins.is_empty() {
            d.stand_ins = self.stand_ins(&d.held);
        }
        self.show_changes(&changes);
        let now = Instant::now();
        if self.edits(d.canvas).is_some_and(|o| o.live) && d.told.is_none_or(|t| now - t >= LIVE) {
            d.told = Some(now);
            self.tell_edit(d.canvas, "move", how(&d.grab), d.copy, &changes);
        }
        Some(d)
    }

    /// What dragging `d` to document point `to` does: each object's name, the node
    /// that changes, and its new props (none if it's back where it was); and the
    /// lines snapped to. `constrain` keeps to one way, a shape or steps of a turn.
    fn dragged(
        &self,
        d: &CanvasDrag,
        to: (f32, f32),
        constrain: bool,
        reach: f32,
    ) -> (Vec<Change>, (Option<f32>, Option<f32>)) {
        let (mut dx, mut dy) = (to.0 - d.start.0, to.1 - d.start.1);
        let (b, t) = (d.bounds, &d.targets);
        let snap = |at: &[f32], lines: &[f32]| {
            (reach > 0.0).then(|| objects::snap(at, lines, t.grid, reach)).flatten()
        };
        let mut lines = (None, None);
        let pose = |now: Pose, h: &Held| Change {
            name: h.name.clone(),
            node: h.node,
            props: now.changes(&h.pose, h.at.corner),
        };
        let changes = match &d.grab {
            Grab::Objects => {
                // Constrained, straight across or down, whichever's further.
                let (mut across, mut down) = (true, true);
                if constrain {
                    if dx.abs() >= dy.abs() {
                        (dy, down) = (0.0, false);
                    } else {
                        (dx, across) = (0.0, false);
                    }
                }
                let places = |at: f32, size: f32| [at, at + size / 2.0, at + size];
                if let Some((by, line)) = across.then(|| snap(&places(b.x + dx, b.w), &t.x)).flatten() {
                    dx += by;
                    lines.0 = Some(line);
                }
                if let Some((by, line)) = down.then(|| snap(&places(b.y + dy, b.h), &t.y)).flatten() {
                    dy += by;
                    lines.1 = Some(line);
                }
                d.held.iter().map(|h| pose(h.moved(dx, dy), h)).collect()
            }
            Grab::Handle(Handle::Turn) => {
                let c = (b.x + b.w / 2.0, b.y + b.h / 2.0);
                let c = match &d.held[..] {
                    [one] => one.doc.apply(one.pose.centre().0, one.pose.centre().1),
                    _ => c,
                };
                let bearing = |p: (f32, f32)| (p.1 - c.1).atan2(p.0 - c.0).to_degrees();
                let mut by = bearing(to) - bearing(d.start);
                if constrain {
                    // To a multiple of the step, for one; by one, for several.
                    let was = if let [one] = &d.held[..] { one.pose.turn } else { 0.0 };
                    by = ((was + by) / objects::TURN_STEP).round() * objects::TURN_STEP - was;
                }
                d.held.iter().map(|h| pose(h.turned(c, by), h)).collect()
            }
            Grab::Handle(Handle::Scale(hx, hy)) => {
                let frame = match &d.held[..] {
                    [one] => Frame(one.pose.corners().map(|(x, y)| one.doc.apply(x, y))),
                    _ => Frame::upright(b),
                };
                let grabbed = frame.handle(Handle::Scale(*hx, *hy));
                let mut p = (grabbed.0 + dx, grabbed.1 + dy);
                // An upright box's sides snap; a turned one's aren't along the lines.
                let upright = (frame.0[0].1 - frame.0[1].1).abs() < 1e-3;
                if upright
                    && *hx != 0
                    && let Some((by, line)) = snap(&[p.0], &t.x)
                {
                    p.0 += by;
                    lines.0 = Some(line);
                }
                if upright
                    && *hy != 0
                    && let Some((by, line)) = snap(&[p.1], &t.y)
                {
                    p.1 += by;
                    lines.1 = Some(line);
                }
                if let [one] = &d.held[..] {
                    let to = one.doc.inverse().map_or(p, |i| i.apply(p.0, p.1));
                    // Some keep their shape unless it's asked not to, as a picture does.
                    let keeps = self.prop(one.node, "keep_shape") == Some(&Value::Bool(true));
                    vec![pose(objects::scaled(&one.pose, (*hx, *hy), to, constrain != keeps), one)]
                } else {
                    // Several keep their shapes: by how far along the box's diagonal it went.
                    let far = frame.handle(Handle::Scale(-hx, -hy));
                    let (vx, vy) = (grabbed.0 - far.0, grabbed.1 - far.1);
                    let k = ((p.0 - far.0) * vx + (p.1 - far.1) * vy) / (vx * vx + vy * vy).max(1e-6);
                    let k = k.max(0.02);
                    d.held.iter().map(|h| pose(h.scaled(far, k), h)).collect()
                }
            }
            Grab::Point { name, path, was, node, map } => {
                let at = map.apply(node.at.x as f32, node.at.y as f32);
                let mut p = (at.0 + dx, at.1 + dy);
                if let Some((by, line)) = snap(&[p.0], &t.x) {
                    p.0 += by;
                    lines.0 = Some(line);
                }
                if let Some((by, line)) = snap(&[p.1], &t.y) {
                    p.1 += by;
                    lines.1 = Some(line);
                }
                let (px, py) = map.inverse().map_or((0.0, 0.0), |i| i.apply(p.0, p.1));
                let shape = objects::reshaped(&was.path, node, Point::new(px.into(), py.into()));
                let d = objects::to_svg(&shape);
                vec![Change { name: name.clone(), node: *path, props: props(json!({"d": d})) }]
            }
        };
        (changes, lines)
    }

    /// Show `changes`, over the app's own props.
    fn show_changes(&mut self, changes: &[Change]) {
        for c in changes {
            // Back where it was, what an earlier movement changed goes back too.
            let back: Vec<String> = objects::PROPS
                .iter()
                .filter(|k| {
                    !c.props.contains_key(**k)
                        && self.scene.overridden(c.node).is_some_and(|o| o.contains_key(**k))
                })
                .map(|k| (*k).to_owned())
                .collect();
            if !back.is_empty() {
                self.scene.reset_overrides(c.node, &back);
            }
            let mut p = c.props.clone();
            if self.prop(c.node, "transition").is_some_and(|t| t != &json!({})) {
                p.insert("transition".into(), json!({}));
            }
            if !p.is_empty() {
                self.scene.override_props(c.node, p);
            }
        }
    }

    /// Tell `canvas`'s app what an edit changed, or (`copy`) where copies go.
    fn tell_edit(&mut self, canvas: NodeId, phase: &str, by: &str, copy: bool, changes: &[Change]) {
        let list: Vec<Value> = changes
            .iter()
            .filter(|c| !c.props.is_empty())
            .map(|c| {
                let mut v = c.props.clone();
                v.insert("object".into(), json!(c.name));
                if let Some(on) = self.place_on(canvas, c.node) {
                    v.insert("on".into(), on);
                }
                Value::Object(v)
            })
            .collect();
        if phase == "end" && list.is_empty() {
            return;
        }
        let mut value = json!({"phase": phase, "by": by, "changes": list});
        if copy {
            value["duplicate"] = json!(true);
        }
        self.event(canvas, "edit", value);
    }

    /// Let go of `d` at (`x`, `y`).
    pub(super) fn drop_canvas(&mut self, d: CanvasDrag) {
        if !d.active {
            match d.click {
                Some(Click::Alone(name)) => self.select_objects(d.canvas, vec![name]),
                Some(Click::Remove(name)) => {
                    let now = self.scene.selected_objects(d.canvas).into_iter().map(|(n, _)| n);
                    let left = now.filter(|n| *n != name).collect();
                    self.select_objects(d.canvas, left);
                }
                None => {}
            }
            return;
        }
        // Where the last movement put them, which is what's shown.
        let nodes: Vec<(String, NodeId)> = match &d.grab {
            Grab::Point { name, path, .. } => vec![(name.clone(), *path)],
            _ => d.held.iter().map(|h| (h.name.clone(), h.node)).collect(),
        };
        let shown = |(name, node): (String, NodeId)| {
            let own = self.scene.overridden(node)?;
            let now = &self.scene.node(node)?.props;
            let changed = objects::PROPS.iter().filter(|k| own.contains_key(**k));
            let props = changed.filter_map(|k| Some(((*k).to_owned(), now.get(*k)?.clone()))).collect();
            Some(Change { name, node, props })
        };
        let changes: Vec<Change> = nodes.into_iter().filter_map(shown).collect();
        if self.scene.node(d.canvas).is_some() {
            self.set(d.canvas, json!({"_snap": Value::Null}));
            self.tell_edit(d.canvas, "end", how(&d.grab), d.copy, &changes);
        }
        self.settle_edit(d.canvas, changes, d.stand_ins);
        self.hover();
    }

    /// Keep `changes` shown until the app's props say the same; or, of a copy (with
    /// `stand_ins`), until the app next answers, as what was copied stays as it was.
    fn settle_edit(&mut self, canvas: NodeId, changes: Vec<Change>, mut stand_ins: Vec<NodeId>) {
        let moved = changes.iter().any(|c| !c.props.is_empty());
        let nodes = changes.into_iter().map(|c| c.node).collect();
        let copy = !stand_ins.is_empty();
        match self.apps.app_node(canvas) {
            Some((window, _)) if moved || !copy => {
                let until = Instant::now() + EDIT_SETTLE;
                self.settling = Some(Settling { window, nodes, until, agree: !copy, stand_ins });
            }
            _ if copy => self.end_copy(nodes, &mut stand_ins),
            _ => self.put_down(nodes),
        }
    }

    /// Draw what's `held` where it was as well, under itself: it's the copy that's
    /// dragged. Returns the nodes made.
    fn stand_ins(&mut self, held: &[Held]) -> Vec<NodeId> {
        held.iter().filter_map(|h| self.stand_in(h.node)).collect()
    }

    fn stand_in(&mut self, of: NodeId) -> Option<NodeId> {
        let parent = self.scene.parent(of)?;
        let index = self.scene.node(parent)?.children.iter().position(|&c| c == of)?;
        let child = self.picture(of)?;
        self.scene.apply(SceneOp::Insert { parent, child, index });
        Some(child)
    }

    /// A copy of `of` and all in it, as its app has it.
    fn picture(&mut self, of: NodeId) -> Option<NodeId> {
        let node = self.scene.node(of)?;
        let (kind, children, mut props) = (node.kind, node.children.clone(), node.props.clone());
        for (k, own) in self.scene.overridden(of).into_iter().flatten() {
            props.insert(k.clone(), own.clone());
        }
        // Nothing to pick, and none of its own for what the app gave none.
        props.retain(|k, v| k != "object" && !v.is_null());
        let id = self.apps.stand_in(of);
        self.scene.apply(SceneOp::Create { id, kind, props });
        for child in children {
            if let Some(child) = self.picture(child) {
                let index = self.scene.node(id)?.children.len();
                self.scene.apply(SceneOp::Insert { parent: id, child, index });
            }
        }
        Some(id)
    }

    fn remove_stand_ins(&mut self, stand_ins: &mut Vec<NodeId>) {
        for id in stand_ins.drain(..) {
            if self.scene.node(id).is_some() {
                self.scene.apply(SceneOp::Destroy { id });
            }
        }
    }

    /// `nodes`, a copy of which was dragged, are where they were, at once: they
    /// never seemed to leave.
    pub(super) fn end_copy(&mut self, nodes: Vec<NodeId>, stand_ins: &mut Vec<NodeId>) {
        self.remove_stand_ins(stand_ins);
        for &n in &nodes {
            self.scene.reset_overrides(n, &objects::PROPS.map(str::to_owned));
        }
        self.put_down(nodes);
    }

    /// Take the stand-ins out of `window`, whose app is about to change its nodes.
    /// Whether a drag there wants them back after.
    pub(super) fn lift_stand_ins(&mut self, window: u64) -> bool {
        if let Some(mut s) = self.settling.take() {
            if s.window == window && !s.stand_ins.is_empty() {
                self.end_copy(std::mem::take(&mut s.nodes), &mut s.stand_ins);
            } else {
                self.settling = Some(s);
            }
        }
        let theirs = |d: &CanvasDrag| self.apps.app_node(d.canvas).is_some_and(|(w, _)| w == window);
        let mut lifted = match &mut self.drag {
            Some(Drag::Canvas(d)) if !d.stand_ins.is_empty() && theirs(d) => std::mem::take(&mut d.stand_ins),
            _ => return false,
        };
        self.remove_stand_ins(&mut lifted);
        true
    }

    /// Whether the app's own props are now what's shown over them on `nodes`.
    pub(super) fn agreed(&self, nodes: &[NodeId]) -> bool {
        let same = |a: &Value, b: Option<&Value>| match (a.as_f64(), b.and_then(Value::as_f64)) {
            (Some(a), Some(b)) => (a - b).abs() < 1e-3,
            _ => Some(a) == b,
        };
        nodes.iter().all(|&n| {
            let (Some(own), Some(now)) = (self.scene.overridden(n), self.scene.node(n)) else { return true };
            own.iter()
                .filter(|(k, _)| objects::PROPS.contains(&k.as_str()))
                .all(|(k, v)| same(v, now.props.get(k)))
        })
    }

    /// Put back what `d` moved: it's cancelled, or something in it is gone.
    fn let_go(&mut self, mut d: CanvasDrag) {
        let mut nodes: Vec<NodeId> = d.held.iter().map(|h| h.node).collect();
        if let Grab::Point { path, .. } = d.grab {
            nodes.push(path);
        }
        if d.copy {
            self.end_copy(nodes, &mut d.stand_ins);
        } else {
            self.put_down(nodes);
        }
        if self.scene.node(d.canvas).is_some() {
            self.set(d.canvas, json!({"_snap": Value::Null}));
        }
    }

    /// Escape, or the canvas went away: what's dragged is where it was.
    pub(super) fn cancel_canvas_drag(&mut self) {
        if let Some(Drag::Canvas(d)) = self.drag.take_if(|d| matches!(d, Drag::Canvas(_))) {
            let (canvas, by, told) = (d.canvas, how(&d.grab), d.told.is_some());
            self.let_go(*d);
            // An app that followed it hears it's back.
            if told && self.scene.node(canvas).is_some() {
                self.event(canvas, "edit", json!({"phase": "cancel", "by": by, "changes": []}));
            }
        }
    }

    /// Tab on canvas `canvas`: to the next object, or point of the path being
    /// edited. False past the last, for the focus to move on.
    pub(super) fn tab_on_canvas(&mut self, canvas: NodeId, back: bool) -> bool {
        let next = |at: Option<usize>, n: usize| match (at, back) {
            (None, false) => (n > 0).then_some(0),
            (None, true) => n.checked_sub(1),
            (Some(i), false) => Some(i + 1).filter(|i| *i < n),
            (Some(i), true) => i.checked_sub(1),
        };
        if let Some((_, _, shape, _)) = self.points_shape(canvas) {
            let n = objects::nodes(&shape.path).len().min(objects::MAX_POINTS);
            let at = self.prop(canvas, "_point").and_then(Value::as_u64).map(|i| i as usize);
            // Round and round, as Escape is the way out.
            let to = next(at, n).or_else(|| next(None, n));
            self.set(canvas, json!({"_point": to}));
            return true;
        }
        // The outermost named nodes, in the order they're drawn, in view or not.
        let mut names = Vec::new();
        let mut nodes: Vec<NodeId> = vec![canvas];
        while let Some(id) = nodes.pop() {
            let Some(n) = self.scene.node(id) else { continue };
            if n.props.get("hidden").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            match n.props.get("object").and_then(Value::as_str).filter(|_| id != canvas) {
                Some(name) => names.push(name.to_owned()),
                None => nodes.extend(n.children.iter().rev()),
            }
        }
        let last = self.scene.selected_objects(canvas).pop();
        let at = last.and_then(|(name, _)| names.iter().position(|n| *n == name));
        match next(at, names.len()) {
            Some(i) => {
                self.select_objects(canvas, vec![names.swap_remove(i)]);
                self.show_selection(canvas);
                true
            }
            None => false,
        }
    }

    /// Scroll so that the caret of `node`, the words of an object on a document's pages,
    /// can be seen: it's at `caret` (x, y and height) in them.
    pub(super) fn show_words_caret(&mut self, node: NodeId, (x, y, h): (f32, f32, f32)) {
        let Some((canvas, _)) = self.words_of(node) else { return };
        let Some(area) = self.scene.on_document(canvas) else { return };
        // A new one may not be on its page yet.
        self.show_document(area);
        let (Some(at), Some(back)) =
            (self.scene.placed(node), self.document(canvas).and_then(|d| d.inverse()))
        else {
            return;
        };
        let to = at.through().then(&back);
        let ends = [y, y + h].map(|y| to.apply(at.rect.x + x, at.rect.y + y));
        self.scroll_document_to(canvas, area, objects::bounds(ends));
    }

    /// Scroll text area `area` so that `b`, on its `canvas`, can be seen.
    fn scroll_document_to(&mut self, canvas: NodeId, area: NodeId, b: Rect) {
        let Some(at) = self.scene.placed(canvas) else { return };
        let view = crate::canvas::view(&self.scene.node(canvas).expect("placed").props, at.rect.w, at.rect.h);
        let (top, room) = (view.y, at.rect.h / view.zoom);
        let by =
            if b.y < top { b.y - top } else { (b.y + b.h - top - room).clamp(0.0, (b.y - top).max(0.0)) };
        if by != 0.0 {
            let now = self.prop(area, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            self.set(area, json!({"_scroll": (now + by * view.zoom).max(0.0)}));
            self.show_document(area);
        }
    }

    /// Pan canvas `canvas` so what's selected can be seen, if it can't.
    fn show_selection(&mut self, canvas: NodeId) {
        let Some(at) = self.scene.placed(canvas) else { return };
        let held = self.held(canvas);
        let b = objects::bounds(held.iter().flat_map(|h| h.pose.corners().map(|(x, y)| h.doc.apply(x, y))));
        let view = crate::canvas::view(&self.scene.node(canvas).expect("placed").props, at.rect.w, at.rect.h);
        if let Some(area) = self.scene.on_document(canvas) {
            // The document scrolls, and it with it.
            return self.scroll_document_to(canvas, area, b);
        }
        let (w, h) = (at.rect.w / view.zoom, at.rect.h / view.zoom);
        let to = |at: f32, size: f32, from: f32, room: f32| {
            let shown = at >= from && at + size <= from + room;
            if shown || size > room { from } else { at + size / 2.0 - room / 2.0 }
        };
        let (x, y) = (to(b.x, b.w, view.x, w), to(b.y, b.h, view.y, h));
        self.move_canvas(canvas, at.rect, |v| crate::canvas::View { x, y, ..v });
    }

    /// A key on canvas `canvas`, being edited: whether it did anything.
    pub(super) fn canvas_key(&mut self, canvas: NodeId, key: Key, mods: Mods) -> bool {
        let Some(options) = self.edits(canvas) else { return false };
        // What was just copied is where it was, before anything's done to it.
        if self.settling.as_ref().is_some_and(|s| !s.stand_ins.is_empty()) {
            self.settle();
        }
        if mods.ctrl || mods.logo {
            return false;
        }
        let points = self.points_shape(canvas);
        let step = if options.grid > 0.0 { options.grid } else { 1.0 } * if mods.shift { 10.0 } else { 1.0 };
        let way = match key {
            Key::Left => Some((-1.0, 0.0)),
            Key::Right => Some((1.0, 0.0)),
            Key::Up => Some((0.0, -1.0)),
            Key::Down => Some((0.0, 1.0)),
            _ => None,
        };
        let turn = match key {
            Key::Char('[') => Some(-1.0),
            Key::Char(']') => Some(1.0),
            Key::Char('{') => Some(-objects::TURN_STEP),
            Key::Char('}') => Some(objects::TURN_STEP),
            _ => None,
        };
        match (key, points) {
            (Key::Escape, Some(_)) => {
                self.show_points(canvas, None);
                true
            }
            (Key::Escape, None) => {
                let any = !self.scene.selected_objects(canvas).is_empty();
                self.select_objects(canvas, Vec::new());
                // From a document's pages, back to its words.
                match self.scene.on_document(canvas) {
                    Some(area) => {
                        self.set_focus(Some(area));
                        true
                    }
                    None => any,
                }
            }
            (Key::Enter, None) if !mods.alt => {
                let one = self.scene.selected_objects(canvas);
                let [(name, node)] = &one[..] else { return false };
                if self.open_words(*node, None) {
                    return true;
                }
                let shape = self.scene.shape_of(*node).is_some();
                if shape {
                    self.show_points(canvas, Some(name.clone()));
                    self.set(canvas, json!({"_point": 0}));
                }
                shape
            }
            (_, Some((name, path, was, map))) => {
                let Some((wx, wy)) = way else { return false };
                let picked = self.prop(canvas, "_point").and_then(Value::as_u64);
                let node = picked.and_then(|i| objects::nodes(&was.path).get(i as usize).copied());
                let back = self.document(canvas).and_then(|d| d.inverse());
                let (Some(node), Some(back)) = (node, back) else { return true };
                let grab = Grab::Point { name, path, was, node, map: map.then(&back) };
                self.key_edit(canvas, grab, (wx * step, wy * step));
                true
            }
            (_, None) => {
                if self.scene.selected_objects(canvas).is_empty() {
                    return false;
                }
                match (way, turn) {
                    (Some((wx, wy)), _) if mods.alt => {
                        // Bigger or smaller, from the top left.
                        self.key_edit(canvas, Grab::Handle(Handle::Scale(1, 1)), (wx * step, wy * step));
                        true
                    }
                    (Some((wx, wy)), _) => {
                        self.key_edit(canvas, Grab::Objects, (wx * step, wy * step));
                        true
                    }
                    (_, Some(by)) => {
                        self.key_turn(canvas, by);
                        true
                    }
                    _ => false,
                }
            }
        }
    }

    /// Do from the keyboard what dragging `grab` by (`dx`, `dy`) in the document does.
    fn key_edit(&mut self, canvas: NodeId, grab: Grab, (dx, dy): (f32, f32)) {
        let Some(d) = self.held_from(canvas, grab, (0.0, 0.0), None) else { return };
        // Several scale together, along their box's diagonal.
        let several = matches!(d.grab, Grab::Handle(_)) && d.held.len() > 1;
        let (dx, dy) =
            if several { (dx + dy, (dx + dy) * d.bounds.h / d.bounds.w.max(1e-6)) } else { (dx, dy) };
        let to = (d.start.0 + dx, d.start.1 + dy);
        let (changes, _) = self.dragged(&d, to, false, 0.0);
        self.key_done(&d, changes);
    }

    /// Turn what's selected on `canvas` by `degrees`, if all of it can.
    fn key_turn(&mut self, canvas: NodeId, degrees: f32) {
        let Some(d) = self.held_from(canvas, Grab::Handle(Handle::Turn), (0.0, 0.0), None) else { return };
        if !d.held.iter().all(|h| h.pose.group) {
            return;
        }
        let c = match &d.held[..] {
            [one] => one.doc.apply(one.pose.centre().0, one.pose.centre().1),
            _ => (d.bounds.x + d.bounds.w / 2.0, d.bounds.y + d.bounds.h / 2.0),
        };
        let change = |h: &Held| Change {
            name: h.name.clone(),
            node: h.node,
            props: h.turned(c, degrees).changes(&h.pose, h.at.corner),
        };
        let changes = d.held.iter().map(change).collect();
        self.key_done(&d, changes);
    }

    /// Show what a key changed, over what's shown already (a key held down goes
    /// faster than an app may answer), and tell the app.
    fn key_done(&mut self, d: &CanvasDrag, changes: Vec<Change>) {
        for c in &changes {
            self.scene.override_props(c.node, c.props.clone());
        }
        self.tell_edit(d.canvas, "end", how(&d.grab), false, &changes);
        self.settle_edit(d.canvas, changes, Vec::new());
    }
}

/// What an edit does to one object: `node` is the object's, or the path's in it.
#[derive(Debug, Clone)]
struct Change {
    name: String,
    node: NodeId,
    props: Props,
}

impl Held {
    /// Moved by (`dx`, `dy`) in the document.
    fn moved(&self, dx: f32, dy: f32) -> Pose {
        let d = &self.doc;
        let by = Affine { e: 0.0, f: 0.0, ..*d }.inverse().map_or((0.0, 0.0), |i| i.apply(dx, dy));
        objects::moved(&self.pose, by.0, by.1)
    }

    fn point(&self, p: (f32, f32)) -> (f32, f32) {
        self.doc.inverse().map_or(p, |i| i.apply(p.0, p.1))
    }

    /// Turned about document point `about`.
    fn turned(&self, about: (f32, f32), degrees: f32) -> Pose {
        objects::turned(&self.pose, self.point(about), degrees)
    }

    /// Scaled about document point `about`.
    fn scaled(&self, about: (f32, f32), k: f32) -> Pose {
        objects::scaled_about(&self.pose, self.point(about), k)
    }
}
