//! Frame timing for the on-screen readout and the M1 performance check, and what
//! each drag looked like on screen ([`DragStats`]).

use std::fmt;
use std::time::{Duration, Instant};

use crate::gpu_work::GpuWork;

/// The CPU work of one phase of getting a frame ready (computing styles, laying out,
/// building the draw list), added up over many runs: how long it took, how many
/// times it ran, and how many nodes it went through. Each phase leaves out the
/// time of the others it sets off (layout measuring text asks for styles), so
/// phases add up rather than overlap.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Work {
    pub time: Duration,
    pub runs: u32,
    pub nodes: usize,
}

impl Work {
    /// One more run that took `time` and went through `nodes` nodes.
    pub fn add(&mut self, time: Duration, nodes: usize) {
        self.time += time;
        self.runs += 1;
        self.nodes += nodes;
    }

    /// The two added together.
    pub fn plus(self, o: Work) -> Work {
        Work { time: self.time + o.time, runs: self.runs + o.runs, nodes: self.nodes + o.nodes }
    }

    /// e.g. `3× 1.24 ms 4120 nodes`, or `-` if it never ran.
    pub fn summary(&self) -> String {
        if self.runs == 0 {
            return "-".into();
        }
        format!("{}× {:.2} ms {} nodes", self.runs, self.time.as_secs_f64() * 1000.0, self.nodes)
    }
}

/// The CPU phases before drawing, as [`Work`]s: what the desktop did to get frames
/// ready since they were last taken.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Phases {
    /// Computing nodes' styles ([`crate::scene::Scene::styles`]).
    pub styles: Work,
    /// Laying out ([`crate::layout::Layout::run`]), styles left out.
    pub layout: Work,
    /// Of `layout`: laying out html nodes' trees (`nodes` counts the html nodes).
    /// The rest of `layout` is the widgets' own: taffy, and measuring their text.
    pub html: Work,
    /// Building the draw list ([`crate::scene::Scene::draw_list`]), styles left out.
    pub draw_list: Work,
}

impl Phases {
    pub fn plus(self, o: Phases) -> Phases {
        Phases {
            styles: self.styles.plus(o.styles),
            layout: self.layout.plus(o.layout),
            html: self.html.plus(o.html),
            draw_list: self.draw_list.plus(o.draw_list),
        }
    }

    /// One line for the log: `styles … · layout … · draw list …`, with the html
    /// part of layout, `(html …)`, when there was some.
    pub fn summary(&self) -> String {
        let html =
            if self.html.runs > 0 { format!(" (html {})", self.html.summary()) } else { String::new() };
        format!(
            "styles {} · layout {}{html} · draw list {}",
            self.styles.summary(),
            self.layout.summary(),
            self.draw_list.summary()
        )
    }
}

#[derive(Debug, Default)]
pub struct FrameTimer {
    frames: u32,
    total: Duration,
    worst: Duration,
    quads: usize,
    texts: usize,
    /// New video frames put on the video plane, which the GPU doesn't draw.
    video: u32,
    /// The desktop's CPU phases over the same window.
    phases: Phases,
}

impl FrameTimer {
    /// Add the desktop's CPU phases since they were last taken.
    pub fn record_phases(&mut self, p: Phases) {
        self.phases = self.phases.plus(p);
    }

    /// The CPU phases since the last [`FrameTimer::reset_window`], as one line.
    pub fn phases_summary(&self) -> String {
        self.phases.summary()
    }

    pub fn record(&mut self, cpu: Duration, quads: usize, texts: usize) {
        self.frames += 1;
        self.total += cpu;
        self.worst = self.worst.max(cpu);
        self.quads = quads;
        self.texts = texts;
    }

    /// A new video frame went on the video plane.
    pub fn record_video_frame(&mut self) {
        self.video += 1;
    }

    pub fn reset_window(&mut self) {
        let (quads, texts) = (self.quads, self.texts);
        *self = FrameTimer { quads, texts, ..Default::default() };
    }

