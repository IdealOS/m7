//! H.264 and H.265 video in a container (MP4 or Matroska), read with symphonia as it
//! plays.
//!
//! The container holds each picture as a sample of length-prefixed NAL units, with
//! the parameter sets once in its header (`avcC`, `hvcC`); the decoder wants Annex B, so
//! each sample's lengths become start codes and the parameter sets go in front of
//! the first picture and of every keyframe a seek lands on.
//!
//! A Matroska file says when each picture is shown, and the player goes by that
//! ([`Times`]). An MP4's frames are counted, not timed: the player shows them a
//! period apart from the keyframe it started at, as at a constant frame rate. (The
//! MP4 reader doesn't apply the composition offsets B-frames need, so a picture's
//! own time can't be trusted; a keyframe's can, as it's shown when it's decoded.)
//!
//! In H.265 a keyframe's *leading* pictures, shown before it but stored after it, may
//! need the pictures before the keyframe. After a seek to it they can't be decoded, so
//! they're left out here, and don't count.
//!
//! A seek goes straight to the keyframe the file's index says ([`keyframes`]);
//! without one, or if it's wrong, it reads from further and further back until
//! it meets one.

use std::collections::VecDeque;
use std::fs::File;
use std::sync::Arc;

use protocol::video::{PictureInfo, VideoInfo};
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::video::well_known::extra_data::{
    VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG, VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG,
};
use symphonia::core::codecs::video::well_known::{CODEC_ID_H264, CODEC_ID_HEVC};
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::well_known::FORMAT_ID_MKV;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Time, TimeBase, Timestamp};

use crate::stream::{Codec, Demux, Times};

/// Video pictures read at the start to tell the frame rate from.
const RATE_SAMPLE: usize = 60;
/// How far back from a seek's target to look for a keyframe at first, in seconds;
/// doubled until one's found.
const SEEK_BACK: f64 = 2.0;
/// Pictures past a seek's target to read while looking for its keyframe: B-frames
/// come out of order, so one shown before the target may be stored a little after it.
const REORDER: u32 = 16;
/// Asked for past a keyframe's own time, in seconds, so rounding never makes it
/// the one before: well inside the keyframe's.
const INSIDE: f64 = 0.0005;
/// Common frame rates: an estimate this close (a fraction) to one is taken as it.
const RATES: [f64; 8] = [24000.0 / 1001.0, 24.0, 25.0, 30000.0 / 1001.0, 30.0, 50.0, 60000.0 / 1001.0, 60.0];
const SNAP: f64 = 0.005;

/// A container's video track.
pub struct Container {
    /// Where it's read from, to read again from the top after the end.
    origin: Origin,
    reader: Box<dyn FormatReader>,
    /// The reader has read to the end. (symphonia's MP4 reader can't seek after,
    /// so a seek opens it again.)
    at_end: bool,
    track: u32,
    time_base: TimeBase,
    nals: Nals,
    /// The SPS and PPS (and VPS), as Annex B.
    parameter_sets: Vec<u8>,
    frames: u32,
    frame_rate: f64,
    /// The picture's size and the length in seconds, if the container says;
    /// whether it has a sound track.
    size: Option<(u32, u32)>,
    duration: Option<f64>,
    sound: bool,
    /// What it holds, but for its size and rate.
    info: VideoInfo,
    /// The sound track, its time base, and where its first packet is, in
    /// seconds, once read past.
    sound_track: Option<(u32, Option<TimeBase>)>,
    sound_start: Option<f64>,
    /// The next unit goes after the parameter sets.
    params_first: bool,
    /// Video packets read already: at the start, to tell the rate; by a seek,
    /// looking for its keyframe.
    ahead: VecDeque<Packet>,
    /// Its keyframes' times in seconds, in order, if its index says.
    keyframes: Vec<f64>,
    /// When the pictures given out are shown, if the file says: Matroska does, and an MP4
    /// file whose pictures are shown in the order they're decoded (symphonia gives only
    /// when that is).
    times: Option<Arc<Times>>,
}

impl Container {
    /// Read `file`'s header and its first pictures.
    pub fn open(file: File) -> Result<Container, String> {
        Container::open_from(Origin::File(file))
    }

