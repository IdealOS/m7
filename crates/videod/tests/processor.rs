//! Real clips decoded by the processor, where this machine has a libavcodec it can use:
//! every picture as FFmpeg's own `ffmpeg` gives it, from the start and after a seek. And damaged ones.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use videod::container::Container;
use videod::source::{Layout, Polled, Source, processor};
use videod::stream::{Codec, Demux, Mapped};

fn clip(name: &str) -> Option<Container> {
    if let Err(why) = avcodec::sys::Lib::system().and(avcodec::shared::available()) {
        assert!(std::env::var_os("MOXON_REQUIRE_AVCODEC").is_none(), "{why}");
        eprintln!("skipped: {why}");
        return None;
    }
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name);
    Some(Container::open(File::open(path).unwrap()).unwrap())
}

fn open(name: &str) -> Option<Box<dyn Source>> {
    Some(processor(Box::new(clip(name)?)).unwrap())
}

/// The Adler-32 of a video's pictures one after another, and how many there are.
struct Sum(u32, u32, u32);

impl Sum {
    fn add(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 + u32::from(b)) % 65521;
            self.1 = (self.1 + self.0) % 65521;
        }
    }
}

struct Shown {
    layout: Layout,
    buffers: Vec<Mapped>,
}

fn next(source: &mut dyn Source, shown: &mut Option<Shown>) -> Option<u32> {
    for _ in 0..2000 {
        match source.poll(Duration::from_millis(20)).unwrap() {
            Polled::Ready { layout: l, buffers } => {
                assert!(shown.is_none(), "it's ready once");
                let len = (l.chroma_offset + l.stride * l.height / 2) as usize;
                let buffers = buffers.iter().map(|fd| Mapped::map(fd, len).unwrap()).collect();
                *shown = Some(Shown { layout: l, buffers });
            }
            Polled::Frame { index } => return Some(index),
            Polled::Ended => return None,
            Polled::Idle => {}
        }
    }
    panic!("no picture");
}

/// All the pictures from here to the end, giving each buffer back when three newer are out.
fn sum(source: &mut dyn Source, shown: &mut Option<Shown>) -> (u32, u32) {
    let mut sum = Sum(1, 0, 0);
    let mut out = Vec::new();
    while let Some(index) = next(source, shown) {
        let Shown { layout: l, buffers } = shown.as_ref().unwrap();
        let row = l.width as usize * if l.ten { 2 } else { 1 };
        let (luma, chroma) = buffers[index as usize].split_at(l.chroma_offset as usize);
        for (plane, rows) in [(luma, l.height), (chroma, l.height / 2)] {
            for r in plane.chunks(l.stride as usize).take(rows as usize) {
                sum.add(&r[..row]);
            }
        }
        sum.2 += 1;
        assert!(!out.contains(&index), "a picture written over while it's held");
        out.push(index);
        if out.len() > 3 {
            source.requeue(out.remove(0)).unwrap();
        }
    }
    for index in out {
        source.requeue(index).unwrap();
    }
    (sum.2, sum.1 << 16 | sum.0)
}

/// `ffmpeg -i CLIP -pix_fmt nv12 (or p010le) -f rawvideo -`, and its Adler-32.
const CLIPS: [(&str, u32, u32); 5] = [
    ("clip.mkv", 30, 0xb8e57790),
    ("late-sound.mkv", 20, 0x8f39dda4),
    ("b-frames.mkv", 120, 0x4872f457),
    ("h265.mkv", 48, 0x164199a0),
    ("h265-ten.mkv", 25, 0x31837c96),
];

#[test]
fn every_picture_is_as_ffmpeg_gives_it() {
    for (clip, frames, want) in CLIPS {
        let Some(mut source) = open(clip) else { return };
        let mut shown = None;
        assert_eq!(sum(&mut *source, &mut shown), (frames, want), "{clip}");
        let l = shown.as_ref().unwrap().layout;
        assert_eq!(l.ten, ["b-frames.mkv", "h265-ten.mkv"].contains(&clip), "{clip}");
        assert!(l.stride % 256 == 0 && l.chroma_offset % 4096 == 0 && l.columns.is_none() && !l.tiled);
        // And again from the start, after its end.
        assert_eq!(source.seek(0).unwrap(), 0);
        assert_eq!(sum(&mut *source, &mut shown), (frames, want), "{clip} once more");
    }
}

