//! Coding sound as FLAC, which loses nothing, and its sample entry (`fLaC`).
//!
//! An encoder of the plain kind: each channel's samples are guessed from the last few
//! with one of the format's fixed predictors, and how far off the guesses are is stored
//! in Rice codes. That's within a tenth or so of the size the best ones make, for very
//! little work, and silence takes next to nothing.
//!
//! The format: RFC 9639.

use crate::boxes::{make, words};
use crate::{Format, Kind};

/// Frames (a sample for each channel) in a packet; the last may have fewer.
pub const BLOCK: usize = 4096;
/// Bits in a sample.
const BITS: u32 = 16;
/// The largest Rice parameter: the one above says something else.
const MOST: u32 = 14;
/// A block is split into up to 2 to the power of this many parts, each with a
/// parameter of its own.
const SPLITS: u32 = 5;

/// A track of 16-bit stereo at `rate` Hz.
pub fn format(rate: u32) -> Format {
    // STREAMINFO: the block's size twice, the frames' sizes (not known), the rate (20
    // bits), channels less one (3), bits less one (5), and the length and the MD5 of it
    // all, not known either.
    let mut info = Vec::new();
    info.extend([BLOCK as u16; 2].iter().flat_map(|n| n.to_be_bytes()));
    info.extend([0; 6]);
    info.extend((rate << 12 | 1 << 9 | (BITS - 1) << 4).to_be_bytes());
    info.extend([0; 4 + 16]);
    // The last of the metadata, and its length.
    let head = [0x80, 0, 0, info.len() as u8];
    let specific = make(b"dfLa", &[&[0; 4], &head, &info]);
    let entry = make(
        b"fLaC",
        &[
            &[0, 0, 0, 0, 0, 0, 0, 1],
            &[0; 8],
            &[0, 2, 0, BITS as u8, 0, 0, 0, 0],
            &words(&[rate << 16]),
            &specific,
        ],
    );
    Format { kind: Kind::Sound, timescale: rate, entry, width: 0, height: 0, matrix: None }
}

/// Codes stereo blocks, one after another.
#[derive(Default)]
pub struct Encoder {
    /// Blocks coded.
    blocks: u32,
}

impl Encoder {
    pub fn new() -> Encoder {
        Encoder::default()
    }

    /// The packet of the next [`BLOCK`] frames of `samples`, left and right in turn, or
    /// of fewer if they're the last.
    pub fn encode(&mut self, samples: &[[i16; 2]]) -> Vec<u8> {
        assert!((1..=BLOCK).contains(&samples.len()), "a block of {} frames", samples.len());
        let channel = |f: fn(i32, i32) -> i32| -> Vec<i32> {
            samples.iter().map(|&[l, r]| f(l.into(), r.into())).collect()
        };
        let [left, right, mid, side] = [
            Channel::new(channel(|l, _| l), BITS),
            Channel::new(channel(|_, r| r), BITS),
            Channel::new(channel(|l, r| (l + r) >> 1), BITS),
            Channel::new(channel(|l, r| l - r), BITS + 1),
        ];
        let (how, pair) = if mid.size + side.size < left.size + right.size {
            (0b1010, [mid, side])
        } else {
            (0b0001, [left, right])
        };

        let mut out = Bits::default();
        // The mark a frame starts with, and that all but the last are as long.
        out.put(0xfff8, 16);
        // Its length in 16 bits below, unless it's the usual; the rate as the track has it.
        let usual = samples.len() == BLOCK;
        out.put(if usual { 0b1100 } else { 0b0111 }, 4);
        out.put(0, 4);
        out.put(how, 4);
        out.put(0b100 << 1, 4); // 16 bits
        out.number(self.blocks);
        if !usual {
            out.put(samples.len() as u32 - 1, 16);
        }
        let check = crc8(&out.bytes);
        out.put(check.into(), 8);
        for c in &pair {
            c.write(&mut out);
        }
        out.fill();
        let check = crc16(&out.bytes);
        out.put(check.into(), 16);
        self.blocks += 1;
        out.bytes
    }
}

