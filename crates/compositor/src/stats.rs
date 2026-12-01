//! Frame timing for the on-screen readout and the M1 performance check, and what
//! each drag looked like on screen ([`DragStats`]).

use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct FrameTimer {
    frames: u32,
    total: Duration,
    worst: Duration,
    quads: usize,
    texts: usize,
}

impl FrameTimer {
    pub fn record(&mut self, cpu: Duration, quads: usize, texts: usize) {
        self.frames += 1;
        self.total += cpu;
        self.worst = self.worst.max(cpu);
        self.quads = quads;
        self.texts = texts;
    }

    pub fn reset_window(&mut self) {
        let (quads, texts) = (self.quads, self.texts);
        *self = FrameTimer { quads, texts, ..Default::default() };
    }

    /// One line for the top bar, e.g. `60 fps · avg 1.8 ms · max 3.1 ms · 412 quads`.
    pub fn summary(&self) -> String {
        if self.frames == 0 {
            return format!("idle · {} quads · {} texts", self.quads, self.texts);
        }
        let avg = self.total.as_secs_f64() * 1000.0 / self.frames as f64;
        format!(
            "{} fps · avg {:.1} ms · max {:.1} ms · {} quads",
            self.frames,
            avg,
            self.worst.as_secs_f64() * 1000.0,
            self.quads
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
/// - **Draw:** each frame's cost, as the frame-time readout counts it.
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
        }
    }

    /// A frame that cost `cost` to draw, drawn with the pointer at `pointer` from input
    /// read at `input_at`, was queued for the next vblank.
    pub fn queued(&mut self, cost: Duration, pointer: (f32, f32), input_at: Instant) {
        self.draws.push(cost);
        self.queued = Some((pointer, input_at));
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
        Some(format!(
            "drag ({}): {} frames in {:.2} s · refreshes apart 1 ×{} 2 ×{} 3+ ×{} · draw p50 {:.1} p99 {:.1} max {:.1} ms · input to screen p50 {:.1} p99 {:.1} ms · cursor off by p50 {:.1} max {:.1} px",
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

#[cfg(test)]
mod tests {
    use super::*;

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
        // Pointers 10, 16, 22, 28 against cursors 10, 13, 20, 26: off by 0, 3, 2, 2.
        assert!(line.contains("cursor off by p50 2.0 max 3.0 px"), "{line}");
    }

    #[test]
    fn a_vblank_with_no_frame_queued_is_ignored() {
        let mut s = DragStats::new("resize", 60);
        s.shown(Instant::now(), (0.0, 0.0));
        assert_eq!(s.summary(), None);
    }
}
