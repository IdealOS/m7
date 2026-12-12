//! Flexbox (`display: flex`), for first-party pages: a row or a column of
//! items, wrapped into lines or not, grown and shrunk to fit, spaced by
//! `justify-content` and `gap`, aligned by `align-items` and `align-self`.
//!
//! Left out: `order`, baseline alignment (taken as `flex-start`),
//! `align-content` (lines are packed at the start), wrapped columns, and
//! `min-height` (CSS's automatic minimum, the content's height, is used).

use super::*;
use crate::style::{Align, Flex, FlexDirection, Justify};
use std::ops::Range;

/// What a flex item is made of: an element, or a run of the container's
/// children (text between elements).
type Source = (Option<NodeId>, Range<usize>);

/// One flex item: an element child, or a run of text between them.
struct Item {
    /// The element, or none for a run of text (`run`, of the container's
    /// children).
    node: Option<NodeId>,
    run: Range<usize>,
    /// Main-axis sizes of its border box: its flex base size and its
    /// automatic or given limits.
    base: f32,
    min: f32,
    max: f32,
    /// Its main size, once flexed.
    main: f32,
    grow: f32,
    shrink: f32,
    /// Main-axis margins (`None` is `auto`), and cross-axis ones.
    margin_start: Option<f32>,
    margin_end: Option<f32>,
    cross_before: f32,
    cross_after: f32,
    align: Align,
    /// Laid out at (0, 0) at its main size (row) or cross size (column).
    laid: Laid,
    sink: Sink,
    /// Its cross size: its height in a row, its width in a column.
    cross: f32,
    stretch: bool,
    /// While its main size is resolved: whether it's settled, and how far
    /// its limits moved it last time round.
    frozen: bool,
    clamped: f32,
    /// Where a row's item was laid out in place: what it put in the sink,
    /// and where.
    from: Mark,
    to: Mark,
    at: (f32, f32),
}

impl Item {
    fn outer_main(&self) -> f32 {
        self.main + self.margin_start.unwrap_or(0.0) + self.margin_end.unwrap_or(0.0)
    }
    fn outer_hypothetical(&self) -> f32 {
        self.base.clamp(self.min, self.max.max(self.min))
            + self.margin_start.unwrap_or(0.0)
            + self.margin_end.unwrap_or(0.0)
    }
}

static NO_FLEX: std::sync::LazyLock<Flex> = std::sync::LazyLock::new(Flex::default);

