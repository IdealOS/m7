//! Spikes A and B: can wgpu output reach the screen through DRM/KMS?
//!
//! This is the copy path. wgpu renders the compositor's demo scene into an offscreen
//! texture. The pixels are read back and copied into one of two or three KMS dumb buffers,
//! which are page-flipped on vblank. It works with any Vulkan driver, lavapipe
//! included. The zero-copy dmabuf path for V3DV (Spike B) comes after this baseline.
//!
//! With `--direct` it tries Spike B instead: the GPU renders straight into the scanout
//! buffers, exported from the display as dma-bufs, with no readback or copy.
//!
//! With `--damage` it redraws only what changed each frame (the sliding window and the
//! readout), as the compositor does.
//!
//! With `--render-height ROWS` it renders at most that many rows, with the display's
//! shape, and has the display's primary plane scale each frame up to the mode, as the
//! compositor's `--render-height` does. `--filter default|nearest` then also sets the
//! plane's `SCALING_FILTER`, where the driver has one.
//!
//! `--planes` lists the card's planes and their properties instead of drawing.
//!
//! `--bench` runs a set of drawing benchmarks instead (see `bench.rs`): what a pass
//! costs before anything is drawn, repainting a rectangle three ways, the renderer
//! with each size of damage, scene size, CPU/GPU overlap and memory bandwidth.
//! `--frames` is then per case (default 60), `--only a,b` runs some sections,
//! `--json PATH` also writes the numbers as JSON, and `--no-display` draws into
//! GPU-owned textures without taking the display (any OS; not Pi numbers).
//!
//! `kms-probe [--frames N] [--windows N] [--hold SECS] [--buffers 2|3] [--direct] [--damage]
//! [--render-height ROWS [--filter default|nearest]] [--planes] [--card /dev/dri/cardN] [--mode WxH]`
//! prints a Markdown report. It needs DRM master: run it from a text console with no
//! display server, as root or a member of the `video` group.

use std::time::{Duration, Instant};

mod bench;
#[cfg(target_os = "linux")]
mod kms;

pub struct Options {
    pub frames: usize,
    pub windows: usize,
    pub hold: Duration,
    pub buffers: usize,
    /// `None` picks the first card with a connected display.
    pub card: Option<String>,
    /// The display mode to use (`WxH`); `None` takes the monitor's preferred one.
    pub mode: Option<(u32, u32)>,
    /// Render straight into the scanout buffers (Spike B) instead of copying.
    pub direct: bool,
    /// Redraw only what changed each frame (region damage), not the whole screen.
    pub damage: bool,
    /// Render at most this many rows and let the display scale frames up.
    pub render_height: Option<u32>,
    /// The `SCALING_FILTER` choice to set while scaling, by its name in Linux.
    pub filter: Option<&'static str>,
    /// List the card's planes instead of drawing.
    pub planes: bool,
    /// Run the drawing benchmarks (`bench.rs`) instead of the frame loop.
    pub bench: bool,
    /// Bench without taking the display: GPU-owned textures, no scanout buffers.
    pub no_display: bool,
    /// Also write the bench's numbers here, as JSON.
    pub json: Option<String>,
    /// Bench sections to run (all when empty).
    pub only: Vec<String>,
    /// `--frames` was given, rather than left at its default.
    pub frames_given: bool,
    /// `--bg-plane KIND|JSON`: the background-plane spike (#108) instead.
    pub bg_plane: Option<BgPlane>,
}

/// The background-plane spike's choices (see `kms::bg_plane`).
pub struct BgPlane {
    /// The `desktop.background` setting's value.
    pub value: serde_json::Value,
    /// The windows on an overlay plane (not `--no-overlay`).
    pub overlay: bool,
    /// The background at the display's size, not half (`--full-background`).
    pub full: bool,
    /// Save the overlay's pixels here as PNG (`--save-overlay PATH`).
    pub save: Option<String>,
    /// Capture what the display composites, through writeback, as PNG (`--writeback PATH`).
    pub writeback: Option<String>,
}

const USAGE: &str = "kms-probe [--frames N] [--windows N] [--hold SECS] [--buffers 2|3] [--direct] [--damage] \
                     [--render-height ROWS [--filter default|nearest]] [--planes] [--card PATH] [--mode WxH]\n\
                     kms-probe --bg-plane KIND|JSON [--no-overlay] [--full-background] [--save-overlay PATH] [--writeback PATH] [--frames N] [--windows N] [--hold SECS]\n\
                     kms-probe --bench [--frames N] [--only SECTION,...] [--json PATH] [--no-display] [--card PATH] [--mode WxH]";

impl Options {
    fn from_args() -> Result<Options, String> {
        Options::parse(std::env::args().skip(1))
    }

    fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut o = Options {
            frames: 300,
            windows: 20,
            hold: Duration::ZERO,
            buffers: 3,
            card: None,
            mode: None,
            direct: false,
            damage: false,
            render_height: None,
            filter: None,
            planes: false,
            bench: false,
            no_display: false,
            json: None,
            only: Vec::new(),
            frames_given: false,
            bg_plane: None,
        };
        let mut overlay = true;
        let mut full = false;
        let mut save = None;
        let mut writeback = None;
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--frames" => {
                    o.frames = value()?.parse().map_err(|e| format!("--frames: {e}"))?;
                    o.frames_given = true;
                }
                "--bench" => o.bench = true,
                "--no-display" => o.no_display = true,
                "--json" => o.json = Some(value()?),
                "--only" => o.only.extend(value()?.split(',').filter(|s| !s.is_empty()).map(String::from)),
                "--windows" => o.windows = value()?.parse().map_err(|e| format!("--windows: {e}"))?,
                "--hold" => {
                    o.hold = Duration::from_secs(value()?.parse().map_err(|e| format!("--hold: {e}"))?)
                }
                "--card" => o.card = Some(value()?),
                "--mode" => {
                    let v = value()?;
                    let size = v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)));
                    o.mode = Some(
                        size.filter(|&(w, h): &(u32, u32)| w > 0 && h > 0)
                            .ok_or_else(|| format!("--mode is WxH, not {v}"))?,
                    );
                }
                "--direct" => o.direct = true,
                "--damage" => o.damage = true,
                "--buffers" => {
                    o.buffers = value()?.parse().map_err(|e| format!("--buffers: {e}"))?;
                    if !(2..=3).contains(&o.buffers) {
                        return Err("--buffers must be 2 or 3".into());
                    }
                }
                "--render-height" => {
                    let rows: u32 = value()?.parse().map_err(|e| format!("--render-height: {e}"))?;
                    if rows == 0 {
                        return Err("--render-height must be at least 1".into());
                    }
                    o.render_height = Some(rows);
                }
                "--filter" => {
                    o.filter = Some(match value()?.as_str() {
                        "default" => "Default",
                        "nearest" => "Nearest Neighbor",
                        other => return Err(format!("--filter is default or nearest, not {other}")),
                    })
                }
                "--planes" => o.planes = true,
                "--bg-plane" => {
                    let v = value()?;
                    let value = if v.starts_with('{') {
                        serde_json::from_str(&v).map_err(|e| format!("--bg-plane: {e}"))?
                    } else {
                        serde_json::json!({ "kind": v })
                    };
                    o.bg_plane =
                        Some(BgPlane { value, overlay: true, full: false, save: None, writeback: None });
                }
                "--no-overlay" => overlay = false,
                "--full-background" => full = true,
                "--save-overlay" => save = Some(value()?),
                "--writeback" => writeback = Some(value()?),
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        if let Some(bg) = &mut o.bg_plane {
            (bg.overlay, bg.full, bg.save, bg.writeback) = (overlay, full, save, writeback);
        } else if !overlay || full || save.is_some() || writeback.is_some() {
            return Err(
                "--no-overlay, --full-background, --save-overlay and --writeback are for --bg-plane".into()
            );
        }
        if o.filter.is_some() && o.render_height.is_none() {
            return Err("--filter needs --render-height: a filter only matters while scaling".into());
        }
        if !o.bench && (o.no_display || o.json.is_some() || !o.only.is_empty()) {
            return Err("--no-display, --json and --only are for --bench".into());
        }
        Ok(o)
    }

    /// Frames timed per bench case: `--frames`, or 60.
    pub fn bench_frames(&self) -> usize {
        if self.frames_given { self.frames.max(1) } else { 60 }
    }
}

/// Per-stage timings for each frame.
#[derive(Default)]
pub struct Timings {
    pub render: Vec<Duration>,
    /// The parts of `render` (see compositor::headless::FrameTiming).
    pub encode: Vec<Duration>,
    pub gpu: Vec<Duration>,
    pub read: Vec<Duration>,
    pub copy: Vec<Duration>,
    pub flip_wait: Vec<Duration>,
    pub frame: Vec<Duration>,
    /// The share of the screen redrawn each frame (1.0 for a full redraw).
    pub damaged: Vec<f32>,
}