    /// The window's frames as numbers, for the `screen` method.
    pub fn stats(&self) -> protocol::scene::FrameStats {
        let avg = if self.frames == 0 { 0.0 } else { self.total.as_secs_f64() * 1000.0 / self.frames as f64 };
        protocol::scene::FrameStats {
            fps: self.frames,
            avg_ms: avg as f32,
            max_ms: (self.worst.as_secs_f64() * 1000.0) as f32,
        }
    }

    /// One line for the top bar, e.g. `60 fps · avg 1.8 ms · max 3.1 ms · 412 quads`,
    /// then `· 30 video` while video frames went to the video plane.
    pub fn summary(&self) -> String {
        let video = if self.video > 0 { format!(" · {} video", self.video) } else { String::new() };
        if self.frames == 0 {
            return format!("idle · {} quads · {} texts{video}", self.quads, self.texts);
        }
        let avg = self.total.as_secs_f64() * 1000.0 / self.frames as f64;
        format!(
            "{} fps · avg {:.1} ms · max {:.1} ms · {} quads{video}",
            self.frames,
            avg,
            self.worst.as_secs_f64() * 1000.0,
            self.quads
        )
    }
}

/// Log the last second's CPU phases (see [`Phases`]), if anything ran: at info
/// level with `--continuous`, else at debug level under the `compositor::phases`
/// target, so `RUST_LOG=info,compositor::phases=debug` turns it on.
pub fn log_phases(timer: &FrameTimer, continuous: bool) {
    if timer.phases == Phases::default() {
        return;
    }
    let line = timer.phases_summary();
    if continuous {
        log::info!(target: "compositor::phases", "{line}");
    } else {
        log::debug!(target: "compositor::phases", "{line}");
    }
}

/// Where a slow frame's time went, as the KMS backend logs it. The parts it names
/// don't overlap, but for those in brackets, which are of the part before them; what
/// they leave of the whole is said last.
#[derive(Debug, Default, Clone, Copy)]
pub struct SlowFrame {
    /// From starting the draw list to the frame being ready to flip.
    pub cost: Duration,
    /// What was held or animating: `resize`, `window animation`.
    pub during: Option<&'static str>,
    /// Since the frame before it was handed to the display. After 50 ms the Pi's GPU
    /// is powered off, and takes 13 to 20 ms to come back.
    pub idle: Option<Duration>,
    /// The share of the screen (0 to 1) redrawn.
    pub redrawn: f64,
    /// Before `cost`, in the same turn: strips of big pictures sent ahead
    /// ([`crate::headless::Offscreen::upload_ahead`]). The GPU does them first.
    pub ahead: GpuWork,
    pub list: Duration,
    /// Getting the video, background and window planes ready, and the driver's calls
    /// in that.
    pub planes: Duration,
    pub planes_work: GpuWork,
    pub canvas: Duration,
    pub canvas_work: GpuWork,
    pub encode: Duration,
    /// Of `encode`: shaping text, preparing its glyphs, and the driver's calls. The
    /// rest of it is recording the passes.
    pub shape: Duration,
    pub glyphs: Duration,
    pub work: GpuWork,
    pub gpu: Duration,
    /// Of `gpu`: waiting for the driver to hand the frame, and a window drawn for its
    /// plane, to the kernel.
    pub fence: Duration,
}

impl fmt::Display for SlowFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        write!(f, "slow frame, {:.0} ms (", ms(self.cost))?;
        if let Some(what) = self.during {
            write!(f, "{what}, ")?;
        }
        match self.idle {
            Some(idle) => write!(f, "{:.0} ms after the last", ms(idle))?,
            None => write!(f, "the first")?,
        }
        write!(f, ", redrew {:.0}%", self.redrawn * 100.0)?;
        if self.ahead != GpuWork::default() {
            write!(f, "; sent ahead: {}", self.ahead)?;
        }
        write!(f, "): draw list {:.1} ms", ms(self.list))?;
        for (name, took, work) in
            [("planes", self.planes, self.planes_work), ("canvas plane", self.canvas, self.canvas_work)]
        {
            write!(f, ", {name} {:.1} ms", ms(took))?;
            if work != GpuWork::default() {
                write!(f, " ({work})")?;
            }
        }
        let recording = self.encode.saturating_sub(self.shape + self.glyphs + self.work.time());
        write!(
            f,
            ", encode {:.1} ms (shaping {:.1}, glyphs {:.1}, recording {:.1}",
            ms(self.encode),
            ms(self.shape),
            ms(self.glyphs),
            ms(recording)
        )?;
        if self.work != GpuWork::default() {
            write!(f, ", {}", self.work)?;
        }
        let named = self.list + self.planes + self.canvas + self.encode + self.gpu;
        write!(
            f,
            "), gpu {:.1} ms (fence {:.1}), other {:.1} ms",
            ms(self.gpu),
            ms(self.fence),
            ms(self.cost.saturating_sub(named))
        )
    }
}

