//! A recording of the screen being written: coded pictures from the backend into an MP4
//! file, on a thread of its own, as a disk can take far longer over a write than the frame
//! loop has.
//!
//! Every picture comes with the tick it's of, ticks being the recording's frames: it lasts
//! until the next one's, so a tick the video hardware had no room for doesn't make what
//! follows early. What's playing comes as a track of its own ([`crate::soundtrack`]).
//!
//! The file has no name from the moment it's open, so whatever happens, nothing is left
//! behind.

use std::fs::File;
use std::io::{BufWriter, PipeReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use protocol::audio::monotonic_ns;

use crate::soundtrack::{self, Soundtrack};

/// High enough to keep text sharp at 1080p, as sharing's is.
pub const BITRATE: u32 = 8_000_000;
/// Pictures, and so ticks, a second.
pub const FPS: u32 = 30;
/// What has to stay free on the disk, besides room for the copy that's kept.
const SPARE: u64 = 500 << 20;
/// The longest a file gets: `db` keeps none longer than [`protocol::db::MAX_BLOB_BYTES`].
const LONGEST: u64 = protocol::db::MAX_BLOB_BYTES - (64 << 20);

/// The tick at `since` the start.
pub fn tick(since: Duration) -> u64 {
    (since.as_nanos() * u128::from(FPS) / 1_000_000_000) as u64
}

/// When tick `n` starts, from the start.
pub fn starts(n: u64) -> Duration {
    // Rounded up, so that it's that tick by then.
    Duration::from_nanos((n * 1_000_000_000).div_ceil(u64::from(FPS)))
}

/// The size to code a `screen` at: its own if it fits within `limit` (the encoder
/// pads to macroblocks itself and crops in the stream header), otherwise the largest
/// size within `limit` with the screen's shape, in whole 16-pixel macroblocks (width
/// a multiple of 32, which the codec pads rows to).
pub fn fit(screen: (u32, u32), limit: (u32, u32)) -> (u32, u32) {
    if screen.0 <= limit.0 && screen.1 <= limit.1 {
        return screen;
    }
    let (w, h) = (screen.0 as f64, screen.1 as f64);
    let s = (limit.0 as f64 / w).min(limit.1 as f64 / h);
    let w = ((w * s) as u32 / 32 * 32).max(32);
    let h = ((h * s) as u32 / 16 * 16).max(16);
    (w, h)
}

/// A part of the screen, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// What of the screen a recording shows just now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Screen,
    Part(Area),
    /// Its window isn't on the screen: the last picture stays.
    Nothing,
}

/// The least of the screen a recording shows, each way.
const LEAST: u32 = 64;

/// What a recording of `part` starts with: that, with even sides (as the chroma is at half
/// the size) no shorter than [`LEAST`], kept on the `screen`.
pub fn first(part: Area, screen: (u32, u32)) -> Area {
    let side = |len: u32, all: u32| len.max(LEAST).next_multiple_of(2).min(all / 2 * 2);
    around(part, (side(part.w, screen.0), side(part.h, screen.1)), screen)
}

/// The area a recording that began with one of `size` shows for `part`: as large, or larger
/// in the same shape when `part` has outgrown it, as a video's size can't change.
pub fn framed(part: Area, size: (u32, u32), screen: (u32, u32)) -> Area {
    let ratio = |a: u32, b: u32| f64::from(a) / f64::from(b);
    let grown = ratio(part.w, size.0).max(ratio(part.h, size.1)).max(1.0);
    let scale = grown.min(ratio(screen.0, size.0)).min(ratio(screen.1, size.1));
    let side = |len: u32, all: u32| ((f64::from(len) * scale).round() as u32).min(all);
    around(part, (side(size.0, screen.0), side(size.1, screen.1)), screen)
}

/// As [`framed`], for a recorder that can put black beside what it shows: `part` alone when
/// the screen hasn't an area in that shape with all of it.
pub fn whole(part: Area, size: (u32, u32), screen: (u32, u32)) -> Area {
    let area = framed(part, size, screen);
    if area.w < part.w || area.h < part.h { part } else { area }
}

