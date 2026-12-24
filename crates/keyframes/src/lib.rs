//! Where a video file's keyframes are, read before symphonia's reader gets the
//! file ([`open`]): from a Matroska file's index (its Cues), or an MP4's sample
//! tables ([`mp4`]). symphonia's readers find a seek's place by these too, but
//! then drop every picture before the time asked for, the keyframe among them,
//! and don't give them out. Knowing the keyframes' own times, a player can ask
//! for exactly one of those rather than read back until it meets one: over a
//! network each step back costs a few requests.
//!
//! In a Matroska file, symphonia's reader (0.6.1) does something wrong too. Where the index says how far into its cluster a picture is, it goes straight
//!   there and takes the picture's time for the cluster's (0.6.1). All it reads
//!   up to the next cluster is then late by the difference, or the seek fails.
//!   [`Whole`] hides that part of the index, so it reads the cluster from its
//!   start, with its time.

use std::io::{self, Read, Seek, SeekFrom};

use symphonia::core::io::MediaSource;

mod mp4;

const EBML: u32 = 0x1a45_dfa3;
const SEGMENT: u32 = 0x1853_8067;
const SEEK_HEAD: u32 = 0x114d_9b74;
const SEEK: u32 = 0x4dbb;
const SEEK_ID: u32 = 0x53ab;
const SEEK_POSITION: u32 = 0x53ac;
const INFO: u32 = 0x1549_a966;
const TIMESTAMP_SCALE: u32 = 0x2a_d7b1;
const CLUSTER: u32 = 0x1f43_b675;
const CUES: u32 = 0x1c53_bb6b;
const CUE_POINT: u32 = 0xbb;
const CUE_TIME: u32 = 0xb3;
const CUE_TRACK_POSITIONS: u32 = 0xb7;
const CUE_TRACK: u32 = 0xf7;
const CUE_RELATIVE_POSITION: u32 = 0xf0;
/// The id of an element that says nothing: a reader passes over it.
const VOID: u8 = 0xec;

/// The most of one element (or box) read into memory: a long film's index is well
/// under a megabyte, an MP4's tables a few.
pub(crate) const MOST: u64 = 16 * 1024 * 1024;
/// How many elements to look through before the first cluster.
const HEADERS: usize = 64;

/// What a file's index says.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Index {
    /// The times of the keyframes it says, in nanoseconds and in order: (track,
    /// time). A Matroska index may name other tracks' places too.
    pub times: Vec<(u64, u64)>,
    /// Where in the file the ids of the places' positions in their clusters are.
    within: Vec<u64>,
}

/// `source` from its top, to give symphonia, and its index: an empty one if it
/// isn't Matroska or has none.
pub fn open(mut source: Box<dyn MediaSource>) -> io::Result<(Box<dyn MediaSource>, Index)> {
    let Some(index) = index(&mut source) else {
        let Some(mut tables) = mp4::tables(&mut source) else {
            source.seek(SeekFrom::Start(0))?;
            return Ok((source, Index::default()));
        };
        let times = std::mem::take(&mut tables.times);
        return Ok((held(source, tables), Index { times, within: Vec::new() }));
    };
    source.seek(SeekFrom::Start(0))?;
    if index.within.is_empty() {
        return Ok((source, index));
    }
    let over = hide(&index.within);
    Ok((Box::new(Whole { source, pos: 0, over }), index))
}

/// `source` from its top, to give symphonia: [`open`] without the keyframes,
/// for a reader that only plays it through (a film's sound).
pub fn readable(mut source: Box<dyn MediaSource>) -> io::Result<Box<dyn MediaSource>> {
    let Some(index) = index(&mut source) else {
        if let Some(tables) = mp4::tables(&mut source) {
            return Ok(held(source, tables));
        }
        source.seek(SeekFrom::Start(0))?;
        return Ok(source);
    };
    source.seek(SeekFrom::Start(0))?;
    if index.within.is_empty() {
        return Ok(source);
    }
    Ok(Box::new(Whole { source, pos: 0, over: hide(&index.within) }))
}

/// An MP4 `source` with its `tables` held, and read as [`mp4::Tables::over`] says.
fn held(source: Box<dyn MediaSource>, tables: mp4::Tables) -> Box<dyn MediaSource> {
    let mp4::Tables { moov, at, over, .. } = tables;
    let read = Box::new(Partly { source, pos: 0, at, held: moov });
    if over.is_empty() { read } else { Box::new(Whole { source: read, pos: 0, over }) }
}