/// What one drag (anything [`crate::desktop::Desktop::holding`] names) looked like on
/// screen, logged as one line when it ends. The KMS backend fills it in: each frame
/// as it's queued, then the vblank that showed it.
///
/// - **Refreshes apart:** how many display refreshes passed between frames reaching
///   the screen. All 1s is full frame rate; a mix of 1s and 2s is uneven motion
///   (judder), which looks worse than a steady 2. Pauses in the drag show as 3+.
/// - **Draw:** each frame's cost, as the frame-time readout counts it. Of frames
///   the GPU drew, its parts too: the draw list, encoding, and the GPU (submit to
///   done), the mean share of the screen redrawn, and how much of encoding was
///   submitting.
/// - **Input to screen:** from reading the newest input a frame drew to the vblank
///   that showed it. Timed from when the compositor read the input, so the kernel's
///   and libinput's queueing before that isn't counted.
/// - **Cursor off by:** at each vblank, how far the cursor on screen was from where
///   the pointer was when the frame under it was drawn: how far the grab point slid.
///   The cursor position is the one last given to the display before the vblank was
///   seen, so a move just after a vblank can count against it.
#[derive(Debug)]
pub struct DragStats {
    what: &'static str,
    period: Duration,
    draws: Vec<Duration>,
    shown: Vec<Instant>,
    latency: Vec<Duration>,
    gaps: Vec<f32>,
    /// The frame waiting for its vblank: where the pointer was, and when the newest
    /// input in it was read.
    queued: Option<((f32, f32), Instant)>,
    /// Frames with the window on an overlay plane, and how many of those drew it
    /// into the plane's buffer first.
    on_plane: usize,
    plane_draws: usize,
    /// Of frames the GPU drew: draw list, encode and GPU ms, the share of the screen
    /// redrawn, and the ms of encode that were submitting.
    parts: Vec<[f64; 5]>,
    /// Frames that waited to be drawn from newer input ([`crate::pacing`]).
    waited: usize,
    /// Those of them that missed the vblank they waited for.
    missed: usize,
}

impl DragStats {
    pub fn new(what: &'static str, refresh_hz: u32) -> DragStats {
        DragStats {
            what,
            period: Duration::from_secs_f64(1.0 / f64::from(refresh_hz.max(1))),
            draws: Vec::new(),
            shown: Vec::new(),
            latency: Vec::new(),
            gaps: Vec::new(),
            queued: None,
            on_plane: 0,
            plane_draws: 0,
            parts: Vec::new(),
            waited: 0,
            missed: 0,
        }
    }

    /// The frame just queued had the window on an overlay plane, `drawn` into its
    /// buffer for it or not.
    pub fn on_plane(&mut self, drawn: bool) {
        self.on_plane += 1;
        self.plane_draws += usize::from(drawn);
    }

    /// A frame that cost `cost` to draw, drawn with the pointer at `pointer` from input
    /// read at `input_at`, was queued for the next vblank.
    pub fn queued(&mut self, cost: Duration, pointer: (f32, f32), input_at: Instant) {
        self.draws.push(cost);
        self.queued = Some((pointer, input_at));
    }

    /// The frame just queued was started late, for newer input.
    pub fn waited(&mut self) {
        self.waited += 1;
    }

    /// A frame that was started late missed its vblank.
    pub fn missed(&mut self) {
        self.missed += 1;
    }

