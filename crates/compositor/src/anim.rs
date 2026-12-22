//! Transitions: values the compositor moves smoothly to where they're set, instead
//! of jumping. Apps never animate anything themselves: they set the end value, and
//! the compositor draws the frames in between, so motion never waits on an app.
//!
//! What moves: positions (`x`, `y`) and colours, both props and the colours a
//! node's style gives it, and whole windows' opacity and shape ([`Channel::Opacity`]
//! and [`Channel::Morph`], drawn through window textures: see
//! [`crate::scene::Effect`]). Colours move in Oklab, so a fade looks even, alpha
//! included.
//!
//! A track is one node's channel moving from one value to another over a duration
//! with an easing. Setting a new target while a track runs starts the new one from
//! where the value is now, so nothing jumps. Time comes from [`Animator::tick`]:
//! the frame loop passes when the frame will reach the screen. With reduce motion
//! on, nothing animates: every change takes effect at once, except windows'
//! crossfades ([`Animator::start_window`]), which the window animations keep.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use protocol::NodeId;
use serde_json::Value;

use crate::scene::{MAX_STOPS, Rgba};
use crate::style::{BoxShadow, Shadows};

/// How long the colours of a widget changing state (hovered, pressed, focused)
/// take to fade.
pub const STATE_FADE: Duration = Duration::from_millis(120);
/// How long switching between the light and dark themes takes to fade.
pub const THEME_FADE: Duration = Duration::from_millis(250);
/// How long a window takes to fade and grow in when it opens.
pub const WINDOW_OPEN: Duration = Duration::from_millis(200);
/// How long a closed window's ghost takes to fade and shrink away.
pub const WINDOW_CLOSE: Duration = Duration::from_millis(150);
/// How long minimizing and restoring a window take.
pub const WINDOW_MINIMIZE: Duration = Duration::from_millis(250);
/// How long minimizing and restoring take with the genie effect: longer, as the
/// window has further to pour.
pub const WINDOW_GENIE: Duration = Duration::from_millis(400);
/// How long a window takes to zoom to its new size when it's maximized or put
/// back.
pub const WINDOW_ZOOM: Duration = Duration::from_millis(200);
/// How long a window's crossfade takes with reduce motion on, in place of any of
/// the above.
pub const WINDOW_FADE: Duration = Duration::from_millis(150);

/// What's moving on a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Channel {
    /// One of [`PROPS`].
    Prop(&'static str),
    /// A colour from the node's style.
    Style(StyleColor),
    /// A dialog's backdrop fading in, from 0 to 1.
    Appear,
    /// A whole window's opacity, 0 to 1, on a root child (or a closed window's
    /// ghost).
    Opacity,
    /// How far a whole window is drawn from its own frame toward another
    /// rectangle, 0 (its frame) to 1 (see [`crate::scene::Toward`]).
    Morph,
}

/// The props a node's `transition` can name.
pub const PROPS: [&str; 16] = [
    "x",
    "y",
    "color",
    "text_color",
    "border_color",
    "gradient",
    "border_gradient",
    // A group's transform (see crate::transform).
    "rotate",
    "scale",
    "scale_x",
    "scale_y",
    "skew_x",
    "skew_y",
    "origin_x",
    "origin_y",
    // A group's (see crate::groups).
    "opacity",
];

/// A colour a style gives a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StyleColor {
    Color,
    Background,
    Border,
    Accent,
    /// The colours of its `background-image`.
    Image,
    /// The colours of its border's gradient.
    BorderImage,
    /// Its `box-shadow`: offsets, blur, spread and colour.
    Shadow,
    /// Its `text-shadow`, as `box-shadow`'s.
    TextShadow,
    /// Its `text-outline`: each band's width (a spread) and colour.
    TextOutline,
}

/// A value a track moves between.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Val {
    Num(f32),
    Color(Rgba),
    /// A gradient's list of colours: the first `.1` of them.
    Colors([Rgba; MAX_STOPS], usize),
    /// A `box-shadow` list: each shadow's sizes move as numbers, its colour as
    /// colours do.
    Shadow(Shadows),
}

