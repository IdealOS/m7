//! Files written, read back and cut, over videod's test films.

// A list of parts to keep that has one part in it, not the numbers of the part.
#![allow(clippy::single_range_in_vec_init)]

use std::io::Cursor;
use std::ops::Range;
use std::path::Path;

use mp4::{Format, Kind, Movie, Part, Run, Sample, Track, Writer, cut, h264, join};

/// 4 s at 30 a second, a keyframe every 10, no B-frames, and AAC.
const LONG: &str = "clip-long.mp4";
/// 1 s, with B-frames.
const SHORT: &str = "clip.mp4";

fn film(name: &str) -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../videod/testdata").join(name)).unwrap()
}

fn read(film: &[u8]) -> Movie {
    Movie::read(&mut Cursor::new(film)).unwrap()
}

fn cut_up(film: &[u8], parts: &[Range<usize>]) -> Result<Vec<u8>, String> {
    cut(&mut Cursor::new(film), &read(film), parts, Cursor::new(Vec::new())).map(Cursor::into_inner)
}

fn bytes<'a>(film: &'a [u8], t: &Track, i: usize) -> &'a [u8] {
    let s = t.samples[i];
    &film[s.at as usize..][..s.size as usize]
}

fn seconds(t: &Track) -> f64 {
    t.samples.iter().map(|s| f64::from(s.ticks)).sum::<f64>() / f64::from(t.format.timescale)
}

#[test]
fn a_films_tables_are_read() {
    let m = read(&film(LONG));
    let (picture, sound) = (&m.tracks[0], &m.tracks[1]);
    assert_eq!((picture.format.kind, picture.format.codec()), (Kind::Picture, *b"avc1"));
    assert_eq!((picture.format.width, picture.format.height), (128, 72));
    assert_eq!((sound.format.kind, sound.format.codec()), (Kind::Sound, *b"mp4a"));
    assert_eq!(picture.samples.len(), 120);
    let keyframes: Vec<usize> = (0..120).filter(|&i| picture.samples[i].sync).collect();
    assert_eq!(keyframes, (0..12).map(|i| i * 10).collect::<Vec<_>>());
    assert_eq!(picture.when(&picture.samples[30]), 1_000_000_000);
    assert_eq!(sound.samples.len(), 189);
}

#[test]
fn parts_are_copied_one_after_another() {
    let old = film(LONG);
    let new = cut_up(&old, &[10..30, 60..70, 110..120]).unwrap();
    let (was, now) = (read(&old), read(&new));
    let (from, to) = (&was.tracks[0], &now.tracks[0]);
    assert_eq!(to.format, from.format);
    let kept: Vec<usize> = (10..30).chain(60..70).chain(110..120).collect();
    assert_eq!(to.samples.len(), kept.len());
    for (i, &k) in kept.iter().enumerate() {
        assert_eq!(bytes(&new, to, i), bytes(&old, from, k), "picture {i}");
        assert_eq!(to.samples[i].sync, from.samples[k].sync);
        assert_eq!(to.when(&to.samples[i]), i as i64 * 1_000_000_000 / 30);
    }
    // The sound is as long as the picture, and each part's is its own.
    let (from, to) = (&was.tracks[1], &now.tracks[1]);
    assert!((seconds(to) - 40.0 / 30.0).abs() < 0.022, "{} s of sound", seconds(to));
    let first = from.samples.iter().enumerate().find(|(i, _)| bytes(&old, from, *i) == bytes(&new, to, 0));
    let first = from.when(first.unwrap().1);
    assert!((first - 333_333_333).abs() < 11_000_000, "it starts at {first}");
}

#[test]
fn sound_stays_with_the_picture_over_many_parts() {
    let old = film(LONG);
    let parts: Vec<Range<usize>> = (0..200).map(|i| (i % 11) * 10..(i % 11) * 10 + 10).collect();
    let now = read(&cut_up(&old, &parts).unwrap());
    let (picture, sound) = (seconds(&now.tracks[0]), seconds(&now.tracks[1]));
    assert!((picture - sound).abs() < 0.022, "{picture} s of picture, {sound} of sound");
}

