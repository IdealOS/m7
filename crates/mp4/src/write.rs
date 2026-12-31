//! Writing a file: the samples as they come, then the tables that find them.

use std::io::{Seek, SeekFrom, Write};

use crate::boxes::{make, words};
use crate::{Format, Kind};

/// The movie's own ticks a second, which the tracks' lengths are also given in.
const MOVIE: u32 = 1000;
/// The most samples in a chunk: a run of one track's, found by one offset.
const CHUNK: u32 = 32;
/// Upright.
const IDENTITY: [u32; 9] = [0x1_0000, 0, 0, 0, 0x1_0000, 0, 0, 0, 0x4000_0000];

/// What's been written of a track.
struct Tables {
    format: Format,
    /// Ticks nothing's shown or heard for at the start.
    delay: u64,
    ticks: u64,
    sizes: Vec<u32>,
    /// How long samples last, and how long after its turn to be decoded each is shown:
    /// (how many in a row, ticks).
    lasts: Vec<(u32, u32)>,
    after: Vec<(u32, i32)>,
    /// The keyframes, counted from 1.
    sync: Vec<u32>,
    /// Where each chunk is, and how many samples are in it.
    chunks: Vec<(u64, u32)>,
}

/// Writes an MP4 file. The tracks are said first; then samples are added in the order
/// they're decoded, those of picture and sound for about the same moment near each
/// other; then [`Writer::finish`].
pub struct Writer<W> {
    out: W,
    tracks: Vec<Tables>,
    /// Where the next sample goes, and where the samples' box starts.
    at: u64,
    mdat: u64,
    /// The track the last sample was of.
    last: Option<usize>,
}

impl<W: Write + Seek> Writer<W> {
    /// Start a file of `tracks`, at the start of `out`.
    pub fn new(mut out: W, tracks: Vec<Format>) -> std::io::Result<Writer<W>> {
        let ftyp = make(b"ftyp", &[b"isom", &512u32.to_be_bytes(), b"isomiso2avc1mp41"]);
        out.write_all(&ftyp)?;
        // The samples' box, its size in the long form, filled in at the end.
        out.write_all(&[0, 0, 0, 1])?;
        out.write_all(b"mdat")?;
        out.write_all(&[0; 8])?;
        let tracks = tracks
            .into_iter()
            .map(|format| Tables {
                format,
                delay: 0,
                ticks: 0,
                sizes: Vec::new(),
                lasts: Vec::new(),
                after: Vec::new(),
                sync: Vec::new(),
                chunks: Vec::new(),
            })
            .collect();
        let mdat = ftyp.len() as u64;
        Ok(Writer { out, tracks, at: mdat + 16, mdat, last: None })
    }

    /// Have `track` start `ticks` (its own) after the movie does.
    pub fn delay(&mut self, track: usize, ticks: u64) {
        self.tracks[track].delay = ticks;
    }

    /// The next sample of `track`, lasting `ticks`: one that's a keyframe, if `sync` (all
    /// sound is), shown `after` ticks later than it's decoded (0, with no B-frames).
    pub fn add(
        &mut self,
        track: usize,
        data: &[u8],
        ticks: u32,
        after: i32,
        sync: bool,
    ) -> std::io::Result<()> {
        let size = u32::try_from(data.len()).map_err(|_| std::io::Error::other("a sample over 4 GB"))?;
        self.out.write_all(data)?;
        let t = &mut self.tracks[track];
        match t.chunks.last_mut() {
            Some((_, n)) if self.last == Some(track) && *n < CHUNK => *n += 1,
            _ => t.chunks.push((self.at, 1)),
        }
        t.sizes.push(size);
        run(&mut t.lasts, ticks);
        run(&mut t.after, after);
        if sync {
            t.sync.push(t.sizes.len() as u32);
        }
        t.ticks += u64::from(ticks);
        self.at += u64::from(size);
        self.last = Some(track);
        Ok(())
    }