impl Val {
    /// Up to [`MAX_STOPS`] of `colors`, as a list a gradient's colours move as.
    pub fn colors(colors: &[Rgba]) -> Val {
        let len = colors.len().min(MAX_STOPS);
        let mut list = [Rgba::TRANSPARENT; MAX_STOPS];
        list[..len].copy_from_slice(&colors[..len]);
        Val::Colors(list, len)
    }
}

/// How a track speeds up and slows down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ease {
    Linear,
    In,
    Out,
    InOut,
}

impl Ease {
    pub fn parse(s: &str) -> Option<Ease> {
        Some(match s {
            "linear" => Ease::Linear,
            "ease-in" | "in" => Ease::In,
            "ease-out" | "out" | "ease" => Ease::Out,
            "ease-in-out" | "in-out" => Ease::InOut,
            _ => return None,
        })
    }

    /// Progress at time `t` (0 to 1), as a cubic.
    pub fn at(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::In => t * t * t,
            Ease::Out => 1.0 - (1.0 - t).powi(3),
            Ease::InOut => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
        }
    }
}

/// A transition a node asks for on one prop: how long, and how.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spec {
    pub duration: Duration,
    pub ease: Ease,
}

/// Longest transition a node may ask for.
pub const MAX_DURATION: Duration = Duration::from_secs(5);

/// What node props `p` ask for on `prop`: its `transition` prop names it with a
/// duration in milliseconds, or `[ms, "ease-in-out"]`. The default easing is
/// ease-out.
pub fn spec(p: &protocol::Props, prop: &str) -> Option<Spec> {
    let entry = p.get("transition")?.get(prop)?;
    let (ms, ease) = match entry {
        Value::Number(n) => (n.as_f64()?, Ease::Out),
        Value::Array(a) => {
            let ease = match a.get(1) {
                Some(e) => Ease::parse(e.as_str()?)?,
                None => Ease::Out,
            };
            (a.first()?.as_f64()?, ease)
        }
        _ => return None,
    };
    if !ms.is_finite() || ms <= 0.0 {
        return None;
    }
    let duration = Duration::from_secs_f64(ms / 1000.0).min(MAX_DURATION);
    Some(Spec { duration, ease })
}

#[derive(Debug, Clone)]
struct Track {
    from: Val,
    to: Val,
    /// When it started; `None` until the next tick, which starts it (a window's
    /// track, so its first frame shows where it starts).
    start: Option<Instant>,
    /// Its first frame was drawn ahead: see [`Animator::drawn_ahead`].
    ahead: Option<Ahead>,
    duration: Duration,
    ease: Ease,
}

/// How the next tick moves the start of a window's track whose first frame was drawn
/// ahead: to `frame` before that tick, but at most `most` later than it was. It ends
/// when it would have.
#[derive(Debug, Clone, Copy)]
struct Ahead {
    frame: Duration,
    most: Duration,
}

impl Track {
    fn at(&self, now: Instant) -> Val {
        let Some(start) = self.start else { return self.from };
        let t = now.saturating_duration_since(start).as_secs_f32() / self.duration.as_secs_f32().max(1e-6);
        let k = self.ease.at(t);
        match (self.from, self.to) {
            (Val::Num(a), Val::Num(b)) => Val::Num(a + (b - a) * k),
            (Val::Color(a), Val::Color(b)) => Val::Color(mix(a, b, k)),
            // Lists of the same length fade colour by colour; others can't.
            (Val::Colors(a, n), Val::Colors(b, m)) if n == m => {
                Val::Colors(std::array::from_fn(|i| mix(a[i], b[i], k)), n)
            }
            (Val::Shadow(a), Val::Shadow(b)) => Val::Shadow(mix_shadows(a, b, k)),
            (_, to) => to,
        }
    }
}

/// Every running track.
#[derive(Debug, Default)]
pub struct Animator {
    tracks: HashMap<(NodeId, Channel), Track>,
    /// How many tracks each node has, to skip nodes with none quickly.
    nodes: HashMap<NodeId, u32>,
    now: Option<Instant>,
    /// Make every change at once.
    pub reduce_motion: bool,
}

