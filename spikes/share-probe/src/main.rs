//! Spike I: can the Pi 4 share its screen with its own video hardware, leaving the
//! CPU and GPU to the desktop?
//!
//! The compositor draws each frame straight into a KMS scanout buffer (direct
//! scanout, Spike B). This hands the buffer just shown to the Pi's ISP, which scales
//! it to fit the H.264 encoder and converts it to YUV, and then to the encoder; both
//! read and write dma-bufs, so no pixel passes through the CPU. The coded stream goes
//! to a file and/or one viewer over TCP. That pipeline now lives in the compositor
//! (`compositor::backend::kms::share`), which shares the screen while the user has
//! sharing on; this probe measures it, and lets every viewer in without asking.
//!
//! It renders the demo scene the way `kms-probe --direct --damage` does, and reports,
//! per frame: render, how long the compositor waited for the hardware to let go of a
//! buffer, ISP time, flip-to-packet latency, packet sizes and the process's CPU time.
//!
//! `share-probe --list` instead lists every V4L2 device, what it reads and writes,
//! and how much CMA memory (which the codec allocates from) is free.
//!
//! `share-probe --part --mode WxH --out FILE.h264` tries coding a part of a screen that
//! size, which moves and grows, as a recording of a window does. Its frames are made up, in
//! memory of their own, so it can run beside the desktop.
//!
//! `share-probe [--frames N] [--windows N] [--fps N] [--bitrate MBPS] [--stream WxH]
//! [--isp] [--out FILE.h264] [--dump FILE.bgrx] [--serve PORT] [--card PATH] [--mode WxH] [--list] [--part]`
//!
//! Watch from another computer with
//! `ffplay -probesize 32 -analyzeduration 0 -flags low_delay -framedrop -f h264 tcp://PI:PORT`.
//! Like kms-probe it needs DRM master: stop the session first.

use std::time::Duration;

// The pipeline itself (V4L2, the ISP and encoder, the SPS rewrite, the TCP sink and
// the pacer) is the compositor's: `compositor::backend::kms::share`.
#[cfg(target_os = "linux")]
mod part;
#[cfg(target_os = "linux")]
mod run;

pub struct Options {
    pub frames: usize,
    pub windows: usize,
    /// Frames handed to the encoder per second, at most (the display may run faster).
    pub fps: u32,
    pub bitrate_mbps: f64,
    /// The coded size; `None` fits the screen within the encoder's limit.
    pub stream: Option<(u32, u32)>,
    /// Go through the ISP even when the encoder could read scanout buffers itself.
    pub isp: bool,
    pub out: Option<String>,
    /// Write the last frame encoded here as raw BGRX, to check the stream's colours.
    pub dump: Option<String>,
    pub serve: Option<u16>,
    pub card: Option<String>,
    /// The display mode to use; `None` takes the monitor's preferred one.
    pub mode: Option<(u32, u32)>,
    pub list: bool,
    /// Code a moving part of made-up frames, without a display.
    pub part: bool,
}

const USAGE: &str = "share-probe [--frames N] [--windows N] [--fps N] [--bitrate MBPS] [--stream WxH] [--isp] \
                     [--out FILE.h264] [--dump FILE.bgrx] [--serve PORT] [--card PATH] [--mode WxH] [--list] [--part]";