impl Engine<'_> {
    fn flex_of(&self, id: NodeId) -> &Flex {
        self.style(id).flex.as_deref().unwrap_or(&NO_FLEX)
    }

    /// The items a flex container makes of `kids`: each element its own,
    /// and each run of text between them one, unless it's only spaces.
    fn flex_items(&self, kids: &[NodeId]) -> Vec<Source> {
        let mut out = Vec::with_capacity(kids.len());
        let mut start = 0;
        let mut shows = false;
        for (i, &c) in kids.iter().enumerate() {
            match &self.node(c).kind {
                Kind::Text(t) => shows |= !t.trim().is_empty(),
                Kind::Break => {}
                _ => {
                    if shows {
                        out.push((None, start..i));
                    }
                    out.push((Some(c), 0..0));
                    (start, shows) = (i + 1, false);
                }
            }
        }
        if shows {
            out.push((None, start..kids.len()));
        }
        out
    }

    /// A run of text's (min-content, max-content) widths, without the spaces
    /// at its ends: they hang at the ends of its lines, as in a browser.
    /// Kept with elements' intrinsic widths, by the run's first node (a text
    /// node or a break, never an element, so never one of theirs).
    fn run_intrinsic(&mut self, run: &[NodeId]) -> (f32, f32) {
        let Some(&first) = run.first() else { return (0.0, 0.0) };
        if let Some(&v) = self.intrinsic.get(&first) {
            self.stats.intrinsic_hits += 1;
            return v;
        }
        self.stats.intrinsic_misses += 1;
        let v = self.run_widths(run);
        self.intrinsic.insert(first, v);
        v
    }

    fn run_widths(&mut self, run: &[NodeId]) -> (f32, f32) {
        let mut pieces = Vec::new();
        let was = std::mem::replace(&mut self.widths_only, true);
        for &c in run {
            let link = self.node(c).link.map(|l| (c, l));
            self.pieces(c, link, 0.0, &mut pieces);
        }
        self.widths_only = was;
        let space = |p: &Piece| matches!(p, Piece::Space { .. });
        let start = pieces.iter().position(|p| !space(p)).unwrap_or(pieces.len());
        let end = pieces.iter().rposition(|p| !space(p)).map_or(start, |e| e + 1);
        self.pieces_intrinsic(&pieces[start..end.max(start)])
    }

    /// Lays out `f` at (0, 0) into a sink of its own.
    fn flex_aside(&mut self, f: impl FnOnce(&mut Self) -> Laid) -> (Laid, Sink) {
        let saved = std::mem::take(&mut self.sink);
        let until = std::mem::replace(&mut self.until, f32::INFINITY);
        let laid = f(self);
        self.until = until;
        (laid, std::mem::replace(&mut self.sink, saved))
    }

    /// Lays out an item `w` wide, its border box at least `forced` high.
    #[allow(clippy::too_many_arguments)]
    fn flex_item_box(
        &mut self,
        container: NodeId,
        kids: &[NodeId],
        item: &Source,
        link: Option<(NodeId, u32)>,
        w: f32,
        forced: Option<f32>,
        opacity: f32,
    ) -> (Laid, Sink) {
        self.flex_aside(|e| e.flex_item_at(container, kids, item, link, 0.0, 0.0, w, forced, opacity))
    }

    /// Lays out an item `w` wide at (`x`, `y`) in the sink, its border box at
    /// least `forced` high.
    #[allow(clippy::too_many_arguments)]
    fn flex_item_at(
        &mut self,
        container: NodeId,
        kids: &[NodeId],
        item: &Source,
        link: Option<(NodeId, u32)>,
        x: f32,
        y: f32,
        w: f32,
        forced: Option<f32>,
        opacity: f32,
    ) -> Laid {
        match item {
            (Some(c), _) => {
                self.forced_height = forced;
                let before = self.sink.links.len();
                let laid = self.block_box(*c, x, y, w, opacity);
                self.forced_height = None;
                if let Some((ln, l)) = link
                    && self.node(*c).link.is_none()
                {
                    // An item inside a link: all of it is the link, as a
                    // block inside one is.
                    self.sink.links.truncate(before);
                    self.sink.links.push((ln, l, Rect { x, y, w, h: laid.height }));
                }
                laid
            }
            (None, run) => self.content(container, &kids[run.clone()], link, x, y, w, opacity),
        }
    }

    /// Element item `c` of a row laid out at (0, 0) in the sink, `w` wide: as
    /// a table's cells are, copied from last time if it was laid out at that
    /// width then (an icon, a button, anything its content sizes), and kept
    /// the second time it's seen at a width.
    fn flex_item_kept(
        &mut self,
        container: NodeId,
        c: NodeId,
        link: Option<(NodeId, u32)>,
        w: f32,
        opacity: f32,
    ) -> Laid {
        if self.cells.len() < self.doc.nodes.len() {
            self.cells.resize(self.doc.nodes.len(), None);
        }
        let item = (Some(c), 0..0);
        let seen = match &self.cells[c as usize] {
            Some(KeptCell::Laid(f)) => {
                let f = f.clone();
                if self.reusable(&f, w, opacity, true) {
                    self.stats.aside_hits += 1;
                    let s = &f.sink;
                    self.sink.paints.extend_from_slice(&s.paints);
                    self.sink.links.extend_from_slice(&s.links);
                    self.sink.anchors.extend_from_slice(&s.anchors);
                    self.sink.boxes.extend_from_slice(&s.boxes);
                    return f.laid;
                }
                false
            }
            Some(KeptCell::Seen { w: sw, opacity: so }) => *sw == w.to_bits() && *so == opacity.to_bits(),
            None => false,
        };
        self.stats.aside_misses += 1;
        if !seen {
            self.cells[c as usize] = Some(KeptCell::Seen { w: w.to_bits(), opacity: opacity.to_bits() });
            return self.flex_item_at(container, &[], &item, link, 0.0, 0.0, w, None, opacity);
        }
        let (laid, fragment) = self.fragment(w, opacity, true, |e| {
            e.flex_item_at(container, &[], &item, link, 0.0, 0.0, w, None, opacity)
        });
        self.cells[c as usize] = fragment.map(|f| KeptCell::Laid(Arc::new(f)));
        laid
    }

    /// Puts `sink`, laid out aside at (0, 0), in place of what the sink has
    /// between `from` and `to`, moved to (`dx`, `dy`): where a row's item laid
    /// out in place is laid out again. The new `to`.
    fn flex_replace(&mut self, from: Mark, to: Mark, mut sink: Sink, dx: f32, dy: f32) -> Mark {
        let end = sink.mark();
        sink.offset_between(Mark::default(), end, dx, dy);
        let s = &mut self.sink;
        s.paints.splice(from.paints..to.paints, sink.paints);
        s.links.splice(from.links..to.links, sink.links);
        s.anchors.splice(from.anchors..to.anchors, sink.anchors);
        s.boxes.splice(from.boxes..to.boxes, sink.boxes);
        Mark {
            paints: from.paints + end.paints,
            links: from.links + end.links,
            anchors: from.anchors + end.anchors,
            boxes: from.boxes + end.boxes,
        }
    }

    /// Adds a sink laid out aside, moved to (`dx`, `dy`).
    fn flex_place(&mut self, sink: Sink, dx: f32, dy: f32) {
        let from = self.sink.mark();
        self.sink.paints.extend(sink.paints);
        self.sink.links.extend(sink.links);
        self.sink.anchors.extend(sink.anchors);
        self.sink.boxes.extend(sink.boxes);
        let to = self.sink.mark();
        self.sink.offset_between(from, to, dx, dy);
    }

    /// An element item's (min-content, max-content) border-box widths.
    fn flex_item_widths(&mut self, c: NodeId, cw: f32) -> (f32, f32) {
        let pb = self.h_padding_border(self.style(c), cw);
        match &self.node(c).kind {
            Kind::Image(img) => {
                let img = img.clone();
                let w = self.image_box(c, &img, cw).0 + pb;
                (w, w)
            }
            _ => {
                let (min, max) = self.intrinsic_of(c);
                (min + pb, max + pb)
            }
        }
    }

    /// Flex container `id`'s content, its content box at (`x`, `y`), `w`
    /// wide and, where it's given, `height` high.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn flex(
        &mut self,
        id: NodeId,
        kids: &[NodeId],
        link: Option<(NodeId, u32)>,
        x: f32,
        y: f32,
        w: f32,
        height: Option<f32>,
        opacity: f32,
    ) -> Laid {
        if !self.spend() || !self.descend() {
            return Laid::default();
        }
        let f = self.flex_of(id).clone();
        let laid = match f.direction {
            FlexDirection::Row | FlexDirection::RowReverse => {
                self.flex_row(id, kids, link, x, y, w, height, opacity, &f)
            }
            FlexDirection::Column | FlexDirection::ColumnReverse => {
                self.flex_column(id, kids, link, x, y, w, height, opacity, &f)
            }
        };
        self.ascend();
        laid
    }

    #[allow(clippy::too_many_arguments)]
    fn flex_row(
        &mut self,
        id: NodeId,
        kids: &[NodeId],
        link: Option<(NodeId, u32)>,
        x: f32,
        y: f32,
        w: f32,
        height: Option<f32>,
        opacity: f32,
        f: &Flex,
    ) -> Laid {
        let reverse = f.direction == FlexDirection::RowReverse;
        let mut sources = self.flex_items(kids);
        if reverse {
            sources.reverse();
        }
        let mut items: Vec<Item> =
            sources.iter().map(|src| self.row_item(kids, src, w, f.align_items)).collect();
        let single = !f.wrap;
        let mut cursor = 0.0;
        let mut out = Laid::default();
        // Each line's items are laid out in place, where their main sizes put
        // them, then moved down to their places across the line once its
        // height is known: nothing is laid out aside and copied over.
        let until = std::mem::replace(&mut self.until, f32::INFINITY);
        let mut start = 0;
        while start < items.len() || start == 0 {
            // A line: as many items as fit, if it wraps.
            let mut end = start;
            let mut used = 0.0;
            while end < items.len() {
                let outer = items[end].outer_hypothetical();
                let gap = if end > start { f.column_gap } else { 0.0 };
                if f.wrap && end > start && used + gap + outer > w {
                    break;
                }
                used += gap + outer;
                end += 1;
            }
            let li = start;
            let line = &mut items[start..end];
            start = end.max(1);
            resolve(line, w, f.column_gap);
            let (mut at, between) = justify(line, w, f.column_gap, f.justify, reverse);
            if li > 0 {
                cursor += f.row_gap;
            }
            for it in line.iter_mut() {
                at += it.margin_start.unwrap_or(0.0);
                it.at = (x + at, y + cursor + it.cross_before);
                it.from = self.sink.mark();
                let laid = match it.node {
                    // Laid out at (0, 0) or copied from last time, then moved.
                    Some(c) => {
                        let laid = self.flex_item_kept(id, c, link, it.main, opacity);
                        let to = self.sink.mark();
                        self.sink.offset_between(it.from, to, it.at.0, it.at.1);
                        laid
                    }
                    None => {
                        let src = (None, it.run.clone());
                        self.flex_item_at(id, kids, &src, link, it.at.0, it.at.1, it.main, None, opacity)
                    }
                };
                it.to = self.sink.mark();
                (it.laid, it.cross) = (laid, laid.height);
                at += it.main + it.margin_end.unwrap_or(0.0) + between;
            }
            let mut cross =
                line.iter().map(|it| it.cross + it.cross_before + it.cross_after).fold(0.0, f32::max);
            if single && let Some(h) = height {
                cross = h;
            }
            // Stretched items as high as their line.
            for i in 0..line.len() {
                let it = &line[i];
                let want = cross - it.cross_before - it.cross_after;
                let Some(c) = it.node.filter(|_| it.stretch && it.align == Align::Stretch && want > it.cross)
                else {
                    continue;
                };
                let s = self.style(c);
                let draws = s.visible
                    && (!s.background.is_transparent() || s.border.iter().any(|b| b.used_width() > 0.0));
                if !draws {
                    // Nothing drawn at its height: only its box is taller.
                    let (from, to) = (line[i].from.boxes, line[i].to.boxes);
                    for (n, r, _) in &mut self.sink.boxes[from..to] {
                        if *n == c {
                            r.h = want;
                        }
                    }
                    (line[i].laid.height, line[i].cross) = (want, want);
                    continue;
                }
                let it = &line[i];
                let (from, to, (ix, iy), main) = (it.from, it.to, it.at, it.main);
                let (laid, sink) =
                    self.flex_item_box(id, kids, &(Some(c), 0..0), link, main, Some(want), opacity);
                let new_to = self.flex_replace(from, to, sink, ix, iy);
                // Later items' marks move by what this one's changed by.
                for later in &mut line[i + 1..] {
                    later.from = shift(later.from, to, new_to);
                    later.to = shift(later.to, to, new_to);
                }
                (line[i].to, line[i].laid, line[i].cross) = (new_to, laid, laid.height);
            }
            for it in line.iter() {
                let room = cross - it.cross - it.cross_before - it.cross_after;
                let dy = match it.align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::End => room,
                    Align::Center => room / 2.0,
                };
                if dy != 0.0 {
                    self.sink.offset_between(it.from, it.to, 0.0, dy);
                }
                let iy = it.at.1 + dy;
                if out.first_baseline.is_none() {
                    out.first_baseline = it.laid.first_baseline.map(|b| b + iy);
                }
                out.last_baseline = it.laid.last_baseline.map(|b| b + iy).or(out.last_baseline);
            }
            cursor += cross;
        }
        self.until = until;
        out.height = cursor;
        out
    }

    /// An item of a row, `cw` its container's width.
    fn row_item(&mut self, kids: &[NodeId], src: &Source, cw: f32, align_items: Align) -> Item {
        let mut it = Item {
            node: src.0,
            run: src.1.clone(),
            base: 0.0,
            min: 0.0,
            max: f32::INFINITY,
            main: 0.0,
            grow: 0.0,
            shrink: 1.0,
            margin_start: Some(0.0),
            margin_end: Some(0.0),
            cross_before: 0.0,
            cross_after: 0.0,
            align: align_items,
            laid: Laid::default(),
            sink: Sink::default(),
            cross: 0.0,
            stretch: false,
            frozen: false,
            clamped: 0.0,
            from: Mark::default(),
            to: Mark::default(),
            at: (0.0, 0.0),
        };
        let Some(c) = src.0 else {
            let (min, max) = self.run_intrinsic(&kids[src.1.clone()]);
            (it.base, it.min) = (max, min);
            return it;
        };
        let s = self.style(c);
        let pb = self.h_padding_border(s, cw);
        let fl = self.flex_of(c);
        (it.grow, it.shrink, it.align) = (fl.grow, fl.shrink, fl.align_self.unwrap_or(align_items));
        let basis = fl.basis;
        let margin = |l: Length| (l != Length::Auto).then(|| px(l, cw));
        (it.margin_start, it.margin_end) = (margin(s.margin[3]), margin(s.margin[1]));
        (it.cross_before, it.cross_after) = (px(s.margin[0], cw), px(s.margin[2], cw));
        it.stretch = s.height == Length::Auto;
        let (width, min_width, max_width, hidden) = (s.width, s.min_width, s.max_width, s.overflow_hidden);
        let given = |l: Length| matches!(l, Length::Px(_) | Length::Percent(_)).then(|| px(l, cw) + pb);
        let (min_content, max_content) = self.flex_item_widths(c, cw);
        it.base = match basis {
            Length::Px(_) | Length::Percent(_) => px(basis, cw) + pb,
            Length::Auto => given(width).unwrap_or(max_content),
        };
        it.max = given(max_width).unwrap_or(f32::INFINITY);
        // CSS's automatic minimum: no narrower than its content can go (or
        // than its width, if that's less), unless it hides what overflows.
        it.min = match given(min_width) {
            Some(m) => m,
            None if hidden => pb,
            None => given(width).map_or(min_content, |w| w.min(min_content)).min(it.max),
        };
        it
    }

    #[allow(clippy::too_many_arguments)]
    fn flex_column(
        &mut self,
        id: NodeId,
        kids: &[NodeId],
        link: Option<(NodeId, u32)>,
        x: f32,
        y: f32,
        w: f32,
        height: Option<f32>,
        opacity: f32,
        f: &Flex,
    ) -> Laid {
        let reverse = f.direction == FlexDirection::ColumnReverse;
        let mut sources = self.flex_items(kids);
        if reverse {
            sources.reverse();
        }
        let mut items = Vec::with_capacity(sources.len());
        for src in &sources {
            let it = self.column_item(id, kids, src, link, w, f.align_items, opacity);
            items.push(it);
        }
        // Without a height, the column is as high as its items: nothing to
        // grow into or shrink from.
        let avail = height.unwrap_or_else(|| {
            items.iter().map(Item::outer_hypothetical).sum::<f32>()
                + f.row_gap * items.len().saturating_sub(1) as f32
        });
        resolve(&mut items, avail, f.row_gap);
        let (mut at, between) = justify(&mut items, avail, f.row_gap, f.justify, reverse);
        let mut out = Laid::default();
        for (it, src) in items.iter_mut().zip(&sources) {
            if it.node.is_some() && it.main > it.laid.height + 0.01 {
                let (laid, sink) = self.flex_item_box(id, kids, src, link, it.cross, Some(it.main), opacity);
                (it.laid, it.sink) = (laid, sink);
            }
            at += it.margin_start.unwrap_or(0.0);
            let room = w - it.cross - it.cross_before - it.cross_after;
            let dx = it.cross_before
                + match it.align {
                    Align::Start | Align::Stretch => 0.0,
                    Align::End => room,
                    Align::Center => room / 2.0,
                };
            let (ix, iy) = (x + dx, y + at);
            if out.first_baseline.is_none() {
                out.first_baseline = it.laid.first_baseline.map(|b| b + iy);
            }
            out.last_baseline = it.laid.last_baseline.map(|b| b + iy).or(out.last_baseline);
            let sink = std::mem::take(&mut it.sink);
            self.flex_place(sink, ix, iy);
            at += it.main + it.margin_end.unwrap_or(0.0) + between;
        }
        out.height = at.max(0.0);
        if let Some(h) = height {
            out.height = h;
        }
        out
    }

    /// An item of a column `cw` wide, laid out at its width.
    #[allow(clippy::too_many_arguments)]
    fn column_item(
        &mut self,
        container: NodeId,
        kids: &[NodeId],
        src: &Source,
        link: Option<(NodeId, u32)>,
        cw: f32,
        align_items: Align,
        opacity: f32,
    ) -> Item {
        let mut it = Item {
            node: src.0,
            run: src.1.clone(),
            base: 0.0,
            min: 0.0,
            max: f32::INFINITY,
            main: 0.0,
            grow: 0.0,
            shrink: 1.0,
            margin_start: Some(0.0),
            margin_end: Some(0.0),
            cross_before: 0.0,
            cross_after: 0.0,
            align: align_items,
            laid: Laid::default(),
            sink: Sink::default(),
            cross: cw,
            stretch: true,
            frozen: false,
            clamped: 0.0,
            from: Mark::default(),
            to: Mark::default(),
            at: (0.0, 0.0),
        };
        let mut basis = Length::Auto;
        let mut given_height = None;
        let mut hidden = false;
        if let Some(c) = src.0 {
            let s = self.style(c);
            let pb = self.h_padding_border(s, cw);
            let fl = self.flex_of(c);
            (it.grow, it.shrink, it.align) = (fl.grow, fl.shrink, fl.align_self.unwrap_or(align_items));
            basis = fl.basis;
            let margin = |l: Length| (l != Length::Auto).then(|| px(l, cw));
            (it.margin_start, it.margin_end) = (margin(s.margin[0]), margin(s.margin[2]));
            (it.cross_before, it.cross_after) = (px(s.margin[3], cw), px(s.margin[1], cw));
            let pbv = px(s.padding[0], cw)
                + px(s.padding[2], cw)
                + s.border[0].used_width()
                + s.border[2].used_width();
            if let Length::Px(h) = s.height {
                given_height = Some(h + pbv);
            }
            if let Length::Px(b) = basis {
                basis = Length::Px(b + pbv);
            }
            hidden = s.overflow_hidden;
            let (width, min_width, max_width) = (s.width, s.min_width, s.max_width);
            let room = (cw - it.cross_before - it.cross_after).max(0.0);
            let given = |l: Length| matches!(l, Length::Px(_) | Length::Percent(_)).then(|| px(l, cw) + pb);
            it.cross = match given(width) {
                Some(w) => w,
                None if it.align == Align::Stretch => room,
                // Otherwise as wide as its content, within the column.
                None => {
                    let (min, max) = self.flex_item_widths(c, cw);
                    max.min(room).max(min)
                }
            };
            if let Some(m) = given(max_width) {
                it.cross = it.cross.min(m);
            }
            if let Some(m) = given(min_width) {
                it.cross = it.cross.max(m);
            }
        }
        let (laid, sink) = self.flex_item_box(container, kids, src, link, it.cross, None, opacity);
        it.base = match basis {
            Length::Px(b) => b,
            _ => given_height.unwrap_or(laid.height),
        };
        // No shorter than its content, unless it hides what overflows.
        it.min = if hidden { 0.0 } else { laid.height.min(given_height.unwrap_or(f32::INFINITY)) };
        (it.laid, it.sink) = (laid, sink);
        it
    }

    /// A flex container's (min-content, max-content) widths.
    pub(super) fn flex_intrinsic(&mut self, id: NodeId) -> (f32, f32) {
        let f = self.flex_of(id).clone();
        let kids = self.shown_children(id);
        let items = self.flex_items(&kids);
        let mut widths = Vec::with_capacity(items.len());
        for (node, run) in &items {
            widths.push(match node {
                Some(c) => self.contribution(*c),
                None => self.run_intrinsic(&kids[run.clone()]),
            });
        }
        let (mins, maxes) = (widths.iter().map(|w| w.0), widths.iter().map(|w| w.1));
        match f.direction {
            FlexDirection::Row | FlexDirection::RowReverse => {
                let gaps = f.column_gap * widths.len().saturating_sub(1) as f32;
                let min = if f.wrap { mins.fold(0.0, f32::max) } else { mins.sum::<f32>() + gaps };
                (min, maxes.sum::<f32>() + gaps)
            }
            _ => (mins.fold(0.0, f32::max), maxes.fold(0.0, f32::max)),
        }
    }
}