impl Animator {
    /// The time tracks are sampled at: the last [`Animator::tick`].
    pub fn now(&self) -> Instant {
        self.now.unwrap_or_else(Instant::now)
    }

    /// Move `node`'s `channel` from `from` to `to`. If it's already moving, it
    /// starts from where it is now instead.
    pub fn start(
        &mut self,
        node: NodeId,
        channel: Channel,
        from: Val,
        to: Val,
        duration: Duration,
        ease: Ease,
    ) {
        let from = self.value(node, channel).unwrap_or(from);
        if self.reduce_motion || duration.is_zero() || from == to {
            self.stop(node, channel);
            return;
        }
        self.insert(node, channel, Track { from, to, start: Some(self.now()), ahead: None, duration, ease });
    }

    /// Move a window's `channel` ([`Channel::Opacity`] or [`Channel::Morph`]) from
    /// `from` to `to`, starting at the next tick: its first frame shows `from`.
    /// Reduce motion doesn't stop it (the window animations make their own
    /// crossfades instead). If it's already moving, it starts from where it is.
    pub fn start_window(
        &mut self,
        node: NodeId,
        channel: Channel,
        from: f32,
        to: f32,
        duration: Duration,
        ease: Ease,
    ) {
        let from = match self.value(node, channel) {
            Some(Val::Num(n)) => n,
            _ => from,
        };
        if duration.is_zero() || from == to {
            self.stop(node, channel);
            return;
        }
        self.insert(
            node,
            channel,
            Track { from: Val::Num(from), to: Val::Num(to), start: None, ahead: None, duration, ease },
        );
    }

    fn insert(&mut self, node: NodeId, channel: Channel, track: Track) {
        if self.tracks.insert((node, channel), track).is_none() {
            *self.nodes.entry(node).or_default() += 1;
        }
    }

    /// The first frame of window `node`'s animation, the one just ticked, was spent
    /// drawing it ready to animate, which can take longer than a frame. Rather than
    /// skip what that took, go on from the next tick as if one `frame` had passed,
    /// starting at most `most` later. It ends when it would have, so it runs that much
    /// faster. Does nothing past the first frame.
    pub fn drawn_ahead(&mut self, node: NodeId, frame: Duration, most: Duration) {
        for channel in [Channel::Opacity, Channel::Morph] {
            if let Some(t) = self.tracks.get_mut(&(node, channel))
                && t.start.is_some()
                && t.start == self.now
            {
                t.ahead = Some(Ahead { frame, most });
            }
        }
    }

    /// Whether `node`'s `channel` started with the last tick, so it's at its start.
    pub fn starting(&self, node: NodeId, channel: Channel) -> bool {
        self.tracks.get(&(node, channel)).is_some_and(|t| t.start.is_some() && t.start == self.now)
    }

    /// Stop `node`'s `channel` where it ends.
    pub fn stop(&mut self, node: NodeId, channel: Channel) {
        if self.tracks.remove(&(node, channel)).is_some() {
            self.dec(node);
        }
    }

    fn dec(&mut self, node: NodeId) {
        if let Some(n) = self.nodes.get_mut(&node) {
            *n -= 1;
            if *n == 0 {
                self.nodes.remove(&node);
            }
        }
    }

    /// Where `node`'s `channel` is now, if it's moving.
    pub fn value(&self, node: NodeId, channel: Channel) -> Option<Val> {
        self.tracks.get(&(node, channel)).map(|t| t.at(self.now()))
    }

    /// Whether anything on `node` is moving.
    pub fn moving(&self, node: NodeId) -> bool {
        self.nodes.contains_key(&node)
    }

