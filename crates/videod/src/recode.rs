//! Coding pictures of a film again, for a part that starts between keyframes: the group
//! from the keyframe before is decoded, and the pictures wanted of it are coded with a
//! keyframe first ([`Encoder`], the `h264-encoder` crate's on the device).

use std::fs::File;
use std::io::{Seek, Write};
use std::ops::Range;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use h264_encoder::colour::say;
use h264_encoder::{Config, Frame, Packet, Profile};
use mp4::{Movie, Sample, Track, h264};
use protocol::surface::Colour;
use protocol::video::Card;

use crate::container::to_annex_b;
use crate::cover::Picture;
use crate::lay::{self, Drawn, Pen};
use crate::poster::sync;
use crate::source::{Layout, MakeSource, Polled, coded_colour, sps};
use crate::stop::{InUse, stopping};
use crate::stream::{Demux, Mapped};

/// How long the decoder may give nothing before it's given up on.
const PATIENCE: Duration = Duration::from_secs(10);
/// Bits a pixel at least, and the most a second: it's a second or so of the film each time,
/// so they're there to look as good as what's round it, not to save room.
const BITS: f64 = 0.15;
const MOST: f64 = 25_000_000.0;
/// The bytes of a sample's length: all [`h264::sets`] takes.
const LENGTH: usize = 4;

/// Codes pictures: [`h264_encoder::Encoder`], or in tests a stand-in.
pub trait Encoder {
    /// Whether it reads a decoder's buffers where they are; if not, it's given copies.
    fn takes_dma_bufs(&self) -> bool;
    fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String>;
    fn finish(self: Box<Self>) -> Result<Vec<Packet>, String>;
}

impl Encoder for h264_encoder::Encoder {
    fn takes_dma_bufs(&self) -> bool {
        h264_encoder::Encoder::takes_dma_bufs(self)
    }
    fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
        h264_encoder::Encoder::encode(self, frame, at, keyframe)
    }
    fn finish(self: Box<Self>) -> Result<Vec<Packet>, String> {
        h264_encoder::Encoder::finish(*self)
    }
}

/// Makes an encoder. An error means there's none to use, or none for such pictures.
pub type MakeEncoder = Arc<dyn Fn(&Config) -> Result<Box<dyn Encoder>, String> + Send + Sync>;

/// The device's encoder.
pub fn hardware(config: &Config) -> Result<Box<dyn Encoder>, String> {
    Ok(Box::new(h264_encoder::Encoder::open(config)?))
}

/// Pictures to code again.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The film's samples from a keyframe up to the next.
    pub samples: Range<usize>,
    /// Which of them are wanted, counted in the order they're shown.
    pub keep: Range<usize>,
    /// One in so many of those.
    pub step: usize,
    /// Its pictures go on from the last group's, with no keyframe.
    pub goes_on: bool,
    /// Which frames each of its pictures is, in the order they're shown: more than one if
    /// some were left out of the film after it.
    pub frames: Vec<Range<u32>>,
}

/// What an encoder is to make for `t`'s pictures, `width` x `height`.
fn config(t: &Track, frame_rate: f64, width: u32, height: u32) -> Config {
    let bytes: u64 = t.samples.iter().map(|s| u64::from(s.size)).sum();
    let ticks: u64 = t.samples.iter().map(|s| u64::from(s.ticks)).sum();
    let now = bytes as f64 * 8.0 * f64::from(t.format.timescale) / ticks.max(1) as f64;
    let least = f64::from(width) * f64::from(height) * frame_rate * BITS;
    let fps = (frame_rate.round() as u32).max(1);
    Config {
        width,
        height,
        fps,
        bitrate: (now * 2.0).max(least).min(MOST) as u32,
        keyframe_every: fps * 2,
        profile: Profile::High,
    }
}

/// Whether pictures of `movie` can be coded again here.
pub fn can(make: &MakeEncoder, movie: &Movie, frame_rate: f64) -> bool {
    let Some(t) = movie.picture() else { return false };
    let (width, height) = (t.format.width & !1, t.format.height & !1);
    let ready = h264::sets(&t.format.entry).is_some();
    ready
        && make(&config(t, frame_rate, width, height))
            .map_err(|e| log::info!("videod: cuts fall on keyframes: {e}"))
            .is_ok()
}

/// The samples of `t` in `group`, in the order they're shown.
fn shown(t: &Track, group: &Range<usize>) -> Vec<usize> {
    let mut order: Vec<usize> = group.clone().collect();
    order.sort_by_key(|&i| t.when(&t.samples[i]));
    order
}