    /// Read the header and first pictures of what `origin` holds.
    pub fn open_from(origin: Origin) -> Result<Container, String> {
        let (reader, index) = reader(&origin)?;
        let matroska = reader.format_info().format == FORMAT_ID_MKV;
        let track = reader.default_track(TrackType::Video).ok_or("it has no video")?;
        let Some(CodecParameters::Video(params)) = &track.codec_params else {
            return Err("its video has no codec parameters".into());
        };
        let (codec, record) = match params.codec {
            CODEC_ID_H264 => (Codec::H264, VIDEO_EXTRA_DATA_ID_AVC_DECODER_CONFIG),
            CODEC_ID_HEVC => (Codec::H265, VIDEO_EXTRA_DATA_ID_HEVC_DECODER_CONFIG),
            _ => return Err("its video is neither H.264 nor H.265".into()),
        };
        let record = params.extra_data.iter().find(|e| e.id == record);
        let record = record.ok_or_else(|| format!("its {codec} has no decoder configuration"))?;
        let (length_size, parameter_sets) = match codec {
            Codec::H264 => avc_config(&record.data)?,
            Codec::H265 => hevc_config(&record.data)?,
        };
        // What's shown in the order it's decoded in: then a picture's time is when it's shown.
        let in_order = codec == Codec::H264
            && crate::source::sps(&parameter_sets)
                .is_some_and(|s| s.vui.reorder_and_kept.is_some_and(|(reorder, _)| reorder == 0));
        let nals = Nals { codec, length_size };
        let of_kind = |kind| {
            let tracks = reader.tracks().iter().filter(move |t| t.track_type() == Some(kind));
            tracks.map(crate::describe::track).collect()
        };
        let info = VideoInfo {
            container: Some(if matroska { "mkv" } else { "mp4" }.into()),
            picture: Some(crate::describe::picture(codec, &record.data)),
            sound: of_kind(TrackType::Audio),
            subtitles: of_kind(TrackType::Subtitle),
            ..VideoInfo::default()
        };
        let size = params.width.zip(params.height).map(|(w, h)| (u32::from(w), u32::from(h)));
        let id = u64::from(track.id);
        let keyframes = index.times.into_iter().filter(|k| k.0 == id);
        let keyframes: Vec<f64> = keyframes.map(|k| k.1 as f64 / 1e9).collect();
        log::debug!("videod: its index has {} keyframes of track {id}", keyframes.len());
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
            nals,
            parameter_sets,
            frames: 0,
            frame_rate: 0.0,
            size: size.filter(|&(w, h)| w > 0 && h > 0),
            duration: duration.filter(|d| d.is_finite() && *d >= 0.0),
            sound,
            info,
            sound_track,
            sound_start: None,
            params_first: true,
            ahead: VecDeque::new(),
            keyframes,
            times: (matroska || in_order).then(Arc::default),
        };
        while c.ahead.len() < RATE_SAMPLE {
            match c.read()? {
                Some(p) => c.ahead.push_back(p),
                None => break,
            }
        }
        let first = c.ahead.front().ok_or("its video has no pictures")?;
        if !nals.is_keyframe(&first.data) {
            return Err("its video doesn't start with a keyframe".into());
        }
        let dur = first.dur;
        // A file cut from a longer one can start with a keyframe like that.
        c.leave_out_leading(0)?;
        let mut times: Vec<f64> = c.ahead.iter().map(|p| c.secs(p.pts)).collect();
        // Pictures are stored in the order they're decoded: the last shown of these
        // have gaps between them, of ones stored after.
        if !c.at_end && times.len() > 2 * REORDER as usize {
            times.sort_by(f64::total_cmp);
            times.truncate(times.len() - REORDER as usize);
        }
        c.frame_rate = frame_rate(&times)
            .or_else(|| {
                let d = c.secs(Timestamp::from(dur.get() as i64));
                (d > 0.0).then_some(1.0 / d)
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

    /// What it holds, for showing its details; the file is `bytes` long.
    pub fn info(&self, bytes: Option<u64>) -> VideoInfo {
        let picture = self.info.picture.clone().unwrap_or_default();
        let (width, height) = self.size.unzip();
        VideoInfo {
            duration: self.duration,
            size: bytes,
            picture: Some(PictureInfo { width, height, frame_rate: Some(self.frame_rate), ..picture }),
            ..self.info.clone()
        }
        .with_bitrate()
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
        self.frame_at(self.secs(p.pts))
    }

    fn frame_at(&self, secs: f64) -> u32 {
        (secs * self.frame_rate).round().max(0.0) as u32
    }

    fn seek_reader(&mut self, secs: f64) -> Result<(), String> {
        let time = Time::try_from_secs_f64(secs).ok_or("can't seek there")?;
        self.reader
            .seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(self.track) })
            .map_err(|e| format!("seeking: {e}"))?;
        Ok(())
    }

