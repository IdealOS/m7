//! Directory entries ("dirents").
//!
//! Layout checked against libzim's `DirentReader::initDirent`:
//!
//! ```text
//! u16  mime index   0xFFFF = redirect, 0xFFFE = link target, 0xFFFD = deleted
//! u8   parameter length
//! u8   namespace (ASCII char)
//! u32  revision (unused)
//! then, by kind:
//!   content:              u32 cluster number, u32 blob number
//!   redirect:             u32 target entry index
//!   link target/deleted:  nothing
//! path  \0
//! title \0     (empty title = same as path)
//! parameter bytes (parameter length)
//! ```

use super::error::{Result, corrupt};

pub const REDIRECT: u16 = 0xFFFF;
pub const LINK_TARGET: u16 = 0xFFFE;
pub const DELETED: u16 = 0xFFFD;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirentKind {
    Content {
        mime: u16,
        cluster: u32,
        blob: u32,
    },
    Redirect {
        target: u32,
    },
    /// Link targets and deleted entries: obsolete and carry no data.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirent {
    pub namespace: char,
    pub path: String,
    title: String,
    pub kind: DirentKind,
}

impl Dirent {
    /// Parses a dirent from the start of `buf`.
    ///
    /// Dirents have no length field, so callers read a guess (a few hundred
    /// bytes) and call this. `Ok(None)` means the buffer ended too early and the
    /// caller should retry with more bytes.
    pub fn parse(buf: &[u8]) -> Result<Option<Dirent>> {
        if buf.len() < 8 {
            return Ok(None);
        }
        let mime = u16::from_le_bytes([buf[0], buf[1]]);
        let param_len = buf[2] as usize;
        let namespace = buf[3] as char;

        let (kind, fixed) = match mime {
            REDIRECT => {
                let Some(b) = buf.get(8..12) else {
                    return Ok(None);
                };
                let target = u32::from_le_bytes(b.try_into().unwrap());
                (DirentKind::Redirect { target }, 12)
            }
            LINK_TARGET | DELETED => (DirentKind::Other, 8),
            _ => {
                let Some(b) = buf.get(8..16) else {
                    return Ok(None);
                };
                let cluster = u32::from_le_bytes(b[0..4].try_into().unwrap());
                let blob = u32::from_le_bytes(b[4..8].try_into().unwrap());
                (DirentKind::Content { mime, cluster, blob }, 16)
            }
        };

        let rest = &buf[fixed..];
        let Some(path_end) = rest.iter().position(|&b| b == 0) else {
            return Ok(None);
        };
        let after_path = &rest[path_end + 1..];
        let Some(title_end) = after_path.iter().position(|&b| b == 0) else {
            return Ok(None);
        };
        if after_path.len() < title_end + 1 + param_len {
            return Ok(None);
        }

        Ok(Some(Dirent {
            namespace,
            path: String::from_utf8_lossy(&rest[..path_end]).into_owned(),
            title: String::from_utf8_lossy(&after_path[..title_end]).into_owned(),
            kind,
        }))
    }

    /// The display title. An empty stored title means "same as the path".
    pub fn title(&self) -> &str {
        if self.title.is_empty() { &self.path } else { &self.title }
    }
}

/// Upper bound on a dirent's size, used to stop retrying with bigger buffers.
/// Path and title are unbounded in the spec, but 64 KiB each is far beyond any real file.
pub const MAX_DIRENT_LEN: usize = 16 + 2 * 64 * 1024 + 256;

pub(crate) fn too_long() -> super::error::Error {
    corrupt("directory entry is too long")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn content(ns: u8, path: &str, title: &str) -> Vec<u8> {
        let mut b = vec![];
        b.extend(3u16.to_le_bytes());
        b.push(0);
        b.push(ns);
        b.extend(0u32.to_le_bytes());
        b.extend(7u32.to_le_bytes());
        b.extend(42u32.to_le_bytes());
        b.extend(path.as_bytes());
        b.push(0);
        b.extend(title.as_bytes());
        b.push(0);
        b
    }

    #[test]
    fn parses_content_entry() {
        let d = Dirent::parse(&content(b'C', "Moon", "The Moon")).unwrap().unwrap();
        assert_eq!(d.namespace, 'C');
        assert_eq!(d.path, "Moon");
        assert_eq!(d.title(), "The Moon");
        assert_eq!(d.kind, DirentKind::Content { mime: 3, cluster: 7, blob: 42 });
    }

    #[test]
    fn empty_title_falls_back_to_path() {
        let d = Dirent::parse(&content(b'A', "Earth", "")).unwrap().unwrap();
        assert_eq!(d.title(), "Earth");
    }

    #[test]
    fn parses_redirect_with_parameter() {
        let mut b = vec![];
        b.extend(REDIRECT.to_le_bytes());
        b.push(2); // parameter length
        b.push(b'C');
        b.extend(0u32.to_le_bytes());
        b.extend(99u32.to_le_bytes());
        b.extend(b"Luna\0\0xy");
        let d = Dirent::parse(&b).unwrap().unwrap();
        assert_eq!(d.kind, DirentKind::Redirect { target: 99 });
        assert_eq!(d.path, "Luna");

        // Missing parameter bytes: ask for more.
        assert_eq!(Dirent::parse(&b[..b.len() - 1]).unwrap(), None);
    }

    #[test]
    fn short_buffer_asks_for_more() {
        let b = content(b'C', "A_long_path", "Title");
        for cut in [0, 5, 12, 20, b.len() - 1] {
            assert_eq!(Dirent::parse(&b[..cut]).unwrap(), None, "cut at {cut}");
        }
    }
}
