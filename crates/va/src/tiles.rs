//! Reading a frame in Intel's Y tiles (`I915_FORMAT_MOD_Y_TILED`) with the CPU.
//!
//! A tile is 4 KiB: 128 bytes across and 32 rows. In it, columns 16 bytes wide follow
//! each other, each with all of its rows. Tiles follow each other along a row of them.

/// Where byte `x` of row `y` of a plane is, from the plane's start. `stride` is the bytes
/// across all of its tiles.
pub fn at(stride: usize, x: usize, y: usize) -> usize {
    let (column, row) = (x / 128, y / 32);
    row * stride * 32 + column * 4096 + x % 128 / 16 * 512 + y % 32 * 16 + x % 16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_has_its_own_place() {
        assert_eq!(at(256, 0, 1), 16, "the next row is 16 bytes on");
        assert_eq!(at(256, 16, 0), 512, "the next column of 16 after 32 rows");
        assert_eq!((at(256, 128, 0), at(256, 0, 32)), (4096, 8192), "tiles, along then down");
        let mut all: Vec<usize> = (0..64).flat_map(|y| (0..256).map(move |x| at(256, x, y))).collect();
        all.sort_unstable();
        assert!(all.into_iter().eq(0..256 * 64));
    }
}