    /// Go to the last keyframe the index has at or before `frame`: the frame it
    /// is, or `None` if there's none or it isn't where the index says.
    fn seek_by_index(&mut self, frame: u32) -> Result<Option<u32>, String> {
        let before = self.keyframes.partition_point(|&t| self.frame_at(t) <= frame);
        let Some(&at) = before.checked_sub(1).and_then(|i| self.keyframes.get(i)) else { return Ok(None) };
        if let Err(e) = self.seek_reader(at + INSIDE) {
            log::info!("videod: its index's keyframe at {at:.3} s: {e}");
            return Ok(None);
        }
        // The reader may give the picture before it first.
        for _ in 0..REORDER {
            let Some(p) = self.read()? else { break };
            let f = self.frame_of(&p);
            if f <= frame && self.nals.is_keyframe(&p.data) {
                self.ahead = VecDeque::from([p]);
                return Ok(Some(f));
            }
        }
        Ok(None)
    }
}

impl Container {
    /// The video's next packet, those already read first.
    fn next_packet(&mut self) -> Result<Option<Packet>, String> {
        match self.ahead.pop_front() {
            Some(p) => Ok(Some(p)),
            None => self.read(),
        }
    }

    /// Leave out the pictures after the keyframe a seek found (the first of `ahead`)
    /// that can't be decoded from it. The frame it's shown at, `at` being what its time
    /// says.
    fn leave_out_leading(&mut self, at: u32) -> Result<u32, String> {
        self.params_first = true;
        let leads = |c: &Container| c.ahead.front().is_some_and(|p| c.nals.may_have_undecodable(&p.data));
        if !leads(self) {
            return Ok(at);
        }
        let Some(keyframe) = self.ahead.pop_front() else { return Ok(at) };
        let mut left_out = 0;
        while let Some(p) = self.next_packet()? {
            if !self.nals.is_undecodable(&p.data) {
                self.ahead.push_front(p);
                break;
            }
            left_out += 1;
        }
        self.ahead.push_front(keyframe);
        // Without times of its own, the keyframe's is when it's decoded: before them.
        Ok(if self.times.is_none() { at + left_out } else { at })
    }
}

impl Demux for Container {
    fn codec(&self) -> Codec {
        self.nals.codec
    }

    fn frames(&self) -> u32 {
        self.frames
    }

    fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    fn times(&self) -> Option<Arc<Times>> {
        self.times.clone()
    }

