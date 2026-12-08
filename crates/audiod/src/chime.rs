//! The chime: a short, soft two-note sound audiod plays over whatever else is
//! playing, at the volume, so that choosing an output or a volume in Settings
//! can be heard. It's made here, not read from a file: two bell-like notes a
//! fifth apart, each a sine with a quieter octave above it, fading out.

use std::f32::consts::TAU;

/// The notes: when each starts (seconds), its pitch (Hz) and how loud it is.
const NOTES: [(f32, f32, f32); 2] = [(0.0, 659.25, 0.22), (0.12, 987.77, 0.16)];
/// How long the chime lasts, in seconds.
pub const LENGTH: f32 = 0.9;
/// How fast a note fades: its loudness falls by e every this many seconds.
const DECAY: f32 = 0.22;
/// How long a note takes to come in, in seconds (so it doesn't click).
const ATTACK: f32 = 0.006;

/// The chime at `rate` Hz, as interleaved stereo samples.
pub fn samples(rate: u32) -> Vec<f32> {
    let frames = (LENGTH * rate as f32) as usize;
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let mut v = 0.0;
        for (start, pitch, loud) in NOTES {
            let t = t - start;
            if t < 0.0 {
                continue;
            }
            let env = (t / ATTACK).min(1.0) * (-t / DECAY).exp();
            v += loud * env * ((TAU * pitch * t).sin() + 0.3 * (TAU * 2.0 * pitch * t).sin());
        }
        // The last few milliseconds fade to nothing, so the end doesn't click either.
        let tail = ((LENGTH - t) / 0.02).clamp(0.0, 1.0);
        out.push(v * tail);
        out.push(v * tail);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_short_stereo_and_never_clips() {
        let s = samples(48_000);
        assert_eq!(s.len(), 2 * (LENGTH * 48_000.0) as usize);
        assert!(s.iter().all(|v| v.abs() < 1.0));
        assert!(s.iter().any(|v| v.abs() > 0.1), "it can be heard");
    }

    #[test]
    fn starts_and_ends_quietly() {
        let s = samples(48_000);
        assert!(s[0].abs() < 1e-3);
        assert!(s[s.len() - 1].abs() < 1e-3);
    }
}
