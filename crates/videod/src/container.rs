//! H.264 video in a container (MP4 or Matroska), read with symphonia as it plays.
//!
//! The container holds each picture as a sample of length-prefixed NAL units, with
//! the parameter sets once in its header (`avcC`); the decoder wants Annex B, so
//! each sample's lengths become start codes and the parameter sets go in front of
//! the first picture and of every keyframe a seek lands on.
//!
//! Frames are counted, not timed: the decoder hands pictures out in display order,
//! and the player shows them a period apart from the keyframe it started at. (The
//! MP4 reader doesn't apply the composition offsets B-frames need, so a picture's
//! own time can't be trusted; a keyframe's can, as it's shown when it's decoded.)
//! So a video is taken to be at a constant frame rate.

use std::collections::VecDeque;
use std::fs::File;

use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::video::well_known::CODEC_ID_H264;
use symphonia::core::codecs::video::well_known::extra_data::VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Time, TimeBase, Timestamp};

use crate::stream::Demux;

/// Video pictures read at the start to tell the frame rate from.
const RATE_SAMPLE: usize = 60;
/// How far back from a seek's target to look for a keyframe at first, in seconds;
/// doubled until one's found.
const SEEK_BACK: f64 = 2.0;
/// Pictures past a seek's target to read while looking for its keyframe: B-frames
/// come out of order, so one shown before the target may be stored a little after it.
const REORDER: u32 = 16;
/// Common frame rates: an estimate this close (a fraction) to one is taken as it.
const RATES: [f64; 8] = [24000.0 / 1001.0, 24.0, 25.0, 30000.0 / 1001.0, 30.0, 50.0, 60000.0 / 1001.0, 60.0];
const SNAP: f64 = 0.005;

/// A container's H.264 track.
pub struct Container {
    /// Where it's read from, to read again from the top after the end.
    origin: Origin,
    reader: Box<dyn FormatReader>,
    /// The reader has read to the end. (symphonia's MP4 reader can't seek after,
    /// so a seek opens it again.)
    at_end: bool,
    track: u32,
    time_base: TimeBase,
    /// Bytes in each NAL unit's length.
    length_size: usize,
    /// The SPS and PPS, as Annex B.
    parameter_sets: Vec<u8>,
    frames: u32,
    frame_rate: f64,
    /// The picture's size and the length in seconds, if the container says;
    /// whether it has a sound track.
    size: Option<(u32, u32)>,
    duration: Option<f64>,
    sound: bool,
    /// The sound track, its time base, and where its first packet is, in
    /// seconds, once read past.
    sound_track: Option<(u32, Option<TimeBase>)>,
    sound_start: Option<f64>,
    /// The next unit goes after the parameter sets.
    params_first: bool,
    /// Video packets read already: at the start, to tell the rate; by a seek,
    /// looking for its keyframe.
    ahead: VecDeque<Packet>,
}

impl Container {
    /// Read `file`'s header and its first pictures.
    pub fn open(file: File) -> Result<Container, String> {
        Container::open_from(Origin::File(file))
    }