    /// The nodes with anything moving, in no particular order.
    pub fn nodes(&self) -> impl Iterator<Item = NodeId> + '_ {
        self.nodes.keys().copied()
    }

    /// Whether all that's moving on `node` is it as a whole: its place (`x` and
    /// `y`) or, for a window, its opacity and shape, none of which change what's
    /// drawn in it.
    pub fn only_whole(&self, node: NodeId) -> bool {
        self.tracks
            .keys()
            .filter(|(n, _)| *n == node)
            .all(|(_, c)| matches!(c, Channel::Prop("x" | "y") | Channel::Opacity | Channel::Morph))
    }

    /// Advance to `now`, dropping finished tracks. Returns whether any still run.
    pub fn tick(&mut self, now: Instant) -> bool {
        self.now = Some(now);
        for t in self.tracks.values_mut() {
            let start = *t.start.get_or_insert(now);
            if let Some(Ahead { frame, most }) = t.ahead.take() {
                let late = now.saturating_duration_since(start).saturating_sub(frame);
                let late = late.min(most).min(t.duration);
                t.start = Some(start + late);
                t.duration -= late;
            }
        }
        let done: Vec<(NodeId, Channel)> = self
            .tracks
            .iter()
            .filter(|(_, t)| t.start.is_some_and(|s| now >= s + t.duration))
            .map(|(k, _)| *k)
            .collect();
        for (node, channel) in done {
            self.stop(node, channel);
        }
        !self.tracks.is_empty()
    }

    pub fn is_animating(&self) -> bool {
        !self.tracks.is_empty()
    }

    /// Forget `node`'s tracks (it was destroyed).
    pub fn forget(&mut self, node: NodeId) {
        if self.nodes.remove(&node).is_some() {
            self.tracks.retain(|(n, _), _| *n != node);
        }
    }

    /// Stop everything (reduce motion was turned on).
    pub fn clear(&mut self) {
        self.tracks.clear();
        self.nodes.clear();
    }
}

// --- Oklab ----------------------------------------------------------------------------