    /// The frame just queued was drawn by the GPU: its draw list, encoding (`submit` of
    /// it submitting) and GPU time, and the share of the screen (0 to 1) it redrew.
    pub fn drew(&mut self, listed: Duration, encode: Duration, submit: Duration, gpu: Duration, area: f64) {
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        self.parts.push([ms(listed), ms(encode), ms(gpu), area, ms(submit)]);
    }

    /// The queued frame reached the screen at `vblank`, with the cursor at `cursor`.
    pub fn shown(&mut self, vblank: Instant, cursor: (f32, f32)) {
        let Some((pointer, input_at)) = self.queued.take() else { return };
        self.shown.push(vblank);
        self.latency.push(vblank.saturating_duration_since(input_at));
        self.gaps.push((cursor.0 - pointer.0).hypot(cursor.1 - pointer.1));
    }

    /// One line for the log, or `None` if no frame of the drag reached the screen.
    pub fn summary(&self) -> Option<String> {
        let (first, last) = (self.shown.first()?, self.shown.last()?);
        let mut apart = [0usize; 3];
        for pair in self.shown.windows(2) {
            let refreshes = ((pair[1] - pair[0]).as_secs_f64() / self.period.as_secs_f64()).round() as usize;
            apart[refreshes.clamp(1, 3) - 1] += 1;
        }
        let ms = |d: Duration| d.as_secs_f64() * 1000.0;
        let draws: Vec<f64> = self.draws.iter().map(|&d| ms(d)).collect();
        let latency: Vec<f64> = self.latency.iter().map(|&d| ms(d)).collect();
        let gaps: Vec<f64> = self.gaps.iter().map(|&g| f64::from(g)).collect();
        let part = |i: usize| -> Vec<f64> { self.parts.iter().map(|p| p[i]).collect() };
        let parts = if self.parts.is_empty() {
            String::new()
        } else {
            let (list, encode, gpu) = (part(0), part(1), part(2));
            format!(
                " · of {} drawn: draw list p50 {:.1}, encode p50 {:.1} p99 {:.1}, gpu p50 {:.1} p99 {:.1} ms, redrew {:.0}%, submit p50 {:.1} p99 {:.1} ms",
                self.parts.len(),
                percentile(&list, 0.5),
                percentile(&encode, 0.5),
                percentile(&encode, 0.99),
                percentile(&gpu, 0.5),
                percentile(&gpu, 0.99),
                part(3).iter().sum::<f64>() / self.parts.len() as f64 * 100.0,
                percentile(&part(4), 0.5),
                percentile(&part(4), 0.99),
            )
        };
        let plane = if self.on_plane > 0 {
            format!(" · on a plane ×{} (drawn into it ×{})", self.on_plane, self.plane_draws)
        } else {
            String::new()
        };
        let late = if self.waited > 0 {
            format!(" · started late ×{} (missed ×{})", self.waited, self.missed)
        } else {
            String::new()
        };
        Some(format!(
            "drag ({}): {} frames in {:.2} s · refreshes apart 1 ×{} 2 ×{} 3+ ×{} · draw p50 {:.1} p99 {:.1} max {:.1} ms · input to screen p50 {:.1} p99 {:.1} ms · cursor off by p50 {:.1} max {:.1} px{}{}{}",
            self.what,
            self.shown.len(),
            (*last - *first).as_secs_f64(),
            apart[0],
            apart[1],
            apart[2],
            percentile(&draws, 0.5),
            percentile(&draws, 0.99),
            percentile(&draws, 1.0),
            percentile(&latency, 0.5),
            percentile(&latency, 0.99),
            percentile(&gaps, 0.5),
            percentile(&gaps, 1.0),
            parts,
            plane,
            late,
        ))
    }
}

/// The `p`th quantile (0 to 1) of `values` by nearest rank; 0 for none.
pub fn percentile(values: &[f64], p: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let rank = (p * sorted.len() as f64).ceil() as usize;
    sorted.get(rank.saturating_sub(1)).copied().unwrap_or(0.0)
}