    /// Read the header and first pictures of what `origin` holds.
    pub fn open_from(origin: Origin) -> Result<Container, String> {
        let reader = reader(&origin)?;
        let track = reader.default_track(TrackType::Video).ok_or("it has no video")?;
        let Some(CodecParameters::Video(params)) = &track.codec_params else {
            return Err("its video has no codec parameters".into());
        };
        if params.codec != CODEC_ID_H264 {
            return Err("its video isn't H.264".into());
        }
        let avcc = params
            .extra_data
            .iter()
            .find(|e| e.id == VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG)
            .ok_or("its H.264 has no decoder configuration (avcC)")?;
        let (length_size, parameter_sets) = avc_config(&avcc.data)?;
        let size = params.width.zip(params.height).map(|(w, h)| (u32::from(w), u32::from(h)));
        let sound_track = reader.default_track(TrackType::Audio).map(|t| (t.id, t.time_base));
        let sound = sound_track.is_some();
        let time_base = track.time_base.ok_or("its video has no time base")?;
        let duration = match track.duration {
            Some(d) => time_base.calc_time(Timestamp::from(d.get() as i64)).map(|t| t.as_secs_f64()),
            None => {
                let info = reader.media_info();
                info.duration
                    .zip(info.time_base)
                    .and_then(|(d, tb)| tb.calc_time(Timestamp::from(d.get() as i64)))
                    .map(|t| t.as_secs_f64())
            }
        };
        let mut c = Container {
            track: track.id,
            origin,
            reader,
            at_end: false,
            time_base,
            length_size,
            parameter_sets,
            frames: 0,
            frame_rate: 0.0,
            size: size.filter(|&(w, h)| w > 0 && h > 0),
            duration: duration.filter(|d| d.is_finite() && *d >= 0.0),
            sound,
            sound_track,
            sound_start: None,
            params_first: true,
            ahead: VecDeque::new(),
        };
        while c.ahead.len() < RATE_SAMPLE {
            match c.read()? {
                Some(p) => c.ahead.push_back(p),
                None => break,
            }
        }
        let first = c.ahead.front().ok_or("its video has no pictures")?;
        if !is_idr(&first.data, length_size) {
            return Err("its video doesn't start with a keyframe".into());
        }
        let times: Vec<f64> = c.ahead.iter().map(|p| c.secs(p.pts)).collect();
        c.frame_rate = frame_rate(&times)
            .or_else(|| {
                let d = c.secs(Timestamp::from(first.dur.get() as i64));
                (d > 0.0).then(|| 1.0 / d)
            })
            .filter(|r| (1.0..=120.0).contains(r))
            .ok_or("its frame rate can't be told")?;
        let seconds = duration.unwrap_or(0.0);
        c.frames = ((seconds * c.frame_rate).round() as u32).max(c.ahead.len() as u32);
        Ok(c)
    }

    /// The picture's width and height, if the container says.
    pub fn size(&self) -> Option<(u32, u32)> {
        self.size
    }

    /// Its length in seconds, if the container says.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    /// Whether it has a sound track.
    pub fn has_sound(&self) -> bool {
        self.sound
    }

    /// Where its sound starts, in seconds, if its first packet has been read
    /// past (the first pictures are read on opening, and the sound comes
    /// between them): a film's sound often starts a little after its picture.
    pub fn sound_start(&self) -> Option<f64> {
        self.sound_start
    }

    /// The next of the track's packets, or `None` at the end.
    fn read(&mut self) -> Result<Option<Packet>, String> {
        loop {
            match self.reader.next_packet() {
                Ok(Some(p)) if p.track_id == self.track => return Ok(Some(p)),
                Ok(Some(p)) => {
                    if self.sound_start.is_none()
                        && let Some((id, tb)) = self.sound_track
                        && p.track_id == id
                    {
                        let secs = tb.and_then(|tb| tb.calc_time(p.pts).map(|t| t.as_secs_f64()));
                        self.sound_start = Some(secs.unwrap_or(0.0).max(0.0));
                    }
                }
                Ok(None) => {
                    self.at_end = true;
                    return Ok(None);
                }
                Err(symphonia::core::errors::Error::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.at_end = true;
                    return Ok(None);
                }
                Err(e) => return Err(format!("reading the video: {e}")),
            }
        }
    }

    fn secs(&self, ts: Timestamp) -> f64 {
        self.time_base.calc_time(ts).map_or(0.0, |t| t.as_secs_f64())
    }

    /// The frame a packet is shown as.
    fn frame_of(&self, p: &Packet) -> u32 {
        (self.secs(p.pts) * self.frame_rate).round().max(0.0) as u32
    }
}

impl Demux for Container {
    fn frames(&self) -> u32 {
        self.frames
    }

    fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        let p = match self.ahead.pop_front() {
            Some(p) => p,
            None => match self.read()? {
                Some(p) => p,
                None => return Ok(None),
            },
        };
        let mut unit = Vec::with_capacity(p.data.len() + self.parameter_sets.len() + 16);
        if std::mem::take(&mut self.params_first) {
            unit.extend_from_slice(&self.parameter_sets);
        }
        to_annex_b(&p.data, self.length_size, &mut unit)?;
        Ok(Some(unit))
    }

    fn seek(&mut self, frame: u32) -> Result<u32, String> {
        let frame = frame.min(self.frames.saturating_sub(1));
        let target = f64::from(frame) / self.frame_rate;
        let mut back = SEEK_BACK;
        loop {
            if std::mem::take(&mut self.at_end) {
                self.reader = reader(&self.origin)?;
            }
            let from = (target - back).max(0.0);
            let time = Time::try_from_secs_f64(from).ok_or("can't seek there")?;
            self.reader
                .seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) })
                .map_err(|e| format!("seeking: {e}"))?;
            // From the last keyframe at or before the target, what's been read.
            let mut found: Option<(u32, VecDeque<Packet>)> = None;
            while let Some(p) = self.read()? {
                let f = self.frame_of(&p);
                let past = f > frame + REORDER;
                if !past && f <= frame && is_idr(&p.data, self.length_size) {
                    found = Some((f, VecDeque::new()));
                }
                if let Some((_, kept)) = &mut found {
                    kept.push_back(p);
                }
                if past {
                    break;
                }
            }
            if let Some((at, kept)) = found {
                self.ahead = kept;
                self.params_first = true;
                return Ok(at);
            }
            if from == 0.0 {
                return Err(format!("no keyframe before frame {frame}"));
            }
            back *= 2.0;
        }
    }
}

/// Where a container is read from.
pub enum Origin {
    /// A file here (a blob dbd sent).
    File(File),
    /// A file on a web server that takes Range requests (a Jellyfin stream),
    /// and who hears when reading it waits on the network.
    Http { url: String, waiting: httpfile::Waiting },
}

impl Origin {
    /// A source of its bytes, from the top.
    fn source(&self) -> Result<Box<dyn symphonia::core::io::MediaSource>, String> {
        match self {
            Origin::File(file) => {
                let file = file.try_clone().map_err(|e| e.to_string())?;
                let len = file.metadata().map_err(|e| e.to_string())?.len();
                Ok(Box::new(Positioned { file, pos: 0, len }))
            }
            Origin::Http { url, waiting } => {
                Ok(Box::new(httpfile::HttpFile::open(url)?.watched_by(waiting.clone())))
            }
        }
    }
}

/// A reader for what `origin` holds, from the top.
fn reader(origin: &Origin) -> Result<Box<dyn FormatReader>, String> {
    let mss = MediaSourceStream::new(origin.source()?, Default::default());
    symphonia::default::get_probe()
        .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("not a container symphonia can read: {e}"))
}

/// A file read at a position of its own. The descriptor's offset is shared
/// with every copy of it (one goes to audiod for the sound), so reads don't use it.
struct Positioned {
    file: File,
    pos: u64,
    len: u64,
}

impl std::io::Read for Positioned {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::os::unix::fs::FileExt;
        let n = self.file.read_at(buf, self.pos)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl std::io::Seek for Positioned {
    fn seek(&mut self, to: std::io::SeekFrom) -> std::io::Result<u64> {
        let pos = match to {
            std::io::SeekFrom::Start(n) => Some(n),
            std::io::SeekFrom::End(d) => self.len.checked_add_signed(d),
            std::io::SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos =
            pos.ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "before the start"))?;
        Ok(self.pos)
    }
}