/// `m` moved by how far the mark `old` moved to `new`.
fn shift(m: Mark, old: Mark, new: Mark) -> Mark {
    let by = |m: usize, o: usize, n: usize| (m + n).saturating_sub(o);
    Mark {
        paints: by(m.paints, old.paints, new.paints),
        links: by(m.links, old.links, new.links),
        anchors: by(m.anchors, old.anchors, new.anchors),
        boxes: by(m.boxes, old.boxes, new.boxes),
    }
}

/// Resolves the items' main sizes in a line `avail` long (CSS Flexbox 9.7):
/// grown or shrunk by their factors, frozen at their limits.
fn resolve(items: &mut [Item], avail: f32, gap: f32) {
    let gaps = gap * items.len().saturating_sub(1) as f32;
    let margins: f32 =
        items.iter().map(|it| it.margin_start.unwrap_or(0.0) + it.margin_end.unwrap_or(0.0)).sum();
    let hypothetical: f32 = items.iter().map(Item::outer_hypothetical).sum::<f32>() + gaps;
    let growing = hypothetical < avail;
    for it in items.iter_mut() {
        let hypo = it.base.clamp(it.min, it.max.max(it.min));
        it.main = hypo;
        let factor = if growing { it.grow } else { it.shrink };
        it.frozen = factor == 0.0 || (growing && it.base > hypo) || (!growing && it.base < hypo);
    }
    let free_of = |items: &[Item]| {
        avail - gaps - margins - items.iter().map(|it| if it.frozen { it.main } else { it.base }).sum::<f32>()
    };
    let initial = free_of(items);
    for _ in 0..=items.len() {
        if items.iter().all(|it| it.frozen) {
            break;
        }
        let mut free = free_of(items);
        let factors: f32 =
            items.iter().filter(|it| !it.frozen).map(|it| if growing { it.grow } else { it.shrink }).sum();
        // Factors adding up to less than one take only that share of it.
        if factors < 1.0 && (initial * factors).abs() < free.abs() {
            free = initial * factors;
        }
        let scaled: f32 = items
            .iter()
            .filter(|it| !it.frozen)
            .map(|it| if growing { it.grow } else { it.shrink * it.base })
            .sum();
        let mut violation = 0.0;
        for it in items.iter_mut().filter(|it| !it.frozen) {
            let share = if growing { it.grow } else { it.shrink * it.base };
            let target = if scaled > 0.0 { it.base + free * share / scaled } else { it.base };
            let c = target.clamp(it.min, it.max.max(it.min));
            it.clamped = c - target;
            violation += c - target;
            it.main = c;
        }
        for it in items.iter_mut().filter(|it| !it.frozen) {
            it.frozen = violation == 0.0
                || (violation > 0.0 && it.clamped > 0.0)
                || (violation < 0.0 && it.clamped < 0.0);
        }
    }
    for it in items.iter_mut() {
        it.main = it.main.max(0.0);
    }
}