    /// Have the last sample of `track` last `ticks` longer.
    pub fn stretch(&mut self, track: usize, ticks: u32) {
        let t = &mut self.tracks[track];
        let Some((n, lasts)) = t.lasts.last_mut() else { return };
        let longer = lasts.saturating_add(ticks);
        let by = longer - *lasts;
        *n -= 1;
        if *n == 0 {
            t.lasts.pop();
        }
        run(&mut t.lasts, longer);
        t.ticks += u64::from(by);
    }

    /// Write the tables: the file's whole.
    pub fn finish(mut self) -> std::io::Result<W> {
        let moov = self.moov();
        self.out.write_all(&moov)?;
        self.out.seek(SeekFrom::Start(self.mdat + 8))?;
        self.out.write_all(&(self.at - self.mdat).to_be_bytes())?;
        self.out.seek(SeekFrom::End(0))?;
        self.out.flush()?;
        Ok(self.out)
    }

    fn moov(&self) -> Vec<u8> {
        // Players take a track with nothing in it for a broken file.
        let tracks: Vec<&Tables> = self.tracks.iter().filter(|t| !t.sizes.is_empty()).collect();
        let longest = tracks.iter().map(|t| t.length()).max().unwrap_or(0);
        let mvhd = timed(
            b"mvhd",
            0,
            &words(&[MOVIE]),
            longest,
            &[
                &words(&[0x1_0000]),                   // at its own speed
                &[1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], // at full volume
                &words(&IDENTITY),
                &[0; 24],
                &words(&[tracks.len() as u32 + 1]),
            ],
        );
        let mut parts = vec![mvhd];
        parts.extend(tracks.iter().enumerate().map(|(i, t)| t.trak(i as u32 + 1)));
        make(b"moov", &parts.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }
}

/// `value` once more, in a list of runs.
fn run<T: PartialEq>(runs: &mut Vec<(u32, T)>, value: T) {
    match runs.last_mut() {
        Some((n, last)) if *last == value => *n += 1,
        _ => runs.push((1, value)),
    }
}

/// A header box that says a length: `before` it, the length, and what's `after`. The
/// numbers for time are long ones only if they must be.
fn timed(kind: &[u8; 4], flags: u8, before: &[u8], length: u64, after: &[&[u8]]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    let (head, short, long);
    match u32::try_from(length) {
        Ok(n) => {
            // The times it was made and changed aren't said.
            head = [&[0, 0, 0, flags][..], &[0; 8]].concat();
            short = n.to_be_bytes();
            parts.extend([&head[..], before, &short]);
        }
        Err(_) => {
            head = [&[1, 0, 0, flags][..], &[0; 16]].concat();
            long = length.to_be_bytes();
            parts.extend([&head[..], before, &long]);
        }
    }
    parts.extend(after);
    make(kind, &parts)
}

impl Tables {
    /// In the movie's ticks.
    fn movie(&self, ticks: u64) -> u64 {
        let scale = u128::from(self.format.timescale.max(1));
        ((u128::from(ticks) * u128::from(MOVIE) + scale / 2) / scale) as u64
    }

    fn length(&self) -> u64 {
        self.movie(self.delay) + self.movie(self.ticks)
    }