#[test]
fn b_frames_keep_their_order() {
    let old = film(SHORT);
    let was = read(&old);
    let n = was.tracks[0].samples.len();
    let now = read(&cut_up(&old, &[0..n, 0..n]).unwrap());
    let t = &now.tracks[0];
    assert!(t.samples.iter().any(|s| s.after != 0));
    let mut shown: Vec<i64> = t.samples.iter().map(|s| t.when(s)).collect();
    shown.sort_unstable();
    assert_eq!(shown[0], 0, "the first picture is at the start");
    let step = 1_000_000_000 * i64::from(t.samples[0].ticks) / i64::from(t.format.timescale);
    assert!(shown.windows(2).all(|w| (w[1] - w[0] - step).abs() < 2), "evenly, over the join too");
}

#[test]
fn a_part_must_be_between_keyframes() {
    let old = film(LONG);
    for parts in [vec![], vec![5..20], vec![10..25], vec![20..20], vec![0..130], vec![130..140]] {
        assert!(cut_up(&old, &parts).is_err(), "{parts:?}");
    }
}

#[test]
fn a_part_can_start_with_pictures_coded_anew_and_end_anywhere() {
    let old = film(LONG);
    let was = read(&old);
    let from = &was.tracks[0];
    let ticks = from.samples[0].ticks;
    // Frames 17, 18 and 19, in a file of their own: a keyframe and two others.
    let coded: [&[u8]; 3] = [&[0, 0, 0, 1, 0x67, 9], &[0, 0, 0, 1, 0x41, 1], &[0, 0, 0, 1, 0x41, 2]];
    let mut made = Vec::new();
    let new = coded.iter().enumerate().map(|(i, unit)| {
        let data = h264::with_sets(unit);
        let at = made.len() as u64;
        made.extend_from_slice(&data);
        Sample { at, size: data.len() as u32, time: 0, ticks, after: 0, sync: i == 0 }
    });
    let new = new.collect();
    let parts = [
        Part { from: from.when(&from.samples[0]), runs: vec![Run::Copied(0..10)], silent: false },
        Part {
            from: from.when(&from.samples[17]),
            runs: vec![Run::Made(new), Run::Copied(20..34)],
            silent: false,
        },
    ];
    let joined = join(&mut Cursor::new(&old), &was, &mut Cursor::new(&made), &parts, Cursor::new(Vec::new()));
    let joined = joined.unwrap().into_inner();
    let now = read(&joined);
    let to = &now.tracks[0];
    assert_eq!(to.samples.len(), 10 + 3 + 14);
    assert_eq!(bytes(&joined, to, 0), bytes(&old, from, 0), "nothing's added before the first new one");
    assert_eq!(bytes(&joined, to, 10), [0, 0, 0, 2, 0x67, 9]);
    assert_eq!(bytes(&joined, to, 12), [0, 0, 0, 2, 0x41, 2]);
    // From there on a keyframe has its own parameter sets.
    let sets = h264::sets(&from.format.entry).unwrap();
    for (i, k) in (13..27).zip(20..) {
        let keyframe = [sets.as_slice(), bytes(&old, from, k)].concat();
        let same = if k % 10 == 0 { keyframe } else { bytes(&old, from, k).to_vec() };
        assert_eq!(bytes(&joined, to, i), same, "picture {i}");
        assert_eq!(to.when(&to.samples[i]), i as i64 * 1_000_000_000 / 30);
    }
    assert!((seconds(&now.tracks[1]) - 27.0 / 30.0).abs() < 0.022);

    // A copied run can't start between keyframes, nor a new one without one.
    let not = |runs: Vec<Run>| {
        let parts = [Part { from: 0, runs, silent: false }];
        join(&mut Cursor::new(&old), &was, &mut Cursor::new(&made), &parts, Cursor::new(Vec::new())).is_err()
    };
    assert!(not(vec![Run::Copied(5..10)]) && not(vec![Run::Made(Vec::new())]) && not(Vec::new()));
}