/// Where a line's first item starts, and the room between items: auto
/// margins take any room left first, then `justify-content` spreads it.
fn justify(items: &mut [Item], avail: f32, gap: f32, justify: Justify, reverse: bool) -> (f32, f32) {
    let n = items.len();
    let used: f32 = items.iter().map(Item::outer_main).sum::<f32>() + gap * n.saturating_sub(1) as f32;
    let free = avail - used;
    let autos = items
        .iter()
        .map(|it| it.margin_start.is_none() as usize + it.margin_end.is_none() as usize)
        .sum::<usize>();
    if autos > 0 {
        let each = free.max(0.0) / autos as f32;
        for it in items.iter_mut() {
            it.margin_start = Some(it.margin_start.unwrap_or(each));
            it.margin_end = Some(it.margin_end.unwrap_or(each));
        }
        return (0.0, gap);
    }
    let justify = match (justify, reverse) {
        (Justify::Start, true) => Justify::End,
        (Justify::End, true) => Justify::Start,
        (j, _) => j,
    };
    match justify {
        Justify::Start => (0.0, gap),
        Justify::End => (free, gap),
        Justify::Center => (free / 2.0, gap),
        Justify::SpaceBetween if n > 1 && free > 0.0 => (0.0, gap + free / (n - 1) as f32),
        Justify::SpaceBetween => (0.0, gap),
        Justify::SpaceAround if free > 0.0 => (free / n as f32 / 2.0, gap + free / n as f32),
        Justify::SpaceEvenly if free > 0.0 => (free / (n + 1) as f32, gap + free / (n + 1) as f32),
        Justify::SpaceAround | Justify::SpaceEvenly => (free / 2.0, gap),
    }
}
