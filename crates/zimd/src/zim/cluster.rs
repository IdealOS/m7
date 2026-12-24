//! Clusters: blobs of entry data, optionally compressed.
//!
//! Layout checked against libzim's `src/cluster.cpp`:
//!
//! ```text
//! u8  info byte: low 4 bits = compression (0 or 1 = none, 4 = XZ, 5 = Zstd;
//!     2 = zlib and 3 = bzip2 are obsolete), bit 4 (0x10) = extended offsets
//! then, decompressed if needed:
//!   offset table: n offsets of 4 bytes (or 8 when extended)
//!   blob data
//! ```
//!
//! Offsets are measured from the start of the offset table. The first offset
//! is therefore the table's size, which tells you how many offsets there are.
//! Blob `i` spans `offsets[i]..offsets[i + 1]`, so there are `n - 1` blobs.

use std::io::Read;

use super::error::{Error, Result, corrupt};
use super::file::ZimFile;

/// Refuse to decompress a single cluster beyond this (protects against corrupt
/// input). Wikipedia's clusters are 1–2 MB; the largest blob kept whole is the
/// title listing, 4 bytes an article (about 28 MB for all of English).
pub const MAX_DECOMPRESSED: u64 = 128 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    None,
    Xz,
    Zstd,
}

pub fn parse_info(info: u8) -> Result<(Compression, bool)> {
    let compression = match info & 0x0F {
        0 | 1 => Compression::None,
        4 => Compression::Xz,
        5 => Compression::Zstd,
        other => return Err(Error::UnsupportedCompression(other)),
    };
    Ok((compression, info & 0x10 != 0))
}

/// A cluster ready for blob extraction.
///
/// Compressed clusters are decompressed whole (that's how the format works)
/// and cached. Uncompressed clusters can be huge (often all of a file's
/// images), so for those we keep only the offset table and read each blob
/// straight from the file when asked.
#[derive(Debug)]
pub enum Cluster {
    Decompressed { data: Vec<u8>, offsets: Vec<u64> },
    Uncompressed { table_start: u64, offsets: Vec<u64> },
}

impl Cluster {
    /// Reads the cluster that starts at `start`. `end` bounds the compressed bytes.
    pub fn read(file: &ZimFile, start: u64, end: u64) -> Result<Cluster> {
        let mut info = [0u8];
        file.read_exact_at(&mut info, start)?;
        let (compression, extended) = parse_info(info[0])?;
        let table_start = start + 1;

        let data = match compression {
            Compression::None => {
                let offsets = read_offsets_from_file(file, table_start, extended)?;
                let last = *offsets.last().unwrap();
                if table_start + last > file.len() {
                    return Err(corrupt("cluster data runs past the end of the file"));
                }
                return Ok(Cluster::Uncompressed { table_start, offsets });
            }
            Compression::Zstd => unzstd(file.range_reader(table_start, end))?,
            Compression::Xz => unxz(file.range_reader(table_start, end))?,
        };
        Cluster::from_decompressed(data, extended)
    }

    /// Builds a cluster from its decompressed payload (offset table + blobs).
    pub fn from_decompressed(data: Vec<u8>, extended: bool) -> Result<Cluster> {
        let width = if extended { 8 } else { 4 };
        let first = data
            .get(..width)
            .map(|b| read_offset(b, extended))
            .ok_or_else(|| corrupt("cluster is too small"))?;
        let count = check_first_offset(first, width)?;
        let table = data.get(..count * width).ok_or_else(|| corrupt("cluster offset table is truncated"))?;
        let offsets: Vec<u64> = table.chunks_exact(width).map(|b| read_offset(b, extended)).collect();
        check_offsets(&offsets)?;
        if *offsets.last().unwrap() > data.len() as u64 {
            return Err(corrupt("cluster blob offset is past the end of the cluster"));
        }
        Ok(Cluster::Decompressed { data, offsets })
    }

    pub fn blob_count(&self) -> usize {
        self.offsets().len() - 1
    }

