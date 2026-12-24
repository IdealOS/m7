//! Spike for #221: can the Pi 4's hardware H.264 decoder feed a display overlay plane
//! directly, frame by frame, with no copy?
//!
//! It reads a raw H.264 file (Annex B), splits it into access units, and feeds them to
//! `bcm2835-codec-decode` (V4L2, stateful). Each decoded frame is a dma-buf in NV12 or
//! YU12, shown as is on a vc4 overlay plane over a plain primary plane, paced at the
//! clip's frame rate. Two ways to share the memory:
//!
//! - default: the codec allocates the frames and exports them; DRM imports them.
//! - `--drm-buffers`: DRM allocates dumb buffers and the decoder writes into them.
//!
//! `--null` only decodes (no display, so it runs beside the session), to time the
//! decoder by itself. `--gpu FILE.rgba` (with `--null`, NV12) also puts the 30th frame
//! through the compositor's video path: imported into the GPU, converted to RGBA,
//! timed, and written out (see gpu.rs). `--list` shows the decoder's formats and the overlay planes.
//!
//! `decode-probe FILE.h264 [--fps N] [--repeat N] [--format nv12|yu12] [--drm-buffers]
//! [--window WxH] [--null] [--gpu FILE.rgba] [--dump FILE.yuv] [--card PATH] [--mode WxH]` or `decode-probe --list`,
//! or `decode-probe --hevc-formats [--null]` for the HEVC decoder's frames (hevc.rs), and
//! `decode-probe FILE.h265` to play H.265 (hevc_play.rs).
//! `decode-probe --guard COMMAND…` runs a command under the hardware watchdog, which
//! reboots the machine if the command hangs it (guard.rs).
//! `decode-probe --watch-display [SECONDS]` looks for the display controller running out
//! of data while the desktop runs (watch.rs).
//! `--dump` writes the 30th decoded frame as the decoder laid it out (pitch and
//! padded rows as the report says), to check the pictures are right.
//!
//! Make a clip with
//! `ffmpeg -i in.mp4 -an -c:v libx264 -profile:v high -level 4.1 -pix_fmt yuv420p -bsf:v h264_mp4toannexb clip.h264`.
//! Except with `--null` or `--list`, it needs DRM master: stop the session first.

use std::time::Duration;

#[cfg(target_os = "linux")]
mod gpu;
#[cfg(target_os = "linux")]
mod guard;
#[cfg(target_os = "linux")]
mod hevc;
#[cfg(target_os = "linux")]
mod hevc_play;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
mod watch;

/// The raw format the decoder writes and the overlay plane reads.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Yuv {
    /// Luma, then interleaved CbCr at half size.
    Nv12,
    /// Luma, then Cb, then Cr, each at half size.
    Yu12,
}

pub struct Options {
    pub file: Option<String>,
    pub fps: f64,
    pub repeat: usize,
    pub format: Yuv,
    pub drm_buffers: bool,
    /// Show the video in a centred rectangle of this size, not the whole screen.
    pub window: Option<(u32, u32)>,
    pub null: bool,
    pub card: Option<String>,
    pub mode: Option<(u32, u32)>,
    pub list: bool,
    /// Check the HEVC decoder's frames on the display and the GPU (see hevc.rs).
    pub hevc_formats: bool,
    /// Write each H.265 picture's checksum here (see hevc_play.rs).
    pub crc: Option<String>,
    /// Write the 30th decoded frame here, raw.
    pub dump: Option<String>,
    /// Convert the 30th frame on the GPU as the compositor would; write it here.
    pub gpu: Option<String>,
}

const USAGE: &str = "decode-probe FILE.h264 [--fps N] [--repeat N] [--format nv12|yu12] [--drm-buffers] \
                     [--window WxH] [--null] [--gpu FILE.rgba] [--dump FILE.yuv] [--card PATH] [--mode WxH] | decode-probe --list | \
                     decode-probe --hevc-formats [--null] | \
                     decode-probe FILE.h265 [--fps N] [--repeat N] [--window WxH] [--null] [--crc FILE]";