/// The frames an animated background cost over the last second, for the
/// Inspector (`inspect_background`): when each was drawn and how long it took.
#[derive(Debug, Default)]
pub struct BackgroundMeter {
    frames: std::collections::VecDeque<(Instant, Duration)>,
}

/// How far back [`BackgroundMeter`] looks.
const METER_WINDOW: Duration = Duration::from_secs(1);

impl BackgroundMeter {
    /// A frame drawn for the background at `at` that took `cost`.
    pub fn record(&mut self, at: Instant, cost: Duration) {
        self.frames.push_back((at, cost));
        self.forget(at);
    }

    /// Drop frames more than a second before `now`.
    fn forget(&mut self, now: Instant) {
        while self.frames.front().is_some_and(|(at, _)| now.saturating_duration_since(*at) >= METER_WINDOW) {
            self.frames.pop_front();
        }
    }

    /// Over the second before `now`: how many frames, their average time in
    /// milliseconds, and the share of the second spent drawing them.
    pub fn last_second(&mut self, now: Instant) -> (u32, f64, f64) {
        self.forget(now);
        let n = self.frames.len() as u32;
        let total: Duration = self.frames.iter().map(|(_, c)| *c).sum();
        let ms = if n == 0 { 0.0 } else { total.as_secs_f64() * 1000.0 / f64::from(n) };
        (n, ms, (total.as_secs_f64() / METER_WINDOW.as_secs_f64()).min(1.0))
    }
}

/// How far the cursor trails the mouse: for each batch of moves, the time from the
/// kernel's stamp on the oldest one to the hardware cursor having moved. The loop
/// that draws also moves the cursor, so whatever holds it up (a slow frame, a flip
/// waited for, no CPU to run on) shows up here, whichever it is.
#[derive(Debug, Default)]
pub struct PointerLag {
    lags: Vec<f64>,
}

/// A cursor this far behind the mouse, in milliseconds, is one to see, so worth a
/// line in the log: about three frames.
const POINTER_LAG_SEEN: f64 = 50.0;

impl PointerLag {
    pub fn record(&mut self, lag: Duration) {
        self.lags.push(lag.as_secs_f64() * 1000.0);
    }

    /// What was recorded since last asked, and whether any of it was enough to see.
    pub fn take(&mut self) -> Option<(String, bool)> {
        let lags = std::mem::take(&mut self.lags);
        if lags.is_empty() {
            return None;
        }
        let max = lags.iter().copied().fold(0.0, f64::max);
        let line = format!(
            "pointer: {} moves, behind the mouse by {:.1} ms (median), {:.1} ms (p95), {max:.1} ms (most)",
            lags.len(),
            percentile(&lags, 0.5),
            percentile(&lags, 0.95),
        );
        Some((line, max >= POINTER_LAG_SEEN))
    }
}

/// What of a call's time was computing styles and laying out, and the nodes laid
/// out: counters that only grow between frames, so two readings subtract.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct CallParts {
    pub styles: Duration,
    pub layout: Duration,
    pub nodes: usize,
}

impl CallParts {
    /// What was done between reading `before` and this.
    pub fn since(self, before: CallParts) -> CallParts {
        CallParts {
            styles: self.styles.saturating_sub(before.styles),
            layout: self.layout.saturating_sub(before.layout),
            nodes: self.nodes.saturating_sub(before.nodes),
        }
    }
}

/// Calls from the bus that held the frame loop for a noticeable part of a frame,
/// tallied by kind and reported once a minute: which ones are worth moving off
/// the frame thread (#1440).
#[derive(Default)]
pub struct CallTally {
    /// By kind: how many, their time in all, the longest, and what of that
    /// time was styling and layout.
    kinds: Vec<(String, u32, Duration, Duration, CallParts)>,
    since: Option<Instant>,
}

impl CallTally {
    /// A call counts from half a 60 Hz frame.
    pub const NOTICED: Duration = Duration::from_millis(8);
    const EVERY: Duration = Duration::from_secs(60);