/// The wanted pictures of each of `groups`, with those that go on from it, coded again with what's `drawn` on them and written to
/// `out`: where each is in it, and how long it's shown.
#[allow(clippy::too_many_arguments)]
pub fn recode(
    make: &MakeSource,
    encoder: &MakeEncoder,
    film: &File,
    movie: &Movie,
    frame_rate: f64,
    groups: &[Group],
    drawn: &Drawn,
    out: &mut File,
) -> Result<Vec<Vec<Sample>>, String> {
    let t = movie.picture().ok_or("it has no picture")?;
    // As they'll come from the encoder: how long each lasts, and which group's first.
    let mut made: Vec<Vec<Sample>> = Vec::new();
    // What the decoder's pictures are, in turn: for one that's wanted, whether it's to be
    // a keyframe, and which frames it is.
    let mut wanted: Vec<Option<(bool, Range<u32>)>> = Vec::new();
    for g in groups {
        let order = shown(t, &g.samples);
        let time = |rank: usize| {
            let s = |i: usize| t.samples[i].time as i64 + i64::from(t.samples[i].after);
            order.get(rank).map_or_else(
                || {
                    let last = order[order.len() - 1];
                    s(last) + i64::from(t.samples[last].ticks)
                },
                |&i| s(i),
            )
        };
        let after = t.samples[g.samples.start].after;
        let want =
            |r: usize| g.keep.contains(&r).then_some((r == g.keep.start && !g.goes_on, g.frames[r].clone()));
        let want = |r: usize| want(r).filter(|_| (r - g.keep.start).is_multiple_of(g.step));
        wanted.extend((0..order.len()).map(want));
        let new = g.keep.clone().step_by(g.step).map(|r| Sample {
            at: 0,
            size: 0,
            time: 0,
            ticks: u32::try_from(time(r + 1) - time(r)).unwrap_or(1),
            after,
            sync: false,
        });
        match made.last_mut() {
            Some(last) if g.goes_on => last.extend(new),
            _ => made.push(new.collect()),
        }
    }

    let sets = h264::sets(&t.format.entry).ok_or("its parameter sets can't be told")?;
    let (said, colour) = colours(&sets)?;
    let units: Vec<Sample> = groups.iter().flat_map(|g| t.samples[g.samples.clone()].to_vec()).collect();
    let file = film.try_clone().map_err(|e| e.to_string())?;
    let demux = Groups { file, units, next: 0, sets, frame_rate };
    let _in_use = InUse::new();
    let mut source = make(Box::new(demux))?;
    let mut ready: Option<(Layout, Vec<OwnedFd>, Box<dyn Encoder>)> = None;
    let mut packets = Packets { out, at: 0, made: made.iter_mut().flatten().collect(), next: 0, said };
    let (mut pictures, mut coded) = (0, 0u64);
    let mut pen = Pen::new(drawn, colour);
    let mut heard = Instant::now();
    loop {
        if stopping() {
            return Err("videod is stopping".into());
        }
        match source.poll(Duration::from_millis(20))? {
            Polled::Ready { layout, buffers } => {
                if layout.ten || layout.columns.is_some() {
                    return Err("the encoder can't read this decoder's pictures".into());
                }
                let c = config(t, frame_rate, layout.width, layout.height);
                ready = Some((layout, buffers, encoder(&c)?));
            }
            Polled::Frame { index } => {
                let (layout, buffers, encoder) =
                    ready.as_mut().ok_or("a picture before the decoder was ready")?;
                let wants = wanted.get(pictures).ok_or("the decoder gave more pictures than there are")?;
                pictures += 1;
                if let &Some((keyframe, ref frames)) = wants {
                    let fd = buffers.get(index as usize).ok_or("a picture in no buffer")?;
                    let in_place = !layout.tiled && encoder.takes_dma_bufs();
                    let new = if drawn.is_empty() && in_place {
                        let rows = layout.chroma_offset / layout.stride.max(1);
                        let frame = Frame::DmaBuf { fd: fd.as_fd(), stride: layout.stride, rows };
                        encoder.encode(frame, coded, keyframe)?
                    } else {
                        // An encoder takes either kind, so those with nothing on them are copied too.
                        let mut picture = copied(layout, fd)?;
                        let stride = picture.stride;
                        let (luma, chroma) = picture.data.split_at_mut(picture.chroma);
                        let (width, height) = (layout.width as usize, layout.height as usize);
                        pen.draw(frames, &mut Picture { width, height, stride, luma, chroma })?;
                        let frame = Frame::Nv12 { y: luma, y_stride: stride, uv: chroma, uv_stride: stride };
                        encoder.encode(frame, coded, keyframe)?
                    };
                    packets.take(new)?;
                    coded += 1;
                }
                source.requeue(index)?;
            }
            Polled::Ended => break,
            Polled::Idle if heard.elapsed() > PATIENCE => return Err("the decoder has stalled".into()),
            Polled::Idle => continue,
        }
        heard = Instant::now();
    }
    if pictures != wanted.len() {
        return Err(format!("the decoder gave {pictures} pictures of {}", wanted.len()));
    }
    let (_, _, encoder) = ready.ok_or("the decoder gave nothing")?;
    packets.take(encoder.finish()?)?;
    packets.all()?;
    starts_well(&made)?;
    Ok(made)
}