fn parse_size(flag: &str, s: &str) -> Result<(u32, u32), String> {
    let (w, h) = s.split_once('x').ok_or_else(|| format!("{flag} is WxH, not {s}"))?;
    let w: u32 = w.parse().map_err(|e| format!("{flag} width: {e}"))?;
    let h: u32 = h.parse().map_err(|e| format!("{flag} height: {e}"))?;
    if w < 16 || h < 16 {
        return Err(format!("{flag} {w}x{h}: at least 16x16"));
    }
    Ok((w, h))
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
        let mut o = Options {
            file: None,
            fps: 30.0,
            repeat: 1,
            format: Yuv::Nv12,
            drm_buffers: false,
            window: None,
            null: false,
            card: None,
            mode: None,
            list: false,
            hevc_formats: false,
            crc: None,
            dump: None,
            gpu: None,
        };
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
            match arg.as_str() {
                "--fps" => {
                    o.fps = value()?.parse().map_err(|e| format!("--fps: {e}"))?;
                    if !(1.0..=120.0).contains(&o.fps) {
                        return Err("--fps must be 1 to 120".into());
                    }
                }
                "--repeat" => {
                    o.repeat = value()?.parse().map_err(|e| format!("--repeat: {e}"))?;
                    if o.repeat == 0 {
                        return Err("--repeat must be at least 1".into());
                    }
                }
                "--format" => {
                    o.format = match value()?.to_ascii_lowercase().as_str() {
                        "nv12" => Yuv::Nv12,
                        "yu12" | "i420" => Yuv::Yu12,
                        other => return Err(format!("--format is nv12 or yu12, not {other}")),
                    }
                }
                "--drm-buffers" => o.drm_buffers = true,
                "--window" => o.window = Some(parse_size("--window", &value()?)?),
                "--null" => o.null = true,
                "--card" => o.card = Some(value()?),
                "--mode" => o.mode = Some(parse_size("--mode", &value()?)?),
                "--list" => o.list = true,
                "--hevc-formats" => o.hevc_formats = true,
                "--crc" => o.crc = Some(value()?),
                "--dump" => o.dump = Some(value()?),
                "--gpu" => o.gpu = Some(value()?),
                "-h" | "--help" => {
                    println!("{USAGE}");
                    std::process::exit(0);
                }
                other if other.starts_with('-') => return Err(format!("unknown argument {other}")),
                file if o.file.is_none() => o.file = Some(file.into()),
                extra => return Err(format!("one file only, not also {extra}")),
            }
        }
        if o.file.is_none() && !o.list && !o.hevc_formats {
            return Err(format!("no file given\nusage: {USAGE}"));
        }
        if o.dump.is_some() && o.drm_buffers {
            return Err("--dump reads the codec's own buffers; not with --drm-buffers".into());
        }
        if o.gpu.is_some() && !(o.null && o.format == Yuv::Nv12) {
            return Err("--gpu goes with --null (the session owns the GPU's display) and NV12".into());
        }
        if o.null && o.drm_buffers {
            return Err("--null decodes into the codec's own buffers; --drm-buffers needs the display".into());
        }
        Ok(o)
    }
}

/// Where each plane of a frame starts and its row pitch, for a frame whose luma rows
/// are `pitch` bytes and whose buffer has `rows` luma rows (the coded height, padded
/// to macroblocks). The decoder lays planes out back to back.
pub fn yuv_layout(format: Yuv, pitch: u32, rows: u32) -> ([u32; 4], [u32; 4]) {
    let luma = pitch * rows;
    match format {
        Yuv::Nv12 => ([pitch, pitch, 0, 0], [0, luma, 0, 0]),
        Yuv::Yu12 => {
            let chroma = (pitch / 2) * (rows / 2);
            ([pitch, pitch / 2, pitch / 2, 0], [0, luma, luma + chroma, 0])
        }
    }
}

/// The largest rectangle with the video's shape that fits `area` (x, y, w, h),
/// centred in it: letterboxed or pillarboxed.
pub fn fit(video: (u32, u32), area: (i32, i32, u32, u32)) -> (i32, i32, u32, u32) {
    let (vw, vh) = (f64::from(video.0.max(1)), f64::from(video.1.max(1)));
    let (x, y, aw, ah) = area;
    let s = (f64::from(aw) / vw).min(f64::from(ah) / vh);
    let (w, h) = ((vw * s).round() as u32, (vh * s).round() as u32);
    (x + ((aw - w) / 2) as i32, y + ((ah - h) / 2) as i32, w, h)
}

pub fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

pub fn pct(v: &[Duration], p: f64) -> f64 {
    let mut v = v.to_vec();
    v.sort();
    v.get(((v.len().saturating_sub(1)) as f64 * p).round() as usize).map_or(0.0, |&d| ms(d))
}