/// The one-byte element ids at `places` read as [`VOID`].
fn hide(places: &[u64]) -> Vec<(u64, Vec<u8>)> {
    places.iter().map(|&at| (at, vec![VOID])).collect()
}

/// A file with some of its bytes read as others.
struct Whole {
    source: Box<dyn MediaSource>,
    pos: u64,
    /// Where, and what's read there: in order, none over another.
    over: Vec<(u64, Vec<u8>)>,
}

impl Read for Whole {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let n = self.source.read(out)?;
        let end = self.pos + n as u64;
        let first = self.over.partition_point(|(at, b)| at + b.len() as u64 <= self.pos);
        for (at, bytes) in self.over[first..].iter().take_while(|(at, _)| *at < end) {
            let (from, to) = (self.pos.max(*at), end.min(at + bytes.len() as u64));
            out[(from - self.pos) as usize..(to - self.pos) as usize]
                .copy_from_slice(&bytes[(from - at) as usize..(to - at) as usize]);
        }
        self.pos = end;
        Ok(n)
    }
}

impl Seek for Whole {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = self.source.seek(to)?;
        Ok(self.pos)
    }
}

impl MediaSource for Whole {
    fn is_seekable(&self) -> bool {
        self.source.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.source.byte_len()
    }
}

/// A file with a part of it read already, given out from here: a long film's
/// tables are a few megabytes, which take seconds to fetch again over a network.
struct Partly {
    source: Box<dyn MediaSource>,
    /// Where the reader is; the source is sought there when it's read.
    pos: u64,
    /// The part held, and where it is: let go once it's been read to its end.
    at: u64,
    held: Vec<u8>,
}

impl Read for Partly {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let end = self.at + self.held.len() as u64;
        let n = if self.pos >= self.at && self.pos < end {
            let n = (&self.held[(self.pos - self.at) as usize..]).read(out)?;
            if self.pos + n as u64 == end {
                self.held = Vec::new();
            }
            n
        } else {
            // No further than the part held, if that's to come.
            let most =
                if self.pos < self.at && !self.held.is_empty() { self.at - self.pos } else { u64::MAX };
            let most = out.len().min(usize::try_from(most).unwrap_or(usize::MAX));
            self.source.seek(SeekFrom::Start(self.pos))?;
            self.source.read(&mut out[..most])?
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Partly {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.pos = match to {
            SeekFrom::Start(n) => n,
            SeekFrom::Current(d) => self
                .pos
                .checked_add_signed(d)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "before the start"))?,
            SeekFrom::End(_) => self.source.seek(to)?,
        };
        Ok(self.pos)
    }
}

impl MediaSource for Partly {
    fn is_seekable(&self) -> bool {
        self.source.is_seekable()
    }

    fn byte_len(&self) -> Option<u64> {
        self.source.byte_len()
    }
}

/// `file`'s Matroska index, or `None` if it isn't Matroska or has none. It's left anywhere.
fn index(file: &mut (impl Read + Seek)) -> Option<Index> {
    file.seek(SeekFrom::Start(0)).ok()?;
    let (id, size) = header(file)?;
    if id != EBML {
        return None;
    }
    file.seek(SeekFrom::Current(i64::try_from(size?).ok()?)).ok()?;
    let (id, _) = header(file)?;
    if id != SEGMENT {
        return None;
    }
    let segment = file.stream_position().ok()?;
    let mut scale = 1_000_000;
    let mut cues_at = None;
    for _ in 0..HEADERS {
        let Some((id, size)) = header(file) else { break };
        match (id, size) {
            (CUES, Some(size)) => return cues(file, size, scale),
            (SEEK_HEAD, Some(size)) => {
                let b = body(file, size)?;
                cues_at = cues_at.or_else(|| {
                    children(&b).filter(|c| c.id == SEEK).find_map(|s| {
                        (find(s.body, SEEK_ID)? == u64::from(CUES)).then(|| find(s.body, SEEK_POSITION))?
                    })
                });
            }
            (INFO, Some(size)) => {
                scale = find(&body(file, size)?, TIMESTAMP_SCALE).filter(|&s| s > 0).unwrap_or(scale);
            }
            (CLUSTER, _) | (_, None) => break,
            (_, Some(size)) => {
                file.seek(SeekFrom::Current(i64::try_from(size).ok()?)).ok()?;
            }
        }
    }
    file.seek(SeekFrom::Start(segment.checked_add(cues_at?)?)).ok()?;
    match header(file)? {
        (CUES, Some(size)) => cues(file, size, scale),
        _ => None,
    }
}