    /// Returns blob `n`'s bytes, reading from the file for uncompressed clusters.
    pub fn blob(&self, file: &ZimFile, n: u32) -> Result<Vec<u8>> {
        let (start, end) = self.blob_range(n)?;
        match self {
            Cluster::Decompressed { data, .. } => Ok(data[start as usize..end as usize].to_vec()),
            Cluster::Uncompressed { table_start, .. } => {
                file.read_vec(table_start + start, (end - start) as usize)
            }
        }
    }

    /// Where blob `n` sits in the file, if this cluster is uncompressed.
    /// Lets callers do small positioned reads into a large blob.
    pub fn blob_file_range(&self, n: u32) -> Result<Option<(u64, u64)>> {
        let (start, end) = self.blob_range(n)?;
        Ok(match self {
            Cluster::Uncompressed { table_start, .. } => Some((table_start + start, end - start)),
            Cluster::Decompressed { .. } => None,
        })
    }

    fn blob_range(&self, n: u32) -> Result<(u64, u64)> {
        let offsets = self.offsets();
        let n = n as usize;
        if n + 1 >= offsets.len() {
            return Err(corrupt(format!("blob {n} is out of range")));
        }
        Ok((offsets[n], offsets[n + 1]))
    }

    fn offsets(&self) -> &[u64] {
        match self {
            Cluster::Decompressed { offsets, .. } | Cluster::Uncompressed { offsets, .. } => offsets,
        }
    }
}

fn read_offsets_from_file(file: &ZimFile, table_start: u64, extended: bool) -> Result<Vec<u64>> {
    let width = if extended { 8 } else { 4 };
    let first = if extended { file.read_u64(table_start)? } else { file.read_u32(table_start)? as u64 };
    let count = check_first_offset(first, width)?;
    let table = file.read_vec(table_start, count * width)?;
    let offsets: Vec<u64> = table.chunks_exact(width).map(|b| read_offset(b, extended)).collect();
    check_offsets(&offsets)?;
    Ok(offsets)
}

/// The first offset is the offset table's size. Validates it as libzim does
/// and returns the number of offsets.
fn check_first_offset(first: u64, width: usize) -> Result<usize> {
    let width = width as u64;
    if first != width && first < 2 * width {
        return Err(corrupt("offset of the first blob is too small"));
    }
    if !first.is_multiple_of(width) {
        return Err(corrupt("offset of the first blob is misaligned"));
    }
    if first > MAX_DECOMPRESSED {
        return Err(corrupt("offset of the first blob is too large"));
    }
    Ok((first / width) as usize)
}

fn check_offsets(offsets: &[u64]) -> Result<()> {
    if offsets.windows(2).any(|w| w[1] < w[0]) {
        return Err(corrupt("cluster offsets are not in order"));
    }
    Ok(())
}

fn read_offset(b: &[u8], extended: bool) -> u64 {
    if extended {
        u64::from_le_bytes(b.try_into().unwrap())
    } else {
        u32::from_le_bytes(b.try_into().unwrap()) as u64
    }
}

/// A zstd frame, decompressed (by `ruzstd`, in Rust: a ZIM file is someone
/// else's bytes, so no C decoder reads it).
fn unzstd(reader: impl Read) -> Result<Vec<u8>> {
    let decoder = ruzstd::decoding::StreamingDecoder::new(reader)
        .map_err(|e| corrupt(format!("cluster failed to decompress: {e}")))?;
    read_limited(decoder)
}

/// An XZ stream (older files), decompressed by `lzma-rs`, in Rust.
fn unxz(reader: impl Read) -> Result<Vec<u8>> {
    let mut out = Capped(Vec::new());
    let mut input = std::io::BufReader::new(reader);
    match lzma_rs::xz_decompress(&mut input, &mut out) {
        Ok(()) => Ok(out.0),
        Err(_) if out.0.len() as u64 >= MAX_DECOMPRESSED => {
            Err(corrupt("cluster is too large to decompress"))
        }
        Err(e) => Err(corrupt(format!("cluster failed to decompress: {e}"))),
    }
}

/// A buffer that refuses to grow past [`MAX_DECOMPRESSED`].
struct Capped(Vec<u8>);