impl symphonia::core::io::MediaSource for Positioned {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

/// An `avcC` box's NAL length size and its parameter sets as Annex B.
fn avc_config(c: &[u8]) -> Result<(usize, Vec<u8>), String> {
    const BAD: &str = "a broken H.264 decoder configuration";
    if c.len() < 7 || c[0] != 1 {
        return Err(BAD.into());
    }
    let length_size = usize::from(c[4] & 3) + 1;
    let mut out = Vec::new();
    let mut pos = 5;
    for mask in [0x1f, 0xff] {
        let count = c.get(pos).ok_or(BAD)? & mask;
        pos += 1;
        for _ in 0..count {
            let len =
                usize::from(u16::from_be_bytes(c.get(pos..pos + 2).ok_or(BAD)?.try_into().expect("two")));
            let nal = c.get(pos + 2..pos + 2 + len).ok_or(BAD)?;
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
            pos += 2 + len;
        }
    }
    if out.is_empty() {
        return Err(BAD.into());
    }
    Ok((length_size, out))
}

/// The NAL units of a sample, each `length_size` bytes of length then its bytes.
fn nal_units(sample: &[u8], length_size: usize) -> impl Iterator<Item = Result<&[u8], String>> {
    let mut rest = sample;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let Some((len, tail)) = rest.split_at_checked(length_size) else {
            rest = &[];
            return Some(Err("a picture cut short".into()));
        };
        let len = len.iter().fold(0usize, |n, &b| n << 8 | usize::from(b));
        let Some((nal, tail)) = tail.split_at_checked(len) else {
            rest = &[];
            return Some(Err("a picture cut short".into()));
        };
        rest = tail;
        Some(Ok(nal))
    })
}

/// Append `sample` to `out` as Annex B.
fn to_annex_b(sample: &[u8], length_size: usize, out: &mut Vec<u8>) -> Result<(), String> {
    for nal in nal_units(sample, length_size) {
        let nal = nal?;
        if !nal.is_empty() {
            out.extend_from_slice(&[0, 0, 0, 1]);
            out.extend_from_slice(nal);
        }
    }
    Ok(())
}

/// Whether a sample holds an IDR picture: one the decoder can start at.
fn is_idr(sample: &[u8], length_size: usize) -> bool {
    nal_units(sample, length_size).any(|n| matches!(n, Ok(n) if n.first().is_some_and(|h| h & 0x1f == 5)))
}

