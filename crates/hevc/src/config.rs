//! HEVCDecoderConfigurationRecord (ISO/IEC 14496-15): an MP4 `hvcC` box, and a
//! Matroska track's private data.

use crate::{Error, Sequence, nal};

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Bytes in the length before each unit of a sample: 1, 2 or 4.
    pub length_size: usize,
    /// The units it holds, parameter sets first of all.
    pub units: Vec<Vec<u8>>,
}

impl Config {
    pub fn read(record: &[u8]) -> Result<Config, Error> {
        let (&version, _) = record.split_first().ok_or(Error::Short)?;
        // Early files say 0.
        if version > 1 {
            return Err(Error::Unsupported("this version of an H.265 file's header"));
        }
        let (head, mut rest) = record.split_at_checked(23).ok_or(Error::Short)?;
        let length_size = usize::from(head[21] & 3) + 1;
        if length_size == 3 {
            return Err(Error::Bad("the size of a sample's lengths"));
        }
        let mut take = |n: usize| -> Result<&[u8], Error> {
            let (taken, left) = rest.split_at_checked(n).ok_or(Error::Short)?;
            rest = left;
            Ok(taken)
        };
        let mut units = Vec::new();
        for _ in 0..head[22] {
            take(1)?;
            let count = take(2)?;
            for _ in 0..u16::from_be_bytes([count[0], count[1]]) {
                let len = take(2)?;
                let len = u16::from_be_bytes([len[0], len[1]]);
                units.push(take(len.into())?.to_vec());
            }
        }
        Ok(Config { length_size, units })
    }

    /// A stream with its parameter sets taken in.
    pub fn sequence(&self) -> Result<Sequence, Error> {
        let mut s = Sequence::new();
        for unit in &self.units {
            if nal::Header::of(unit).is_ok_and(|h| matches!(h.kind, nal::SPS | nal::PPS)) {
                s.parameters(unit)?;
            }
        }
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_files_record() {
        let mut r = vec![1; 21];
        r.extend([0xfc | 3, 2]);
        r.extend([0x20, 0, 1, 0, 3, 0x40, 1, 9]);
        r.extend([0x21, 0, 2, 0, 1, 7, 0, 0]);
        let c = Config::read(&r).unwrap();
        assert_eq!(c, Config { length_size: 4, units: vec![vec![0x40, 1, 9], vec![7], vec![]] });
        for cut in 0..r.len() {
            assert!(Config::read(&r[..cut]).is_err(), "{cut}");
        }
        r[21] = 0xfe;
        assert!(Config::read(&r).is_err(), "lengths of 3 bytes");
        r[0] = 9;
        assert!(matches!(Config::read(&r), Err(Error::Unsupported(_))));
    }
}
