//! ZIM header (offset 0, little-endian) and the MIME type list.
//!
//! Layout checked against libzim's `src/fileheader.cpp`:
//!
//! | offset | size | field          |
//! |-------:|-----:|----------------|
//! |      0 |    4 | magic number (72173914) |
//! |      4 |    2 | major version (5 or 6) |
//! |      6 |    2 | minor version  |
//! |      8 |   16 | uuid           |
//! |     24 |    4 | entry count    |
//! |     28 |    4 | cluster count  |
//! |     32 |    8 | path pointer list position |
//! |     40 |    8 | title pointer list position (`u64::MAX` = none) |
//! |     48 |    8 | cluster pointer list position |
//! |     56 |    8 | MIME list position (80, or 72 in very old files) |
//! |     64 |    4 | main page entry (`u32::MAX` = none) |
//! |     68 |    4 | layout page (unused) |
//! |     72 |    8 | checksum position (absent when the MIME list starts at 72) |

use super::error::{Error, Result, corrupt};

pub const MAGIC: u32 = 72_173_914;
pub const SIZE: usize = 80;
const NO_TITLE_LIST: u64 = u64::MAX;
const NO_PAGE: u32 = u32::MAX;
/// The MIME list is tiny in practice; refuse to read more than this.
const MAX_MIME_LIST: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub major_version: u16,
    pub minor_version: u16,
    pub uuid: [u8; 16],
    pub entry_count: u32,
    pub cluster_count: u32,
    pub path_ptr_pos: u64,
    /// `None` in newer files that only have the `X/listing/titleOrdered/v1` index.
    pub title_ptr_pos: Option<u64>,
    pub cluster_ptr_pos: u64,
    pub mime_list_pos: u64,
    pub main_page: Option<u32>,
    pub checksum_pos: Option<u64>,
}

impl Header {
    /// Parses the header from the first bytes of a file (at most [`SIZE`] are used).
    pub fn parse(bytes: &[u8]) -> Result<Header> {
        if bytes.len() < 4 || u32_at(bytes, 0) != MAGIC {
            return Err(Error::NotZim);
        }
        if bytes.len() < 72 {
            return Err(Error::Truncated(bytes.len() as u64));
        }
        let major_version = u16::from_le_bytes([bytes[4], bytes[5]]);
        let minor_version = u16::from_le_bytes([bytes[6], bytes[7]]);
        if major_version != 5 && major_version != 6 {
            return Err(Error::UnsupportedVersion(major_version, minor_version));
        }

        let mime_list_pos = u64_at(bytes, 56);
        // Files whose MIME list starts at 72 predate the checksum field.
        let checksum_pos = if mime_list_pos >= SIZE as u64 {
            if bytes.len() < SIZE {
                return Err(Error::Truncated(bytes.len() as u64));
            }
            Some(u64_at(bytes, 72)).filter(|&p| p != 0)
        } else {
            None
        };

        let title_ptr_pos = u64_at(bytes, 40);
        let main_page = u32_at(bytes, 64);

        Ok(Header {
            major_version,
            minor_version,
            uuid: bytes[8..24].try_into().unwrap(),
            entry_count: u32_at(bytes, 24),
            cluster_count: u32_at(bytes, 28),
            path_ptr_pos: u64_at(bytes, 32),
            title_ptr_pos: (title_ptr_pos != NO_TITLE_LIST).then_some(title_ptr_pos),
            cluster_ptr_pos: u64_at(bytes, 48),
            mime_list_pos,
            main_page: (main_page != NO_PAGE).then_some(main_page),
            checksum_pos,
        })
    }

    /// Checks that every section the header points to fits in a file of `file_len` bytes.
    /// Mirrors libzim's `sanity_check` and `quickCheckForCorruptFile`.
    pub fn validate(&self, file_len: u64) -> Result<()> {
        if self.mime_list_pos != SIZE as u64 && self.mime_list_pos != 72 {
            return Err(corrupt("MIME list position must be 80"));
        }
        if (self.entry_count == 0) != (self.cluster_count == 0) {
            return Err(corrupt("entry and cluster counts disagree"));
        }
        if self.cluster_count > self.entry_count {
            return Err(corrupt("more clusters than entries"));
        }
        let fits = |pos: u64, elem: u64, count: u32| {
            pos >= self.mime_list_pos
                && pos.checked_add(elem * count as u64).is_some_and(|end| end <= file_len)
        };
        if !fits(self.path_ptr_pos, 8, self.entry_count) {
            return Err(corrupt("path pointer list is out of bounds"));
        }
        if !fits(self.cluster_ptr_pos, 8, self.cluster_count) {
            return Err(corrupt("cluster pointer list is out of bounds"));
        }
        if let Some(pos) = self.title_ptr_pos
            && !fits(pos, 4, self.entry_count)
        {
            return Err(corrupt("title pointer list is out of bounds"));
        }
        if let Some(main) = self.main_page
            && main >= self.entry_count
        {
            return Err(corrupt("main page index is out of range"));
        }
        if let Some(pos) = self.checksum_pos {
            if pos < self.mime_list_pos {
                return Err(corrupt("checksum position is before the MIME list"));
            }
            // The 16-byte MD5 checksum is the last thing in the file.
            if pos.checked_add(16) != Some(file_len) {
                return Err(Error::Truncated(file_len));
            }
        }
        Ok(())
    }

