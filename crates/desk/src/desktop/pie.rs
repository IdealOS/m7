//! The Apps menu as a pie menu, with the `desktop.pie_menu` setting on: a ring of
//! slices about the pointer, and for a slice with items of its own (a category of
//! apps), those in a second ring outside it. It's a [`Menu`] like any other, so
//! what's chosen acts as it does from the list; only where things are (see
//! [`crate::pie`]) and how the pointer and keys move in it are its own.
//!
//! Click a slice to choose it; or press the secondary button on the desktop, move
//! toward a slice (as far as you like) and let go. The middle does nothing: a
//! click there closes it.

use super::*;
use crate::pie::{GAP, HOLE, Ring};

/// Most slices a pie's first ring has before the apps in no category share one.
const MAX_SLICES: usize = 10;
/// The slice of the apps in no category, then.
const APPS_SLICE: &str = "Apps";
/// The height of a label, and of the icon over it in the first ring.
const LABEL: f32 = 18.0;
const ICON: f32 = 20.0;
/// Kept clear about a pie.
const MARGIN: f32 = 8.0;

/// A ring's labels, as wide and high as they are.
type Sizes = Vec<(f32, f32)>;

/// Where an open pie menu's parts are, and what the pointer or the keys are on.
/// Its open slice's items are the menu's [`Submenu`], whose `active` says one of
/// them is highlighted.
pub(super) struct Pie {
    centre: (f32, f32),
    ring: Ring,
    /// The first ring's labels, icons included.
    labels: Sizes,
    /// Each slice's own ring and labels, if it has items.
    pub(super) subs: Vec<Option<(Ring, Sizes)>>,
    /// The highlighted slice.
    hot: Option<usize>,
}

impl Desktop {
    /// Open the Apps menu's items as a pie: about the pointer at `at`, or under
    /// the Apps button (`under`), moved in from the screen's edges. False if the
    /// screen is too small for it, with nothing opened.
    pub(super) fn open_pie(
        &mut self,
        labels: &[String],
        values: &[String],
        subs: &[Items],
        under: Rect,
        at: Option<(f32, f32)>,
    ) -> bool {
        let (labels, values, subs) = slices(labels, values, subs);
        let font = crate::draw::text_font(
            &self.scene.style(ROOT),
            &Props::from_iter([("size".to_owned(), json!(MENU_TEXT))]),
        );
        let mut width = |l: &str| self.layout.text_width(l, &font).ceil() + 1.0;
        let sizes: Vec<_> = labels.iter().map(|l| (width(l), LABEL + ICON)).collect();
        let ring = Ring::round(HOLE, &sizes);
        let sub_rings: Vec<_> = subs
            .iter()
            .enumerate()
            .map(|(i, items)| {
                let sizes: Vec<_> = items.iter().map(|(l, _)| (width(l), LABEL)).collect();
                (!items.is_empty()).then(|| (Ring::fan(ring.outer + GAP, &sizes, ring.angle(i)), sizes))
            })
            .collect();
        // Room for the biggest ring any slice opens, so the pie stays put.
        let reach = sub_rings.iter().flatten().map(|(r, _)| r.outer).fold(ring.outer, f32::max) + MARGIN;
        let (w, h) = self.seat.bounds();
        if 2.0 * reach > w || 2.0 * reach > h - BAR_HEIGHT {
            log::info!("desktop: no room for a pie menu {} px across", 2.0 * reach);
            return false;
        }
        let (x, y) = at.unwrap_or((under.x, under.y));
        let centre = (x.clamp(reach, w - reach), y.clamp(BAR_HEIGHT + reach, h - reach));
        self.close_menu();
        let rect = about(centre, ring.outer);
        let pie = Pie { centre, ring, labels: sizes, subs: sub_rings, hot: None };
        let purpose = MenuFor::Launcher { at };
        self.menu =
            Some(Menu { labels, values, subs, highlight: 0, rect, purpose, sub: None, pie: Some(pie) });
        self.draw_pie();
        self.fade_in(MENU);
        // The apps took a moment to come: the pointer may be on its way already.
        if let Some(Drag::Menu { from }) = self.drag {
            let (x, y) = self.seat.cursor();
            if (x - from.0).hypot(y - from.1) > HOLE {
                self.pie_hover(x, y);
            }
        }
        true
    }

