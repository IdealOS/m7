//! Music: short songs composed and played by this program (chords, a bass line,
//! a melody and drums from a seeded generator, through a small synthesizer),
//! encoded as MP3 and tagged with album, artist, track and a painted cover.

use std::f32::consts::TAU;
use std::path::Path;

use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag, TagType};

use crate::raster::{Canvas, Rgb, Rng, fbm2, mix, rgb};

const RATE: usize = 44_100;

/// How a song sounds.
#[derive(Clone, Copy)]
struct Style {
    bpm: f32,
    /// Scale steps above the root.
    scale: &'static [i32],
    /// MIDI note of the root.
    root: i32,
    /// Chords, as scale degrees, one a bar.
    chords: &'static [usize],
    lead: Voice,
    drums: Drums,
    /// Eighth notes played late by this share of an eighth.
    swing: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum Voice {
    Bell,
    Pluck,
    Keys,
}

#[derive(Clone, Copy, PartialEq)]
enum Drums {
    /// Kick on every beat.
    Four,
    /// A slow hip-hop beat.
    Lazy,
    /// Brushes: only hats and a soft kick.
    Soft,
}

const MAJOR: &[i32] = &[0, 2, 4, 5, 7, 9, 11];
const MINOR: &[i32] = &[0, 2, 3, 5, 7, 8, 10];
const DORIAN: &[i32] = &[0, 2, 3, 5, 7, 9, 10];

struct Song {
    title: &'static str,
    seed: u64,
    style: Style,
}

struct Album {
    title: &'static str,
    artist: &'static str,
    year: u32,
    genre: &'static str,
    colors: [u32; 3],
    songs: &'static [Song],
}

const ALBUMS: &[Album] = &[
    Album {
        title: "Paper Satellites",
        artist: "Lumen Drift",
        year: 2025,
        genre: "Electronic",
        colors: [0x1b1f4a, 0xff7a59, 0x5ad1e6],
        songs: &[
            Song {
                title: "Launch Window",
                seed: 11,
                style: Style {
                    bpm: 118.0,
                    scale: MINOR,
                    root: 45,
                    chords: &[0, 5, 2, 6],
                    lead: Voice::Pluck,
                    drums: Drums::Four,
                    swing: 0.0,
                },
            },
            Song {
                title: "Low Orbit",
                seed: 12,
                style: Style {
                    bpm: 104.0,
                    scale: DORIAN,
                    root: 50,
                    chords: &[0, 3, 0, 4],
                    lead: Voice::Bell,
                    drums: Drums::Four,
                    swing: 0.0,
                },
            },
            Song {
                title: "Ground Control Garden",
                seed: 13,
                style: Style {
                    bpm: 112.0,
                    scale: MAJOR,
                    root: 48,
                    chords: &[0, 4, 5, 3],
                    lead: Voice::Pluck,
                    drums: Drums::Four,
                    swing: 0.0,
                },
            },
            Song {
                title: "Re-entry",
                seed: 14,
                style: Style {
                    bpm: 96.0,
                    scale: MINOR,
                    root: 43,
                    chords: &[0, 6, 5, 4],
                    lead: Voice::Bell,
                    drums: Drums::Lazy,
                    swing: 0.0,
                },
            },
        ],
    },
    Album {
        title: "Harbor Lights",
        artist: "Harbor & Pine",
        year: 2026,
        genre: "Lo-fi",
        colors: [0x20342e, 0xf2c14e, 0xe8e2d0],
        songs: &[
            Song {
                title: "Morning Ferry",
                seed: 21,
                style: Style {
                    bpm: 84.0,
                    scale: MAJOR,
                    root: 53,
                    chords: &[0, 5, 3, 4],
                    lead: Voice::Keys,
                    drums: Drums::Lazy,
                    swing: 0.28,
                },
            },
            Song {
                title: "Tea by the Window",
                seed: 22,
                style: Style {
                    bpm: 78.0,
                    scale: DORIAN,
                    root: 50,
                    chords: &[0, 3, 6, 4],
                    lead: Voice::Keys,
                    drums: Drums::Soft,
                    swing: 0.3,
                },
            },
            Song {
                title: "Rain on the Pier",
                seed: 23,
                style: Style {
                    bpm: 88.0,
                    scale: MINOR,
                    root: 52,
                    chords: &[0, 5, 3, 6],
                    lead: Voice::Pluck,
                    drums: Drums::Lazy,
                    swing: 0.25,
                },
            },
            Song {
                title: "Lanterns",
                seed: 24,
                style: Style {
                    bpm: 72.0,
                    scale: MAJOR,
                    root: 48,
                    chords: &[3, 4, 2, 5],
                    lead: Voice::Bell,
                    drums: Drums::Soft,
                    swing: 0.2,
                },
            },
        ],
    },
];

/// Write every album under `dir` (`Music`), a folder per artist and album.
pub fn write(dir: &Path) -> std::io::Result<usize> {
    let mut n = 0;
    for album in ALBUMS {
        let folder = dir.join(album.artist).join(album.title);
        std::fs::create_dir_all(&folder)?;
        let cover = cover(album).png();
        for (i, song) in album.songs.iter().enumerate() {
            let path = folder.join(format!("{:02} {}.mp3", i + 1, song.title));
            std::fs::write(&path, mp3(&render(song)))?;
            tag(&path, album, song, i as u32 + 1, &cover)?;
            n += 1;
        }
    }
    Ok(n)
}

fn tag(path: &Path, album: &Album, song: &Song, track: u32, cover: &[u8]) -> std::io::Result<()> {
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title(song.title.into());
    tag.set_artist(album.artist.into());
    tag.set_album(album.title.into());
    tag.insert_text(ItemKey::AlbumArtist, album.artist.into());
    tag.set_track(track);
    tag.set_track_total(album.songs.len() as u32);
    tag.set_genre(album.genre.into());
    tag.insert_text(ItemKey::RecordingDate, album.year.to_string());
    tag.insert_text(
        ItemKey::Comment,
        "Generated by idealos demo-content. CC0 1.0: no rights reserved.".into(),
    );
    tag.push_picture(
        Picture::unchecked(cover.to_vec()).pic_type(PictureType::CoverFront).mime_type(MimeType::Png).build(),
    );
    tag.save_to_path(path, WriteOptions::default()).map_err(std::io::Error::other)
}

/// Stereo samples, interleaved, in [-1, 1].
pub fn mp3(pcm: &[f32]) -> Vec<u8> {
    let mut encoder =
        rusty_mp3::Mp3Encoder::new(rusty_mp3::Mp3EncoderConfig { bitrate_kbps: 128, vbr_quality: None });
    encoder.push_pcm_f32(pcm, 2, RATE as u32).expect("PCM the encoder takes");
    encoder.finish();
    let mut out = Vec::new();
    while let Ok(packet) = encoder.next_packet() {
        out.extend_from_slice(&packet);
    }
    out
}

fn freq(midi: i32) -> f32 {
    440.0 * 2f32.powf((midi - 69) as f32 / 12.0)
}

/// The MIDI note of scale degree `d` (any integer: octaves wrap).
fn degree(style: &Style, d: i32) -> i32 {
    let n = style.scale.len() as i32;
    let octave = d.div_euclid(n);
    style.root + 12 * octave + style.scale[d.rem_euclid(n) as usize]
}

/// Two channels being mixed, and a send to the reverb.
struct Mix {
    left: Vec<f32>,
    right: Vec<f32>,
    verb: Vec<f32>,
}

impl Mix {
    fn new(len: usize) -> Mix {
        Mix { left: vec![0.0; len], right: vec![0.0; len], verb: vec![0.0; len] }
    }