#[test]
fn a_seek_partway_drops_what_was_being_decoded() {
    let Some(mut source) = open("h265-ten.mkv") else { return };
    let mut shown = None;
    for _ in 0..3 {
        let index = next(&mut *source, &mut shown).unwrap();
        source.requeue(index).unwrap();
    }
    let at = source.seek(20).unwrap();
    assert!((1..=20).contains(&at), "{at}");
    assert_eq!(sum(&mut *source, &mut shown).0, 25 - at);
}

/// A clip with some of its bytes changed, as a bad disk or a hostile file would have them.
struct Damaged {
    clip: Container,
    random: u32,
    /// Units to leave alone: without the first one's parameters nothing starts.
    whole: u32,
}

impl Demux for Damaged {
    fn codec(&self) -> Codec {
        self.clip.codec()
    }
    fn frames(&self) -> u32 {
        self.clip.frames()
    }
    fn frame_rate(&self) -> f64 {
        self.clip.frame_rate()
    }
    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(mut unit) = self.clip.next_unit()? else { return Ok(None) };
        if self.whole > 0 {
            self.whole -= 1;
        } else {
            for _ in 0..3 {
                self.random = self.random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let at = (self.random >> 8) as usize % unit.len();
                unit[at] ^= self.random as u8;
            }
        }
        Ok(Some(unit))
    }
    fn seek(&mut self, frame: u32) -> Result<u32, String> {
        self.clip.seek(frame)
    }
}

#[test]
fn a_damaged_video_loses_pictures_and_goes_on_to_its_end() {
    for (name, frames, _) in CLIPS {
        for seed in 0..20 {
            let Some(clip) = clip(name) else { return };
            let mut source = processor(Box::new(Damaged { clip, random: seed, whole: 1 })).unwrap();
            let (mut out, mut ended) = (0, false);
            for _ in 0..2000 {
                match source.poll(Duration::from_millis(20)) {
                    Ok(Polled::Frame { index }) => {
                        out += 1;
                        source.requeue(index).unwrap();
                    }
                    Ok(Polled::Ended) => {
                        ended = true;
                        break;
                    }
                    Ok(_) => {}
                    // Its size may be what's damaged, which it says.
                    Err(why) => {
                        assert!(why.contains("size"), "{name}: {why}");
                        ended = true;
                        break;
                    }
                }
            }
            assert!(ended && out <= frames, "{name} {seed}: {out} of {frames}, ended: {ended}");
        }
    }
}

/// Nothing but noise after its parameters: an error, not a video that's over at once.
#[test]
fn a_video_with_no_picture_that_decodes_says_so() {
    let Some(clip) = clip("clip.mkv") else { return };
    let mut demux = Damaged { clip, random: 1, whole: 1 };
    let mut first = demux.next_unit().unwrap().unwrap();
    // Its parameters only: the units before the picture's.
    let units = hevc::nal::in_stream(&first);
    let picture = units.iter().find(|u| matches!(first[u.start] & 31, 1 | 5)).unwrap().start;
    first.truncate(picture);
    struct Only(Damaged, Option<Vec<u8>>);
    impl Demux for Only {
        fn frames(&self) -> u32 {
            self.0.frames()
        }
        fn frame_rate(&self) -> f64 {
            self.0.frame_rate()
        }
        fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
            Ok(self.1.take())
        }
        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            self.0.seek(frame)
        }
    }
    let mut source = processor(Box::new(Only(demux, Some(first)))).unwrap();
    let said = (0..100).find_map(|_| source.poll(Duration::from_millis(20)).err()).unwrap();
    assert!(said.contains("none of its pictures"), "{said}");
}