    /// Draw the open pie, and the ring of its open slice.
    pub(super) fn draw_pie(&mut self) {
        let Some(m) = &self.menu else { return };
        let Some(pie) = &m.pie else { return };
        let ops = ring_ops(&pie.ring, pie.centre, &m.labels, &pie.labels, pie.hot);
        self.scene.apply(SceneOp::Destroy { id: MENU });
        self.scene.apply_all(ops);
        self.draw_pie_sub();
    }

    fn draw_pie_sub(&mut self) {
        let Some(m) = &self.menu else { return };
        let Some(pie) = &m.pie else { return };
        let ops = m.sub.as_ref().and_then(|s| {
            let (ring, sizes) = pie.subs[s.of].as_ref()?;
            Some(fan_ops(ring, pie.centre, &s.labels, sizes, s.active.then_some(s.highlight)))
        });
        self.scene.apply(SceneOp::Destroy { id: SUBMENU });
        self.scene.apply_all(ops.unwrap_or_default());
        // A slice's ring that goes all the way round is a disc behind the first.
        self.scene.raise(MENU);
    }

    /// Highlight slice `hot` (or none), opening its ring if `open`, or closing the
    /// one that's open if it's another's.
    fn pie_slice(&mut self, hot: Option<usize>, open: bool) {
        let Some(m) = &mut self.menu else { return };
        let Some(pie) = &mut m.pie else { return };
        let changed = std::mem::replace(&mut pie.hot, hot) != hot;
        let wedge = hot.map(|i| pie.ring.wedge(i, pie.ring.outer, INSET));
        let shown = m.sub.as_ref().map(|s| s.of);
        if changed {
            self.set(MENU + 2, json!({"d": wedge.as_deref().unwrap_or_default(), "hidden": wedge.is_none()}));
        }
        if shown.is_some() && shown != hot {
            self.close_submenu();
        }
        let Some(m) = self.menu.as_mut() else { return };
        if let Some(of) = hot.filter(|&i| open && shown != Some(i) && !m.subs[i].is_empty())
            && let Some(pie) = &m.pie
            && let Some((ring, _)) = &pie.subs[of]
        {
            let (labels, values) = m.subs[of].iter().cloned().unzip();
            let rect = about(pie.centre, ring.outer);
            m.sub = Some(Submenu { of, labels, values, highlight: 0, rect, active: false });
            self.draw_pie_sub();
            self.fade_in(SUBMENU);
        }
    }

    /// Highlight item `hot` of the open slice's ring, or none.
    fn pie_item(&mut self, hot: Option<usize>) {
        let Some(m) = &mut self.menu else { return };
        let (Some(pie), Some(s)) = (&m.pie, &mut m.sub) else { return };
        if s.active.then_some(s.highlight) == hot {
            return;
        }
        s.active = hot.is_some();
        s.highlight = hot.unwrap_or(0);
        let wedge = pie.subs[s.of].as_ref().zip(hot).map(|((r, _), i)| r.wedge(i, r.outer, INSET));
        self.set(SUBMENU + 2, json!({"d": wedge.as_deref().unwrap_or_default(), "hidden": wedge.is_none()}));
    }

    /// The pointer moved to (`x`, `y`): the slice or item under it is highlighted,
    /// and a slice with items opens them. While the button that opened the pie is
    /// held only the direction counts, so a stroke can go past its slice.
    pub(super) fn pie_hover(&mut self, x: f32, y: f32) {
        let held = matches!(self.drag, Some(Drag::Menu { .. }));
        let Some(m) = &self.menu else { return };
        let Some(pie) = &m.pie else { return };
        let (dx, dy) = (x - pie.centre.0, y - pie.centre.1);
        let out = dx.hypot(dy);
        if out > pie.ring.outer
            && let Some((ring, _)) = m.sub.as_ref().and_then(|s| pie.subs[s.of].as_ref())
        {
            let item = ring.toward(dx, dy).filter(|_| held || out <= ring.outer);
            return self.pie_item(item);
        }
        let slice = pie.ring.toward(dx, dy).filter(|_| out >= HOLE && (held || out <= pie.ring.outer));
        self.pie_item(None);
        self.pie_slice(slice, true);
    }

