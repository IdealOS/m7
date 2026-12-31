//! Try the machine's encoder: code frames made up here, check what comes out, and time it.
//!
//! cargo run --release -p h264-encoder --example encode -- WIDTH HEIGHT FRAMES [OUT.h264] [--at-once N] [--main]
//!
//! `--at-once` runs that many encoders side by side, and `--main` uses the Main profile.

use std::time::Instant;

use h264_encoder::{Config, Encoder, Frame, Packet, Profile};

/// The frame a keyframe is asked for at, between those that come by themselves.
const FORCED: u64 = 7;
const KEYFRAME_EVERY: u32 = 30;

/// Bars that move along, over a ramp.
fn picture(w: usize, h: usize, n: usize) -> (Vec<u8>, Vec<u8>) {
    let mut y = vec![0; w * h];
    let mut uv = vec![0; w * h / 2];
    for (row, line) in y.chunks_mut(w).enumerate() {
        for (x, p) in line.iter_mut().enumerate() {
            *p = if ((x + n * 4) / 32).is_multiple_of(2) { 40 } else { (60 + row * 160 / h) as u8 };
        }
    }
    for (row, line) in uv.chunks_mut(w).enumerate() {
        for (x, p) in line.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *p = [(80 + x * 200 / w) as u8, (80 + row * 160 / h) as u8];
        }
    }
    (y, uv)
}

fn code(w: usize, h: usize, frames: usize, profile: Profile) -> Result<Vec<Packet>, String> {
    let config = Config {
        width: w as u32,
        height: h as u32,
        fps: 30,
        bitrate: 8_000_000,
        keyframe_every: KEYFRAME_EVERY,
        profile,
    };
    let mut encoder = Encoder::open(&config)?;
    let pictures: Vec<_> = (0..16).map(|n| picture(w, h, n)).collect();
    let started = Instant::now();
    let mut out = Vec::new();
    for n in 0..frames {
        let (y, uv) = &pictures[n % pictures.len()];
        let frame = Frame::Nv12 { y, y_stride: w, uv, uv_stride: w };
        out.extend(encoder.encode(frame, n as u64, n as u64 == FORCED)?);
    }
    out.extend(encoder.finish()?);
    let (secs, bytes) = (started.elapsed().as_secs_f64(), out.iter().map(|p| p.data.len()).sum::<usize>());
    println!(
        "{w}x{h}: {frames} frames in {secs:.2} s ({:.1} fps), {} KB",
        frames as f64 / secs,
        bytes / 1000
    );
    Ok(out)
}

/// The NAL units of `data`, without start codes.
fn units(data: &[u8]) -> Vec<&[u8]> {
    let starts: Vec<usize> =
        (0..data.len().saturating_sub(3)).filter(|&i| data[i..i + 3] == [0, 0, 1]).map(|i| i + 3).collect();
    let end = |i: usize| starts.get(i + 1).map_or(data.len(), |&next| next - 3);
    let whole = |s: usize, e: usize| {
        // Zeros before the next start code aren't the unit's.
        let zeros = data[s..e].iter().rev().take_while(|&&b| b == 0).count();
        &data[s..e - zeros]
    };
    starts.iter().enumerate().map(|(i, &s)| whole(s, end(i))).collect()
}

fn check(packets: &[Packet], w: usize, h: usize, frames: usize) -> Result<(), String> {
    if !packets.iter().map(|p| p.at).eq(0..frames as u64) {
        return Err("the packets aren't one for each frame, in order".into());
    }
    let keys: Vec<u64> = packets.iter().filter(|p| p.keyframe).map(|p| p.at).collect();
    println!("keyframes at {keys:?}");
    if keys.first() != Some(&0) || (frames as u64 > FORCED && !keys.contains(&FORCED)) {
        return Err("a keyframe is missing".into());
    }
    if keys.windows(2).any(|k| k[1] - k[0] > u64::from(KEYFRAME_EVERY)) {
        return Err("keyframes are too far apart".into());
    }
    for p in packets.iter().filter(|p| p.keyframe) {
        let units = units(&p.data);
        let kinds: Vec<u8> = units.iter().map(|u| u[0] & 0x1f).collect();
        if !kinds.starts_with(&[7, 8]) {
            return Err(format!("keyframe {} has units {kinds:?}: no SPS and PPS first", p.at));
        }
        let sps = h264::Sps::read(units[0]).map_err(|e| e.to_string())?;
        if p.at == 0 {
            println!("{sps:?}, shows {:?}", sps.visible());
        }
        let (_, _, sw, sh) = sps.visible();
        if (usize::from(sw), usize::from(sh)) != (w, h) {
            return Err(format!("the stream shows {sw}x{sh}, not {w}x{h}"));
        }
    }
    Ok(())
}

fn main() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut at_once = 1;
    if let Some(i) = args.iter().position(|a| a == "--at-once") {
        at_once = args.get(i + 1).and_then(|n| n.parse().ok()).ok_or("--at-once takes a number")?;
        args.drain(i..i + 2);
    }
    let mut profile = Profile::High;
    if let Some(i) = args.iter().position(|a| a == "--main") {
        profile = Profile::Main;
        args.remove(i);
    }
    let number =
        |i: usize| args.get(i).and_then(|a| a.parse::<usize>().ok()).ok_or("WIDTH HEIGHT FRAMES [OUT]");
    let (w, h, frames) = (number(0)?, number(1)?, number(2)?);
    let running: Vec<_> =
        (0..at_once).map(|_| std::thread::spawn(move || code(w, h, frames, profile))).collect();
    for thread in running {
        let packets = thread.join().map_err(|_| "it panicked")??;
        check(&packets, w, h, frames)?;
        if let Some(path) = args.get(3) {
            let all: Vec<u8> = packets.into_iter().flat_map(|p| p.data).collect();
            std::fs::write(path, all).map_err(|e| format!("{path}: {e}"))?;
        }
    }
    println!("fine");
    Ok(())
}