    /// Note that a call of kind `name` took `took`, `parts` of it styling and
    /// layout, `now`.
    pub fn note(&mut self, name: &str, took: Duration, parts: CallParts, now: Instant) {
        if took < Self::NOTICED {
            return;
        }
        self.since.get_or_insert(now);
        match self.kinds.iter_mut().find(|(n, ..)| n == name) {
            Some((_, count, all, longest, p)) => {
                *count += 1;
                *all += took;
                *longest = (*longest).max(took);
                p.styles += parts.styles;
                p.layout += parts.layout;
                p.nodes += parts.nodes;
            }
            None => self.kinds.push((name.to_string(), 1, took, took, parts)),
        }
    }

    /// The minute's tally as a line, once a minute has passed since its first
    /// call: the kinds by time in all, most first. Then it starts again.
    pub fn line(&mut self, now: Instant) -> Option<String> {
        if now.duration_since(self.since?) < Self::EVERY {
            return None;
        }
        self.since = None;
        let mut kinds = std::mem::take(&mut self.kinds);
        kinds.sort_by_key(|k| std::cmp::Reverse(k.2));
        let parts: Vec<String> = kinds
            .iter()
            .map(|(name, count, all, longest, p)| {
                let ms = |d: &Duration| d.as_secs_f64() * 1e3;
                // What the time was made of, for calls that styled or laid out.
                let made_of = if p.styles.is_zero() && p.layout.is_zero() {
                    String::new()
                } else {
                    format!("; styles {:.0}, layout {:.0} of {} nodes", ms(&p.styles), ms(&p.layout), p.nodes)
                };
                format!("{name} ×{count} ({:.0} ms in all, longest {:.0}{made_of})", ms(all), ms(longest))
            })
            .collect();
        Some(format!(
            "calls of {} ms or more in the last minute: {}",
            Self::NOTICED.as_millis(),
            parts.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_on_its_plane_counts_beside_the_frames_drawn() {
        let mut t = FrameTimer::default();
        t.record_video_frame();
        t.record_video_frame();
        assert_eq!(t.summary(), "idle · 0 quads · 0 texts · 2 video");
        t.record(Duration::from_millis(4), 10, 2);
        assert_eq!(t.summary(), "1 fps · avg 4.0 ms · max 4.0 ms · 10 quads · 2 video");
        t.reset_window();
        assert_eq!(t.summary(), "idle · 10 quads · 2 texts", "counted afresh");
    }

    #[test]
    fn work_adds_up_and_summarises() {
        let mut w = Work::default();
        assert_eq!(w.summary(), "-", "never ran");
        w.add(Duration::from_micros(1500), 10);
        w.add(Duration::from_micros(500), 30);
        assert_eq!(w.summary(), "2× 2.00 ms 40 nodes");
        let p = Phases { styles: w, ..Phases::default() }.plus(Phases { layout: w, ..Phases::default() });
        assert_eq!(p.summary(), "styles 2× 2.00 ms 40 nodes · layout 2× 2.00 ms 40 nodes · draw list -");
        let mut t = FrameTimer::default();
        t.record_phases(p);
        t.record_phases(p);
        assert!(t.phases_summary().starts_with("styles 4× 4.00 ms 80 nodes"), "{}", t.phases_summary());
        t.reset_window();
        assert_eq!(t.phases_summary(), "styles - · layout - · draw list -");
        let p = Phases { layout: w, html: Work { runs: 1, nodes: 1, time: Duration::from_micros(250) }, ..p };
        assert!(
            p.summary().contains("layout 2× 2.00 ms 40 nodes (html 1× 0.25 ms 1 nodes) · "),
            "{}",
            p.summary()
        );
    }

    #[test]
    fn percentiles_by_nearest_rank() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&v, 0.5), 50.0);
        assert_eq!(percentile(&v, 0.99), 99.0);
        assert_eq!(percentile(&v, 1.0), 100.0);
        assert_eq!(percentile(&[3.0, 1.0, 2.0], 0.5), 2.0, "unsorted input");
        assert_eq!(percentile(&[], 0.5), 0.0);
    }

