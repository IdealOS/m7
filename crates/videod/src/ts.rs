//! MPEG transport stream segments, as a server cuts a converted film into
//! ([`crate::hls`]): the H.264 pictures in one, already Annex B, with when each
//! is shown, and when its sound starts.
//!
//! Only what those segments hold is read: one programme, its first H.264 track,
//! a picture to a PES packet (as ffmpeg writes them). Anything else is passed over.

/// The clock timestamps count: 90 kHz, in 33 bits.
pub const CLOCK: f64 = 90_000.0;
const WRAP: i64 = 1 << 33;

const PACKET: usize = 188;
const SYNC: u8 = 0x47;
const H264: u8 = 0x1b;
/// Stream types that are sound: MPEG-1 and 2, AAC (two ways), AC-3, E-AC-3.
const SOUND: [u8; 6] = [0x03, 0x04, 0x0f, 0x11, 0x81, 0x87];

/// A picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    /// Annex B, its parameter sets in front if the encoder put them there.
    pub data: Vec<u8>,
    /// When it's shown, on the stream's own clock.
    pub pts: i64,
    /// The decoder can start at it.
    pub key: bool,
}

/// What a segment holds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Segment {
    /// In the order they're decoded.
    pub pictures: Vec<Picture>,
    /// When its first sound is heard.
    pub sound: Option<i64>,
}

/// How far `a` is past `b` on the stream's clock, which starts over every 26 hours.
pub fn since(a: i64, b: i64) -> i64 {
    let d = (a - b).rem_euclid(WRAP);
    if d >= WRAP / 2 { d - WRAP } else { d }
}

/// Read `data`, a whole segment.
pub fn read(data: &[u8]) -> Result<Segment, String> {
    let mut out = Segment::default();
    let (mut pmt, mut video, mut sound) = (None, None, None);
    // The picture being gathered: its packets' payloads.
    let mut gathering: Vec<u8> = Vec::new();
    for p in data.as_chunks::<PACKET>().0 {
        if p[0] != SYNC {
            return Err("not a transport stream (it lost its place)".into());
        }
        let starts = p[1] & 0x40 != 0;
        let pid = u16::from_be_bytes([p[1] & 0x1f, p[2]]);
        let Some(payload) = payload(p) else { continue };
        if pid == 0 {
            pmt = pmt.or_else(|| programme(section(payload, starts)?));
        } else if Some(pid) == pmt {
            if video.is_none()
                && let Some(s) = section(payload, starts)
            {
                (video, sound) = tracks(s);
            }
        } else if Some(pid) == video {
            if starts {
                finish(&mut gathering, &mut out)?;
            }
            // What comes before the first start belongs to a picture not in here.
            if starts || !gathering.is_empty() {
                gathering.extend_from_slice(payload);
            }
        } else if Some(pid) == sound && starts && out.sound.is_none() {
            out.sound = pes(payload).and_then(|(pts, _)| pts);
        }
    }
    finish(&mut gathering, &mut out)?;
    if video.is_none() {
        return Err("the server's stream has no H.264 in it".into());
    }
    Ok(out)
}

/// A packet's payload, past its adaptation field; `None` if it has none.
fn payload(p: &[u8]) -> Option<&[u8]> {
    match p[3] >> 4 & 3 {
        1 => p.get(4..),
        3 => p.get(5 + usize::from(p[4])..),
        _ => None,
    }
    .filter(|p| !p.is_empty())
}

/// A table's body, between its header and its checksum. One that runs over a
/// packet isn't read: these list a programme and a few tracks.
fn section(payload: &[u8], starts: bool) -> Option<&[u8]> {
    if !starts {
        return None;
    }
    let s = payload.get(1 + usize::from(payload[0])..)?;
    let len = usize::from(u16::from_be_bytes([*s.get(1)? & 0x0f, *s.get(2)?]));
    s.get(8..(3 + len).checked_sub(4)?)
}

/// The PID of the first programme's track list.
fn programme(pat: &[u8]) -> Option<u16> {
    let entry = pat.as_chunks::<4>().0.iter().find(|e| e[..2] != [0, 0])?;
    Some(u16::from_be_bytes([entry[2] & 0x1f, entry[3]]))
}