/// The area of `size` whose middle is `part`'s, or as near as the `screen` lets it be.
fn around(part: Area, (w, h): (u32, u32), screen: (u32, u32)) -> Area {
    let start = |at: u32, len: u32, size: u32, all: u32| {
        (i64::from(at) + (i64::from(len) - i64::from(size)) / 2).clamp(0, i64::from(all.saturating_sub(size)))
            as u32
    };
    Area { x: start(part.x, part.w, w, screen.0), y: start(part.y, part.h, h, screen.1), w, h }
}

/// Where a recording is written until it's kept: beside the documents, as memory hasn't
/// the room.
pub fn dir() -> PathBuf {
    let data = Path::new("/data");
    if data.is_dir() { data.to_owned() } else { std::env::temp_dir() }
}

/// A coded picture: H.264, Annex B.
struct Picture {
    data: Vec<u8>,
    tick: u64,
}

/// A recording being made.
pub struct Film {
    pictures: Sender<Picture>,
    /// When tick 0 was, as [`monotonic_ns`] has it; 0 before then.
    began: Arc<AtomicU64>,
    over: Arc<AtomicBool>,
    writer: JoinHandle<Result<File, String>>,
}

impl Film {
    /// Start one of `width` by `height` pictures, `fps` a second, in a file in `dir`, with
    /// the `sound` audiod writes to a pipe.
    pub fn start(
        dir: &Path,
        (width, height): (u32, u32),
        fps: u32,
        sound: Option<PipeReader>,
    ) -> Result<Film, String> {
        let size = u16::try_from(width).ok().zip(u16::try_from(height).ok());
        let size = size.ok_or_else(|| format!("{width}x{height} is too big to record"))?;
        if !has_room(dir, 0) {
            return Err("there isn't enough space on the disk".into());
        }
        let file = nameless(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let sound = sound.map(Soundtrack::new).transpose().map_err(|e| e.to_string())?;
        let (pictures, coming) = channel();
        let began = Arc::new(AtomicU64::new(0));
        let over = Arc::new(AtomicBool::new(false));
        let (dir, start, end) = (dir.to_owned(), began.clone(), over.clone());
        let writer = std::thread::Builder::new()
            .name("recording".into())
            .spawn(move || {
                let written = write(file, &dir, (size, fps), &coming, sound, &start, &end);
                // Nothing more is any use, if it failed.
                end.store(true, Ordering::Relaxed);
                written
            })
            .map_err(|e| e.to_string())?;
        Ok(Film { pictures, began, over, writer })
    }

    /// Tick 0 is now: sound heard from here on goes with it.
    pub fn begin(&self) {
        self.began.store(monotonic_ns(), Ordering::Relaxed);
    }

    /// Add the picture of `tick`, which is later than the last one's.
    pub fn add(&self, data: Vec<u8>, tick: u64) {
        // A writer that failed says so in the end.
        let _ = self.pictures.send(Picture { data, tick });
    }

    /// It can't go on: the disk is nearly full, the file as long as one may be, or
    /// writing it failed.
    pub fn is_over(&self) -> bool {
        self.over.load(Ordering::Relaxed)
    }

    /// No more pictures. What's left to write may take a while: [`Finishing::wait`].
    pub fn finish(self) -> Finishing {
        Finishing(self.writer)
    }
}

/// A recording whose last pictures are being written.
pub struct Finishing(JoinHandle<Result<File, String>>);

impl Finishing {
    /// One that `writer` is finishing.
    pub(crate) fn of(writer: JoinHandle<Result<File, String>>) -> Finishing {
        Finishing(writer)
    }

    /// The whole file, read from its start.
    pub fn wait(self) -> Result<File, String> {
        self.0.join().map_err(|_| "writing it failed".to_owned())?
    }
}

/// A new file in `dir` that no longer has a name there.
fn nameless(dir: &Path) -> std::io::Result<File> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path: PathBuf = dir.join(format!(".recording-{}-{n}", std::process::id()));
    let file = File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(&path)?;
    Ok(file)
}

/// Whether a file `written` long can grow, and still be copied.
fn has_room(dir: &Path, written: u64) -> bool {
    written < LONGEST && crate::disk_space::space(dir).is_none_or(|(_, free)| free > written + SPARE)
}