    /// Add `sample` at `i`, panned (-1 left, 1 right), with `send` of it to the reverb.
    fn put(&mut self, i: usize, sample: f32, pan: f32, send: f32) {
        if i >= self.left.len() {
            return;
        }
        let a = (pan + 1.0) * 0.25 * std::f32::consts::PI;
        self.left[i] += sample * a.cos();
        self.right[i] += sample * a.sin();
        self.verb[i] += sample * send;
    }
}

/// Bars: 4 of intro, 8 of groove, 8 with the melody, 8 more, 4 of outro.
const BARS: usize = 32;

fn render(song: &Song) -> Vec<f32> {
    let st = &song.style;
    let beat = 60.0 / st.bpm;
    let bar = beat * 4.0;
    let len = ((BARS as f32 * bar + 3.0) * RATE as f32) as usize;
    let mut m = Mix::new(len);
    let mut rng = Rng::new(song.seed);
    let at = |t: f32| (t * RATE as f32) as usize;

    // Two motifs, each two bars of eighth notes: (step, length in eighths, degree offset).
    let motifs: Vec<Vec<(usize, usize, i32)>> = (0..2).map(|_| motif(&mut rng)).collect();

    for b in 0..BARS {
        let t0 = b as f32 * bar;
        let chord = st.chords[b % st.chords.len()] as i32;
        let intro = b < 4;
        let outro = b >= BARS - 4;
        let melody = (12..28).contains(&b);
        // Pad: the chord's triad and seventh, held for the bar.
        for (k, d) in [0, 2, 4, 6].iter().enumerate() {
            let note = degree(st, chord + d) + 12;
            pad(&mut m, at(t0), at(bar + 0.3), freq(note), 0.05, -0.5 + k as f32 * 0.33);
        }
        if !intro && !outro {
            // Bass: the root on the beats it lands on, an octave down.
            let pattern: &[(f32, f32)] = match st.drums {
                Drums::Four => &[(0.0, 0.9), (1.5, 0.4), (2.0, 0.9), (3.5, 0.4)],
                Drums::Lazy => &[(0.0, 1.4), (2.5, 0.4), (3.0, 0.9)],
                Drums::Soft => &[(0.0, 1.8), (2.0, 1.8)],
            };
            for &(pos, dur) in pattern {
                let d = if pos == 3.5 || pos == 2.5 { chord + 4 } else { chord };
                bass(&mut m, at(t0 + pos * beat), at(dur * beat), freq(degree(st, d) - 12));
            }
            drums(&mut m, st, t0, beat, &mut rng);
        }
        if melody {
            let motif = &motifs[(b / 4) % 2];
            let half = b % 2;
            for &(step, length, offset) in motif.iter().filter(|n| n.0 / 8 == half) {
                let mut pos = (step % 8) as f32 * 0.5;
                if step % 2 == 1 {
                    pos += st.swing * 0.5;
                }
                // On the beat: a note of the chord; off it, the scale.
                let d = if step % 2 == 0 {
                    chord + [0, 2, 4][offset.rem_euclid(3) as usize]
                } else {
                    chord + offset
                };
                let note = degree(st, d) + 24;
                lead(&mut m, st.lead, at(t0 + pos * beat), at(length as f32 * 0.5 * beat), freq(note), 0.16);
            }
        }
    }
    master(m, len)
}

fn motif(rng: &mut Rng) -> Vec<(usize, usize, i32)> {
    let mut notes = Vec::new();
    let mut step = 0;
    let mut offset = rng.below(3) as i32;
    while step < 16 {
        let length = [1, 1, 2, 2, 3, 4][rng.below(6)];
        if rng.f32() < 0.78 {
            notes.push((step, length, offset));
        }
        offset = (offset + [-2, -1, -1, 1, 1, 2][rng.below(6)]).clamp(-3, 6);
        step += length;
    }
    notes
}

fn envelope(i: usize, len: usize, attack: usize, release: usize) -> f32 {
    let a = if i < attack { i as f32 / attack as f32 } else { 1.0 };
    let r = if i + release > len { (len - i) as f32 / release as f32 } else { 1.0 };
    a.min(r)
}

/// Detuned saws through a low-pass filter: a warm pad.
fn pad(m: &mut Mix, start: usize, len: usize, f: f32, vol: f32, pan: f32) {
    let mut lp = 0.0;
    let (mut p1, mut p2) = (0.0f32, 0.37f32);
    for i in 0..len {
        p1 = (p1 + f * 1.003 / RATE as f32).fract();
        p2 = (p2 + f * 0.997 / RATE as f32).fract();
        let saw = (p1 * 2.0 - 1.0) + (p2 * 2.0 - 1.0);
        let cutoff = 0.04 + 0.02 * (i as f32 / RATE as f32 * 0.5 * TAU).sin();
        lp += cutoff * (saw - lp);
        let env = envelope(i, len, RATE / 3, RATE / 3);
        m.put(start + i, lp * vol * env, pan, 0.5);
    }
}

fn bass(m: &mut Mix, start: usize, len: usize, f: f32) {
    let mut phase = 0.0f32;
    for i in 0..len {
        phase = (phase + f / RATE as f32).fract();
        let s = (phase * TAU).sin() + 0.25 * (phase * 2.0 * TAU).sin();
        let env = envelope(i, len, 200, RATE / 20) * (-(i as f32) / RATE as f32 * 1.5).exp();
        m.put(start + i, s * 0.28 * env, 0.0, 0.05);
    }
}

fn lead(m: &mut Mix, voice: Voice, start: usize, len: usize, f: f32, vol: f32) {
    let tail = len + RATE / 2;
    match voice {
        Voice::Bell => {
            for i in 0..tail {
                let t = i as f32 / RATE as f32;
                let index = 2.5 * (-t * 4.0).exp();
                let s = (TAU * f * t + index * (TAU * f * 3.5 * t).sin()).sin();
                let env = (-t * 2.2).exp() * envelope(i, tail, 60, RATE / 10);
                m.put(start + i, s * vol * env, 0.3, 0.45);
            }
        }
        Voice::Keys => {
            for i in 0..tail {
                let t = i as f32 / RATE as f32;
                let index = 1.2 * (-t * 3.0).exp();
                let s = (TAU * f * t + index * (TAU * f * t).sin()).sin();
                let tremolo = 1.0 + 0.15 * (TAU * 5.0 * t).sin();
                let env = (-t * 1.6).exp() * envelope(i, tail, 100, RATE / 8) * tremolo;
                m.put(start + i, s * vol * env, -0.25, 0.35);
            }
        }
        Voice::Pluck => {
            // Karplus-Strong: a burst of noise in a delay line that smooths itself.
            let period = (RATE as f32 / f) as usize;
            let mut rng = Rng::new(start as u64);
            let mut line: Vec<f32> = (0..period.max(2)).map(|_| rng.f32() * 2.0 - 1.0).collect();
            let mut k = 0;
            for i in 0..tail {
                let next = (k + 1) % line.len();
                let s = line[k];
                line[k] = 0.996 * 0.5 * (line[k] + line[next]);
                k = next;
                let env = envelope(i, tail, 20, RATE / 10);
                m.put(start + i, s * vol * 1.2 * env, 0.35, 0.3);
            }
        }
    }
}

fn drums(m: &mut Mix, st: &Style, t0: f32, beat: f32, rng: &mut Rng) {
    let at = |t: f32| (t * RATE as f32) as usize;
    let swing = |eighth: usize| eighth as f32 * 0.5 + if eighth % 2 == 1 { st.swing * 0.5 } else { 0.0 };
    let (kicks, snares, hats): (&[f32], &[f32], f32) = match st.drums {
        Drums::Four => (&[0.0, 1.0, 2.0, 3.0], &[1.0, 3.0], 0.5),
        Drums::Lazy => (&[0.0, 1.75, 2.5], &[1.0, 3.0], 0.35),
        Drums::Soft => (&[0.0, 2.5], &[], 0.25),
    };
    for &k in kicks {
        kick(m, at(t0 + k * beat), if st.drums == Drums::Soft { 0.5 } else { 0.9 });
    }
    for &s in snares {
        snare(m, at(t0 + s * beat), rng);
    }
    for e in 0..8 {
        let accent = if e % 2 == 0 { 1.0 } else { 0.6 };
        hat(m, at(t0 + swing(e) * beat), hats * accent, rng);
    }
}

fn kick(m: &mut Mix, start: usize, vol: f32) {
    let mut phase = 0.0f32;
    for i in 0..RATE / 3 {
        let t = i as f32 / RATE as f32;
        let f = 45.0 + 90.0 * (-t * 30.0).exp();
        phase += f / RATE as f32;
        let s = (phase * TAU).sin() * (-t * 9.0).exp();
        m.put(start + i, s * 0.55 * vol, 0.0, 0.02);
    }
}

fn snare(m: &mut Mix, start: usize, rng: &mut Rng) {
    for i in 0..RATE / 5 {
        let t = i as f32 / RATE as f32;
        let noise = (rng.f32() * 2.0 - 1.0) * (-t * 22.0).exp();
        let tone = (TAU * 185.0 * t).sin() * (-t * 30.0).exp();
        m.put(start + i, (noise * 0.22 + tone * 0.15) * 0.9, -0.1, 0.35);
    }
}

fn hat(m: &mut Mix, start: usize, vol: f32, rng: &mut Rng) {
    let mut last = 0.0;
    for i in 0..RATE / 20 {
        let t = i as f32 / RATE as f32;
        let n = rng.f32() * 2.0 - 1.0;
        let high = n - last;
        last = n;
        m.put(start + i, high * 0.06 * vol * (-t * 70.0).exp(), 0.4, 0.1);
    }
}

/// A small Schroeder reverb on the send, a soft limiter, fades at both ends.
fn master(m: Mix, len: usize) -> Vec<f32> {
    let Mix { mut left, mut right, verb } = m;
    for (side, out) in [(0usize, &mut left), (1, &mut right)] {
        let combs = [1557, 1617, 1491, 1422].map(|d: usize| d + side * 23);
        let mut wet = vec![0.0f32; len];
        for d in combs {
            let mut buf = vec![0.0f32; d];
            let mut lp = 0.0;
            for i in 0..len {
                let y = buf[i % d];
                lp = y * 0.6 + lp * 0.4;
                buf[i % d] = verb[i] + lp * 0.82;
                wet[i] += y * 0.25;
            }
        }
        for d in [225usize + side * 7, 556 + side * 11] {
            // All-pass: diffuses the echoes without colouring them.
            let mut buf = vec![0.0f32; d];
            for (i, w) in wet.iter_mut().enumerate() {
                let delayed = buf[i % d];
                let input = *w;
                buf[i % d] = input + delayed * 0.5;
                *w = delayed - input * 0.5;
            }
        }
        for i in 0..len {
            out[i] += wet[i] * 0.6;
        }
    }
    let peak = left.iter().chain(&right).fold(0.0f32, |a, s| a.max(s.abs())).max(1e-6);
    let gain = 0.95 / peak.min(1.6);
    let fade_in = RATE;
    let fade_out = RATE * 4;
    let mut pcm = Vec::with_capacity(len * 2);
    for i in 0..len {
        let fade = (i as f32 / fade_in as f32).min(1.0).min((len - i) as f32 / fade_out as f32);
        pcm.push((left[i] * gain).tanh() * fade);
        pcm.push((right[i] * gain).tanh() * fade);
    }
    pcm
}

/// An album cover: the album's colours as overlapping discs over a soft field.
fn cover(album: &Album) -> Canvas {
    let size = 500;
    let [bg, a, b]: [Rgb; 3] = album.colors.map(rgb);
    let mut c = Canvas::new(size, size);
    let seed = album.title.len() as u32 * 7919;
    c.shade(|x, y, p| {
        let n = fbm2(x * 3.0, y * 3.0, 4, seed);
        *p = mix(bg, mix(bg, a, 0.35), n * y);
    });
    let mut rng = Rng::new(seed as u64);
    for i in 0..7 {
        let r = rng.range(30.0, 150.0);
        let col = if i % 2 == 0 { a } else { b };
        c.disc(rng.range(60.0, 440.0), rng.range(60.0, 440.0), r, col, 0.55);
    }
    c.glow(250.0, 250.0, 180.0, b, 0.12);
    c.finish(0.4, 0.03, seed as u64);
    c
}

#[cfg(test)]
pub fn sample_song() -> Vec<f32> {
    // Two bars only, so the test is quick.
    let song = &ALBUMS[0].songs[0];
    let full = render(song);
    full[..RATE * 2 * 4].to_vec()
}