    #[test]
    fn a_slow_frame_says_where_its_time_went() {
        use crate::gpu_work::Calls;
        let ms = Duration::from_millis;
        let calls = |count, bytes, took| Calls { count, bytes, time: ms(took) };
        let mut slow = SlowFrame {
            cost: ms(77),
            during: Some("window animation"),
            idle: Some(ms(812)),
            redrawn: 0.34,
            list: ms(1),
            planes: ms(2),
            encode: ms(70),
            shape: ms(1),
            glyphs: ms(4),
            work: GpuWork {
                textures: calls(2, 8_300_000, 31),
                submits: calls(3, 0, 30),
                ..GpuWork::default()
            },
            gpu: ms(3),
            fence: ms(2),
            ..SlowFrame::default()
        };
        assert_eq!(
            slow.to_string(),
            "slow frame, 77 ms (window animation, 812 ms after the last, redrew 34%): draw list 1.0 ms, \
             planes 2.0 ms, canvas plane 0.0 ms, encode 70.0 ms (shaping 1.0, glyphs 4.0, recording 4.0, \
             textures ×2 8.30 MB 31.0, submit ×3 30.0), gpu 3.0 ms (fence 2.0), other 1.0 ms"
        );
        // The first, with nothing held, pictures sent ahead, and a plane drawn into.
        slow = SlowFrame {
            cost: ms(60),
            ahead: GpuWork { uploads: calls(1, 4_000_000, 5), ..GpuWork::default() },
            planes: ms(50),
            planes_work: GpuWork { submits: calls(1, 0, 45), ..GpuWork::default() },
            redrawn: 1.0,
            ..SlowFrame::default()
        };
        let line = slow.to_string();
        assert!(
            line.starts_with(
                "slow frame, 60 ms (the first, redrew 100%; sent ahead: uploads ×1 4.00 MB 5.0): "
            ),
            "{line}"
        );
        assert!(line.contains("planes 50.0 ms (submit ×1 45.0), canvas"), "{line}");
        assert!(line.ends_with("other 10.0 ms"), "{line}");
    }

    #[test]
    fn a_drag_reports_the_parts_of_the_frames_the_gpu_drew() {
        let start = Instant::now();
        let mut s = DragStats::new("resize", 60);
        let ms = Duration::from_millis;
        for (i, gpu) in [10u64, 12, 11].into_iter().enumerate() {
            let vblank = start + ms(17 * (i as u64 + 1));
            s.queued(ms(15), (0.0, 0.0), vblank - ms(12));
            s.drew(ms(1), ms(3), ms(2), ms(gpu), 0.25);
            s.shown(vblank, (0.0, 0.0));
        }
        // A frame where only a plane moved: no GPU parts.
        s.queued(ms(1), (0.0, 0.0), start + ms(60));
        s.shown(start + ms(68), (0.0, 0.0));
        let line = s.summary().unwrap();
        assert!(
            line.contains(
                "of 3 drawn: draw list p50 1.0, encode p50 3.0 p99 3.0, gpu p50 11.0 p99 12.0 ms, redrew 25%, submit p50 2.0 p99 2.0 ms"
            ),
            "{line}"
        );
    }