fn write(
    file: File,
    dir: &Path,
    ((width, height), fps): ((u16, u16), u32),
    coming: &Receiver<Picture>,
    mut sound: Option<Soundtrack>,
    began: &AtomicU64,
    over: &AtomicBool,
) -> Result<File, String> {
    let failed = |e: std::io::Error| format!("writing it: {e}");
    let mut out = Some(BufWriter::with_capacity(256 << 10, file));
    let mut film: Option<mp4::Writer<BufWriter<File>>> = None;
    let mut written = 0;
    // The last picture, kept until the next says how long it lasts.
    let mut last: Option<(mp4::h264::Picture, u64)> = None;
    for Picture { data, tick } in coming {
        let picture = mp4::h264::picture(&data);
        if film.is_none() {
            // The first, a keyframe, has the parameter sets of them all.
            let (Some(sps), Some(pps)) = (&picture.sps, &picture.pps) else { continue };
            let entry = mp4::h264::entry(width, height, sps, pps).ok_or("the pictures aren't H.264")?;
            let track = mp4::Format {
                kind: mp4::Kind::Picture,
                timescale: fps,
                entry,
                width: width.into(),
                height: height.into(),
                matrix: None,
            };
            let out = out.take().ok_or("it was started twice")?;
            film = Some(mp4::Writer::new(out, vec![track, soundtrack::format()]).map_err(failed)?);
        }
        let Some(film) = &mut film else { continue };
        if picture.keyframe && !over.load(Ordering::Relaxed) && !has_room(dir, written) {
            over.store(true, Ordering::Relaxed);
        }
        written += picture.data.len() as u64;
        if let Some((p, from)) = last.replace((picture, tick)) {
            let ticks = u32::try_from(tick.saturating_sub(from)).unwrap_or(u32::MAX).max(1);
            film.add(0, &p.data, ticks, 0, p.keyframe).map_err(failed)?;
        }
        if let Some(sound) = &mut sound {
            let packets = sound.until(at(tick, fps), began.load(Ordering::Relaxed));
            written += keep(film, packets).map_err(failed)?;
        }
    }
    let (Some(mut film), Some((p, tick))) = (film, last) else { return Err("it has no pictures".into()) };
    film.add(0, &p.data, 1, 0, p.keyframe).map_err(failed)?;
    if let Some(sound) = sound {
        let packets = sound.finish(at(tick + 1, fps), began.load(Ordering::Relaxed));
        keep(&mut film, packets).map_err(failed)?;
    }
    let mut file = film.finish().map_err(failed)?.into_inner().map_err(|e| failed(e.into_error()))?;
    file.seek(SeekFrom::Start(0)).map_err(failed)?;
    Ok(file)
}

/// When tick `n` of `fps` a second starts, from the start.
fn at(n: u64, fps: u32) -> Duration {
    Duration::from_nanos(n * 1_000_000_000 / u64::from(fps))
}