#[test]
fn a_silent_part_keeps_its_time_and_the_sound_after_it_its_place() {
    let old = film(LONG);
    let was = read(&old);
    let t = &was.tracks[0];
    let part = |r: Range<usize>, silent| Part {
        from: t.when(&t.samples[r.start]),
        runs: vec![Run::Copied(r)],
        silent,
    };
    let parts = [part(0..10, false), part(20..40, true), part(50..60, false)];
    let made = &mut Cursor::new(Vec::new());
    let new = join(&mut Cursor::new(&old), &was, made, &parts, Cursor::new(Vec::new())).unwrap().into_inner();
    let now = read(&new);
    let (sound, old_sound) = (&now.tracks[1], &was.tracks[1]);
    assert!((seconds(&now.tracks[0]) - 40.0 / 30.0).abs() < 0.001);
    let heard = |from: f64, to: f64| {
        let when = |s: &Sample| sound.when(s) as f64 / 1e9;
        sound.samples.iter().filter(|s| when(s) > from && when(s) < to).count()
    };
    assert_eq!(heard(0.36, 0.97), 0, "none in the silent part");
    let third = sound.samples.iter().position(|s| sound.when(s) as f64 / 1e9 > 0.97).unwrap();
    let was_at = |s: &Sample| old_sound.when(s) as f64 / 1e9;
    let same = old_sound.samples.iter().position(|s| was_at(s) > 50.0 / 30.0 - 0.012).unwrap();
    assert_eq!(bytes(&new, sound, third), bytes(&old, old_sound, same), "the third part starts with its own");
}

#[test]
fn a_recording_is_written_as_it_comes() {
    let sps = [0x67, 77, 0, 30, 5];
    let pps = [0x68, 1];
    let picture = Format {
        kind: Kind::Picture,
        timescale: 30,
        entry: h264::entry(64, 32, &sps, &pps).unwrap(),
        width: 64,
        height: 32,
        matrix: None,
    };
    let mut w = Writer::new(Cursor::new(Vec::new()), vec![picture]).unwrap();
    for i in 0..90u8 {
        let kind = if i % 30 == 0 { 0x65 } else { 0x41 };
        let p = h264::picture(&[0, 0, 0, 1, kind, i | 0x80]);
        w.add(0, &p.data, 1, 0, p.keyframe).unwrap();
    }
    let file = w.finish().unwrap().into_inner();
    let m = read(&file);
    let t = m.picture().unwrap();
    assert_eq!((t.samples.len(), seconds(t)), (90, 3.0));
    assert_eq!(bytes(&file, t, 31), [0, 0, 0, 2, 0x41, 31 | 0x80]);
    let keyframes: Vec<usize> = (0..90).filter(|&i| t.samples[i].sync).collect();
    assert_eq!(keyframes, [0, 30, 60]);
}

#[test]
fn broken_files_are_refused_not_followed() {
    assert!(Movie::read(&mut Cursor::new(b"not a film at all")).is_err());
    let whole = film(LONG);
    // Cut short anywhere, or with any of its tables' numbers changed: an error or an
    // answer, never a panic, and none that takes long.
    for end in (0..whole.len()).step_by(997) {
        let _ = cut_up_any(&whole[..end]);
    }
    let moov = whole.windows(4).position(|w| w == b"moov").unwrap();
    let size = u32::from_be_bytes(whole[moov - 4..moov].try_into().unwrap()) as usize;
    for at in (moov + 4..moov - 4 + size - 4).step_by(4) {
        let mut broken = whole.clone();
        broken[at..at + 4].copy_from_slice(&[0xff; 4]);
        let _ = cut_up_any(&broken);
    }
}

fn cut_up_any(film: &[u8]) -> Result<(), String> {
    let m = Movie::read(&mut Cursor::new(film))?;
    let n = m.picture().map_or(0, |t| t.samples.len());
    cut(&mut Cursor::new(film), &m, &[0..n], Cursor::new(Vec::new())).map(|_| ())
}