    /// Choose what's highlighted. A slice with items of its own stays open for one
    /// of them to be chosen. False if nothing is highlighted.
    fn pie_choose(&mut self) -> bool {
        let Some(m) = &mut self.menu else { return false };
        if m.sub.as_ref().is_some_and(|s| s.active) {
            self.choose_menu();
            return true;
        }
        let Some(hot) = m.pie.as_ref().and_then(|p| p.hot) else { return false };
        if m.subs[hot].is_empty() {
            m.highlight = hot;
            self.choose_menu();
        }
        true
    }

    /// A press at (`x`, `y`): choose what's there, or close the pie if nothing is.
    pub(super) fn pie_press(&mut self, x: f32, y: f32) {
        self.pie_hover(x, y);
        let Some(m) = &self.menu else { return };
        let Some(pie) = &m.pie else { return };
        let out = (x - pie.centre.0).hypot(y - pie.centre.1);
        // Past the ring with a slice's items open, only they can be chosen.
        let on_items = m.sub.as_ref().is_some_and(|s| s.active);
        if (out > pie.ring.outer && !on_items) || !self.pie_choose() {
            self.close_menu();
        }
    }

    /// The button that opened the pie was let go at (`x`, `y`), having gone down at
    /// `from`: the end of a stroke, which chooses, if it went anywhere. A click
    /// leaves the pie open for another click to choose.
    pub(super) fn pie_release(&mut self, from: (f32, f32), x: f32, y: f32) {
        if (x - from.0).hypot(y - from.1) > HOLE {
            self.pie_choose();
        }
    }

    /// The arrow keys go round the ring they're in: Right and Down on, Left and
    /// Up back. Enter opens a slice's items or chooses, and Escape goes back.
    pub(super) fn pie_key(&mut self, key: Key) {
        let Some(m) = &self.menu else { return };
        let Some(pie) = &m.pie else { return };
        let item = m.sub.as_ref().filter(|s| s.active).map(|s| (s.highlight, s.values.len()));
        let (now, count) = item.map_or((pie.hot, m.values.len()), |(i, n)| (Some(i), n));
        let to = match key {
            Key::Right | Key::Down => now.map_or(0, |i| (i + 1) % count),
            Key::Left | Key::Up => now.map_or(count - 1, |i| (i + count - 1) % count),
            Key::Enter | Key::Char(' ') => {
                if item.is_none()
                    && let Some(hot) = pie.hot.filter(|&i| !m.subs[i].is_empty())
                {
                    self.pie_slice(Some(hot), true);
                    self.pie_item(Some(0));
                } else {
                    self.pie_choose();
                }
                return;
            }
            Key::Escape if m.sub.is_some() => return self.close_submenu(),
            Key::Escape => return self.close_menu(),
            _ => return,
        };
        if item.is_some() {
            self.pie_item(Some(to));
        } else {
            self.pie_slice(Some(to), false);
        }
    }
}

/// The Apps menu's items as a pie's slices: the same, or if that's more than
/// [`MAX_SLICES`], with the apps in no category in a slice of their own, first.
fn slices(labels: &[String], values: &[String], subs: &[Items]) -> (Vec<String>, Vec<String>, Vec<Items>) {
    let all = labels.iter().cloned().zip(values.iter().cloned()).zip(subs.iter().cloned());
    let loose = |value: &str, items: &Items| {
        items.is_empty()
            && ![SCREENSHOT_ITEM, RECORD_ITEM, SLEEP_ITEM, RESTART_ITEM, SHUT_DOWN_ITEM].contains(&value)
    };
    let (mut apps, mut rest): (Vec<_>, Vec<_>) = if labels.len() > MAX_SLICES {
        all.partition(|((_, value), items)| loose(value, items))
    } else {
        (Vec::new(), all.collect())
    };
    if !apps.is_empty() {
        let mut items: Items = apps.drain(..).map(|(item, _)| item).collect();
        // A category an app called the same.
        if let Some(i) = rest.iter().position(|((label, _), items)| label == APPS_SLICE && !items.is_empty())
        {
            items.extend(rest.remove(i).1);
            items.sort();
        }
        rest.insert(0, ((APPS_SLICE.to_owned(), format!("{CATEGORY_ITEM}{APPS_SLICE}")), items));
    }
    let (items, subs): (Items, Vec<Items>) = rest.into_iter().unzip();
    let (labels, values) = items.into_iter().unzip();
    (labels, values, subs)
}