/// A channel of a block, and the best way found to code it.
struct Channel {
    samples: Vec<i32>,
    /// Bits in each.
    bits: u32,
    way: Way,
    /// Bits it takes, about.
    size: u64,
}

enum Way {
    /// All the same.
    Constant,
    /// As they are.
    Verbatim,
    /// What the predictor of this order is off by, folded to have no sign, with a
    /// parameter for each part.
    Fixed { order: usize, off: Vec<u32>, parameters: Vec<u32> },
}

impl Channel {
    fn new(samples: Vec<i32>, bits: u32) -> Channel {
        if samples.iter().all(|&s| s == samples[0]) {
            return Channel { samples, bits, way: Way::Constant, size: bits.into() };
        }
        let mut best = (Way::Verbatim, samples.len() as u64 * u64::from(bits));
        // Each order is off by the difference between the last one's neighbours.
        let mut off = samples.clone();
        let mut least = (0, u64::MAX, Vec::new());
        for order in 0..=4.min(samples.len() - 1) {
            if order > 0 {
                off = off.windows(2).map(|w| w[1] - w[0]).collect();
            }
            let sum: u64 = off.iter().map(|&v| u64::from(v.unsigned_abs())).sum();
            if sum < least.1 {
                least = (order, sum, off.clone());
            }
        }
        let (order, _, off) = least;
        let off: Vec<u32> = off.into_iter().map(|v| ((v << 1) ^ (v >> 31)) as u32).collect();
        for split in 0..=SPLITS {
            // Parts are equal, the first less the samples stored as they are.
            let part = samples.len() >> split;
            if part << split != samples.len() || part <= order {
                break;
            }
            let (mut size, mut parameters) = (order as u64 * u64::from(bits), Vec::new());
            for part in parts(&off, part, order) {
                let (parameter, takes) = rice(part);
                size += 4 + takes;
                parameters.push(parameter);
            }
            if size < best.1 {
                best = (Way::Fixed { order, off: off.clone(), parameters }, size);
            }
        }
        Channel { samples, bits, way: best.0, size: best.1 }
    }

    fn write(&self, out: &mut Bits) {
        let sample = |out: &mut Bits, s: i32| out.put(s as u32, self.bits);
        match &self.way {
            Way::Constant => {
                out.put(0, 8);
                sample(out, self.samples[0]);
            }
            Way::Verbatim => {
                out.put(1 << 1, 8);
                self.samples.iter().for_each(|&s| sample(out, s));
            }
            Way::Fixed { order, off, parameters } => {
                out.put((8 + *order as u32) << 1, 8);
                self.samples[..*order].iter().for_each(|&s| sample(out, s));
                // Parameters of 4 bits, and how many parts there are.
                out.put(0, 2);
                out.put(parameters.len().trailing_zeros(), 4);
                let part = self.samples.len() / parameters.len();
                for (part, &k) in parts(off, part, *order).zip(parameters) {
                    out.put(k, 4);
                    for &v in part {
                        out.zeros(v >> k);
                        out.put(1 << k | (v & ((1 << k) - 1)), k + 1);
                    }
                }
            }
        }
    }
}

/// `off` in parts of `length`, the first being `order` short.
fn parts(off: &[u32], length: usize, order: usize) -> impl Iterator<Item = &[u32]> {
    let (first, rest) = off.split_at(length - order);
    std::iter::once(first).chain(rest.chunks(length))
}