    fn trak(&self, id: u32) -> Vec<u8> {
        let f = &self.format;
        let sound = f.kind == Kind::Sound;
        let volume: [u8; 8] = if sound { [0, 0, 0, 1, 1, 0, 0, 0] } else { [0; 8] };
        let matrix = f.matrix.map_or_else(|| words(&IDENTITY), |m| m.to_vec());
        let size = words(&[f.width << 16, f.height << 16]);
        // Flags: on, and in the movie.
        let tkhd = timed(b"tkhd", 3, &words(&[id, 0]), self.length(), &[&[0; 8], &volume, &matrix, &size]);
        // English isn't claimed: `und`.
        let mdhd = timed(b"mdhd", 0, &words(&[f.timescale]), self.ticks, &[&[0x55, 0xc4, 0, 0]]);
        let (handler, name, header): (&[u8; 4], &[u8], _) = if sound {
            (b"soun", b"Sound\0", make(b"smhd", &[&[0; 8]]))
        } else {
            (b"vide", b"Picture\0", make(b"vmhd", &[&[0, 0, 0, 1], &[0; 8]]))
        };
        let hdlr = make(b"hdlr", &[&[0; 8], handler, &[0; 12], name]);
        let here = make(b"url ", &[&[0, 0, 0, 1]]);
        let dinf = make(b"dinf", &[&make(b"dref", &[&words(&[0, 1]), &here])]);
        let minf = make(b"minf", &[&header, &dinf, &self.stbl()]);
        let mdia = make(b"mdia", &[&mdhd, &hdlr, &minf]);
        make(b"trak", &[&tkhd, &self.edits(), &mdia])
    }

    /// Where the track starts in the movie, if not together with it: after a wait, or,
    /// with B-frames, at the time its first picture is shown.
    fn edits(&self) -> Vec<u8> {
        let first = self.after.first().map_or(0, |a| a.1.max(0)) as u32;
        if self.delay == 0 && first == 0 {
            return Vec::new();
        }
        let short = |n: u64| u32::try_from(n).unwrap_or(u32::MAX);
        let mut edits = Vec::new();
        if self.delay > 0 {
            edits.extend([short(self.movie(self.delay)), u32::MAX, 0x1_0000]);
        }
        edits.extend([short(self.movie(self.ticks)), first, 0x1_0000]);
        let count = words(&[0, edits.len() as u32 / 3]);
        make(b"edts", &[&make(b"elst", &[&count, &words(&edits)])])
    }

    fn stbl(&self) -> Vec<u8> {
        let table = |kind, entries: Vec<u32>, wide: usize| {
            make(kind, &[&words(&[0, (entries.len() / wide) as u32]), &words(&entries)])
        };
        let mut parts = vec![
            make(b"stsd", &[&words(&[0, 1]), &self.format.entry]),
            table(b"stts", self.lasts.iter().flat_map(|r| [r.0, r.1]).collect(), 2),
        ];
        if self.after.iter().any(|r| r.1 != 0) {
            let entries: Vec<u32> = self.after.iter().flat_map(|r| [r.0, r.1 as u32]).collect();
            // Version 1 has negative ones.
            let version = u32::from(self.after.iter().any(|r| r.1 < 0)) << 24;
            let head = words(&[version, self.after.len() as u32]);
            parts.push(make(b"ctts", &[&head, &words(&entries)]));
        }
        // With no table of keyframes, every sample is one.
        if self.sync.len() < self.sizes.len() {
            parts.push(table(b"stss", self.sync.clone(), 1));
        }
        let mut runs: Vec<u32> = Vec::new();
        for (i, &(_, n)) in self.chunks.iter().enumerate() {
            if runs.len() < 3 || runs[runs.len() - 2] != n {
                runs.extend([i as u32 + 1, n, 1]);
            }
        }
        parts.push(table(b"stsc", runs, 3));
        let sizes = words(&[0, 0, self.sizes.len() as u32]);
        parts.push(make(b"stsz", &[&sizes, &words(&self.sizes)]));
        let short: Option<Vec<u32>> = self.chunks.iter().map(|c| u32::try_from(c.0).ok()).collect();
        parts.push(match short {
            Some(at) => table(b"stco", at, 1),
            None => {
                let at: Vec<u8> = self.chunks.iter().flat_map(|c| c.0.to_be_bytes()).collect();
                make(b"co64", &[&words(&[0, self.chunks.len() as u32]), &at])
            }
        });
        make(b"stbl", &parts.iter().map(Vec::as_slice).collect::<Vec<_>>())
    }
}