/// The icon over a slice's label. Apps have none of their own yet.
fn icon_of(label: &str) -> &'static str {
    match label {
        APPS_SLICE => "layout-grid",
        "Developer" => "code-xml",
        "Games" => "gamepad-2",
        "Internet" => "globe",
        "Media" => "clapperboard",
        "System" => "cpu",
        "Utilities" => "wrench",
        WIDGETS_MENU => "shapes",
        "Screenshot" => "camera",
        "Record Screen" => "video",
        "Stop Recording" => "square",
        "Sleep" => "moon",
        "Restart" => "rotate-cw",
        "Shut Down" => "power",
        _ => "app-window",
    }
}

/// How far the highlight is in from its wedge's edges.
const INSET: f32 = 3.0;

/// The square about `centre` that a ring `outer` out is in.
fn about(centre: (f32, f32), outer: f32) -> Rect {
    Rect { x: centre.0 - outer, y: centre.1 - outer, w: 2.0 * outer, h: 2.0 * outer }
}

/// A path as big as the group it fills, `d` in the group's own coordinates.
fn path(id: NodeId, size: f32, d: &str, mut p: Value) -> SceneOp {
    p["w"] = json!(size);
    p["h"] = json!(size);
    p["view_box"] = json!([0, 0, size, size]);
    p["d"] = json!(d);
    create(id, NodeKind::Path, p)
}

/// The highlight of `ring`'s wedge `hot`, hidden if it's none, node `root + 2`,
/// and the lines between its wedges, from `root + 2_000`. Each line is a path of
/// its own: a path's cost is its box's area, and one of them all has the ring's.
fn wedge_ops(root: NodeId, ring: &Ring, hot: Option<usize>) -> Vec<SceneOp> {
    let size = 2.0 * ring.outer;
    let d = hot.map(|i| ring.wedge(i, ring.outer, INSET)).unwrap_or_default();
    let mut ops = vec![
        path(root + 2, size, &d, json!({"fill": "$selection", "hidden": hot.is_none()})),
        insert(root, root + 2),
    ];
    for (i, d) in ring.dividers(ring.outer).iter().enumerate() {
        let id = root + 2_000 + i as NodeId;
        ops.push(path(id, size, d, json!({"fill": "none", "stroke": "$border", "stroke_width": 1})));
        ops.push(insert(root, id));
    }
    ops
}

/// `ring`'s label `i`, node `root + 10 + i`, `down` below its middle.
fn label_ops(
    root: NodeId,
    ring: &Ring,
    sizes: &[(f32, f32)],
    i: usize,
    label: &str,
    down: f32,
) -> [SceneOp; 2] {
    let (x, y) = ring.label_at(i, sizes);
    let (id, w) = (root + 10 + i as NodeId, sizes[i].0);
    let p = json!({"x": ring.outer + x - w / 2.0, "y": ring.outer + y + down - LABEL / 2.0, "w": w, "h": LABEL,
        "text": label, "size": MENU_TEXT, "align": "center", "color": "$text"});
    [create(id, NodeKind::Text, p), insert(root, id)]
}

