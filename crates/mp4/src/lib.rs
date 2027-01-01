//! MP4 files, without decoding what's in them.
//!
//! [`Writer`] makes one from samples (coded pictures and packets of sound) given one
//! at a time, each written as it comes, so a recording of any length takes little
//! memory. [`Movie`] reads a file's sample tables: where each sample is, how long it
//! lasts and which are keyframes. [`cut`] puts the two together: parts of a file, from
//! keyframe to keyframe, copied into a new one just as they're coded. [`join`] does it
//! with some of the pictures coded anew, for a part that starts between keyframes.
//!
//! Files are ordinary ones, not fragmented: until [`Writer::finish`] writes the tables
//! at the end, there's nothing a player can open.

mod boxes;
mod cut;
pub mod flac;
pub mod h264;
mod read;
mod write;

pub use cut::{Part, Run, cut, join};
pub use read::{Movie, Sample, Track};
pub use write::Writer;

/// What a track is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Sound,
}

/// How a track is coded: all [`Writer`] needs to know of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Format {
    pub kind: Kind,
    /// Its clock's ticks a second: sound's sample rate; for pictures, one that each
    /// picture's time is a whole number of.
    pub timescale: u32,
    /// Its sample entry, a whole box (`avc1`, `mp4a`): the codec and its settings.
    /// [`h264::entry`] makes H.264's.
    pub entry: Vec<u8>,
    /// The picture's size in pixels; 0 for sound.
    pub width: u32,
    pub height: u32,
    /// How the picture is turned: `None` for as it's stored.
    pub matrix: Option<[u8; 36]>,
}

impl Format {
    /// The codec's four letters: `avc1`, `mp4a`.
    pub fn codec(&self) -> [u8; 4] {
        self.entry.get(4..8).and_then(|c| c.try_into().ok()).unwrap_or_default()
    }
}
