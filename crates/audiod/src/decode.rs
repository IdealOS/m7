//! Decoding a track's audio, with symphonia, to stereo `f32` frames.
//!
//! audiod is handed the open blob, so nothing here opens files. Mono is played on
//! both sides, and of more than two channels the front left and right are kept.

use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::packet::Packet;
use symphonia::core::units::{Duration, Time, TimeBase, Timestamp};

/// Decode errors in a row after which a track is given up on.
const MAX_BAD_PACKETS: u32 = 16;
/// Packets read at most looking for a track's first.
const PEEK_PACKETS: usize = 500;

pub struct Track {
    reader: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    rate: u32,
    duration: Option<f64>,
    /// A stream a server is still making: what its header says of its length isn't so.
    live: bool,
    /// Frames still to drop after a seek landed early.
    skip: u64,
    /// Where its first sound is, in seconds: a film's sound often starts a
    /// little after its picture.
    first: f64,
    /// The first packet, read to learn `first`, still to decode.
    pending: Option<Packet>,
    /// The decoded packet, interleaved in its own channels, then as stereo.
    raw: Vec<f32>,
    stereo: Vec<f32>,
}

impl Track {
    /// Read `file`'s format and get ready to decode it.
    pub fn open(source: impl symphonia::core::io::MediaSource + 'static) -> Result<Track, String> {
        let mut source: Box<dyn symphonia::core::io::MediaSource> = Box::new(source);
        let live = !source.is_seekable();
        if !live {
            source = keyframes::readable(source).map_err(|e| e.to_string())?;
        }
        let mss = MediaSourceStream::new(source, Default::default());
        let reader = symphonia::default::get_probe()
            .probe(&Hint::new(), mss, FormatOptions::default(), MetadataOptions::default())
            .map_err(|e| format!("not audio symphonia can read: {e}"))?;
        let track = reader.default_track(TrackType::Audio).ok_or("it has no audio")?;
        let params =
            track.codec_params.as_ref().and_then(|p| p.audio()).ok_or("its audio has no codec parameters")?;
        let decoder = symphonia::default::get_codecs()
            .make_audio_decoder(params, &AudioDecoderOptions::default())
            .map_err(|e| format!("no decoder for it: {e}"))?;
        let rate = params.sample_rate.filter(|&r| r > 0).ok_or("its audio has no sample rate")?;
        let duration = track.num_frames.filter(|_| !live).map(|n| n as f64 / rate as f64);
        let mut t = Track {
            track_id: track.id,
            time_base: track.time_base,
            rate,
            duration,
            live,
            reader,
            decoder,
            skip: 0,
            first: 0.0,
            pending: None,
            raw: Vec::new(),
            stereo: Vec::new(),
        };
        // Its first packet says where its sound starts. Other tracks' packets
        // (a film's pictures) come between; give up looking after a while.
        for _ in 0..PEEK_PACKETS {
            match t.reader.next_packet() {
                Ok(Some(p)) if p.track_id == t.track_id => {
                    t.first = t.secs(p.pts);
                    t.pending = Some(p);
                    break;
                }
                Ok(Some(_)) => {}
                _ => break,
            }
        }
        Ok(t)
    }

    /// `ts` of its own in seconds, not before 0.
    fn secs(&self, ts: Timestamp) -> f64 {
        match self.time_base {
            Some(tb) if ts.get() > 0 => tb.calc_time(ts).map_or(0.0, |t| t.as_secs_f64()),
            _ => 0.0,
        }
    }

    /// Where its first sound is, in seconds.
    pub fn first(&self) -> f64 {
        self.first
    }

    /// Its sample rate.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// Its length in seconds, if the format says.
    pub fn duration(&self) -> Option<f64> {
        self.duration
    }

    /// Go to `secs` from the start; where it is now.
    pub fn seek(&mut self, secs: f64) -> Result<f64, String> {
        let time = Time::try_from_secs_f64(secs.max(0.0)).ok_or("can't seek there")?;
        let to = SeekTo::Time { time, track_id: Some(self.track_id) };
        let seeked = self.reader.seek(SeekMode::Accurate, to).map_err(|e| format!("seeking: {e}"))?;
        self.decoder.reset();
        self.pending = None;
        // An accurate seek lands at or before the time asked for: decode from there
        // and drop what comes before.
        self.skip = match self.time_base {
            Some(tb) => {
                let early = seeked.required_ts.get().saturating_sub(seeked.actual_ts.get()).max(0);
                let secs = tb.calc_time(Timestamp::new(early)).map(|t| t.as_secs_f64()).unwrap_or(0.0);
                (secs * self.rate as f64).round() as u64
            }
            None => 0,
        };
        Ok(secs.max(0.0))
    }