    #[test]
    fn a_drag_reports_its_pacing_latency_and_cursor_gap() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut s = DragStats::new("move", 60);
        assert_eq!(s.summary(), None, "nothing shown yet");
        // Frames reach the screen 1, 2 and 1 refreshes apart (60 Hz: ~16.7 ms each).
        for (i, (vblank, cursor_x)) in
            [(17, 10.0), (33, 13.0), (67, 20.0), (83, 26.0)].into_iter().enumerate()
        {
            let pointer = (10.0 + 3.0 * i as f32 * 2.0, 0.0);
            s.queued(Duration::from_millis(5 + i as u64), pointer, at(vblank - 12));
            s.shown(at(vblank), (cursor_x, 0.0));
        }
        let line = s.summary().unwrap();
        assert!(line.starts_with("drag (move): 4 frames in 0.07 s"), "{line}");
        assert!(line.contains("refreshes apart 1 ×2 2 ×1 3+ ×0"), "{line}");
        assert!(line.contains("draw p50 6.0 p99 8.0 max 8.0 ms"), "{line}");
        assert!(line.contains("input to screen p50 12.0 p99 12.0 ms"), "{line}");
        assert!(!line.contains("drawn:"), "no parts recorded: {line}");
        assert!(!line.contains("plane"), "no frame had a window on a plane: {line}");
        s.on_plane(true);
        s.on_plane(false);
        s.on_plane(false);
        let line = s.summary().unwrap();
        assert!(line.ends_with(" · on a plane ×3 (drawn into it ×1)"), "{line}");
        s.waited();
        assert!(s.summary().unwrap().ends_with(" · started late ×1 (missed ×0)"));
        // Pointers 10, 16, 22, 28 against cursors 10, 13, 20, 26: off by 0, 3, 2, 2.
        assert!(line.contains("cursor off by p50 2.0 max 3.0 px"), "{line}");
    }

    #[test]
    fn a_vblank_with_no_frame_queued_is_ignored() {
        let mut s = DragStats::new("resize", 60);
        s.shown(Instant::now(), (0.0, 0.0));
        assert_eq!(s.summary(), None);
    }

    #[test]
    fn the_background_meter_counts_the_last_second_only() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut m = BackgroundMeter::default();
        assert_eq!(m.last_second(start), (0, 0.0, 0.0), "nothing drawn");
        // Four frames a quarter of a second apart, 20 and 30 ms each in turn.
        for (i, ms) in [20, 30, 20, 30].into_iter().enumerate() {
            m.record(at(250 * i as u64), Duration::from_millis(ms));
        }
        let (n, avg, share) = m.last_second(at(800));
        assert_eq!(n, 4);
        assert!((avg - 25.0).abs() < 1e-9, "{avg}");
        assert!((share - 0.1).abs() < 1e-9, "{share}");
        // A second after the first, it's gone; long after, all are.
        assert_eq!(m.last_second(at(1000)).0, 3);
        assert_eq!(m.last_second(at(5000)), (0, 0.0, 0.0));
    }

    #[test]
    fn pointer_lag_is_summed_up_once_and_says_when_it_shows() {
        let mut lag = PointerLag::default();
        assert_eq!(lag.take(), None, "the mouse didn't move");
        for ms in [1, 2, 3] {
            lag.record(Duration::from_millis(ms));
        }
        let (line, seen) = lag.take().expect("moves");
        assert!(line.starts_with("pointer: 3 moves, behind the mouse by 2.0 ms (median)"), "{line}");
        assert!(line.ends_with("3.0 ms (most)") && !seen, "{line}");
        lag.record(Duration::from_millis(80));
        assert!(lag.take().is_some_and(|(_, seen)| seen));
        assert_eq!(lag.take(), None, "each move counts once");
    }

    #[test]
    fn slow_calls_are_tallied_by_kind_and_reported_once_a_minute() {
        let ms = Duration::from_millis;
        let (mut tally, t0) = (CallTally::default(), Instant::now());
        let none = CallParts::default();
        let laid = |styles, layout, nodes| CallParts { styles: ms(styles), layout: ms(layout), nodes };
        assert_eq!(laid(9, 30, 500).since(laid(4, 10, 100)), laid(5, 20, 400));
        tally.note("commit", ms(3), laid(1, 1, 10), t0);
        assert_eq!(tally.line(t0 + ms(120_000)), None, "nothing noticed: nothing to say");
        tally.note("commit", ms(10), laid(1, 6, 800), t0);
        tally.note("StyleSheets", ms(112), none, t0 + ms(5));
        tally.note("commit", ms(31), laid(4, 20, 1600), t0 + ms(9));
        assert_eq!(tally.line(t0 + ms(59_000)), None, "not yet a minute");
        assert_eq!(
            tally.line(t0 + ms(60_000)).as_deref(),
            Some(
                "calls of 8 ms or more in the last minute: StyleSheets ×1 (112 ms in all, longest 112), \
                 commit ×2 (41 ms in all, longest 31; styles 5, layout 26 of 2400 nodes)"
            )
        );
        assert_eq!(tally.line(t0 + ms(200_000)), None, "and it starts again");
    }
}
