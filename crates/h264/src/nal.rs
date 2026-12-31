//! The units a stream is made of (7.3.1).

use crate::Error;

pub const SLICE: u8 = 1;
/// A slice in three parts, 2 to 4 (Extended profile).
pub const PARTITION_A: u8 = 2;
pub const PARTITION_C: u8 = 4;
/// A slice of an IDR picture: nothing after it refers to anything before.
pub const IDR: u8 = 5;
pub const SPS: u8 = 7;
pub const PPS: u8 = 8;
pub const END_OF_SEQUENCE: u8 = 10;
pub const END_OF_STREAM: u8 = 11;

/// A unit's first byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub kind: u8,
    /// Whether anything may refer to the picture it's in.
    pub reference: bool,
}

impl Header {
    pub fn of(unit: &[u8]) -> Result<Header, Error> {
        let b = *unit.first().ok_or(Error::Short)?;
        if b & 0x80 != 0 {
            return Err(Error::Bad("a unit's first bit"));
        }
        Ok(Header { kind: b & 0x1f, reference: b >> 5 != 0 })
    }

    pub fn is_slice(self) -> bool {
        matches!(self.kind, SLICE | IDR)
    }

    pub fn is_idr(self) -> bool {
        self.kind == IDR
    }
}