fn pct(v: &[Duration], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort();
    v.get(((v.len().saturating_sub(1)) as f64 * p).round() as usize).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

impl Timings {
    pub fn report(&self, started: Instant, direct: bool) -> Vec<String> {
        let row = |name: &str, v: &[Duration]| {
            format!("| {name} | {:.2} ms | {:.2} ms |", pct(v, 0.5), pct(v, 0.99))
        };
        let elapsed = started.elapsed().as_secs_f64();
        let mut lines = vec!["| Stage | p50 | p99 |".into(), "| --- | --- | --- |".into()];
        if direct {
            lines.extend([
                row("Render into the scanout buffer", &self.render),
                row("  of which: encode (CPU)", &self.encode),
                row("  of which: GPU draws", &self.gpu),
            ]);
        } else {
            lines.extend([
                row("Render + GPU readback", &self.render),
                row("  of which: encode (CPU)", &self.encode),
                row("  of which: GPU draws and copies out", &self.gpu),
                row("  of which: read back (CPU)", &self.read),
                row("Copy into dumb buffer", &self.copy),
            ]);
        }
        lines.extend([
            row("Wait for page flip", &self.flip_wait),
            row("Whole frame", &self.frame),
            String::new(),
            format!(
                "Redrawn per frame: {:.1}% of the screen on average",
                100.0 * self.damaged.iter().sum::<f32>() / self.damaged.len().max(1) as f32
            ),
            format!(
                "{} frames in {:.2} s = {:.1} fps",
                self.frame.len(),
                elapsed,
                self.frame.len() as f64 / elapsed
            ),
        ]);
        lines
    }
}

/// Animate the demo: slide the topmost window and update the HUD text, so every frame
/// changes and text is reshaped, as it would be in real use.
pub fn animate(scene: &mut compositor::scene::Scene, frame: usize, hud: &str) {
    use protocol::SceneOp;
    let top = scene.top_level();
    // The desktop is first and the top bar last; the window just under the bar is the
    // frontmost. With no windows there's nothing to slide: moving the desktop itself
    // would make it stop covering the screen and measure a cost the desktop never has.
    if top.len() >= 3 {
        let id = top[top.len() - 2];
        let x = 300.0 + 200.0 * (frame as f32 / 30.0).sin();
        let props = serde_json::json!({ "x": x }).as_object().cloned().unwrap_or_default();
        scene.apply(SceneOp::Set { id, props });
    }
    scene.apply(compositor::demo::hud(hud));
}

#[cfg(target_os = "linux")]
fn run(o: &Options) -> Result<Vec<String>, String> {
    if o.bench { bench::run(o) } else { kms::run(o) }
}

#[cfg(not(target_os = "linux"))]
fn run(o: &Options) -> Result<Vec<String>, String> {
    if o.bench && o.no_display {
        return bench::run(o);
    }
    Err("kms-probe drives DRM/KMS and only runs on Linux (except --bench --no-display)".into())
}

fn main() {
    let result = Options::from_args().and_then(|o| run(&o));
    match result {
        Ok(lines) => println!("{}", lines.join("\n")),
        Err(e) => {
            eprintln!("kms-probe: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn animate_moves_frontmost_window() {
        let mut scene = compositor::scene::Scene::new();
        scene.apply_all(compositor::demo::build(1280.0, 800.0, 3));
        let top = scene.top_level().to_vec();
        let front = top[top.len() - 2];
        let before = scene.local_rect(front).unwrap();
        animate(&mut scene, 15, "frame 15");
        let after = scene.local_rect(front).unwrap();
        assert_ne!(before.x, after.x);
        assert_eq!(before.y, after.y);
    }

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_scaling_options() {
        let o = parse(&[]).unwrap();
        assert_eq!((o.render_height, o.filter, o.planes), (None, None, false));

        let o = parse(&["--direct", "--damage", "--render-height", "1080", "--filter", "nearest"]).unwrap();
        assert_eq!(o.render_height, Some(1080));
        assert_eq!(o.filter, Some("Nearest Neighbor"));
        assert_eq!(
            parse(&["--render-height", "720", "--filter", "default"]).unwrap().filter,
            Some("Default")
        );
        assert!(parse(&["--planes"]).unwrap().planes);
    }

    #[test]
    fn parses_a_mode() {
        assert_eq!(parse(&[]).unwrap().mode, None);
        assert_eq!(parse(&["--mode", "1920x1080"]).unwrap().mode, Some((1920, 1080)));
        for bad in ["1080p", "1920", "0x1080", "1920x", "x1080"] {
            assert!(parse(&["--mode", bad]).is_err(), "{bad}");
        }
        assert!(parse(&["--mode"]).is_err());
    }

    #[test]
    fn rejects_bad_scaling_options() {
        assert!(parse(&["--render-height", "0"]).is_err());
        assert!(parse(&["--render-height", "1080p"]).is_err());
        assert!(parse(&["--render-height"]).is_err());
        assert!(parse(&["--render-height", "1080", "--filter", "bilinear"]).is_err());
        // A filter without scaling would do nothing, so it's a mistake.
        assert!(parse(&["--filter", "nearest"]).is_err());
    }

    #[test]
    fn parses_bench_options() {
        let o = parse(&["--bench", "--only", "floor,rect", "--json", "out.json", "--no-display"]).unwrap();
        assert!(o.bench && o.no_display);
        assert_eq!(o.only, ["floor", "rect"]);
        assert_eq!(o.json.as_deref(), Some("out.json"));
        assert_eq!(o.bench_frames(), 60, "the bench's own default, not the frame loop's");
        assert_eq!(parse(&["--bench", "--frames", "10"]).unwrap().bench_frames(), 10);
        // Bench-only options without --bench are a mistake.
        assert!(parse(&["--only", "floor"]).is_err());
        assert!(parse(&["--no-display"]).is_err());
    }

    #[test]
    fn percentiles() {
        let v: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
        assert_eq!(pct(&v, 0.5).round(), 51.0);
        assert_eq!(pct(&v, 0.99), 99.0);
        assert_eq!(pct(&[], 0.5), 0.0);
    }
}
