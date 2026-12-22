//! Reading a NAL unit's bits, stepping over the emulation prevention bytes (the 3 in
//! 0 0 3) as it goes, so that where it is is always a place in the unit's own bytes.

use crate::Error;

pub struct Bits<'a> {
    data: &'a [u8],
    /// The next byte to load.
    next: usize,
    /// Zero bytes just before `next`.
    zeros: u32,
    byte: u8,
    left: u32,
    read: u64,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, next: 0, zeros: 0, byte: 0, left: 0, read: 0 }
    }

    /// The bits read so far, emulation prevention bytes not counted.
    pub fn read(&self) -> u64 {
        self.read
    }

    fn load(&mut self) -> Result<(), Error> {
        let mut b = *self.data.get(self.next).ok_or(Error::Short)?;
        self.next += 1;
        if self.zeros >= 2 && b == 3 {
            b = *self.data.get(self.next).ok_or(Error::Short)?;
            self.next += 1;
            self.zeros = 0;
        }
        self.zeros = if b == 0 { self.zeros + 1 } else { 0 };
        (self.byte, self.left) = (b, 8);
        Ok(())
    }

    /// `n` bits (up to 32), the first the highest.
    pub fn u(&mut self, n: u32) -> Result<u32, Error> {
        debug_assert!(n <= 32);
        let (mut v, mut n) = (0u64, n);
        while n > 0 {
            if self.left == 0 {
                self.load()?;
            }
            let take = n.min(self.left);
            self.left -= take;
            v = v << take | (u64::from(self.byte) >> self.left & ((1 << take) - 1));
            n -= take;
            self.read += u64::from(take);
        }
        Ok(v as u32)
    }

    pub fn flag(&mut self) -> Result<bool, Error> {
        Ok(self.u(1)? == 1)
    }

    pub fn skip(&mut self, mut n: u32) -> Result<(), Error> {
        while n > 0 {
            let take = n.min(32);
            self.u(take)?;
            n -= take;
        }
        Ok(())
    }

    /// An unsigned Exp-Golomb number.
    pub fn ue(&mut self) -> Result<u32, Error> {
        let mut zeros = 0;
        while !self.flag()? {
            zeros += 1;
            if zeros > 32 {
                return Err(Error::Bad("an Exp-Golomb number"));
            }
        }
        let v = (1u64 << zeros) - 1 + u64::from(self.u(zeros)?);
        u32::try_from(v).map_err(|_| Error::Bad("an Exp-Golomb number"))
    }

    /// An unsigned Exp-Golomb number of at most `max`; `what` it is, if not.
    pub fn ue_max(&mut self, max: u32, what: &'static str) -> Result<u32, Error> {
        match self.ue()? {
            v if v <= max => Ok(v),
            _ => Err(Error::Bad(what)),
        }
    }

    /// A signed Exp-Golomb number within `range`; `what` it is, if not.
    pub fn se(&mut self, range: std::ops::RangeInclusive<i32>, what: &'static str) -> Result<i32, Error> {
        let v = i64::from(self.ue()?);
        let v = if v & 1 == 1 { (v + 1) / 2 } else { -(v / 2) };
        match i32::try_from(v) {
            Ok(v) if range.contains(&v) => Ok(v),
            _ => Err(Error::Bad(what)),
        }
    }

    /// The end of a slice segment's header: a 1, then zeros to the next byte. Where in
    /// the unit that byte is. (The 1 means the byte before isn't zero, so this one is
    /// never an emulation prevention byte.)
    pub fn align(&mut self) -> Result<usize, Error> {
        if !self.flag()? {
            return Err(Error::Bad("the end of a slice header"));
        }
        self.left = 0;
        Ok(self.next)
    }
}

/// Bits to hold a number below `n`: Ceil(Log2(n)).
pub fn bits_for(n: u32) -> u32 {
    n.max(1).next_power_of_two().trailing_zeros()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_bits_and_exp_golomb() {
        // 1 010 011 00100 | 00101 ...
        let mut b = Bits::new(&[0b1010_0110, 0b0100_0010, 0b1000_0000]);
        assert_eq!([b.ue(), b.ue(), b.ue(), b.ue(), b.ue()], [Ok(0), Ok(1), Ok(2), Ok(3), Ok(4)]);
        let mut b = Bits::new(&[0b0100_1100, 0b1000_0101]);
        let v: Vec<i32> = (0..3).map(|_| b.se(-9..=9, "x").unwrap()).collect();
        assert_eq!(v, [1, -1, 2]);
        assert_eq!(b.read(), 11);
    }

    #[test]
    fn steps_over_emulation_prevention() {
        let mut b = Bits::new(&[0, 0, 3, 1, 0, 0, 3, 0x80, 9]);
        assert_eq!(b.u(32), Ok(0x0000_0100));
        assert_eq!(b.u(8), Ok(0));
        assert_eq!(b.align(), Ok(8));
        // A 3 after two zeros is only skipped there.
        assert_eq!(Bits::new(&[0, 3, 0]).u(24), Ok(0x000300));
    }

    #[test]
    fn short_and_silly_input_is_an_error() {
        assert_eq!(Bits::new(&[]).u(1), Err(Error::Short));
        assert_eq!(Bits::new(&[0, 0, 3]).u(24), Err(Error::Short));
        assert!(Bits::new(&[0; 12]).ue().is_err());
        assert!(Bits::new(&[0xff, 0]).align().is_ok());
        assert!(Bits::new(&[0]).align().is_err());
    }

    #[test]
    fn sizes() {
        assert_eq!([1, 2, 3, 4, 5, 510, 512, 513].map(bits_for), [0, 1, 2, 2, 3, 9, 9, 10]);
    }
}

/// Building units for tests.
#[cfg(test)]
pub mod write {
    #[derive(Default)]
    pub struct Writer(Vec<bool>);

    impl Writer {
        pub fn u(&mut self, bits: u32, v: u32) -> &mut Self {
            self.0.extend((0..bits).rev().map(|i| v >> i & 1 == 1));
            self
        }

        pub fn ue(&mut self, v: u32) -> &mut Self {
            let len = (v + 1).ilog2();
            self.u(len, 0).u(len + 1, v + 1)
        }

        pub fn se(&mut self, v: i32) -> &mut Self {
            self.ue(if v > 0 { 2 * v as u32 - 1 } else { 2 * v.unsigned_abs() })
        }

        /// Each of `bits` as a flag.
        pub fn flags(&mut self, bits: &[u8]) -> &mut Self {
            self.0.extend(bits.iter().map(|&b| b == 1));
            self
        }

        /// The unit of `kind`, with its closing 1 and emulation prevention.
        pub fn unit(&self, kind: u8) -> Vec<u8> {
            let mut bits = self.0.clone();
            bits.push(true);
            let mut out = vec![kind << 1, 1];
            for byte in bits.chunks(8) {
                let b = byte.iter().enumerate().fold(0, |b, (i, &on)| b | u8::from(on) << (7 - i));
                if out.ends_with(&[0, 0]) && b <= 3 {
                    out.push(3);
                }
                out.push(b);
            }
            out
        }
    }
}