/// The PIDs of the first H.264 track and the first sound.
fn tracks(pmt: &[u8]) -> (Option<u16>, Option<u16>) {
    let (mut video, mut sound) = (None, None);
    let Some(head) = pmt.get(2..4) else { return (None, None) };
    let mut rest = pmt.get(4 + usize::from(u16::from_be_bytes([head[0] & 0x0f, head[1]]))..).unwrap_or(&[]);
    while let Some(e) = rest.get(..5) {
        let pid = u16::from_be_bytes([e[1] & 0x1f, e[2]]);
        if e[0] == H264 {
            video = video.or(Some(pid));
        } else if SOUND.contains(&e[0]) {
            sound = sound.or(Some(pid));
        }
        rest = rest.get(5 + usize::from(u16::from_be_bytes([e[3] & 0x0f, e[4]]))..).unwrap_or(&[]);
    }
    (video, sound)
}

/// A PES packet's presentation time, if it gives one, and its contents.
fn pes(p: &[u8]) -> Option<(Option<i64>, &[u8])> {
    if p.get(..3)? != [0, 0, 1] {
        return None;
    }
    let flags = *p.get(7)?;
    let body = p.get(9 + usize::from(*p.get(8)?)..)?;
    let pts = match p.get(9..14) {
        Some(t) if flags & 0x80 != 0 => Some(
            i64::from(t[0] >> 1 & 7) << 30
                | i64::from(t[1]) << 22
                | i64::from(t[2] >> 1) << 15
                | i64::from(t[3]) << 7
                | i64::from(t[4] >> 1),
        ),
        _ => None,
    };
    Some((pts, body))
}

/// The picture gathered is whole: add it to `out`.
fn finish(gathering: &mut Vec<u8>, out: &mut Segment) -> Result<(), String> {
    if gathering.is_empty() {
        return Ok(());
    }
    let whole = std::mem::take(gathering);
    let (pts, data) = pes(&whole).ok_or("a broken packet in the server's stream")?;
    let pts = pts.ok_or("a picture in the server's stream doesn't say when it's shown")?;
    out.pictures.push(Picture { key: v4l2::annexb::is_keyframe(data), data: data.to_vec(), pts });
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn segment(n: usize) -> Vec<u8> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/hls");
        std::fs::read(dir.join(format!("{n}.ts"))).unwrap()
    }

    #[test]
    fn a_segments_pictures_have_their_times_and_start_with_a_keyframe() {
        let s = read(&segment(1)).unwrap();
        assert_eq!(s.pictures.len(), 30);
        assert!(s.pictures[0].key && s.pictures.iter().filter(|p| p.key).count() == 1);
        assert!(s.pictures.iter().all(|p| p.data.starts_with(&[0, 0, 0, 1])));
        assert!(!v4l2::annexb::parameter_sets(&s.pictures[0].data).is_empty(), "with its parameter sets");
        // B-frames: stored out of order, 3000 ticks (a 30th of a second) apart once sorted.
        let mut pts: Vec<i64> = s.pictures.iter().map(|p| p.pts).collect();
        assert!(!pts.is_sorted());
        pts.sort();
        assert!(pts.windows(2).all(|w| w[1] - w[0] == 3000), "{pts:?}");
        // A second after the segment before it.
        let first = read(&segment(0)).unwrap();
        assert_eq!(since(pts[0], first.pictures[0].pts), 90_000);
        let sound = first.sound.expect("it has sound");
        assert!(since(sound, first.pictures[0].pts).abs() < 9_000);
    }

    #[test]
    fn broken_segments_are_errors_not_panics() {
        assert!(read(b"").is_err());
        assert!(read(&[0; 400]).is_err());
        let good = segment(0);
        for n in (0..good.len()).step_by(97) {
            let _ = read(&good[..n]);
            let mut bad = good.clone();
            for b in &mut bad[n..(n + 9).min(good.len())] {
                *b ^= 0xff;
            }
            let _ = read(&bad);
        }
    }

    #[test]
    fn the_clock_starts_over() {
        assert_eq!(since(10, WRAP - 5), 15);
        assert_eq!(since(WRAP - 5, 10), -15);
    }
}