impl std::io::Write for Capped {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.0.len() as u64 + buf.len() as u64 > MAX_DECOMPRESSED {
            self.0.resize(MAX_DECOMPRESSED as usize, 0);
            return Err(std::io::Error::other("too large"));
        }
        self.0.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn read_limited(reader: impl Read) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    reader
        .take(MAX_DECOMPRESSED + 1)
        .read_to_end(&mut out)
        .map_err(|e| corrupt(format!("cluster failed to decompress: {e}")))?;
    if out.len() as u64 > MAX_DECOMPRESSED {
        return Err(corrupt("cluster is too large to decompress"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a decompressed cluster payload holding `blobs`.
    fn payload(blobs: &[&[u8]], extended: bool) -> Vec<u8> {
        let width = if extended { 8 } else { 4 };
        let mut offset = ((blobs.len() + 1) * width) as u64;
        let mut out = vec![];
        let push = |v: u64, out: &mut Vec<u8>| {
            if extended { out.extend(v.to_le_bytes()) } else { out.extend((v as u32).to_le_bytes()) }
        };
        push(offset, &mut out);
        for b in blobs {
            offset += b.len() as u64;
            push(offset, &mut out);
        }
        for b in blobs {
            out.extend(*b);
        }
        out
    }

    fn blobs_of(c: &Cluster) -> Vec<Vec<u8>> {
        let Cluster::Decompressed { data, offsets } = c else { panic!() };
        offsets.windows(2).map(|w| data[w[0] as usize..w[1] as usize].to_vec()).collect()
    }

    #[test]
    fn info_byte() {
        assert_eq!(parse_info(0x01).unwrap(), (Compression::None, false));
        assert_eq!(parse_info(0x00).unwrap(), (Compression::None, false));
        assert_eq!(parse_info(0x04).unwrap(), (Compression::Xz, false));
        assert_eq!(parse_info(0x05).unwrap(), (Compression::Zstd, false));
        assert_eq!(parse_info(0x15).unwrap(), (Compression::Zstd, true));
        let err = parse_info(0x02).unwrap_err();
        assert_eq!(err.to_string(), "Unsupported compression type 2");
    }

    #[test]
    fn normal_offsets() {
        let c = Cluster::from_decompressed(payload(&[b"hello", b"", b"world!"], false), false).unwrap();
        assert_eq!(c.blob_count(), 3);
        assert_eq!(blobs_of(&c), [b"hello".to_vec(), vec![], b"world!".to_vec()]);
    }

    #[test]
    fn extended_offsets() {
        let c = Cluster::from_decompressed(payload(&[b"abc", b"defg"], true), true).unwrap();
        assert_eq!(c.blob_count(), 2);
        assert_eq!(blobs_of(&c), [b"abc".to_vec(), b"defg".to_vec()]);
    }

    #[test]
    fn empty_cluster() {
        let c = Cluster::from_decompressed(4u32.to_le_bytes().to_vec(), false).unwrap();
        assert_eq!(c.blob_count(), 0);
    }

    #[test]
    fn rejects_bad_tables() {
        // first offset 0: too small
        assert!(Cluster::from_decompressed(vec![0, 0, 0, 0], false).is_err());
        // first offset 6: misaligned
        assert!(Cluster::from_decompressed(vec![6, 0, 0, 0, 0, 0, 0, 0], false).is_err());
        // offset past the end
        let mut p = payload(&[b"abc"], false);
        p.truncate(p.len() - 1);
        assert!(Cluster::from_decompressed(p, false).is_err());
        // offsets out of order
        let p = [8u32, 4].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert!(Cluster::from_decompressed(p, false).is_err());
    }

    #[test]
    fn decompresses_zstd_and_xz_streams() {
        let raw = payload(&[b"compressed blob"], false);

        let z = ruzstd::encoding::compress_to_vec(&raw[..], ruzstd::encoding::CompressionLevel::Fastest);
        assert_eq!(unzstd(&z[..]).unwrap(), raw);

        let mut x = vec![];
        lzma_rs::xz_compress(&mut &raw[..], &mut x).unwrap();
        assert_eq!(unxz(&x[..]).unwrap(), raw);
    }
}