#[cfg(target_os = "linux")]
fn run(o: &Options) -> Result<Vec<String>, String> {
    if let Some(file) = o.file.as_deref().filter(|f| f.ends_with(".h265")) {
        hevc_play::run(o, file)
    } else if o.hevc_formats {
        hevc::run(o)
    } else if o.list {
        run::list(o)
    } else {
        run::run(o)
    }
}

#[cfg(not(target_os = "linux"))]
fn run(o: &Options) -> Result<Vec<String>, String> {
    // Off the device, say how the file splits, which is all that runs here.
    let Some(file) = &o.file else {
        return Err("decode-probe drives V4L2 and KMS and only runs on Linux".into());
    };
    let data = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let units = v4l2::annexb::access_units(&data);
    Ok(vec![
        format!("{file}: {} bytes, {} access units", data.len(), units.len()),
        "Decoding needs the Pi: decode-probe drives V4L2 and KMS and only runs on Linux.".into(),
    ])
}

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).is_some_and(|a| a == "--guard") {
        let command: Vec<String> = std::env::args().skip(2).collect();
        if let Err(e) = guard::run(&command) {
            eprintln!("decode-probe: {e}");
            std::process::exit(1);
        }
        return;
    }
    #[cfg(target_os = "linux")]
    if std::env::args().nth(1).is_some_and(|a| a == "--watch-display") {
        let seconds = match std::env::args().nth(2).map(|s| s.parse::<u64>()) {
            None => 10,
            Some(Ok(s)) => s,
            Some(Err(e)) => {
                eprintln!("decode-probe: --watch-display takes seconds: {e}");
                std::process::exit(2);
            }
        };
        match watch::run(Duration::from_secs(seconds)) {
            Ok(lines) => println!("{}", lines.join("\n")),
            Err(e) => {
                eprintln!("decode-probe: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    match Options::parse(std::env::args().skip(1)).and_then(|o| run(&o)) {
        Ok(lines) => println!("{}", lines.join("\n")),
        Err(e) => {
            eprintln!("decode-probe: {e}");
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
        let o = parse(&["clip.h264"]).unwrap();
        assert_eq!((o.file.as_deref(), o.fps, o.repeat, o.format), (Some("clip.h264"), 30.0, 1, Yuv::Nv12));
        assert!(!o.drm_buffers && !o.null && o.window.is_none());
        let o = parse(&[
            "--fps",
            "23.976",
            "c.h264",
            "--format",
            "YU12",
            "--drm-buffers",
            "--window",
            "1280x720",
        ])
        .unwrap();
        assert_eq!((o.fps, o.format, o.window), (23.976, Yuv::Yu12, Some((1280, 720))));
        assert!(o.drm_buffers);
        assert!(parse(&["--list"]).unwrap().list);
    }

    #[test]
    fn rejects_bad_options() {
        assert!(parse(&[]).is_err());
        assert!(parse(&["a.h264", "b.h264"]).is_err());
        assert!(parse(&["a.h264", "--fps", "0"]).is_err());
        assert!(parse(&["a.h264", "--repeat", "0"]).is_err());
        assert!(parse(&["a.h264", "--format", "rgb"]).is_err());
        assert!(parse(&["a.h264", "--window", "1280"]).is_err());
        assert!(parse(&["a.h264", "--null", "--drm-buffers"]).is_err());
        assert!(parse(&["a.h264", "--bogus"]).is_err());
    }

    #[test]
    fn plane_layouts() {
        // 1080p pads to 1088 rows; the codec pads rows to 32 bytes.
        assert_eq!(yuv_layout(Yuv::Nv12, 1920, 1088), ([1920, 1920, 0, 0], [0, 1920 * 1088, 0, 0]));
        let luma = 1920 * 1088;
        assert_eq!(yuv_layout(Yuv::Yu12, 1920, 1088), ([1920, 960, 960, 0], [0, luma, luma + 960 * 544, 0]));
    }

    #[test]
    fn fits_letterboxed_and_pillarboxed() {
        // 16:9 on 21:9: bars at the sides.
        assert_eq!(fit((1920, 1080), (0, 0, 3440, 1440)), (440, 0, 2560, 1440));
        // 21:9 on 16:9: bars above and below.
        assert_eq!(fit((2560, 1080), (0, 0, 1920, 1080)), (0, 135, 1920, 810));
        // Same shape: the whole area, offset kept.
        assert_eq!(fit((1280, 720), (100, 50, 640, 360)), (100, 50, 640, 360));
    }
}