/// The index in a Cues element, whose body `file` is at.
fn cues(file: &mut (impl Read + Seek), size: u64, scale: u64) -> Option<Index> {
    let start = file.stream_position().ok()?;
    let b = body(file, size)?;
    let mut index = Index::default();
    for point in children(&b).filter(|c| c.id == CUE_POINT) {
        let time = find(point.body, CUE_TIME).and_then(|t| t.checked_mul(scale));
        for place in children(point.body).filter(|c| c.id == CUE_TRACK_POSITIONS) {
            index.times.extend(find(place.body, CUE_TRACK).zip(time));
            for e in children(place.body).filter(|c| c.id == CUE_RELATIVE_POSITION) {
                index.within.push(start + (point.inside + place.inside + e.at) as u64);
            }
        }
    }
    index.times.sort_by_key(|&(_, time)| time);
    index.within.sort_unstable();
    Some(index)
}

/// An element's number and size (`None`: not known) from its header.
fn header(file: &mut impl Read) -> Option<(u32, Option<u64>)> {
    let mut b = [0u8; 8];
    file.read_exact(&mut b[..1]).ok()?;
    let n = b[0].leading_zeros() as usize + 1;
    if n > 4 {
        return None;
    }
    file.read_exact(&mut b[1..n]).ok()?;
    let id = b[..n].iter().fold(0, |v, &x| v << 8 | u32::from(x));
    file.read_exact(&mut b[..1]).ok()?;
    let n = b[0].leading_zeros() as usize + 1;
    if n > 8 {
        return None;
    }
    file.read_exact(&mut b[1..n]).ok()?;
    Some((id, size_of(&b[..n])))
}

/// A size as stored, its length marked by the first byte's leading zeros.
fn size_of(b: &[u8]) -> Option<u64> {
    let all = b.iter().fold(0u64, |v, &x| v << 8 | u64::from(x));
    let value = all & ((1u64 << (7 * b.len())) - 1);
    (value != (1u64 << (7 * b.len())) - 1).then_some(value)
}

fn body(file: &mut impl Read, size: u64) -> Option<Vec<u8>> {
    if size > MOST {
        return None;
    }
    let mut out = Vec::new();
    file.take(size).read_to_end(&mut out).ok()?;
    (out.len() as u64 == size).then_some(out)
}

/// An element in another's body.
struct Child<'a> {
    id: u32,
    /// Where it starts in that body, and where what's in it does.
    at: usize,
    inside: usize,
    body: &'a [u8],
}

/// The elements in an element's body, as far as they're whole.
fn children(all: &[u8]) -> impl Iterator<Item = Child<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let mut rest = all.get(at..)?;
        let (id, size) = header(&mut rest)?;
        let body = rest.get(..usize::try_from(size?).ok()?)?;
        let inside = all.len() - rest.len();
        let child = Child { id, at, inside, body };
        at = inside + body.len();
        Some(child)
    })
}