    fn ahead(&self) -> Option<crate::stream::Ahead> {
        let Origin::Http(film) = &self.origin else { return None };
        let (waiting, seconds) = (film.waiting().clone(), f64::from(self.frames) / self.frame_rate);
        Some(Box::new(move || Some(waiting.ahead()? * seconds)))
    }

    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(p) = self.next_packet()? else { return Ok(None) };
        if let Some(times) = &self.times {
            times.push(self.secs(p.pts));
        }
        let mut unit = Vec::with_capacity(p.data.len() + self.parameter_sets.len() + 16);
        if std::mem::take(&mut self.params_first) {
            unit.extend_from_slice(&self.parameter_sets);
        }
        to_annex_b(&p.data, self.nals.length_size, &mut unit)?;
        Ok(Some(unit))
    }

    fn seek(&mut self, frame: u32) -> Result<u32, String> {
        let frame = frame.min(self.frames.saturating_sub(1));
        let target = f64::from(frame) / self.frame_rate;
        if let Some(times) = &self.times {
            times.clear();
        }
        if std::mem::take(&mut self.at_end) {
            self.reader = reader(&self.origin)?.0;
        }
        if let Some(at) = self.seek_by_index(frame)? {
            return self.leave_out_leading(at);
        }
        let mut back = SEEK_BACK;
        loop {
            if std::mem::take(&mut self.at_end) {
                self.reader = reader(&self.origin)?.0;
            }
            let from = (target - back).max(0.0);
            self.seek_reader(from)?;
            // From the last keyframe at or before the target, what's been read.
            let mut found: Option<(u32, VecDeque<Packet>)> = None;
            while let Some(p) = self.read()? {
                let f = self.frame_of(&p);
                let past = f > frame + REORDER;
                if !past && f <= frame && self.nals.is_keyframe(&p.data) {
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
                return self.leave_out_leading(at);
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
    /// A file on a web server that takes Range requests (a Jellyfin stream), being
    /// downloaded: each source of it is another reader of that.
    Http(httpfile::HttpFile),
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
            Origin::Http(film) => Ok(Box::new(film.again())),
        }
    }
}

/// A reader for what `origin` holds, from the top, and its index.
fn reader(origin: &Origin) -> Result<(Box<dyn FormatReader>, keyframes::Index), String> {
    let (source, index) = keyframes::open(origin.source()?).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(source, Default::default());
    let reader = symphonia::default::get_probe()
        .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| format!("not a container symphonia can read: {e}"))?;
    Ok((reader, index))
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

/// An `hvcC` box's (or a Matroska track's) NAL length size and its parameter sets as
/// Annex B. There may be none (`hev1`): then they come with the pictures.
fn hevc_config(c: &[u8]) -> Result<(usize, Vec<u8>), String> {
    let c = hevc::Config::read(c).map_err(|e| e.to_string())?;
    let sets = c.units.iter().filter(|u| {
        hevc::nal::Header::of(u).is_ok_and(|h| (hevc::nal::VPS..=hevc::nal::PPS).contains(&h.kind))
    });
    let out = sets.flat_map(|u| [&[0, 0, 0, 1], &u[..]].concat()).collect();
    Ok((c.length_size, out))
}

/// How a track's samples are cut into NAL units, and what those are.
#[derive(Clone, Copy)]
struct Nals {
    codec: Codec,
    /// Bytes in each NAL unit's length.
    length_size: usize,
}

impl Nals {
    /// Whether a sample holds a picture the decoder can start at.
    fn is_keyframe(self, sample: &[u8]) -> bool {
        match self.codec {
            Codec::H264 => is_idr(sample, self.length_size),
            Codec::H265 => self.any(sample, |h| h.is_irap()),
        }
    }

    /// Whether a keyframe is of the kind whose leading pictures may need those before it.
    fn may_have_undecodable(self, sample: &[u8]) -> bool {
        self.codec == Codec::H265 && self.any(sample, |h| h.is_irap() && !h.is_idr())
    }

    /// Whether a sample is a leading picture that does.
    fn is_undecodable(self, sample: &[u8]) -> bool {
        self.codec == Codec::H265 && self.any(sample, |h| h.is_rasl())
    }

    /// Whether any NAL unit of an H.265 sample is as `is` says.
    fn any(self, sample: &[u8], is: impl Fn(hevc::nal::Header) -> bool) -> bool {
        let units = nal_units(sample, self.length_size).filter_map(Result::ok);
        units.filter_map(|u| hevc::nal::Header::of(u).ok()).any(is)
    }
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
pub(crate) fn to_annex_b(sample: &[u8], length_size: usize, out: &mut Vec<u8>) -> Result<(), String> {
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

/// How many frames long `times`, in order, are, if they're all whole frames apart: a
/// screen recording leaves out a picture now and then, and the next is two after the last.
fn steps(times: &[f64]) -> Option<usize> {
    let mut gaps: Vec<f64> = times.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    // From the shortest, which is one frame. Each makes the length of one surer, as times
    // in a file can be rounded.
    let (mut frames, mut length) = (0.0, 0.0);
    for gap in gaps {
        let n = if frames == 0.0 { 1.0 } else { (gap * frames / length).round() };
        if frames > 0.0 && (gap * frames / length - n).abs() > 0.1 {
            return None;
        }
        frames += n;
        length += gap;
    }
    Some(frames as usize)
}

/// The frame rate presentation times (in any order) say, snapped to a common
/// rate if it's close to one; `None` from fewer than two distinct times.
pub(crate) fn frame_rate(times: &[f64]) -> Option<f64> {
    let mut t = times.to_vec();
    t.sort_by(f64::total_cmp);
    t.dedup();
    let span = t.last()? - t.first()?;
    if t.len() < 2 || span <= 0.0 {
        return None;
    }
    let rate = steps(&t).unwrap_or(t.len() - 1) as f64 / span;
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

    /// 24 a second, long enough that only its start is read, in H.265 with B-frames.
    #[test]
    fn b_frames_dont_skew_the_rate() {
        let mut c = clip("b-frames.mkv");
        assert_eq!((c.frame_rate(), all(&mut c).len()), (24.0, 120));
        let p = c.info(None).picture.unwrap();
        assert_eq!(
            (p.profile.as_deref(), p.bit_depth, p.range.as_deref()),
            (Some("Main 10"), Some(10), Some("SDR"))
        );
    }

    #[test]
    fn a_file_says_what_it_holds() {
        let i = clip("clip.mp4").info(Some(10_080));
        let p = i.picture.clone().unwrap();
        assert_eq!((i.container.as_deref(), i.size, i.bitrate), (Some("mp4"), Some(10_080), Some(80_640)));
        assert_eq!(
            (p.codec.as_deref(), p.profile.as_deref(), p.bit_depth),
            (Some("h264"), Some("Main"), Some(8))
        );
        assert_eq!((p.width, p.height, p.frame_rate), (Some(64), Some(32), Some(30.0)));
        assert_eq!(i.sound.len(), 1);
        assert_eq!((i.sound[0].codec.as_deref(), i.sound[0].language.as_deref()), (Some("aac"), None));

        let i = clip("h265.mkv").info(None);
        let p = i.picture.unwrap();
        assert_eq!((i.container.as_deref(), i.size, i.bitrate), (Some("mkv"), None, None));
        assert_eq!(
            (p.codec.as_deref(), p.profile.as_deref(), p.bit_depth),
            (Some("hevc"), Some("Main"), Some(8))
        );
        assert_eq!(p.range.as_deref(), Some("SDR"));
        assert!(i.sound.is_empty());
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

    /// The H.265 clips: 64x64, 24 a second, 2 s, a keyframe every 12 of which those after
    /// the first have leading pictures that need the ones before.
    #[test]
    fn h265_comes_out_of_mp4_and_matroska_and_seeks() {
        for name in ["h265.mp4", "h265.mkv"] {
            let mut c = clip(name);
            assert_eq!((c.codec(), c.frame_rate(), c.size()), (Codec::H265, 24.0, Some((64, 64))), "{name}");
            let units = all(&mut c);
            assert_eq!(units.len(), 48, "{name}");
            // The whole of it reads as a stream, in the order of its pictures' times.
            let follow = |units: &[Vec<u8>]| {
                let (mut s, mut shown) = (hevc::Sequence::new(), Vec::new());
                for (i, u) in units.iter().enumerate() {
                    let step = s.next(u, &hevc::nal::in_stream(u), i as u64).unwrap();
                    assert!(step.picture.is_some_and(|p| p.missing == 0), "{name}: picture {i}");
                    shown.extend(step.show);
                }
                shown.extend(s.finish());
                shown.len()
            };
            assert_eq!(follow(&units), 48, "{name}");
            for to in [0, 5, 20, 30, 47] {
                let at = c.seek(to).unwrap();
                // A keyframe is shown at 0, then every 12.
                assert_eq!(at % 12, 0, "{name}: seek to {to} landed on {at}");
                assert!(at <= to + 3 && to < at + 12, "{name}: seek to {to} landed on {at}");
                let units = all(&mut c);
                assert!(units[0].starts_with(&c.parameter_sets));
                assert_eq!(follow(&units), 48 - at as usize, "{name}: from {at}");
                if let Some(times) = c.times() {
                    let first = times.pop().unwrap();
                    assert_eq!(c.frame_at(first), at, "{name}");
                }
            }
        }
    }

    /// As x265 leaves it: a message with all its options in the file's settings, longer
    /// than symphonia reads. `ffmpeg -f lavfi -i testsrc2=size=128x72:rate=30:duration=1
    /// -f lavfi -i sine=440:duration=1 -c:v libx265 -x265-params keyint=10:min-keyint=10
    /// -tag:v hvc1 -pix_fmt yuv420p -c:a aac -b:a 32k -movflags +faststart`.
    #[test]
    fn h265_with_a_long_message_in_its_settings_opens() {
        let mut c = clip("clip-x265.mp4");
        assert_eq!((c.codec(), c.frame_rate(), c.size()), (Codec::H265, 30.0, Some((128, 72))));
        assert_eq!(all(&mut c).len(), 30);
        assert_eq!(c.seek(25).unwrap(), 20);
    }

    /// h265.mkv from its second keyframe on, so its first leading pictures can't be decoded.
    #[test]
    fn an_h265_file_cut_from_another_leaves_out_what_cant_be_decoded() {
        let mut c = clip("h265-cut.mkv");
        let units = all(&mut c);
        let rasl = |u: &Vec<u8>| {
            let kinds = hevc::nal::in_stream(u).into_iter().map(|r| hevc::nal::Header::of(&u[r]).unwrap());
            kinds.into_iter().any(|h| h.is_rasl())
        };
        assert!(units.len() > 20 && !units[..5].iter().any(rasl), "{}", units.len());
        let times = c.times().unwrap();
        assert_eq!(std::iter::from_fn(|| times.pop()).count(), units.len(), "a time for each");
    }

    #[test]
    fn a_seek_goes_straight_to_the_indexs_keyframe() {
        let mut c = clip("clip.mkv");
        assert_eq!(c.keyframes.len(), 3, "{:?}", c.keyframes);
        for (to, at) in [(17, 10), (20, 20), (9, 0), (0, 0), (29, 20)] {
            assert_eq!(c.seek(to).unwrap(), at, "seek to {to}");
            assert_eq!(c.ahead.len(), 1, "nothing read past the keyframe");
        }
        // An index that's wrong is found out, and the seek reads for its keyframe.
        c.keyframes = vec![0.0, 0.5];
        assert_eq!(c.seek(17).unwrap(), 10);
        c.keyframes.clear();
        assert_eq!(c.seek(25).unwrap(), 20);
        let mut c = clip("clip.mp4");
        assert_eq!(c.keyframes.len(), 3, "{:?}", c.keyframes);
        for (to, at) in [(17, 10), (20, 20), (9, 0), (29, 20)] {
            assert_eq!(c.seek(to).unwrap(), at, "mp4: seek to {to}");
            assert_eq!(c.ahead.len(), 1, "mp4: nothing read past the keyframe");
        }
    }

    #[test]
    fn so_do_an_mp4_files_if_theyre_shown_in_the_order_theyre_decoded() {
        let mut c = clip("skips.mp4");
        all(&mut c);
        let times = c.times().unwrap();
        let frames = std::iter::from_fn(|| times.pop()).map(|t| (t * 30.0).round() as u32);
        assert_eq!(frames.take(5).collect::<Vec<_>>(), [0, 1, 2, 4, 5], "3 was left out");
        assert!(clip("clip.mp4").times().is_none(), "B-frames");
    }

    #[test]
    fn a_matroska_files_pictures_have_their_own_times() {
        // 30 pictures at 30 a second, then 15 at 15, with B-frames.
        let mut c = clip("uneven.mkv");
        let units = all(&mut c).len();
        assert_eq!(units, 45);
        let times = c.times().unwrap();
        let t: Vec<f64> = std::iter::from_fn(|| times.pop()).collect();
        assert_eq!(t.len(), units);
        for (i, &t) in t.iter().enumerate() {
            let want = if i < 30 { i as f64 / 30.0 } else { 1.0 + (i - 30) as f64 / 15.0 };
            assert!((t - want).abs() < 0.04, "picture {i} at {t}, not {want}");
        }
        let at = c.seek(c.frames() - 1).unwrap();
        assert_eq!(at, c.frame_at(1.0), "the keyframe at 1 s");
        assert!(times.pop().is_none(), "a seek forgets those before it");
        all(&mut c);
        let first = times.pop().unwrap();
        assert_eq!(c.frame_at(first), at, "from where it landed");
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
        assert!(hevc_config(&[1, 2, 3]).is_err());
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
        // A screen recording, some of its pictures left out; in milliseconds too.
        let skips = (0..60).filter(|i| ![3, 17, 18, 40].contains(i)).map(|i| f64::from(i) / 30.0);
        let skips: Vec<f64> = skips.collect();
        assert_eq!(frame_rate(&skips), Some(30.0));
        let ms: Vec<f64> = skips.iter().map(|t| (t * 1000.0).round() / 1000.0).collect();
        assert_eq!(frame_rate(&ms), Some(30.0));
        // Not whole frames apart: what they come to.
        let uneven = frame_rate(&[0.0, 0.04, 0.1, 0.16, 0.2, 0.27]).unwrap();
        assert!((uneven - 5.0 / 0.27).abs() < 1e-9);
        assert_eq!(frame_rate(&[1.0, 1.0]), None);
    }
}