/// What a film with these parameter `sets` says of its colours, and what its values stand for:
/// new pictures keep its colours, and say so as it does.
fn colours(sets: &[u8]) -> Result<(::h264::params::Colour, Colour), String> {
    let mut stream = Vec::new();
    to_annex_b(sets, LENGTH, &mut stream)?;
    let said = sps(&stream).map(|s| s.vui.colour).unwrap_or_default();
    Ok((said, coded_colour(said.transfer, said.matrix, said.full_range)?))
}

/// Pictures for `cards`, to go between those of `movie`: each card's `frames` of them, a
/// keyframe first, written to `out` from where it is.
pub fn cards(
    encoder: &MakeEncoder,
    movie: &Movie,
    frame_rate: f64,
    cards: &[(Card, Vec<u8>)],
    out: &mut File,
) -> Result<Vec<Vec<Sample>>, String> {
    let t = movie.picture().ok_or("it has no picture")?;
    let first = t.samples.first().ok_or("it has no pictures")?;
    let sets = h264::sets(&t.format.entry).ok_or("its parameter sets can't be told")?;
    let (said, colour) = colours(&sets)?;
    let (width, height) = (t.format.width & !1, t.format.height & !1);
    // When frame `i` of one starts: rounded from there, so that many don't add up to a slip.
    let time = |i: u32| (f64::from(i) * f64::from(t.format.timescale) / frame_rate).round() as u32;
    let sample =
        |i| Sample { at: 0, size: 0, time: 0, ticks: time(i + 1) - time(i), after: first.after, sync: false };
    let mut made: Vec<Vec<Sample>> = cards.iter().map(|(c, _)| (0..c.frames).map(sample).collect()).collect();
    let at = out.stream_position().map_err(|e| e.to_string())?;
    let mut packets = Packets { out, at, made: made.iter_mut().flatten().collect(), next: 0, said };
    let mut encoder = encoder(&config(t, frame_rate, width, height))?;
    let (width, height) = (width as usize, height as usize);
    let mut coded = 0;
    for (c, png) in cards {
        let whole = lay::card(png, width, height, colour)?;
        let mut data = whole.clone();
        for i in 0..c.frames {
            if stopping() {
                return Err("videod is stopping".into());
            }
            let level = card_level(c, i);
            data.copy_from_slice(&whole);
            let (luma, chroma) = data.split_at_mut(width * height);
            if level < 1.0 {
                let mut picture = Picture { width, height, stride: width, luma, chroma };
                lay::darken(&mut picture, level, colour.full_range);
            }
            let (y, uv) = data.split_at(width * height);
            let frame = Frame::Nv12 { y, y_stride: width, uv, uv_stride: width };
            packets.take(encoder.encode(frame, coded, i == 0)?)?;
            coded += 1;
        }
    }
    packets.take(encoder.finish()?)?;
    packets.all()?;
    starts_well(&made)?;
    Ok(made)
}

/// How much is left of `card`'s picture `i`: as with parts, it starts or ends all black.
fn card_level(card: &Card, i: u32) -> f32 {
    let part = |at: u32, of: u32| if at < of { at as f32 / of as f32 } else { 1.0 };
    part(i, card.fade_in) * part(card.frames - 1 - i, card.fade_out)
}

/// Whether each of `made` can be decoded without those before it.
fn starts_well(made: &[Vec<Sample>]) -> Result<(), String> {
    if made.iter().any(|m| m.first().is_some_and(|s| !s.sync)) {
        return Err("the encoder didn't start a part with a keyframe".into());
    }
    Ok(())
}