    /// Files from minor version 1 on keep all content in `C/` (the "new namespace scheme").
    pub fn uses_new_namespace_scheme(&self) -> bool {
        self.major_version >= 6 && self.minor_version >= 1
    }

    pub fn uuid_hex(&self) -> String {
        self.uuid.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Where the MIME list must end at the latest: the next section after it.
    pub fn mime_list_max_len(&self, file_len: u64) -> usize {
        let next = [Some(self.path_ptr_pos), self.title_ptr_pos, Some(self.cluster_ptr_pos), Some(file_len)]
            .into_iter()
            .flatten()
            .filter(|&p| p > self.mime_list_pos)
            .min()
            .unwrap_or(file_len);
        (next - self.mime_list_pos).min(MAX_MIME_LIST) as usize
    }
}

/// Parses the MIME list: null-terminated strings, ending with an empty string.
pub fn parse_mime_list(bytes: &[u8]) -> Result<Vec<String>> {
    let mut mimes = Vec::new();
    let mut rest = bytes;
    loop {
        let end = rest.iter().position(|&b| b == 0).ok_or_else(|| corrupt("MIME list is not terminated"))?;
        if end == 0 {
            return Ok(mimes);
        }
        mimes.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        rest = &rest[end + 1..];
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut b = vec![0u8; SIZE];
        b[0..4].copy_from_slice(&MAGIC.to_le_bytes());
        b[4..6].copy_from_slice(&6u16.to_le_bytes());
        b[6..8].copy_from_slice(&1u16.to_le_bytes());
        b[8..24].copy_from_slice(&[0xab; 16]);
        b[24..28].copy_from_slice(&10u32.to_le_bytes());
        b[28..32].copy_from_slice(&2u32.to_le_bytes());
        b[32..40].copy_from_slice(&100u64.to_le_bytes());
        b[40..48].copy_from_slice(&u64::MAX.to_le_bytes());
        b[48..56].copy_from_slice(&180u64.to_le_bytes());
        b[56..64].copy_from_slice(&80u64.to_le_bytes());
        b[64..68].copy_from_slice(&3u32.to_le_bytes());
        b[68..72].copy_from_slice(&u32::MAX.to_le_bytes());
        b[72..80].copy_from_slice(&500u64.to_le_bytes());
        b
    }

    #[test]
    fn parses_fields() {
        let h = Header::parse(&sample()).unwrap();
        assert_eq!((h.major_version, h.minor_version), (6, 1));
        assert_eq!(h.entry_count, 10);
        assert_eq!(h.cluster_count, 2);
        assert_eq!(h.path_ptr_pos, 100);
        assert_eq!(h.title_ptr_pos, None);
        assert_eq!(h.cluster_ptr_pos, 180);
        assert_eq!(h.main_page, Some(3));
        assert_eq!(h.checksum_pos, Some(500));
        assert!(h.uses_new_namespace_scheme());
        assert_eq!(h.uuid_hex(), "ab".repeat(16));
        h.validate(516).unwrap();
    }

    #[test]
    fn rejects_bad_magic_and_version() {
        let mut b = sample();
        b[0] = 0;
        assert!(matches!(Header::parse(&b), Err(Error::NotZim)));
        assert!(matches!(Header::parse(b"PK\x03\x04"), Err(Error::NotZim)));

        let mut b = sample();
        b[4..6].copy_from_slice(&7u16.to_le_bytes());
        assert!(matches!(Header::parse(&b), Err(Error::UnsupportedVersion(7, 1))));
    }

    #[test]
    fn validate_detects_truncation_and_bad_pointers() {
        let h = Header::parse(&sample()).unwrap();
        assert!(matches!(h.validate(400), Err(Error::Truncated(_))));

        let mut b = sample();
        b[48..56].copy_from_slice(&10_000u64.to_le_bytes());
        let h = Header::parse(&b).unwrap();
        assert!(matches!(h.validate(516), Err(Error::Corrupt(_))));
    }

    #[test]
    fn old_scheme_detection() {
        let mut b = sample();
        b[4..6].copy_from_slice(&5u16.to_le_bytes());
        b[6..8].copy_from_slice(&0u16.to_le_bytes());
        assert!(!Header::parse(&b).unwrap().uses_new_namespace_scheme());
    }

    #[test]
    fn mime_list() {
        let list = parse_mime_list(b"text/html\0image/png\0\0garbage").unwrap();
        assert_eq!(list, ["text/html", "image/png"]);
        assert!(parse_mime_list(b"text/html\0image/png").is_err());
    }
}
