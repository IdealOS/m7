//! Flexbox (`display: flex`), for first-party pages: a row or a column of
//! items, wrapped into lines or not, grown and shrunk to fit, spaced by
//! `justify-content` and `gap`, aligned by `align-items` and `align-self`.
//!
//! Left out: `order`, baseline alignment (taken as `flex-start`),
//! `align-content` (lines are packed at the start), wrapped columns, and
//! `min-height` (CSS's automatic minimum, the content's height, is used).

use super::*;
use crate::style::{Align, Flex, FlexDirection, Justify};

/// One flex item: an element child, or a run of text between them.
struct Item {
    /// The element, or none for a run of text (`run`).
    node: Option<NodeId>,
    run: Vec<NodeId>,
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

    /// The items flex container `id` makes of `kids`: each element its own,
    /// and each run of text between them one, unless it's only spaces.
    fn flex_items(&self, kids: &[NodeId]) -> Vec<(Option<NodeId>, Vec<NodeId>)> {
        let mut out = Vec::new();
        let mut run: Vec<NodeId> = Vec::new();
        let flush = |run: &mut Vec<NodeId>, out: &mut Vec<_>| {
            let shows = run.iter().any(|&c| match &self.node(c).kind {
                Kind::Text(t) => !t.trim().is_empty(),
                _ => false,
            });
            if shows {
                out.push((None, std::mem::take(run)));
            }
            run.clear();
        };
        for &c in kids {
            if matches!(self.node(c).kind, Kind::Text(_) | Kind::Break) {
                run.push(c);
            } else {
                flush(&mut run, &mut out);
                out.push((Some(c), Vec::new()));
            }
        }
        flush(&mut run, &mut out);
        out
    }

    /// A run of text's (min-content, max-content) widths, without the spaces
    /// at its ends: they hang at the ends of its lines, as in a browser.
    fn run_intrinsic(&mut self, run: &[NodeId]) -> (f32, f32) {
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
        item: &(Option<NodeId>, Vec<NodeId>),
        link: Option<(NodeId, u32)>,
        w: f32,
        forced: Option<f32>,
        opacity: f32,
    ) -> (Laid, Sink) {
        self.flex_aside(|e| match item {
            (Some(c), _) => {
                e.forced_height = forced;
                let before = e.sink.links.len();
                let laid = e.block_box(*c, 0.0, 0.0, w, opacity);
                e.forced_height = None;
                if let Some((ln, l)) = link
                    && e.node(*c).link.is_none()
                {
                    // An item inside a link: all of it is the link, as a
                    // block inside one is.
                    e.sink.links.truncate(before);
                    e.sink.links.push((ln, l, Rect { x: 0.0, y: 0.0, w, h: laid.height }));
                }
                laid
            }
            (None, run) => e.content(container, run, link, 0.0, 0.0, w, opacity),
        })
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
        let mut items: Vec<Item> = sources.iter().map(|src| self.row_item(src, w, f.align_items)).collect();
        // Lines: as many items as fit on each, if it wraps.
        let mut lines: Vec<std::ops::Range<usize>> = Vec::new();
        let mut start = 0;
        let mut used = 0.0;
        for (i, it) in items.iter().enumerate() {
            let outer = it.outer_hypothetical();
            let gap = if i > start { f.column_gap } else { 0.0 };
            if f.wrap && i > start && used + gap + outer > w {
                lines.push(start..i);
                (start, used) = (i, outer);
            } else {
                used += gap + outer;
            }
        }
        if start < items.len() || lines.is_empty() {
            lines.push(start..items.len());
        }
        let single = lines.len() == 1 && !f.wrap;
        let mut cursor = 0.0;
        let mut out = Laid::default();
        for (li, line) in lines.iter().enumerate() {
            let line = &mut items[line.clone()];
            resolve(line, w, f.column_gap);
            for it in line.iter_mut() {
                let src = (it.node, std::mem::take(&mut it.run));
                let (laid, sink) = self.flex_item_box(id, &src, link, it.main, None, opacity);
                it.run = src.1;
                (it.laid, it.sink, it.cross) = (laid, sink, laid.height);
            }
            let mut cross =
                line.iter().map(|it| it.cross + it.cross_before + it.cross_after).fold(0.0, f32::max);
            if single && let Some(h) = height {
                cross = h;
            }
            // Stretched items are laid out again as high as their line.
            for it in line.iter_mut() {
                let src = (it.node, std::mem::take(&mut it.run));
                let want = cross - it.cross_before - it.cross_after;
                if it.stretch
                    && it.align == Align::Stretch
                    && want > it.cross
                    && let Some(c) = it.node
                {
                    if self.box_paints(self.style(c), Rect::default(), 1.0).is_empty() {
                        // Nothing drawn at its height: only its box is taller.
                        for (n, r, _) in &mut it.sink.boxes {
                            if *n == c {
                                r.h = want;
                            }
                        }
                        (it.laid.height, it.cross) = (want, want);
                    } else {
                        let (laid, sink) = self.flex_item_box(id, &src, link, it.main, Some(want), opacity);
                        (it.laid, it.sink, it.cross) = (laid, sink, laid.height);
                    }
                }
                it.run = src.1;
            }
            let (mut at, between) = justify(line, w, f.column_gap, f.justify, reverse);
            if li > 0 {
                cursor += f.row_gap;
            }
            for it in line.iter_mut() {
                at += it.margin_start.unwrap_or(0.0);
                let room = cross - it.cross - it.cross_before - it.cross_after;
                let dy = cursor
                    + it.cross_before
                    + match it.align {
                        Align::Start | Align::Stretch => 0.0,
                        Align::End => room,
                        Align::Center => room / 2.0,
                    };
                let (ix, iy) = (x + at, y + dy);
                if out.first_baseline.is_none() {
                    out.first_baseline = it.laid.first_baseline.map(|b| b + iy);
                }
                out.last_baseline = it.laid.last_baseline.map(|b| b + iy).or(out.last_baseline);
                let sink = std::mem::take(&mut it.sink);
                self.flex_place(sink, ix, iy);
                at += it.main + it.margin_end.unwrap_or(0.0) + between;
            }
            cursor += cross;
        }
        out.height = cursor;
        out
    }