/// The frame rate presentation times (in any order) say, snapped to a common
/// rate if it's close to one; `None` from fewer than two distinct times.
fn frame_rate(times: &[f64]) -> Option<f64> {
    let mut t = times.to_vec();
    t.sort_by(f64::total_cmp);
    t.dedup();
    let span = t.last()? - t.first()?;
    if t.len() < 2 || span <= 0.0 {
        return None;
    }
    let rate = (t.len() - 1) as f64 / span;
    let off = |r: f64| ((rate - r) / r).abs();
    Some(
        RATES
            .into_iter()
            .min_by(|&a, &b| off(a).total_cmp(&off(b)))
            .filter(|&r| off(r) < SNAP)
            .unwrap_or(rate),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(name: &str) -> Container {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name);
        Container::open(File::open(path).unwrap()).unwrap()
    }

    fn all(c: &mut Container) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| c.next_unit().unwrap()).collect()
    }

    /// The clips: 64x32, 30 a second, 1 s, a keyframe every 10 and B-frames, with sound.
    #[test]
    fn mp4_and_matroska_give_annex_b_pictures_at_their_rate() {
        for name in ["clip.mp4", "clip.mkv"] {
            let mut c = clip(name);
            // MP4 says the track's length; Matroska only the whole file's, which
            // the sound runs a little past.
            assert_eq!(c.frame_rate(), 30.0, "{name}");
            assert!((30..=31).contains(&c.frames()), "{name}: {}", c.frames());
            assert_eq!(c.size(), Some((64, 32)), "{name}");
            assert!(c.duration().is_some_and(|d| (1.0..1.1).contains(&d)), "{name}: {:?}", c.duration());
            assert!(c.has_sound(), "{name}");
            let units = all(&mut c);
            assert_eq!(units.len(), 30, "{name}: every picture, no audio");
            let first = &units[0];
            assert!(first.starts_with(&c.parameter_sets), "{name}: parameter sets first");
            assert_eq!(v4l2::annexb::parameter_sets(first), c.parameter_sets);
            let keyframes: Vec<usize> = (0..30).filter(|&i| v4l2::annexb::is_keyframe(&units[i])).collect();
            assert_eq!(keyframes, [0, 10, 20], "{name}");
            assert!(units.iter().all(|u| u.starts_with(&[0, 0, 0, 1])), "{name}");
            assert!(c.next_unit().unwrap().is_none(), "{name}: still the end");
        }
    }

    #[test]
    fn a_seek_lands_on_the_keyframe_at_or_before_with_parameter_sets() {
        for name in ["clip.mp4", "clip.mkv"] {
            let mut c = clip(name);
            for (to, at, left) in [(17, 10, 20), (20, 20, 10), (9, 0, 30), (0, 0, 30), (500, 20, 10)] {
                assert_eq!(c.seek(to).unwrap(), at, "{name}: seek to {to}");
                let units = all(&mut c);
                assert_eq!(units.len(), left, "{name}: from {at}");
                assert!(units[0].starts_with(&c.parameter_sets) && v4l2::annexb::is_keyframe(&units[0]));
            }
        }
    }

    #[test]
    fn broken_headers_and_samples_are_errors_not_panics() {
        assert!(avc_config(&[]).is_err());
        assert!(avc_config(&[1, 77, 64, 10, 0xff, 0xe1, 0, 9, 0x67]).is_err(), "SPS cut short");
        assert!(avc_config(&[1, 77, 64, 10, 0xff, 0xe0, 0]).is_err(), "no parameter sets");
        let (n, ps) = avc_config(&[1, 77, 64, 10, 0xfd, 0xe1, 0, 2, 0x67, 1, 1, 0, 1, 0x68]).unwrap();
        assert_eq!((n, ps), (2, vec![0, 0, 0, 1, 0x67, 1, 0, 0, 0, 1, 0x68]));

        let mut out = Vec::new();
        assert!(to_annex_b(&[0, 0, 0, 9, 0x65], 4, &mut out).is_err(), "longer than the sample");
        assert!(to_annex_b(&[0, 0], 4, &mut out).is_err(), "a length cut short");
        out.clear();
        to_annex_b(&[0, 2, 0x65, 0x88, 0, 1, 0x06], 2, &mut out).unwrap();
        assert_eq!(out, [0, 0, 0, 1, 0x65, 0x88, 0, 0, 0, 1, 0x06]);
        assert!(is_idr(&[0, 2, 0x65, 0x88], 2) && !is_idr(&[0, 2, 0x41, 0x9a], 2) && !is_idr(&[0, 9], 2));
        assert!(File::open("/dev/null").map(Container::open).unwrap().is_err(), "not a container");
    }

    #[test]
    fn a_frame_rate_is_told_from_times_and_snapped() {
        // Matroska's milliseconds, B-frame order.
        let ms = [0, 100, 33, 67, 200, 133, 167, 300, 233, 267].map(|m| f64::from(m) / 1000.0);
        assert_eq!(frame_rate(&ms), Some(30.0));
        let ntsc: Vec<f64> = (0..48).map(|i| f64::from(i) * 1001.0 / 24000.0).collect();
        assert_eq!(frame_rate(&ntsc), Some(24000.0 / 1001.0));
        assert_eq!(frame_rate(&[0.0, 0.08]), Some(12.5), "not a common one: as it is");
        assert_eq!(frame_rate(&[1.0]), None);
        assert_eq!(frame_rate(&[1.0, 1.0]), None);
    }
}