    /// The next stereo frames, interleaved; `None` at the end.
    pub fn frames(&mut self) -> Result<Option<&[f32]>, String> {
        let mut bad = 0;
        loop {
            let next = match self.pending.take() {
                Some(p) => Ok(Some(p)),
                None => self.reader.next_packet(),
            };
            let mut packet = match next {
                Ok(Some(p)) => p,
                Ok(None) => return Ok(None),
                // A file cut short ends where it ends.
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
                Err(e) => return Err(format!("reading it: {e}")),
            };
            if packet.track_id != self.track_id {
                continue;
            }
            if self.live {
                // ffmpeg fills in an MP3's length when it's done, and until then it
                // says 0: symphonia would trim every packet to nothing.
                packet.trim_end = Duration::ZERO;
            }
            let buf = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                // One damaged packet is skipped; many mean the file is no good.
                Err(Error::DecodeError(e)) => {
                    bad += 1;
                    if bad >= MAX_BAD_PACKETS {
                        return Err(format!("decoding it: {e}"));
                    }
                    continue;
                }
                Err(e) => return Err(format!("decoding it: {e}")),
            };
            let channels = buf.spec().channels().count().max(1);
            self.raw.resize(buf.samples_interleaved(), 0.0);
            buf.copy_to_slice_interleaved(&mut self.raw);
            self.stereo.clear();
            for frame in self.raw.chunks_exact(channels) {
                let (l, r) = if channels == 1 { (frame[0], frame[0]) } else { (frame[0], frame[1]) };
                self.stereo.push(l);
                self.stereo.push(r);
            }
            let frames = (self.stereo.len() / 2) as u64;
            if self.skip > 0 && self.skip >= frames {
                self.skip -= frames;
                continue;
            }
            let from = 2 * self.skip as usize;
            self.skip = 0;
            if from == self.stereo.len() {
                continue;
            }
            return Ok(Some(&self.stereo[from..]));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::fs::File;
    use std::io::Write;

    /// A WAV file of `secs` seconds of a tone at `rate` Hz, with `channels`.
    pub fn wav(rate: u32, channels: u16, secs: f64) -> File {
        let frames = (rate as f64 * secs) as u32;
        let mut data = Vec::new();
        for n in 0..frames {
            let v = ((2.0 * std::f64::consts::PI * 440.0 * n as f64 / rate as f64).sin() * 8000.0) as i16;
            for c in 0..channels {
                data.extend((if c == 0 { v } else { -v }).to_le_bytes());
            }
        }
        let mut f = Vec::new();
        f.extend(b"RIFF");
        f.extend((36 + data.len() as u32).to_le_bytes());
        f.extend(b"WAVEfmt ");
        f.extend(16u32.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.extend(channels.to_le_bytes());
        f.extend(rate.to_le_bytes());
        f.extend((rate * channels as u32 * 2).to_le_bytes());
        f.extend((channels * 2).to_le_bytes());
        f.extend(16u16.to_le_bytes());
        f.extend(b"data");
        f.extend((data.len() as u32).to_le_bytes());
        f.extend(data);
        let mut file = tempfile();
        file.write_all(&f).unwrap();
        use std::io::Seek;
        file.rewind().unwrap();
        file
    }

    /// An unnamed file that's gone when closed.
    fn tempfile() -> File {
        // Tests make files at the same moment: a count keeps their names apart.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("audiod-test-{}-{n}", std::process::id()));
        let file = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        file
    }

    fn all_frames(t: &mut Track) -> Vec<f32> {
        let mut out = Vec::new();
        while let Some(chunk) = t.frames().unwrap() {
            out.extend_from_slice(chunk);
        }
        out
    }

    #[test]
    fn decodes_every_frame_as_stereo() {
        let mut t = Track::open(wav(8000, 1, 1.0)).unwrap();
        assert_eq!(t.rate(), 8000);
        assert_eq!(t.duration(), Some(1.0));
        let frames = all_frames(&mut t);
        assert_eq!(frames.len(), 2 * 8000);
        // Mono plays on both sides.
        assert!(frames.chunks(2).all(|f| f[0] == f[1]));
        let mut t = Track::open(wav(44_100, 2, 0.5)).unwrap();
        let frames = all_frames(&mut t);
        assert_eq!(frames.len(), 2 * 22_050);
        assert!(frames.chunks(2).skip(10).take(100).all(|f| f[0] == -f[1]));
    }

    /// A recording's sound is coded as FLAC by `mp4::flac`.
    #[test]
    fn a_recordings_sound_comes_back_as_it_was() {
        use mp4::flac::{BLOCK, Encoder, format};
        use std::io::Seek;
        // A tone in both ears, in one, noise, the loudest there is, silence, and a short end.
        let mut seed = 1u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as i16
        };
        let tone = |i: usize| ((i as f64 * 0.05).sin() * 9000.0) as i16;
        let sound: Vec<[i16; 2]> = (0..6 * BLOCK + 777)
            .map(|i| match i / BLOCK {
                0 => [tone(i), tone(i) / 2],
                1 => [tone(i), 0],
                2 => [noise(), noise()],
                3 => [
                    if i % 2 == 0 { i16::MIN } else { i16::MAX },
                    if i % 2 == 0 { i16::MAX } else { i16::MIN },
                ],
                4 => [0; 2],
                _ => [noise() / 64, tone(i)],
            })
            .collect();
        let mut film = mp4::Writer::new(tempfile(), vec![format(48_000)]).unwrap();
        let mut encoder = Encoder::new();
        for block in sound.chunks(BLOCK) {
            film.add(0, &encoder.encode(block), block.len() as u32, 0, true).unwrap();
        }
        let mut file = film.finish().unwrap();
        file.rewind().unwrap();
        let mut t = Track::open(file).unwrap();
        assert_eq!(t.rate(), 48_000);
        let heard = all_frames(&mut t);
        let heard: Vec<[i16; 2]> =
            heard.as_chunks::<2>().0.iter().map(|f| f.map(|s| (s * 32_768.0) as i16)).collect();
        assert_eq!(heard.len(), sound.len());
        assert_eq!(heard.iter().zip(&sound).position(|(a, b)| a != b), None, "the first that differs");
    }

    #[test]
    fn seeking_lands_on_the_frame() {
        let mut t = Track::open(wav(8000, 1, 2.0)).unwrap();
        assert_eq!(t.seek(1.5).unwrap(), 1.5);
        assert_eq!(all_frames(&mut t).len(), 2 * 4000);
        assert_eq!(t.seek(0.0).unwrap(), 0.0);
        assert_eq!(all_frames(&mut t).len(), 2 * 16_000);
    }

    #[test]
    fn junk_is_refused_when_opened() {
        let mut f = tempfile();
        f.write_all(&[7u8; 4096]).unwrap();
        use std::io::Seek;
        f.rewind().unwrap();
        assert!(Track::open(f).is_err());
    }

    #[test]
    fn a_films_sound_says_where_it_starts() {
        // Its picture starts at 0 and its sound about half a second in, as a
        // DVD rip's often does.
        let film = concat!(env!("CARGO_MANIFEST_DIR"), "/../videod/testdata/late-sound.mkv");
        let mut t = Track::open(File::open(film).unwrap()).unwrap();
        assert!((t.first() - 0.479).abs() < 0.002, "{}", t.first());
        // The packet read to learn it is still played.
        let mut frames = 0;
        while let Some(f) = t.frames().unwrap() {
            frames += f.len() / 2;
        }
        assert!(frames as f64 > 1.4 * t.rate() as f64, "{frames}");
        // A plain file starts at 0.
        assert_eq!(Track::open(wav(8000, 1, 1.0)).unwrap().first(), 0.0);
    }

    /// The MP4 clip x265 made, whose picture settings are longer than symphonia reads: a
    /// second of a tone.
    #[test]
    fn a_films_sound_plays_whatever_its_pictures_settings() {
        let film = concat!(env!("CARGO_MANIFEST_DIR"), "/../videod/testdata/clip-x265.mp4");
        let mut t = Track::open(File::open(film).unwrap()).unwrap();
        let (mut frames, mut loud) = (0, 0f32);
        while let Some(f) = t.frames().unwrap() {
            frames += f.len() / 2;
            loud = f.iter().fold(loud, |l, s| l.max(s.abs()));
        }
        assert!(frames as f64 > 0.95 * t.rate() as f64, "{frames}");
        assert!(loud > 0.05, "{loud}");
    }
}