    /// An item of a row, `cw` its container's width.
    fn row_item(&mut self, src: &(Option<NodeId>, Vec<NodeId>), cw: f32, align_items: Align) -> Item {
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
        };
        let Some(c) = src.0 else {
            let (min, max) = self.run_intrinsic(&src.1);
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
            let it = self.column_item(id, src, link, w, f.align_items, opacity);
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
                let (laid, sink) = self.flex_item_box(id, src, link, it.cross, Some(it.main), opacity);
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
    fn column_item(
        &mut self,
        container: NodeId,
        src: &(Option<NodeId>, Vec<NodeId>),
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
        let (laid, sink) = self.flex_item_box(container, src, link, it.cross, None, opacity);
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
                None => self.run_intrinsic(run),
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

/// Resolves the items' main sizes in a line `avail` long (CSS Flexbox 9.7):
/// grown or shrunk by their factors, frozen at their limits.
fn resolve(items: &mut [Item], avail: f32, gap: f32) {
    let gaps = gap * items.len().saturating_sub(1) as f32;
    let margins: f32 =
        items.iter().map(|it| it.margin_start.unwrap_or(0.0) + it.margin_end.unwrap_or(0.0)).sum();
    let hypothetical: f32 = items.iter().map(Item::outer_hypothetical).sum::<f32>() + gaps;
    let growing = hypothetical < avail;
    let mut frozen = vec![false; items.len()];
    for (i, it) in items.iter_mut().enumerate() {
        let hypo = it.base.clamp(it.min, it.max.max(it.min));
        it.main = hypo;
        let factor = if growing { it.grow } else { it.shrink };
        if factor == 0.0 || (growing && it.base > hypo) || (!growing && it.base < hypo) {
            frozen[i] = true;
        }
    }
    let free_of = |items: &[Item], frozen: &[bool]| {
        avail
            - gaps
            - margins
            - items.iter().zip(frozen).map(|(it, &f)| if f { it.main } else { it.base }).sum::<f32>()
    };
    let initial = free_of(items, &frozen);
    for _ in 0..=items.len() {
        if frozen.iter().all(|&f| f) {
            break;
        }
        let mut free = free_of(items, &frozen);
        let factors: f32 = items
            .iter()
            .zip(&frozen)
            .filter(|(_, f)| !**f)
            .map(|(it, _)| if growing { it.grow } else { it.shrink })
            .sum();
        // Factors adding up to less than one take only that share of it.
        if factors < 1.0 && (initial * factors).abs() < free.abs() {
            free = initial * factors;
        }
        let scaled: f32 = items
            .iter()
            .zip(&frozen)
            .filter(|(_, f)| !**f)
            .map(|(it, _)| if growing { it.grow } else { it.shrink * it.base })
            .sum();
        let mut violation = 0.0;
        let mut clamped = vec![0.0f32; items.len()];
        for (i, it) in items.iter_mut().enumerate() {
            if frozen[i] {
                continue;
            }
            let share = if growing { it.grow } else { it.shrink * it.base };
            let target = if scaled > 0.0 { it.base + free * share / scaled } else { it.base };
            let c = target.clamp(it.min, it.max.max(it.min));
            clamped[i] = c - target;
            violation += c - target;
            it.main = c;
        }
        for i in 0..items.len() {
            if frozen[i] {
                continue;
            }
            if violation == 0.0
                || (violation > 0.0 && clamped[i] > 0.0)
                || (violation < 0.0 && clamped[i] < 0.0)
            {
                frozen[i] = true;
            }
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