/// A picture in memory, NV12 in rows `stride` bytes apart, the chroma from byte `chroma`.
struct Copied {
    data: Vec<u8>,
    stride: usize,
    chroma: usize,
}

/// Buffer `fd`'s picture, in memory, and in rows if it's in tiles. The buffer's own isn't cached: one copy of it all is
/// far quicker than reading it here and there, and it's the decoder's to write in.
fn copied(layout: &Layout, fd: &OwnedFd) -> Result<Copied, String> {
    let (stride, chroma) = (layout.stride as usize, layout.chroma_offset as usize);
    let (width, height) = (layout.width as usize, layout.height as usize);
    // Whole rows of tiles.
    let rows = if layout.tiled { (height / 2).next_multiple_of(32) } else { height / 2 };
    let len = chroma + stride * rows;
    let map = Mapped::map(fd, len)?;
    sync(fd, true);
    let copy = map.to_vec();
    sync(fd, false);
    if !layout.tiled {
        return Ok(Copied { data: copy, stride, chroma });
    }
    let plane = |from: usize, rows| {
        let tiles = copy.get(from..).unwrap_or_default();
        va::tiles::rows(tiles, stride, width, rows).ok_or("the decoder's buffer is too small")
    };
    let data = [plane(0, height)?, plane(chroma, height / 2)?].concat();
    Ok(Copied { data, stride: width, chroma: width * height })
}

/// What a film says of its colours, for the encoder's crate to say.
fn encoded(c: ::h264::params::Colour) -> h264_encoder::colour::Colour {
    let ::h264::params::Colour { full_range, primaries, transfer, matrix } = c;
    h264_encoder::colour::Colour { full_range, primaries, transfer, matrix }
}

/// Where the encoder's packets go.
struct Packets<'a> {
    out: &'a mut File,
    at: u64,
    made: Vec<&'a mut Sample>,
    /// The picture the next packet is.
    next: usize,
    said: ::h264::params::Colour,
}

impl Packets<'_> {
    /// Whether they've all come.
    fn all(&self) -> Result<(), String> {
        if self.next != self.made.len() {
            return Err(format!("the encoder gave {} pictures of {}", self.next, self.made.len()));
        }
        Ok(())
    }

    fn take(&mut self, packets: Vec<Packet>) -> Result<(), String> {
        for p in packets {
            if p.at != self.next as u64 {
                return Err("the encoder left out a picture".into());
            }
            let s = self.made.get_mut(self.next).ok_or("the encoder gave a picture too many")?;
            let said = (self.said != Default::default()).then(|| say(&p.data, encoded(self.said))).flatten();
            let data = h264::with_sets(said.as_deref().unwrap_or(&p.data));
            self.out.write_all(&data).map_err(|e| format!("writing the new pictures: {e}"))?;
            s.at = self.at;
            s.size = u32::try_from(data.len()).map_err(|_| "a picture over 4 GB")?;
            s.sync = p.keyframe;
            self.at += data.len() as u64;
            self.next += 1;
        }
        Ok(())
    }
}

/// Some of a film's pictures, for a decoder: whole groups, one after another. Each starts
/// with a keyframe and its parameter sets, so they needn't follow each other in the film.
struct Groups {
    file: File,
    units: Vec<Sample>,
    next: usize,
    /// As a sample has them.
    sets: Vec<u8>,
    frame_rate: f64,
}

impl Demux for Groups {
    fn frames(&self) -> u32 {
        self.units.len() as u32
    }

    fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(s) = self.units.get(self.next) else { return Ok(None) };
        self.next += 1;
        let mut sample = if s.sync { self.sets.clone() } else { Vec::new() };
        let head = sample.len();
        // No more than the file has, whatever its tables say.
        let len = self.file.metadata().map_err(|e| e.to_string())?.len();
        if s.at.checked_add(u64::from(s.size)).is_none_or(|end| end > len) {
            return Err("it's cut short".into());
        }
        sample.resize(head + s.size as usize, 0);
        self.file.read_exact_at(&mut sample[head..], s.at).map_err(|e| format!("reading it: {e}"))?;
        let mut unit = Vec::with_capacity(sample.len() + 16);
        to_annex_b(&sample, LENGTH, &mut unit)?;
        Ok(Some(unit))
    }

    fn seek(&mut self, _: u32) -> Result<u32, String> {
        Err("these pictures are only decoded in turn".into())
    }
}