/// The group `root` that a ring about `centre` is drawn in, and a disc as big as
/// it that casts a menu's shadow.
fn disc_ops(root: NodeId, ring: &Ring, centre: (f32, f32)) -> Vec<SceneOp> {
    let r = about(centre, ring.outer);
    vec![
        // `_menu`: it casts its surface's shadows, as the list does.
        create(root, NodeKind::Group, json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h, "_menu": true})),
        create(
            root + 1,
            NodeKind::Rect,
            json!({"w": r.w, "h": r.h, "color": "$surface", "radius": ring.outer, "border_color": "$border",
                "border_width": 1, "class": "menu-surface"}),
        ),
        insert(root, root + 1),
    ]
}

/// The scene ops that draw a pie's first ring: a disc that casts a menu's
/// shadow, with a hole's outline in the middle, and an icon over each label.
fn ring_ops(
    ring: &Ring,
    centre: (f32, f32),
    labels: &[String],
    sizes: &[(f32, f32)],
    hot: Option<usize>,
) -> Vec<SceneOp> {
    let mut ops = disc_ops(MENU, ring, centre);
    ops.extend(wedge_ops(MENU, ring, hot));
    let (x, y) = (ring.outer - HOLE, ring.outer - HOLE);
    ops.extend([
        create(
            MENU + 4,
            NodeKind::Rect,
            json!({"x": x, "y": y, "w": 2.0 * HOLE, "h": 2.0 * HOLE, "color": "$surface", "radius": HOLE,
                "border_color": "$border", "border_width": 1}),
        ),
        create(
            MENU + 5,
            NodeKind::Icon,
            json!({"x": x, "y": y, "w": 2.0 * HOLE, "h": 2.0 * HOLE, "name": "x", "size": 16, "color": "$muted"}),
        ),
        insert(MENU, MENU + 4),
        insert(MENU, MENU + 5),
        insert(ROOT, MENU),
    ]);
    for (i, label) in labels.iter().enumerate() {
        ops.extend(label_ops(MENU, ring, sizes, i, label, ICON / 2.0));
        let (x, y) = ring.label_at(i, sizes);
        // Between the labels' ids and the slices' own rings'.
        let id = MENU + 1_010 + i as NodeId;
        ops.push(create(
            id,
            NodeKind::Icon,
            json!({"x": ring.outer + x - ICON / 2.0, "y": ring.outer + y - (LABEL + ICON) / 2.0, "w": ICON, "h": ICON,
                "name": icon_of(label), "size": 17, "color": "$text"}),
        ));
        ops.push(insert(MENU, id));
    }
    ops
}

/// The scene ops that draw a slice's own ring, outside the first: a disc behind
/// it if it goes all the way round, or else the part of a ring it is. That has no
/// shadow: a path's works out every pixel of its blur, which takes a Pi hundreds
/// of milliseconds at a ring's size.
fn fan_ops(
    ring: &Ring,
    centre: (f32, f32),
    labels: &[String],
    sizes: &[(f32, f32)],
    hot: Option<usize>,
) -> Vec<SceneOp> {
    let mut ops = if ring.is_round() {
        let mut ops = disc_ops(SUBMENU, ring, centre);
        // The gap between it and the first ring, which a fan has nothing in.
        let (at, across) = (ring.outer - ring.inner, 2.0 * ring.inner);
        let gap = json!({"x": at, "y": at, "w": across, "h": across, "color": "$menu-shadow",
            "radius": ring.inner, "border_color": "$border", "border_width": 1});
        ops.extend([create(SUBMENU + 3, NodeKind::Rect, gap), insert(SUBMENU, SUBMENU + 3)]);
        ops
    } else {
        let r = about(centre, ring.outer);
        let surface =
            json!({"fill": "$surface", "fill_rule": "evenodd", "stroke": "$border", "stroke_width": 1});
        vec![
            create(SUBMENU, NodeKind::Group, json!({"x": r.x, "y": r.y, "w": r.w, "h": r.h})),
            path(SUBMENU + 1, r.w, &ring.outline(ring.outer), surface),
            insert(SUBMENU, SUBMENU + 1),
        ]
    };
    ops.extend(wedge_ops(SUBMENU, ring, hot));
    for (i, label) in labels.iter().enumerate() {
        ops.extend(label_ops(SUBMENU, ring, sizes, i, label, 0.0));
    }
    ops.push(insert(ROOT, SUBMENU));
    ops
}