fn to_linear(c: u8) -> f32 {
    let v = c as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// sRGB to Oklab (Björn Ottosson's matrices).
pub(crate) fn oklab(c: Rgba) -> [f32; 3] {
    let [r, g, b] = [to_linear(c.0[0]), to_linear(c.0[1]), to_linear(c.0[2])];
    let l = (0.412_221_47 * r + 0.536_332_55 * g + 0.051_445_99 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

pub(crate) fn from_oklab([ll, a, b]: [f32; 3], alpha: u8) -> Rgba {
    let l = (ll + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (ll - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (ll - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    Rgba([
        from_linear(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        from_linear(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s),
        from_linear(-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s),
        alpha,
    ])
}

/// The colour `k` of the way from `a` to `b`, in Oklab, alpha straight. A fully
/// transparent end takes the other end's colour, so a fade in or out doesn't pass
/// through black.
pub fn mix(a: Rgba, b: Rgba, k: f32) -> Rgba {
    let a = if a.0[3] == 0 { Rgba([b.0[0], b.0[1], b.0[2], 0]) } else { a };
    let b = if b.0[3] == 0 { Rgba([a.0[0], a.0[1], a.0[2], 0]) } else { b };
    let (x, y) = (oklab(a), oklab(b));
    let lab = [x[0] + (y[0] - x[0]) * k, x[1] + (y[1] - x[1]) * k, x[2] + (y[2] - x[2]) * k];
    let alpha = (a.0[3] as f32 + (b.0[3] as f32 - a.0[3] as f32) * k).round() as u8;
    from_oklab(lab, alpha)
}

/// `k` of the way from shadow `a` to `b`: each size moved along, and the colour
/// mixed as [`mix`] does. An inset shadow and an outer one can't move between
/// each other: it's `b` at once.
pub fn mix_shadow(a: BoxShadow, b: BoxShadow, k: f32) -> BoxShadow {
    if a.inset != b.inset {
        return b;
    }
    let at = |x: f32, y: f32| x + (y - x) * k;
    BoxShadow {
        dx: at(a.dx, b.dx),
        dy: at(a.dy, b.dy),
        blur: at(a.blur, b.blur).max(0.0),
        spread: at(a.spread, b.spread),
        color: mix(a.color, b.color, k),
        inset: b.inset,
    }
}

/// `k` of the way from list `a` to `b`, shadow by shadow in order. Lists
/// [`shadow_pair`] made are the same length; past the shorter, `b`'s.
pub fn mix_shadows(a: Shadows, b: Shadows, k: f32) -> Shadows {
    let list: Vec<BoxShadow> = b
        .as_slice()
        .iter()
        .enumerate()
        .map(|(i, &to)| a.as_slice().get(i).map_or(to, |&from| mix_shadow(from, to, k)))
        .collect();
    Shadows::new(&list)
}

/// The lists a `box-shadow` fades between, going from `old` to `new` (`None`
/// for none): paired by position, as CSS pairs them, the shorter padded with
/// clear copies of the longer's, so a shadow that comes or goes fades in or
/// out at its own size. `None` if there's nothing to fade.
pub fn shadow_pair(old: Option<Shadows>, new: Option<Shadows>) -> Option<(Shadows, Shadows)> {
    if old == new {
        return None;
    }
    let (a, b) = (old.unwrap_or_default(), new.unwrap_or_default());
    let n = a.len().max(b.len());
    let pad = |own: &[BoxShadow], other: &[BoxShadow]| -> Shadows {
        let list: Vec<BoxShadow> =
            (0..n).map(|i| own.get(i).copied().unwrap_or_else(|| other[i].clear())).collect();
        Shadows::new(&list)
    };
    Some((pad(a.as_slice(), b.as_slice()), pad(b.as_slice(), a.as_slice())))
}

/// `c` as a colour prop's text.
pub fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c.0[0], c.0[1], c.0[2], c.0[3])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn hexc(s: &str) -> Rgba {
        Rgba::parse(s).unwrap()
    }

    #[test]
    fn shadow_lists_pair_by_position_padded_clear_and_inset_against_outer_snaps() {
        let sh = |spread: f32, inset: bool, color: &str| BoxShadow {
            dx: 0.0,
            dy: 0.0,
            blur: 4.0,
            spread,
            color: hexc(color),
            inset,
        };
        let one = Shadows::new(&[sh(2.0, false, "#ff0000")]);
        let two = Shadows::new(&[sh(6.0, false, "#0000ff"), sh(1.0, true, "#000000")]);
        let (from, to) = shadow_pair(Some(one), Some(two)).unwrap();
        assert_eq!((from.len(), to.len()), (2, 2));
        assert_eq!(from.as_slice()[1], sh(1.0, true, "#000000").clear(), "padded with a clear copy");
        let mid = mix_shadows(from, to, 0.5);
        assert_eq!(mid.as_slice()[0].spread, 4.0);
        assert_eq!(mid.as_slice()[1].color.0[3], 128, "fading in");
        // Going away, the second fades out at its size.
        let (from, to) = shadow_pair(Some(two), Some(one)).unwrap();
        assert_eq!(to.as_slice()[1], sh(1.0, true, "#000000").clear());
        assert_eq!(mix_shadows(from, to, 0.5).as_slice()[1].spread, 1.0);
        // Inset against outer snaps to the new one.
        let outer = Shadows::new(&[sh(3.0, false, "#ff0000")]);
        let inset = Shadows::new(&[sh(3.0, true, "#0000ff")]);
        let (from, to) = shadow_pair(Some(outer), Some(inset)).unwrap();
        assert_eq!(mix_shadows(from, to, 0.1), inset);
        assert_eq!(shadow_pair(Some(one), Some(one)), None);
    }

    #[test]
    fn easings_start_at_zero_and_end_at_one() {
        for e in [Ease::Linear, Ease::In, Ease::Out, Ease::InOut] {
            assert_eq!((e.at(0.0), e.at(1.0)), (0.0, 1.0), "{e:?}");
            assert!(e.at(0.5) > 0.0 && e.at(0.5) < 1.0);
        }
        assert!(Ease::Out.at(0.2) > Ease::In.at(0.2), "ease-out starts fast");
    }

    #[test]
    fn colour_lists_fade_colour_by_colour_when_they_are_as_long() {
        let t0 = Instant::now();
        let mut a = Animator::default();
        a.tick(t0);
        let ms = |n: u64| Duration::from_millis(n);
        let (black, white) = (hexc("#000000"), hexc("#ffffff"));
        let from = Val::colors(&[black, white]);
        a.start(1, Channel::Prop("gradient"), from, Val::colors(&[white, black]), ms(100), Ease::Linear);
        a.tick(t0 + ms(50));
        let Some(Val::Colors(mid, 2)) = a.value(1, Channel::Prop("gradient")) else {
            panic!("a list of two")
        };
        assert_eq!(mid[0], mix(black, white, 0.5));
        assert_eq!(mid[1], mix(white, black, 0.5));
        // A list of another length can't fade into it, so it's there at once.
        let three = Val::colors(&[black, white, black]);
        a.start(2, Channel::Prop("gradient"), from, three, ms(100), Ease::Linear);
        a.tick(t0 + ms(60));
        assert_eq!(a.value(2, Channel::Prop("gradient")), Some(three));
    }

    #[test]
    fn colours_mix_in_oklab_and_round_trip() {
        for c in ["#000000ff", "#ffffffff", "#3b82f6ff", "#d9480f80"] {
            let c = hexc(c);
            assert_eq!(mix(c, c, 0.5), c);
            assert_eq!(mix(c, hexc("#123456ff"), 0.0), c);
        }
        // Halfway from black to white in Oklab is a mid grey, lighter than sRGB's 50%.
        let mid = mix(hexc("#000000"), hexc("#ffffff"), 0.5);
        assert!(mid.0[0] == mid.0[1] && mid.0[1] == mid.0[2] && mid.0[0] > 90 && mid.0[0] < 120, "{mid:?}");
        // Fading in from transparent keeps the colour and moves only alpha.
        let fade = mix(Rgba::TRANSPARENT, hexc("#3b82f6"), 0.5);
        assert_eq!((fade.0[0], fade.0[1], fade.0[2]), (0x3b, 0x82, 0xf6));
        assert!((fade.0[3] as i32 - 128).abs() <= 1);
    }

    #[test]
    fn a_track_moves_then_ends_and_a_new_target_starts_from_where_it_is() {
        let t0 = Instant::now();
        let mut a = Animator::default();
        a.tick(t0);
        let ms = |n: u64| Duration::from_millis(n);
        a.start(1, Channel::Prop("x"), Val::Num(0.0), Val::Num(100.0), ms(100), Ease::Linear);
        assert!(a.moving(1) && a.is_animating());
        a.tick(t0 + ms(50));
        assert_eq!(a.value(1, Channel::Prop("x")), Some(Val::Num(50.0)));
        // Retarget halfway: the new track starts at 50, not 0.
        a.start(1, Channel::Prop("x"), Val::Num(0.0), Val::Num(0.0), ms(100), Ease::Linear);
        assert_eq!(a.value(1, Channel::Prop("x")), Some(Val::Num(50.0)));
        a.tick(t0 + ms(100));
        assert_eq!(a.value(1, Channel::Prop("x")), Some(Val::Num(25.0)));
        assert!(!a.tick(t0 + ms(150)), "finished");
        assert!(!a.moving(1) && a.value(1, Channel::Prop("x")).is_none());
        // Reduce motion: nothing starts.
        a.reduce_motion = true;
        a.start(2, Channel::Prop("y"), Val::Num(0.0), Val::Num(10.0), ms(100), Ease::Out);
        assert!(!a.is_animating());
    }

    #[test]
    fn a_nodes_transition_prop_names_durations_and_easings() {
        let p =
            json!({"transition": {"x": 200, "color": [150, "ease-in-out"], "y": [0], "text_color": "fast"}});
        let p = p.as_object().unwrap();
        assert_eq!(spec(p, "x"), Some(Spec { duration: Duration::from_millis(200), ease: Ease::Out }));
        assert_eq!(spec(p, "color").map(|s| s.ease), Some(Ease::InOut));
        assert_eq!(spec(p, "y"), None, "zero");
        assert_eq!(spec(p, "text_color"), None);
        assert_eq!(spec(p, "border_color"), None);
        let long = json!({"transition": {"x": 60_000}});
        assert_eq!(spec(long.as_object().unwrap(), "x").unwrap().duration, MAX_DURATION);
    }
}
