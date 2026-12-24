//! Which of a plane's buffers a canvas or scroll view is drawn into, and what of
//! the one after is got ready (see [`crate::canvas_plane`] and
//! [`crate::scroll_plane`]). Nothing here is KMS's: the backend, the bench and the
//! tests each keep buffers and ask.
//!
//! A scroll view goes on being drawn into the buffer on screen until scrolling
//! reaches the picture's end. The *next* picture begins right there: at the end of
//! one going down, the view is at the top of the other. All it will show first is
//! already in view, or comes into it on the way, so [`next`] has it drawn a piece a
//! step, and no step draws a view's worth. The picture just left stays as it was,
//! for scrolling back.

use crate::alias::PxRect;
use crate::canvas_plane::{AHEAD, Lift, Picture, Plan, minus, plan};
use crate::damage::order_diff;
use crate::scene::Rect;

/// How much of what a scroll view shows may be drawn again in the buffer on screen.
/// The Pi's GPU stores finished tiles, so a row lit up as the pointer comes over it
/// is never seen half drawn, only a refresh early. (A click's repaint reaches from
/// the row selected before to the new one.) More goes into another buffer.
const IN_SIGHT: f32 = 0.5;
/// The fewest rows of the next picture worth a pass of their own.
const PIECE: f32 = 64.0;
/// At most this much of a view is got ready in a step, however fast it scrolls.
const MOST: f32 = 0.35;

/// What [`choose`] found to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    /// Show buffer `i` as it is.
    Show(usize),
    /// Draw `plan` into buffer `i`, then show it.
    Draw(usize, Plan),
    /// Draw the canvas on the GPU this frame.
    Fallback,
}

/// A plane's buffers, as far as choosing among them goes.
pub struct Buffers<'a> {
    /// The picture each holds, if any.
    pub pictures: &'a [Option<&'a Picture>],
    /// The one on screen, or about to be.
    pub showing: Option<usize>,
    /// Those nothing shows, the first to use first.
    pub free: &'a [usize],
    /// The parts of `showing` on screen, now or once a pending flip is done.
    pub seen: &'a [PxRect],
    /// They're drawn into through aliases, so a part of one can be drawn while the
    /// rest is on screen. (A scissored pass stores all of it again.)
    pub aliased: bool,
    /// How big they are, px.
    pub size: (u32, u32),
}

/// Which of `count` buffers may be drawn into, the first to use first: the one shown
/// before `showing` ([`Buffers::free`]), then the oldest. Not `showing`, nor `leaving`,
/// which a commit yet to flip takes off the screen. A flip is pending most of the
/// time while scrolling, so `previous` mustn't count as busy for that alone: it's the
/// picture to go back to.
pub fn free(
    count: usize,
    showing: Option<usize>,
    previous: Option<usize>,
    leaving: Option<usize>,
) -> Vec<usize> {
    let ok = |i: &usize| Some(*i) != showing && Some(*i) != leaving;
    previous.into_iter().chain((0..count).filter(|&i| Some(i) != previous)).filter(ok).collect()
}

/// What to do to show `lift` (drawn at `scale`): show the buffer on screen as it is,
/// draw what's missing into it if that's out of sight, or bring another up to date.
pub fn choose(b: &Buffers, lift: &Lift, scale: f32) -> Choice {
    let plan_for = |i: usize| plan(b.pictures[i], lift, scale, b.size);
    if let Some(i) = b.showing {
        match plan_for(i) {
            Plan::Draw { fresh: false, rects, .. } if rects.is_empty() => return Choice::Show(i),
            Plan::Fallback => return Choice::Fallback,
            p => {
                if let (Plan::Draw { fresh: false, rects, .. }, Some(picture)) = (&p, b.pictures[i])
                    && lift.whole
                    && b.aliased
                    && picture.in_sight(rects, b.seen) <= IN_SIGHT
                {
                    return Choice::Draw(i, p);
                }
            }
        }
    }
    // The one that needs the least drawn: for a scroll view, the picture got ready.
    let mut best: Option<(f32, usize, Plan)> = None;
    for &i in b.free {
        let p = plan_for(i);
        let cost = match &p {
            Plan::Fallback => return Choice::Fallback,
            Plan::Draw { fresh: true, .. } => f32::INFINITY,
            Plan::Draw { rects, .. } if lift.whole => rects.iter().map(Rect::area).sum(),
            Plan::Draw { .. } => 0.0,
        };
        if best.as_ref().is_none_or(|(least, ..)| cost < *least) {
            best = Some((cost, i, p));
        }
    }
    best.map_or(Choice::Fallback, |(_, i, p)| Choice::Draw(i, p))
}

/// What to draw into which free buffer now that scroll view `lift` has moved by
/// `moved` px (down if positive), so that its next picture is done by the time it's
/// needed. `None` if there's nothing to do.
pub fn next(b: &Buffers, lift: &Lift, moved: f32) -> Option<(usize, Plan)> {
    if !lift.whole || !b.aliased || moved == 0.0 {
        return None;
    }
    let on = b.pictures[b.showing?]?;
    let (shown, now, down) = (lift.shown(), on.extent(), moved > 0.0);
    let bottom = |r: &Rect| r.y + r.h;
    // How far there is to go in this one, and where the next begins.
    let (left, y) = if down {
        if lift.height <= bottom(&now) {
            return None;
        }
        (bottom(&now) - bottom(&shown), (bottom(&now) - shown.h).floor())
    } else {
        if now.y <= 0.0 {
            return None;
        }
        (shown.y - now.y, (now.y + shown.h).ceil() - now.h)
    };
    let origin = (on.origin.0, y);
    let holds =
        |i: usize| b.pictures[i].filter(|p| p.origin == origin && p.size == b.size && p.fill == lift.fill);
    let i = b.free.iter().copied().find(|&i| holds(i).is_some()).or_else(|| {
        // The one farthest from here: the other is the one just left.
        let far = |i: usize| b.pictures[i].map_or(f32::INFINITY, |p| (p.origin.1 - shown.y).abs());
        b.free.iter().copied().max_by(|&i, &j| far(i).total_cmp(&far(j)))
    })?;
    let blank = Picture::blank(lift, b.size, origin, on.zoom);
    let old = holds(i);
    let p = old.unwrap_or(&blank);
    let want = p.on_pixels(shown.expand(AHEAD));
    if want.is_empty() {
        return None;
    }
    let kept = p.valid.intersect(&want);
    let has = if kept.is_empty() { 0.0 } else { kept.h };
    // It shows a view and what's just past it when it's needed: as much of what's
    // missing as this step is of the way there.
    let missing = shown.h + AHEAD - has;
    let step = moved.abs();
    let rows = (missing * step / left.max(step)).clamp(PIECE, (shown.h * MOST).max(PIECE)).ceil();
    let h = (has + rows).min(want.h);
    // From the end the view comes to first.
    let valid = p.on_pixels(Rect { y: if down { want.y } else { bottom(&want) - h }, h, ..want });
    let mut rects = minus(valid, kept);
    if let Some(p) = old.filter(|_| !kept.is_empty()) {
        let mut changed = Vec::new();
        order_diff(&p.layers, &lift.layers, kept, &mut changed);
        rects.extend(changed.into_iter().map(|r| r.intersect(&kept)).filter(|r| !r.is_empty()));
    }
    let fresh = old.is_none();
    (!rects.is_empty()).then_some((i, Plan::Draw { origin, zoom: p.zoom, fresh, rects, valid }))
}