/// The whole number in the first child of `b` that's an `id`.
fn find(b: &[u8], id: u32) -> Option<u64> {
    let v = children(b).find(|c| c.id == id)?.body;
    (v.len() <= 8).then(|| v.iter().fold(0, |n, &x| n << 8 | u64::from(x)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use symphonia::core::formats::probe::Hint;
    use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo, TrackType};
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::units::Time;

    /// videod's clips: 30 pictures at 30 a second, a keyframe every 10, sound.
    fn clip(name: &str) -> Vec<u8> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../videod/testdata");
        std::fs::read(dir.join(name)).unwrap()
    }

    #[test]
    fn a_matroska_index_says_the_keyframes() {
        let (_, index) = open(Box::new(Cursor::new(clip("clip.mkv")))).unwrap();
        let ms: Vec<u64> = index.times.iter().filter(|p| p.0 == 1).map(|p| p.1 / 1_000_000).collect();
        assert_eq!(ms, [0, 333, 667]);
    }

    #[test]
    fn symphonia_seeks_rightly_in_it_past_a_cluster_that_starts_before_a_keyframe() {
        // The keyframe at 667 ms is 64 ms into its cluster.
        for (to, want) in [(0.0, 0), (0.34, 333), (0.668, 667), (0.9, 867)] {
            let (source, _) = open(Box::new(Cursor::new(clip("clip.mkv")))).unwrap();
            let mss = MediaSourceStream::new(source, Default::default());
            let mut r = symphonia::default::get_probe()
                .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
                .unwrap();
            let track = r.default_track(TrackType::Video).unwrap().id;
            let time = Time::try_from_secs_f64(to).unwrap();
            r.seek(SeekMode::Accurate, SeekTo::Time { time, track_id: Some(track) }).expect("a seek");
            let p = r.next_packet().unwrap().unwrap();
            assert_eq!((p.track_id, p.pts.get()), (track, want), "to {to}");
        }
    }

    #[test]
    fn only_the_places_within_clusters_are_hidden_however_its_read() {
        let whole = clip("clip.mkv");
        let (mut source, index) = open(Box::new(Cursor::new(whole.clone()))).unwrap();
        assert_eq!(index.within.len(), 3);
        for step in [1, 7, 4096] {
            source.seek(SeekFrom::Start(3)).unwrap();
            let mut read = whole[..3].to_vec();
            let mut b = vec![0; step];
            loop {
                match source.read(&mut b).unwrap() {
                    0 => break,
                    n => read.extend(&b[..n]),
                }
            }
            let changed: Vec<u64> =
                (0..whole.len()).filter(|&i| read[i] != whole[i]).map(|i| i as u64).collect();
            assert_eq!(changed, index.within, "read {step} at a time");
        }
    }

    #[test]
    fn other_files_and_broken_ones_have_none() {
        let empty = |b: Vec<u8>| open(Box::new(Cursor::new(b))).unwrap().1 == Index::default();
        assert!(empty(Vec::new()));
        assert!(empty(b"not a video at all".to_vec()));
        let whole = clip("clip.mkv");
        for cut in 0..whole.len() {
            // Cut short, or with a byte wrong: none, or some of it, but no panic.
            index(&mut Cursor::new(&whole[..cut]));
            let mut wrong = whole.clone();
            wrong[cut] ^= 0xff;
            index(&mut Cursor::new(wrong));
        }
        for whole in [clip("clip.mp4"), clip("clip-x265.mp4")] {
            for cut in 0..whole.len() {
                mp4::tables(&mut Cursor::new(&whole[..cut]));
                let mut wrong = whole.clone();
                wrong[cut] ^= 0xff;
                mp4::tables(&mut Cursor::new(wrong));
            }
        }
    }

    #[test]
    fn an_mp4s_tables_say_its_keyframes() {
        let (_, index) = open(Box::new(Cursor::new(clip("clip.mp4")))).unwrap();
        let ms: Vec<u64> = index.times.iter().map(|p| p.1 / 1_000_000).collect();
        assert_eq!(ms, [0, 333, 666], "{:?}", index.times);
        assert!(index.within.is_empty(), "nothing hidden");
    }

    /// Where `kind`'s box starts in `file`, and its size.
    fn find(file: &[u8], kind: &[u8; 4]) -> (usize, usize) {
        let at = file.windows(4).position(|w| w == kind).unwrap() - 4;
        (at, u32::from_be_bytes(file[at..at + 4].try_into().unwrap()) as usize)
    }

    /// x265's message with its options takes a track's settings past what symphonia
    /// reads, which would refuse the sound too (#487).
    #[test]
    fn an_mp4_with_a_long_message_in_its_settings_can_be_read() {
        let whole = clip("clip-x265.mp4");
        let probe = |source: Box<dyn MediaSource>| {
            let mss = MediaSourceStream::new(source, Default::default());
            symphonia::default::get_probe().probe(
                &Hint::new(),
                mss,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
        };
        let refused = probe(Box::new(Cursor::new(whole.clone()))).err().expect("symphonia takes it now?");
        assert!(refused.to_string().contains("hvcC"), "{refused}");
        let sources = [
            open(Box::new(Cursor::new(whole.clone()))).unwrap().0,
            readable(Box::new(Cursor::new(whole))).unwrap(),
        ];
        for source in sources {
            let mut r = probe(source).unwrap();
            let track = r.default_track(TrackType::Video).unwrap();
            let settings = &track.codec_params.as_ref().unwrap().video().unwrap().extra_data[0].data;
            // What decoding needs is all there: VPS, SPS and PPS.
            assert_eq!(settings[22], 3);
            assert!(settings.len() < 200, "{}", settings.len());
            assert!(r.default_track(TrackType::Audio).is_some());
            let mut packets = 0;
            while r.next_packet().unwrap().is_some() {
                packets += 1;
            }
            assert!(packets > 60, "{packets}");
        }
    }

    #[test]
    fn only_the_settings_change_however_its_read() {
        let whole = clip("clip-x265.mp4");
        let (at, size) = find(&whole, b"hvcC");
        for step in [1, 7, 4096] {
            let mut source = readable(Box::new(Cursor::new(whole.clone()))).unwrap();
            for _ in 0..2 {
                source.seek(SeekFrom::Start(0)).unwrap();
                let (mut read, mut b) = (Vec::new(), vec![0; step]);
                loop {
                    match source.read(&mut b).unwrap() {
                        0 => break,
                        n => read.extend(&b[..n]),
                    }
                }
                assert_eq!(read.len(), whole.len());
                assert!(read[..at] == whole[..at] && read[at + size..] == whole[at + size..]);
                let (free, left) = find(&read[at..at + size], b"free");
                assert_eq!((find(&read, b"hvcC").1, free + left), (free, size), "{step} at a time");
            }
        }
    }

    #[test]
    fn settings_too_long_without_the_message_are_left_alone() {
        // The message said to be a picture's parameters, which may not be dropped.
        let mut whole = clip("clip-x265.mp4");
        let (at, size) = find(&whole, b"hvcC");
        let hvcc = at + 8;
        let mut array = hvcc + 23;
        while whole[array] & 0x3f != 39 {
            array += 5 + usize::from(u16::from_be_bytes([whole[array + 3], whole[array + 4]]));
            assert!(array < at + size);
        }
        whole[array] = 34;
        assert!(mp4::tables(&mut Cursor::new(&whole)).unwrap().over.is_empty());
        // Nor with a length that runs past the end.
        whole[array] = 39;
        whole[array + 3] = 0xff;
        assert!(mp4::tables(&mut Cursor::new(&whole)).unwrap().over.is_empty());
        // An ordinary file's are as they are.
        assert!(mp4::tables(&mut Cursor::new(clip("clip.mp4"))).unwrap().over.is_empty());
    }

    /// A file that notes which of its bytes are read.
    struct Noted(Cursor<Vec<u8>>, std::sync::Arc<std::sync::Mutex<Vec<u32>>>);

    impl Read for Noted {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            let at = self.0.position() as usize;
            let n = self.0.read(out)?;
            self.1.lock().unwrap()[at..at + n].iter_mut().for_each(|c| *c += 1);
            Ok(n)
        }
    }

    impl Seek for Noted {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    impl MediaSource for Noted {
        fn is_seekable(&self) -> bool {
            true
        }
        fn byte_len(&self) -> Option<u64> {
            Some(self.0.get_ref().len() as u64)
        }
    }

    #[test]
    fn an_mp4s_tables_are_read_from_the_file_once() {
        let whole = clip("clip.mp4");
        let tables = mp4::tables(&mut Cursor::new(&whole)).unwrap();
        let (from, to) = (tables.at as usize, tables.at as usize + tables.moov.len());
        assert_eq!(&whole[from - 4..from], b"moov");
        for step in [1, 7, 4096, 1 << 20] {
            let counts = std::sync::Arc::new(std::sync::Mutex::new(vec![0; whole.len()]));
            let noted = Noted(Cursor::new(whole.clone()), counts.clone());
            let (mut source, _) = open(Box::new(noted)).unwrap();
            for again in [1, 2] {
                source.seek(SeekFrom::Start(0)).unwrap();
                let mut read: Vec<u8> = Vec::new();
                let mut b = vec![0; step];
                loop {
                    match source.read(&mut b).unwrap() {
                        0 => break,
                        n => read.extend(&b[..n]),
                    }
                }
                assert!(read == whole, "the same bytes, {step} at a time");
                // The second time through they're let go of, and read again.
                assert!(counts.lock().unwrap()[from..to].iter().all(|&c| c == again), "time {again}");
            }
        }
    }
}