/// Write `packets` of sound: how many bytes.
fn keep(film: &mut mp4::Writer<BufWriter<File>>, packets: Vec<soundtrack::Packet>) -> std::io::Result<u64> {
    let mut written = 0;
    for (data, ticks) in packets {
        film.add(1, &data, ticks, 0, true)?;
        written += data.len() as u64;
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture as the Pi codes one: a keyframe's parameter sets are with it.
    fn coded(keyframe: bool, n: u8) -> Vec<u8> {
        let unit = |b: &[u8]| [&[0, 0, 0, 1], b].concat();
        let (sps, pps) = (unit(&[0x67, 0x64, 0, 0x2a, 0xac]), unit(&[0x68, 0xee, 1]));
        if keyframe { [sps, pps, unit(&[0x65, 0x88, n])].concat() } else { unit(&[0x41, 0x9a, n]) }
    }

    #[test]
    fn a_part_is_followed_at_one_size_and_in_one_shape() {
        let screen = (1920, 1080);
        let area = |x, y, w, h| Area { x, y, w, h };
        let start = first(area(100, 50, 641, 481), screen);
        assert_eq!(start, area(100, 50, 642, 482), "even");
        assert_eq!(first(area(0, 1079, 1, 1), screen), area(0, 1016, 64, 64), "not too small");
        assert_eq!(first(area(0, 0, 1367, 767), (1367, 767)), area(0, 0, 1366, 766), "all there is");
        let size = (start.w, start.h);
        assert_eq!(framed(area(300, 90, 641, 481), size, screen), area(300, 90, 642, 482), "moved");
        assert_eq!(framed(area(1500, 90, 420, 481), size, screen), area(1278, 90, 642, 482), "partly off");
        assert_eq!(framed(area(300, 90, 241, 281), size, screen), area(100, 0, 642, 482), "smaller");
        let larger = framed(area(300, 90, 1284, 482), size, screen);
        assert_eq!(larger, area(300, 0, 1284, 964), "larger");
        let all = framed(area(0, 0, 1920, 1080), size, screen);
        assert_eq!((all.w, all.h), (1439, 1080), "as much as the shape allows");
        assert_eq!(whole(area(0, 0, 1920, 1080), size, screen), area(0, 0, 1920, 1080), "or all of it");
        assert_eq!(whole(area(300, 90, 1284, 482), size, screen), larger, "the same when it fits");
    }

    #[test]
    fn a_skipped_tick_makes_the_picture_before_it_last_longer() {
        let dir = std::env::temp_dir();
        let film = Film::start(&dir, (1920, 1080), 30, None).unwrap();
        film.add(coded(false, 9), 0); // nothing can show it before a keyframe
        for (n, tick) in [1, 2, 5, 6].into_iter().enumerate() {
            film.add(coded(n == 0 || n == 3, n as u8 + 1), tick);
        }
        let mut file = film.finish().wait().unwrap();
        let movie = mp4::Movie::read(&mut file).unwrap();
        let track = movie.picture().unwrap();
        assert_eq!((track.format.timescale, track.format.width, track.format.height), (30, 1920, 1080));
        assert_eq!(track.format.codec(), *b"avc1");
        let samples: Vec<_> = track.samples.iter().map(|s| (s.ticks, s.sync)).collect();
        assert_eq!(samples, [(1, true), (3, false), (1, false), (1, true)]);
    }

    #[test]
    fn one_with_no_pictures_is_an_error() {
        let film = Film::start(&std::env::temp_dir(), (640, 480), 30, None).unwrap();
        assert!(!film.is_over());
        film.finish().wait().unwrap_err();
        assert!(Film::start(Path::new("/no/such/dir"), (640, 480), 30, None).is_err());
        assert!(Film::start(&std::env::temp_dir(), (70_000, 480), 30, None).is_err());
    }

    #[test]
    fn a_tick_has_started_when_its_time_comes() {
        for n in [0, 1, 2, 29, 30, 31, 107_999, 1_000_003] {
            assert_eq!(tick(starts(n)), n);
            assert_eq!(tick(starts(n + 1) - Duration::from_nanos(1)), n);
        }
    }

    #[test]
    fn streams_fit_the_encoder_in_whole_macroblocks() {
        assert_eq!(fit((3440, 1440), (1920, 1080)), (1920, 800));
        assert_eq!(fit((3840, 2160), (1920, 1080)), (1920, 1072));
        assert_eq!(fit((2560, 1440), (1920, 1080)), (1920, 1072));
        assert_eq!(fit((1920, 1200), (1920, 1080)), (1728, 1072));
        // Already small enough: coded at its own size, no ISP needed.
        assert_eq!(fit((1280, 800), (1920, 1080)), (1280, 800));
        assert_eq!(fit((1920, 1080), (1920, 1080)), (1920, 1080));
        assert_eq!(fit((1366, 768), (1920, 1080)), (1366, 768));
    }

    #[test]
    fn a_file_grows_only_while_a_copy_of_it_fits_too() {
        let dir = std::env::temp_dir();
        let (_, free) = crate::disk_space::space(&dir).unwrap();
        assert!(!has_room(&dir, free));
        assert!(!has_room(&dir, LONGEST));
    }
}