/// The Rice parameter for `values`, and the bits they take with it.
fn rice(values: &[u32]) -> (u32, u64) {
    let sum: u64 = values.iter().map(|&v| u64::from(v)).sum();
    let n = values.len().max(1) as u64;
    let near = (sum / n).checked_ilog2().unwrap_or(0).min(MOST);
    let takes = |k: u32| n * u64::from(k + 1) + values.iter().map(|&v| u64::from(v >> k)).sum::<u64>();
    (near.saturating_sub(1)..=(near + 1).min(MOST))
        .map(|k| (k, takes(k)))
        .min_by_key(|t| t.1)
        .expect("there's one at least")
}

/// Bits put together, the highest first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    /// Those not yet a byte, the last `held` bits of it.
    part: u64,
    held: u32,
}

impl Bits {
    /// The lowest `n` (32 at most) bits of `value`.
    fn put(&mut self, value: u32, n: u32) {
        self.part = self.part << n | (u64::from(value) & ((1 << n) - 1));
        self.held += n;
        while self.held >= 8 {
            self.held -= 8;
            self.bytes.push((self.part >> self.held) as u8);
        }
    }

    fn zeros(&mut self, mut n: u32) {
        while n > 32 {
            self.put(0, 32);
            n -= 32;
        }
        self.put(0, n);
    }

    /// Up to the end of a byte.
    fn fill(&mut self) {
        self.zeros((8 - self.held) % 8);
    }

    /// `n` as UTF-8 would have it, in up to six bytes.
    fn number(&mut self, n: u32) {
        if n < 0x80 {
            return self.put(n, 8);
        }
        let bits = 32 - n.leading_zeros();
        // Each byte after the first has 6, and each takes one from the first's.
        let more = (1..6).find(|m| bits <= 6 * m + (6 - m)).unwrap_or(5);
        self.put(0xff << (7 - more) | n >> (6 * more), 8);
        for m in (0..more).rev() {
            self.put(0x80 | (n >> (6 * m) & 0x3f), 8);
        }
    }
}

fn crc8(bytes: &[u8]) -> u8 {
    bytes.iter().fold(0, |crc, b| (0..8).fold(crc ^ b, |c, _| c << 1 ^ if c & 0x80 > 0 { 0x07 } else { 0 }))
}

fn crc16(bytes: &[u8]) -> u16 {
    const TABLE: [u16; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let (mut c, mut bit) = ((i as u16) << 8, 0);
            while bit < 8 {
                c = c << 1 ^ if c & 0x8000 > 0 { 0x8005 } else { 0 };
                bit += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    };
    bytes.iter().fold(0, |crc, &b| crc << 8 ^ TABLE[usize::from((crc >> 8) as u8 ^ b)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_are_the_standard_ones() {
        // CRC-8/SMBUS and CRC-16/UMTS, by their usual check.
        assert_eq!(crc8(b"123456789"), 0xf4);
        assert_eq!(crc16(b"123456789"), 0xfee8);
    }

    #[test]
    fn numbers_are_coded_as_utf_8_is() {
        for n in [0, 0x7f, 0x80, 0x7ff, 0x800, 0xffff, 0x1_0000, 0x10_ffff] {
            let Some(c) = char::from_u32(n) else { continue };
            let mut bits = Bits::default();
            bits.number(n);
            assert_eq!(bits.bytes, c.to_string().as_bytes(), "{n:x}");
        }
        let mut bits = Bits::default();
        bits.number(0x7fff_ffff);
        assert_eq!(bits.bytes, [0xfd, 0xbf, 0xbf, 0xbf, 0xbf, 0xbf]);
    }

    #[test]
    fn silence_takes_next_to_nothing_and_music_less_than_it_did() {
        let mut encoder = Encoder::new();
        assert!(encoder.encode(&[[0; 2]; BLOCK]).len() < 16);
        let tone: Vec<[i16; 2]> = (0..BLOCK)
            .map(|i| [((i as f64 * 0.05).sin() * 9000.0) as i16, ((i as f64 * 0.05).sin() * 8000.0) as i16])
            .collect();
        assert!(encoder.encode(&tone).len() < BLOCK * 4 / 3);
    }
}