/// An encoder for tests: each picture's data is the first byte of its luma.
pub mod fake {
    use std::os::fd::BorrowedFd;

    use super::*;

    struct Fake {
        /// The last picture is kept back, as an encoder may.
        held: Option<Packet>,
        dma_bufs: bool,
    }

    pub fn make() -> MakeEncoder {
        Arc::new(|_: &Config| Ok(Box::new(Fake { held: None, dma_bufs: true }) as Box<dyn Encoder>))
    }

    /// One that only takes pictures in memory, as a PC's.
    pub fn make_for_memory() -> MakeEncoder {
        Arc::new(|_: &Config| Ok(Box::new(Fake { held: None, dma_bufs: false }) as Box<dyn Encoder>))
    }

    fn first(fd: BorrowedFd) -> Result<u8, String> {
        let mut b = [0];
        let file = File::from(fd.try_clone_to_owned().map_err(|e| e.to_string())?);
        file.read_exact_at(&mut b, 0).map_err(|e| e.to_string())?;
        Ok(b[0])
    }

    impl Encoder for Fake {
        fn takes_dma_bufs(&self) -> bool {
            self.dma_bufs
        }
        fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
            let n = match frame {
                Frame::DmaBuf { fd, .. } if self.dma_bufs => first(fd)?,
                Frame::DmaBuf { .. } => return Err("a dma-buf isn't copied".into()),
                Frame::Nv12 { y, .. } => y[0],
                Frame::Planar { .. } => return Err("not NV12".into()),
            };
            let mut data = Vec::new();
            if keyframe {
                data.extend_from_slice(&[0, 0, 0, 1, 0x67, 100, 0, 30, 1, 0, 0, 0, 1, 0x68, 1]);
            }
            // Its number is never the unit's last byte, which can't be zero.
            data.extend_from_slice(&[0, 0, 0, 1, if keyframe { 0x65 } else { 0x41 }, n, 0x80]);
            Ok(self.held.replace(Packet { data, at, keyframe }).into_iter().collect())
        }
        fn finish(self: Box<Self>) -> Result<Vec<Packet>, String> {
            Ok(self.held.into_iter().collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_pictures_say_the_films_colours() {
        // The Pi's encoder's SPS, which says nothing of them.
        let sps_unit = [
            0x27, 0x64, 0x00, 0x2a, 0xac, 0x2b, 0x40, 0x3c, 0x03, 0x2d, 0x08, 0x00, 0x03, 0x00, 0x08, 0x00,
            0x00, 0x03, 0x01, 0xe7, 0x16, 0x00, 0x01, 0xe8, 0x48, 0x00, 0x03, 0xb9, 0xaf, 0x7b, 0xdc, 0x03,
            0xc4, 0x89, 0xa8,
        ];
        let mut data = vec![0, 0, 0, 1];
        data.extend(sps_unit);
        data.extend([0, 0, 0, 1, 0x28, 0xee, 0x02, 0x5c, 0xb0, 0, 0, 0, 1, 0x25, 0x88, 0x80, 0x40]);
        let film = ::h264::params::Colour { full_range: true, primaries: 1, transfer: 13, matrix: 6 };
        for said in [film, Default::default()] {
            let path = std::env::temp_dir().join(format!("videod-says-{}", std::process::id()));
            let mut out =
                File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            let mut made = Sample { at: 0, size: 0, time: 0, ticks: 1, after: 0, sync: false };
            let mut packets = Packets { out: &mut out, at: 0, made: vec![&mut made], next: 0, said };
            packets.take(vec![Packet { data: data.clone(), at: 0, keyframe: true }]).unwrap();
            let mut sample = vec![0; made.size as usize];
            out.read_exact_at(&mut sample, 0).unwrap();
            let mut stream = Vec::new();
            to_annex_b(&sample, LENGTH, &mut stream).unwrap();
            assert_eq!(sps(&stream).unwrap().vui.colour, said);
        }
    }

    #[test]
    fn a_card_fades_as_parts_do() {
        let card = Card { before: 0, frames: 8, blob: String::new(), fade_in: 2, fade_out: 4 };
        let levels: Vec<f32> = (0..8).map(|i| card_level(&card, i)).collect();
        assert_eq!(levels, [0.0, 0.5, 1.0, 1.0, 0.75, 0.5, 0.25, 0.0]);
    }
}
