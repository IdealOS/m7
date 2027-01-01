//! Scrolling, and lists and tables: selection, reordering rows, and their keys.

use super::*;

impl Desktop {
    /// How far list `id` can scroll sideways (its columns, or its
    /// `content_width`, past its width).
    pub(super) fn scroll_x_extent(&self, id: NodeId) -> f32 {
        if self.kind(id) != Some(NodeKind::Vlist) {
            return 0.0;
        }
        let Some(view) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return 0.0 };
        table::scroll_x_extent(&self.scene.node(id).expect("has a rect").props, view.w)
    }

    /// Scroll list `id` `dx` pixels sideways, within what it can (0 just
    /// brings it back within that, after it got wider).
    pub(super) fn scroll_x_by(&mut self, id: NodeId, dx: f32) {
        let extent = self.scroll_x_extent(id);
        let now = self.prop(id, "_scroll_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let to = (now + dx).clamp(0.0, extent);
        if to != now {
            self.set(id, json!({"_scroll_x": to}));
        }
    }

    /// How far node `id` can scroll.
    pub(super) fn scroll_extent(&mut self, id: NodeId) -> f32 {
        let Some(view) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return 0.0 };
        // A table scrolls below its header.
        let view =
            table::body(view, &self.scene.node(id).expect("has a rect").props, self.scene.table_metrics(id));
        let content = match self.kind(id) {
            Some(NodeKind::Scroll) => num(&self.scene.node(id).expect("exists").props, "_content", 0.0),
            Some(NodeKind::Vlist) => {
                let p = &self.scene.node(id).expect("exists").props;
                num(p, "count", 0.0) * num(p, "row_height", 28.0)
            }
            Some(NodeKind::TextArea) if self.fits(id) => 0.0,
            Some(NodeKind::TextArea) => {
                let p = &self.scene.node(id).expect("exists").props;
                let text =
                    p.get("_value").or(p.get("value")).and_then(Value::as_str).unwrap_or_default().to_owned();
                let font = self.font_of(id);
                let (pad_l, pad_r) = self.text_pad(id);
                // Exact through a view past what shows, which covers a scroll step;
                // estimated below that, so a long text isn't all laid out to scroll.
                let through = num(p, "_scroll", 0.0) + 2.0 * view.h;
                self.layout.text_height(id, &text, &font, Some((view.w - pad_l - pad_r).max(1.0)), through)
                    + 12.0
            }
            _ => 0.0,
        };
        (content - view.h).max(0.0)
    }

    pub(super) fn scroll_by(&mut self, id: NodeId, dy: f32) {
        let extent = self.scroll_extent(id);
        let now = self.prop(id, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let to = (now + dy).clamp(0.0, extent);
        if to != now {
            self.set(id, json!({"_scroll": to}));
        }
        match self.kind(id) {
            Some(NodeKind::Vlist) => self.vlist_range(id),
            Some(NodeKind::TextArea) => {
                self.show_gutter(id);
                self.show_tasks(id);
                self.show_document(id);
            }
            Some(NodeKind::Scroll) => self.scroll_near_top(id),
            _ => {}
        }
    }

    /// Tell a scroll view's app that asked (`near_top`) when less than a view's
    /// height is left above what shows: once as it gets there, and again if it's
    /// still so when its content's length changes, so an app adding a little at
    /// a time goes on until there's enough. Not while all there is fits: that's how one
    /// starts, before its first content is there.
    pub(super) fn scroll_near_top(&mut self, id: NodeId) {
        // One about to be scrolled to a point isn't where it will be.
        if self.prop(id, "near_top").and_then(Value::as_bool) != Some(true)
            || self.prop(id, "_scroll_y").is_some_and(|v| !v.is_null())
        {
            return;
        }
        let Some(view) = self.scene.layout_rect(id) else { return };
        if view.h <= 0.0 {
            return;
        }
        let p = &self.scene.node(id).expect("has a rect").props;
        let near = num(p, "_scroll", 0.0) < view.h && num(p, "_content", 0.0) > view.h;
        let at = if near { json!(num(p, "_content", 0.0)) } else { Value::Null };
        if p.get("_near_top").unwrap_or(&Value::Null) != &at {
            self.set(id, json!({"_near_top": at}));
            if near {
                self.event(id, "near_top", Value::Null);
            }
        }
    }

    /// Tell a virtual list's app which rows are visible, and whether it's
    /// scrolled to its end, when that changes.
    pub(super) fn vlist_range(&mut self, id: NodeId) {
        let Some(view) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return };
        let p = &self.scene.node(id).expect("exists").props;
        let view = table::body(view, p, self.scene.table_metrics(id));
        let (count, row) = (num(p, "count", 0.0) as i64, num(p, "row_height", 28.0).max(1.0));
        let scrolled = num(p, "_scroll", 0.0);
        if count == 0 || view.h <= 0.0 {
            return;
        }
        let first = ((scrolled / row).floor() as i64).clamp(0, count - 1);
        let last = (((scrolled + view.h) / row).ceil() as i64 - 1).clamp(first, count - 1);
        // Whether it's scrolled to its end (one that scrolls at all): then the
        // last row is the one being read, though the row before it starts
        // higher up.
        let end = count as f32 * row - view.h;
        let range = json!([first, last, end > 0.0 && scrolled >= end - 0.5]);
        if p.get("_range") != Some(&range) {
            self.set(id, json!({"_range": range.clone()}));
            self.event(id, "range", range);
        }
    }

    // --- Reordering a list's rows ------------------------------------------------------

    /// The virtual list under (`x`, `y`) in `root` whose rows can be dragged, the
    /// row there, and whether it's reorderable (rather than only drag-out). Not
    /// its scrollbar: that still scrolls.
    pub(super) fn reorder_at(&mut self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, usize, bool)> {
        let (list, rect) = self.list_at(root, x, y)?;
        let flag = |k: &str| self.prop(list, k).and_then(Value::as_bool) == Some(true);
        let reorder = flag("reorder");
        if !(reorder || flag("drag_out"))
            || (self.scroll_extent(list) > 0.0
                && x >= rect.x + rect.w - self.scene.table_metrics(list).zone())
        {
            return None;
        }
        Some((list, self.row_under(list, rect, y)?, reorder))
    }

    /// The row of list `list`, at `rect` on screen, at height `y`, if any.
    pub(super) fn row_under(&self, list: NodeId, rect: Rect, y: f32) -> Option<usize> {
        let p = &self.scene.node(list)?.props;
        let body = table::body(rect, p, self.scene.table_metrics(list));
        if y < body.y {
            return None;
        }
        let (count, row) = (num(p, "count", 0.0).max(0.0) as usize, num(p, "row_height", 28.0));
        reorder::row_at(y - body.y + num(p, "_scroll", 0.0), row, count)
    }

    /// Whether a plain press on row `row` of list `list` should leave its
    /// selection alone for now: the row is in a selection of several.
    pub(super) fn keeps_selection(&self, list: NodeId, row: usize) -> bool {
        let mods = self.seat.mods();
        let Some((s, ..)) = self.list_selection(list) else { return false };
        let several = s.ranges.iter().map(|&(a, b)| b - a + 1).sum::<usize>() > 1;
        !mods.shift && !self.command_held(mods) && several && selection::contains(&s.ranges, row)
    }

    /// Another list in the same window as `source` that takes drops on the row
    /// under (`x`, `y`), and that row.
    pub(super) fn drop_target_at(&mut self, source: NodeId, x: f32, y: f32) -> Option<(NodeId, usize)> {
        let window = self.wm.window_at(&self.scene, x, y)?;
        if !self.is_within(source, window) {
            return None;
        }
        let root = self.dialog_in(window).unwrap_or(window);
        let (list, rect) = self.list_at(root, x, y)?;
        let row = self.row_under(list, rect, y).filter(|_| list != source)?;
        let takes = match self.prop(list, "drop_rows")? {
            Value::Bool(b) => *b,
            Value::Array(rows) => rows.iter().any(|v| v.as_u64() == Some(row as u64)),
            _ => false,
        };
        takes.then_some((list, row))
    }

    /// Outline row `row` of list `list` as where a drag would drop.
    pub(super) fn show_drop_target(&mut self, list: NodeId, row: usize) {
        let Some(&(rect, clip)) = self.scene.screen_rects().get(&list) else { return };
        let p = &self.scene.node(list).expect("has a rect").props;
        let body = table::body(rect, p, self.scene.table_metrics(list));
        let (h, scrolled) = (num(p, "row_height", 28.0).max(1.0), num(p, "_scroll", 0.0));
        let view = body.intersect(&clip);
        let (ox, oy) = (view.x - body.x, view.y - body.y);
        self.scene.apply_all([
            SceneOp::Destroy { id: DROP },
            create(DROP, NodeKind::Group, json!({"x": view.x, "y": view.y, "w": view.w, "h": view.h, "clip": true})),
            create(
                DROP + 1,
                NodeKind::Rect,
                json!({"x": 1.0 - ox, "y": row as f32 * h - scrolled - oy, "w": body.w - 2.0, "h": h,
                       "color": "transparent", "border_color": "$accent", "border_width": 2, "radius": theme::radius::S}),
            ),
            insert(DROP, DROP + 1),
            insert(ROOT, DROP),
        ]);
    }

    /// Follow the pointer with a dragged row: the gap it's nearest, how fast the
    /// list should scroll, and the drop line and outline that show them.
    pub(super) fn track_reorder(&mut self, mut r: Reorder) -> Reorder {
        let (x, y) = self.seat.cursor();
        // Over another list that takes the rows: that's where they'd go.
        r.target = self.drop_target_at(r.list, x, y);
        if let Some((list, row)) = r.target {
            r.speed = 0.0;
            self.show_drop_target(list, row);
            return r;
        }
        if !r.reorder {
            r.speed = 0.0;
            self.scene.apply(SceneOp::Destroy { id: DROP });
            return r;
        }
        let Some(&(rect, clip)) = self.scene.screen_rects().get(&r.list) else { return r };
        let p = &self.scene.node(r.list).expect("has a rect").props;
        let rect = table::body(rect, p, self.scene.table_metrics(r.list));
        let (count, row, scrolled) = (
            num(p, "count", 0.0).max(0.0) as usize,
            num(p, "row_height", 28.0).max(1.0),
            num(p, "_scroll", 0.0),
        );
        let view = rect.intersect(&clip);
        // The nearest gap that shows: at an edge, the nearest can be just out of view.
        let top = scrolled + view.y - rect.y;
        let (lo, hi) =
            ((top / row).ceil() as usize, (((top + view.h) / row).floor().max(0.0) as usize).min(count));
        r.gap = reorder::gap_at(y - rect.y + scrolled, row, count);
        if lo <= hi {
            r.gap = r.gap.clamp(lo, hi);
        }
        // Only scroll a list that can, and not past its ends.
        let extent = self.scroll_extent(r.list);
        let speed = reorder::edge_speed(y, view.y, view.h);
        r.speed =
            if (speed < 0.0 && scrolled > 0.0) || (speed > 0.0 && scrolled < extent) { speed } else { 0.0 };
        // In the list's coordinates, clipped to what shows of it.
        let (ox, oy) = (view.x - rect.x, view.y - rect.y);
        let mut ops = vec![
            SceneOp::Destroy { id: DROP },
            create(
                DROP,
                NodeKind::Group,
                json!({"x": view.x, "y": view.y, "w": view.w, "h": view.h, "clip": true}),
            ),
            create(
                DROP + 1,
                NodeKind::Rect,
                json!({"x": 1.0 - ox, "y": r.from as f32 * row - scrolled - oy, "w": rect.w - 2.0, "h": row,
                       "color": "transparent", "border_color": "$accent", "border_width": 1, "radius": theme::radius::S}),
            ),
            insert(DROP, DROP + 1),
        ];
        if r.result().is_some() {
            let line_y = (r.gap as f32 * row - scrolled - oy - 1.0).clamp(0.0, (view.h - 2.0).max(0.0));
            ops.push(create(
                DROP + 2,
                NodeKind::Rect,
                json!({"x": 8.0 - ox, "y": line_y, "w": (rect.w - 16.0).max(0.0), "h": 2, "color": "$accent", "radius": 1}),
            ));
            ops.push(insert(DROP, DROP + 2));
        }
        ops.push(insert(ROOT, DROP));
        self.scene.apply_all(ops);
        r
    }

    /// Let go of a dragged row: the app hears where it went, if it moved, or
    /// the list it was dropped on hears which row, and from which list.
    pub(super) fn drop_row(&mut self, r: Reorder) {
        self.scene.apply(SceneOp::Destroy { id: DROP });
        if let Some((list, row)) = r.target
            && let Some((_, source)) = self.apps.app_node(r.list)
        {
            self.event(list, "drop", json!({"row": row, "source": source}));
        } else if let Some((from, to)) = r.result() {
            self.event(r.list, "reorder", json!([from, to]));
        }
        self.hover();
    }

    /// Stop dragging a row, leaving it where it was: Escape, or its list went away.
    pub(super) fn cancel_reorder(&mut self) {
        if matches!(self.drag, Some(Drag::Reorder(_))) {
            self.drag = None;
            self.apps.cancel_press(&mut self.scene);
            self.scene.apply(SceneOp::Destroy { id: DROP });
            self.hover();
        }
    }

    // --- Selecting a list's rows, and tables ---------------------------------------

    /// Whether list `id` lets its rows be selected, and how many.
    pub(super) fn selectable(&self, id: NodeId) -> Option<selection::Mode> {
        if self.kind(id) != Some(NodeKind::Vlist) {
            return None;
        }
        selection::Mode::of(self.prop(id, "selectable"))
    }

    /// List `list`'s selection now, its row count, and how many may be selected.
    pub(super) fn list_selection(&self, list: NodeId) -> Option<(Selection, usize, selection::Mode)> {
        let mode = self.selectable(list)?;
        let p = &self.scene.node(list)?.props;
        let row = |k: &str| p.get(k).and_then(Value::as_u64).map(|n| n as usize);
        let s = Selection {
            ranges: selection::ranges_from(p.get("_selected").or(p.get("selected"))),
            anchor: row("_anchor_row"),
            cursor: row("_cursor_row"),
        };
        Some((s, num(p, "count", 0.0).max(0.0) as usize, mode))
    }

    /// Show `s` as list `list`'s selection, telling its app if the rows changed
    /// (or, with `always`, even if they didn't).
    pub(super) fn set_selection(&mut self, list: NodeId, s: Selection, always: bool) {
        let Some((old, ..)) = self.list_selection(list) else { return };
        let rows = selection::ranges_json(&s.ranges);
        self.set(list, json!({"_selected": rows.clone(), "_anchor_row": s.anchor, "_cursor_row": s.cursor}));
        if always || old.ranges != s.ranges {
            self.apps.reported(list, rows.clone());
            self.event(list, "selection", rows);
        }
    }

    /// A press on row `row` of selectable list `list` (`None`: below its rows),
    /// with the modifiers held now.
    pub(super) fn press_row(&mut self, list: NodeId, row: Option<usize>) {
        let now = Instant::now();
        let mods = self.seat.mods();
        let plain = !mods.shift && !self.command_held(mods);
        if let (Some(r), Some((l, last, at))) = (row, self.last_click)
            && plain
            && l == list
            && last == r
            && now.duration_since(at) < DOUBLE_CLICK
        {
            self.last_click = None;
            self.event(list, "activate", json!(r));
            return;
        }
        self.last_click = row.filter(|_| plain).map(|r| (list, r, now));
        let Some((s, count, mode)) = self.list_selection(list) else { return };
        let click = selection::Click { extend: mods.shift, toggle: self.command_held(mods) };
        // A list that picks one thing (a sidebar) reports every click on a row,
        // the one chosen already too: clicking it again goes back to its page.
        let always = mode == selection::Mode::Single && row.is_some_and(|r| r < count);
        self.set_selection(list, s.click(row, count, mode, click), always);
    }

    /// A key for focused list `list`: arrows, Page Up and Down, Home and End
    /// move through it (with Shift, selecting as they go), Command-A selects
    /// every row, and Enter activates the row the keyboard is on. In a `tree`
    /// list, Left and Right ask the app to close or open that row. Returns whether
    /// it's a key lists use: any other goes on to the app (see `unused_key`).
    pub(super) fn list_key(&mut self, list: NodeId, key: Key, typing: Typing) -> bool {
        use selection::Nav;
        if self.scroll_keys(list) {
            return self.scroll_key(list, key);
        }
        let Some((s, count, mode)) = self.list_selection(list) else { return false };
        let nav = match key {
            // In a tree, Right opens the row the keyboard is on and Left closes
            // it: the app knows the tree, so it hears `[row, open]` and decides
            // (opening it, or going to its first child or to its parent).
            Key::Left | Key::Right if self.prop(list, "tree") == Some(&Value::Bool(true)) => {
                if let Some(c) = s.cursor.filter(|&c| c < count) {
                    self.event(list, "expand", json!([c, key == Key::Right]));
                }
                return true;
            }
            // Left and Right scroll a table whose columns don't fit; else the app hears them.
            Key::Left | Key::Right => {
                if self.scroll_x_extent(list) <= 0.0 {
                    return false;
                }
                self.scroll_x_by(list, if key == Key::Right { 48.0 } else { -48.0 });
                return true;
            }
            Key::Up => Nav::Up,
            Key::Down => Nav::Down,
            Key::PageUp => Nav::PageUp,
            Key::PageDown => Nav::PageDown,
            Key::Home => Nav::Home,
            Key::End => Nav::End,
            Key::Enter => {
                if let Some(c) = s.cursor.filter(|&c| c < count) {
                    self.event(list, "activate", json!(c));
                }
                return true;
            }
            _ => return false,
        };
        let Some(view) = self.scene.screen_rects().get(&list).map(|r| r.0) else { return true };
        let p = &self.scene.node(list).expect("has a rect").props;
        let row = num(p, "row_height", 28.0).max(1.0);
        let page = (table::body(view, p, self.scene.table_metrics(list)).h / row).floor().max(1.0) as usize;
        if let Some(next) = s.key(nav, count, page, mode, typing.extend) {
            let cursor = next.cursor;
            self.set_selection(list, next, false);
            if let Some(c) = cursor {
                self.scroll_to_row(list, c);
            }
        }
        true
    }

    /// Select every row of list `list`. False if it doesn't select several.
    pub(super) fn select_all_rows(&mut self, list: NodeId) -> bool {
        let Some((s, count, selection::Mode::Multiple)) = self.list_selection(list) else { return false };
        self.set_selection(list, s.all(count), false);
        true
    }

    /// A key for focused list `list`, which has no selection: arrows scroll a
    /// little (Left and Right sideways, if its rows are wider than it), Page Up
    /// and Down (and Space, Shift-Space) a view's height, Home and End to either
    /// end. Returns whether it's one of those.
    pub(super) fn scroll_key(&mut self, list: NodeId, key: Key) -> bool {
        let Some(view) = self.scene.screen_rects().get(&list).map(|r| r.0) else { return false };
        let page = table::body(
            view,
            &self.scene.node(list).expect("has a rect").props,
            self.scene.table_metrics(list),
        )
        .h
        .max(1.0);
        let extent = self.scroll_extent(list);
        let dy = match key {
            Key::Left | Key::Right => {
                self.scroll_x_by(list, if key == Key::Right { SCROLL_STEP } else { -SCROLL_STEP });
                return true;
            }
            Key::Up => -SCROLL_STEP,
            Key::Down => SCROLL_STEP,
            Key::PageUp => -page,
            Key::PageDown | Key::Char(' ') => page,
            Key::Home => -extent,
            Key::End => extent,
            _ => return false,
        };
        self.scroll_by(list, dy);
        true
    }

    /// Scroll list `list` just enough to show row `row` whole.
    pub(super) fn scroll_to_row(&mut self, list: NodeId, row: usize) {
        let Some(view) = self.scene.screen_rects().get(&list).map(|r| r.0) else { return };
        let p = &self.scene.node(list).expect("has a rect").props;
        let h = num(p, "row_height", 28.0).max(1.0);
        let (view, scrolled) = (table::body(view, p, self.scene.table_metrics(list)), num(p, "_scroll", 0.0));
        let (top, bottom) = (row as f32 * h, (row + 1) as f32 * h);
        if top < scrolled {
            self.scroll_by(list, top - scrolled);
        } else if bottom > scrolled + view.h {
            self.scroll_by(list, bottom - view.h - scrolled);
        }
    }

    /// The topmost list under (`x`, `y`) in `root`, with where it is.
    pub(super) fn list_at(&self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, Rect)> {
        self.scene
            .paint_order(root)
            .into_iter()
            .rev()
            .find(|&(id, rect, clip)| {
                self.kind(id) == Some(NodeKind::Vlist) && rect.intersect(&clip).contains(x, y)
            })
            .map(|(id, rect, _)| (id, rect))
    }

    /// The selectable list under (`x`, `y`) in `root`, and the row there
    /// (`None` below its rows). Not its header or scrollbar.
    pub(super) fn selectable_at(&mut self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, Option<usize>)> {
        let (list, rect) = self.list_at(root, x, y)?;
        self.selectable(list)?;
        let m = self.scene.table_metrics(list);
        if self.scroll_extent(list) > 0.0 && x >= rect.x + rect.w - m.zone() {
            return None;
        }
        let p = &self.scene.node(list).expect("found").props;
        let body = table::body(rect, p, m);
        // Not the header, nor the sideways scrollbar along the bottom.
        if y < body.y || table::x_thumb(rect, p, m).is_some_and(|t| y >= t.y + t.h + 2.0 - m.zone()) {
            return None;
        }
        let (count, h) = (num(p, "count", 0.0).max(0.0) as usize, num(p, "row_height", 28.0).max(1.0));
        let at = ((y - body.y + num(p, "_scroll", 0.0)) / h).floor();
        Some((list, (at >= 0.0 && (at as usize) < count).then_some(at as usize)))
    }

    /// The table whose header is under (`x`, `y`) in `root`, and what's there.
    pub(super) fn header_at(&self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, table::Hit)> {
        let (list, rect) = self.list_at(root, x, y)?;
        table::header_hit(&self.scene.node(list)?.props, rect, self.scene.table_metrics(list), x, y)
            .map(|hit| (list, hit))
    }
}