/// A `WxH` size given to `flag`.
fn parse_size(flag: &str, s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or_else(|| format!("{flag} is WxH, not {s}"))?;
    let w: u32 = w.parse().map_err(|e| format!("{flag} width: {e}"))?;
    let h: u32 = h.parse().map_err(|e| format!("{flag} height: {e}"))?;
    if w < 32 || h < 16 || w % 2 == 1 || h % 2 == 1 {
        return Err(format!("{flag} {w}x{h}: needs even sizes of at least 32x16"));
    }
    Ok((w, h))
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut o = Options {
            frames: 600,
            windows: 20,
            fps: 30,
            bitrate_mbps: 8.0,
            stream: None,
            isp: false,
            out: None,
            dump: None,
            serve: None,
            card: None,
            mode: None,
            list: false,
            part: false,
        };
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--frames" => o.frames = value()?.parse().map_err(|e| format!("--frames: {e}"))?,
                "--windows" => o.windows = value()?.parse().map_err(|e| format!("--windows: {e}"))?,
                "--fps" => {
                    o.fps = value()?.parse().map_err(|e| format!("--fps: {e}"))?;
                    if !(1..=60).contains(&o.fps) {
                        return Err("--fps must be 1 to 60".into());
                    }
                }
                "--bitrate" => {
                    o.bitrate_mbps = value()?.parse().map_err(|e| format!("--bitrate: {e}"))?;
                    if !(0.1..=25.0).contains(&o.bitrate_mbps) {
                        return Err("--bitrate is in Mbit/s, 0.1 to 25".into());
                    }
                }
                "--stream" => o.stream = Some(parse_size("--stream", &value()?)?),
                "--isp" => o.isp = true,
                "--out" => o.out = Some(value()?),
                "--dump" => o.dump = Some(value()?),
                "--serve" => o.serve = Some(value()?.parse().map_err(|e| format!("--serve: {e}"))?),
                "--card" => o.card = Some(value()?),
                "--mode" => o.mode = Some(parse_size("--mode", &value()?)?),
                "--list" => o.list = true,
                "--part" => o.part = true,
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                other => return Err(format!("unknown argument {other}")),
            }
        }
        Ok(o)
    }
}

pub fn pct(v: &[Duration], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort();
    v.get(((v.len().saturating_sub(1)) as f64 * p).round() as usize).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

#[cfg(target_os = "linux")]
fn run(o: &Options) -> Result<Vec<String>, String> {
    match o {
        _ if o.list => run::list(),
        _ if o.part => part::run(o),
        _ => run::run(o),
    }
}

#[cfg(not(target_os = "linux"))]
fn run(_o: &Options) -> Result<Vec<String>, String> {
    Err("share-probe drives DRM/KMS and V4L2 and only runs on Linux".into())
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    match Options::parse(std::env::args().skip(1)).and_then(|o| run(&o)) {
        Ok(lines) => println!("{}", lines.join("\n")),
        Err(e) => {
            eprintln!("share-probe: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Options, String> {
        Options::parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_options() {
        let o = parse(&[]).unwrap();
        assert_eq!((o.fps, o.bitrate_mbps, o.stream, o.isp, o.serve), (30, 8.0, None, false, None));
        let o = parse(&["--fps", "60", "--bitrate", "4", "--stream", "1280x720", "--isp", "--serve", "5901"])
            .unwrap();
        assert_eq!(
            (o.fps, o.bitrate_mbps, o.stream, o.isp, o.serve),
            (60, 4.0, Some((1280, 720)), true, Some(5901))
        );
        assert_eq!(parse(&[]).unwrap().mode, None);
        assert_eq!(parse(&["--mode", "1920x1080"]).unwrap().mode, Some((1920, 1080)));
    }

    #[test]
    fn rejects_bad_options() {
        assert!(parse(&["--fps", "0"]).is_err());
        assert!(parse(&["--fps", "120"]).is_err());
        assert!(parse(&["--bitrate", "100"]).is_err());
        assert!(parse(&["--stream", "1280"]).is_err());
        assert!(parse(&["--stream", "1281x720"]).is_err());
        assert!(parse(&["--serve", "http"]).is_err());
        assert!(parse(&["--mode", "1080p"]).is_err());
        assert_eq!(parse(&["--mode", "1920"]).err().unwrap(), "--mode is WxH, not 1920");
        assert!(parse(&["--bogus"]).is_err());
    }

    #[test]
    fn percentiles() {
        let v: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
        assert_eq!(pct(&v, 0.5).round(), 51.0);
        assert_eq!(pct(&v, 0.99), 99.0);
    }
}
