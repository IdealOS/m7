//! Reading untrusted files outside importd: what `import-reader` does, and how
//! importd talks to it.
//!
//! importd runs as root, so it never decodes a music file or a picture itself.
//! Per import it starts `import-reader` in the tightest sandbox (see the
//! `sandbox` crate): its own Unix user, no network, no file it may open, nowhere
//! to write, limited memory. For each file importd opens the file and passes the
//! descriptor over a socket pair; the reader answers with what it found. A
//! reader that dies, hangs or answers nonsense fails that one file, and importd
//! starts another for the rest.
//!
//! On the wire, importd sends one message per file: a byte saying what to read
//! (`a` music, `i` a picture, `p` a PDF, `w` a Word file, `x` an Excel file) and the file's extension, with the
//! descriptor attached. Or, to list a computer's shares, `s` and JSON saying who to sign in
//! as ([`ShareLogin`]), with a TCP connection to the computer attached: the
//! reader speaks SMB on it (see [`crate::smb`]), since what a computer sends is
//! as untrusted as a file. The reader answers with a little-endian `u32` length, that many
//! bytes of JSON (a [`Reply`]), then `artwork` bytes of cover art (a PDF's
//! thumbnail), then `text` bytes of a PDF's page text (a Word or Excel file's document, as
//! JSON), then `display` bytes of a picture's display copy (a Word file's pictures). importd trusts none of it:
//! [`check`] bounds every field.
//!
//! A PDF is read with the `pdf` crate (hayro), which has no memory limit of its
//! own; the reader's [`READER_MEMORY`] is what makes a hostile PDF fail alone.
//!
//! A picture's answer is its size and what its EXIF says (see [`crate::photo`]),
//! with a JPEG thumbnail of a JPEG or PNG ([`crate::thumb`]) as the artwork. A
//! WebP or GIF, which the compositor can't show, is converted too
//! ([`crate::convert`]): a JPEG or PNG display copy follows, and the thumbnail
//! is made from it. So is a HEIC, where the system has libheif
//! ([`crate::heif`]); where it hasn't, a HEIC gets neither, as before.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::audio::{self, Artwork, Tags};
use crate::convert;
use crate::heif::Heif;
use crate::kinds::{HEAD_BYTES, image_size};
use crate::photo::{self, LocalTime};
use crate::smb::{self, ShareInfo};
use crate::thumb;

/// What to read from a file.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ask {
    /// A music file's tags, length and cover.
    Audio,
    /// A picture's width and height, its EXIF and a thumbnail.
    Image,
    /// What a PDF says about itself, its outline, its pages' text and a thumbnail.
    Pdf,
    /// A Word file as one of Writer's documents.
    Word,
    /// An Excel file as one of Sheets' spreadsheets.
    Excel,
}

impl Ask {
    fn byte(self) -> u8 {
        match self {
            Ask::Audio => b'a',
            Ask::Image => b'i',
            Ask::Pdf => b'p',
            Ask::Word => b'w',
            Ask::Excel => b'x',
        }
    }
}

/// Who the reader signs in to a computer as, to list its shares.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShareLogin {
    pub host: String,
    pub user: String,
    pub password: String,
}

/// The longest message importd sends the reader.
pub const MAX_MESSAGE: usize = 4096;
/// The most shares importd takes from a list, and the longest name and comment.
pub const MAX_SHARES: usize = 256;
pub const MAX_SHARE_NAME: usize = 80;
pub const MAX_SHARE_COMMENT: usize = 256;

/// What the reader found in a file, before importd checks it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Tags>,
    /// A picture's width and height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<[u32; 2]>,
    /// How many bytes of cover art follow, and their MIME type.
    #[serde(default)]
    pub artwork: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork_mime: Option<String>,
    /// A computer's shares.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shares: Option<Vec<ShareInfo>>,
    /// What a PDF says; its thumbnail is the artwork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pdf: Option<PdfReply>,
    /// What a photo says; its thumbnail is the artwork.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<PhotoReply>,
    /// What a Word file is; its document is the text, and its pictures the display copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub word: Option<WordReply>,
    /// Whether it's an Excel file, whose sheets are the text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub excel: bool,
    /// How many bytes of a PDF's page text follow the artwork.
    #[serde(default)]
    pub text: u32,
    /// How many bytes of a picture's display copy (a JPEG or PNG) follow the text.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub display: u32,
    /// Why nothing could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What the reader found in a PDF, before importd checks it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PdfReply {
    /// It needs a password, so nothing else could be read.
    #[serde(default)]
    pub locked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keywords: Option<String>,
    /// Milliseconds since the Unix epoch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
    #[serde(default)]
    pub pages: u32,
    /// The first page's width and height in points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_size: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outline: Vec<OutlineEntry>,
    /// The bytes of text of the first pages, in order, which follow the reply.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub page_text: Vec<u32>,
}

/// What the reader found in a Word file, before importd checks it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WordReply {
    /// How many bytes each picture is, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<u32>,
}

/// What the reader found in a photo's EXIF, before importd checks it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PhotoReply {
    /// The wall-clock time it was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken: Option<LocalTime>,
    /// Minutes ahead of UTC, where the camera wrote it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
    /// Latitude and longitude, in degrees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub location: Option<[f64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orientation: Option<u16>,
    /// Why a JPEG or PNG has no thumbnail.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_thumb: Option<String>,
    /// A JPEG or PNG small enough to be its own thumbnail, so none was made;
    /// or, for a picture converted, a display copy small enough to be its own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub own_thumb: bool,
    /// Why a WebP or GIF has no display copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_display: Option<String>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One entry of a PDF's outline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutlineEntry {
    pub title: String,
    /// From 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<u32>,
    pub depth: u32,
}

/// The longest reply header importd reads (a PDF's outline can be long).
pub const MAX_HEADER: u32 = 1024 * 1024;
/// The largest cover importd takes.
pub const MAX_ARTWORK: u32 = 16 * 1024 * 1024;
/// The largest display copy importd takes: a 32 MP PNG of noise, at worst.
pub const MAX_DISPLAY: u32 = 160 * 1024 * 1024;
/// The longest a tag may be, in characters; longer ones are cut.
pub const MAX_TAG_CHARS: usize = 512;
/// How long the reader gets for one file.
pub const PER_FILE: Duration = Duration::from_secs(30);
/// The Unix user the reader runs as (when importd is root): one nothing else
/// uses, which owns no files and can't log in.
pub const READER_USER: u32 = 61_000;
/// How much memory the reader may map. Spike H: real PDFs peaked at 47–157 MB on
/// a Pi 4 (230–280 MB on x86), while hostile ones ask for gigabytes.
pub const READER_MEMORY: u64 = 384 * 1024 * 1024;

/// The largest PDF the reader reads (it holds the whole file).
pub const MAX_PDF_BYTES: u64 = 128 * 1024 * 1024;
/// How many pages' text is read from a PDF, and how much text in all and per page.
pub const MAX_PDF_TEXT_PAGES: usize = 2_000;
pub const MAX_PDF_TEXT: u32 = 4 * 1024 * 1024;
pub const MAX_PAGE_TEXT: usize = 64 * 1024;
/// How long reading a PDF's text may take; pages after that have none.
pub const PDF_TEXT_TIME: Duration = Duration::from_secs(15);
/// The most outline entries kept, the longest title and the deepest level.
pub const MAX_OUTLINE: usize = 500;
pub const MAX_OUTLINE_TITLE: usize = 200;
pub const MAX_OUTLINE_DEPTH: u32 = 16;
/// The most pages a PDF is believed to have, and its largest side in points
/// (PDF's own limit, 200 inches).
pub const MAX_PDF_PAGES: u32 = 100_000;
pub const MAX_PAGE_SIDE: f32 = 14_400.0;
/// A PDF thumbnail's height in pixels.
pub const THUMBNAIL_HEIGHT: u32 = 256;
/// The largest picture the reader reads whole, for its EXIF and thumbnail; a
/// larger one gives its size and what EXIF is in its first [`HEAD_BYTES`].
pub const MAX_PHOTO_BYTES: u64 = 64 * 1024 * 1024;
/// The largest photo thumbnail importd takes (Spike J's are 13–19 KB).
pub const MAX_THUMB_BYTES: usize = 2 * 1024 * 1024;
/// The largest picture that may be its own thumbnail ([`thumb::small_enough`]),
/// in bytes: a 256 x 256 PNG with transparency, stored uncompressed, is 256 KB,
/// so a file bigger than this holds more than its pixels, and gets a thumbnail.
pub const MAX_OWN_THUMB_BYTES: u64 = 256 * 1024;
/// The longest camera name kept, in characters.
pub const MAX_CAMERA: usize = 100;

/// What a checked reply says about a file.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub tags: Tags,
    pub size: Option<(u32, u32)>,
    pub pdf: Option<PdfFound>,
    pub photo: Option<PhotoFound>,
    /// A Word file's document, with its pictures.
    pub word: Option<docx::Writing>,
    /// An Excel file's sheets.
    pub excel: Option<xlsx::Workbook>,
    /// Why the reader could read nothing (the file is still imported, by its name).
    pub problem: Option<String>,
}

/// What a checked reply says about a PDF.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PdfFound {
    pub locked: bool,
    pub title: Option<String>,
    pub author: Option<String>,
    pub subject: Option<String>,
    pub keywords: Option<String>,
    pub created: Option<i64>,
    pub modified: Option<i64>,
    /// None when the reader couldn't tell (a locked PDF).
    pub pages: Option<u32>,
    pub page_size: Option<(f32, f32)>,
    pub outline: Vec<OutlineEntry>,
    /// The text of pages 1, 2, … as far as it was read; a page may have none.
    pub text: Vec<String>,
    /// The first page as a PNG.
    pub thumbnail: Option<Vec<u8>>,
}

/// What a checked reply says about a photo.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PhotoFound {
    pub taken: Option<LocalTime>,
    pub offset: Option<i32>,
    pub camera: Option<String>,
    /// Latitude and longitude, in degrees.
    pub location: Option<(f64, f64)>,
    /// 1 to 8, as EXIF numbers them.
    pub orientation: Option<u16>,
    /// A JPEG, upright.
    pub thumbnail: Option<Vec<u8>>,
    pub no_thumb: Option<String>,
    /// The reader says the picture (or its display copy) can be its own
    /// thumbnail (importd checks its size again before it believes it).
    pub own_thumb: bool,
    /// A JPEG or PNG to show in place of a WebP, GIF or HEIC, upright.
    pub display: Option<Vec<u8>>,
    pub no_display: Option<String>,
}

/// Bound everything in `reply` (and its `artwork` and `text`), which came from a
/// process that may be in a bad file's hands: tags cut to [`MAX_TAG_CHARS`],
/// numbers kept only when plausible, cover art only with a picture type.
pub fn check(reply: Reply, artwork: Vec<u8>, text: Vec<u8>, display: Vec<u8>) -> Found {
    if let Some(e) = reply.error {
        return Found {
            problem: Some(e.chars().filter(|c| !c.is_control()).take(200).collect()),
            ..Found::default()
        };
    }
    if let Some(pdf) = reply.pdf {
        return Found { pdf: Some(check_pdf(pdf, artwork, text)), ..Found::default() };
    }
    if let Some(word) = reply.word {
        return match check_word(&word, &text, &display) {
            Some(w) => Found { word: Some(w), ..Found::default() },
            None => Found { problem: Some("import-reader read it wrongly".into()), ..Found::default() },
        };
    }
    if reply.excel {
        return match check_excel(&text) {
            Some(s) => Found { excel: Some(s), ..Found::default() },
            None => Found { problem: Some("import-reader read it wrongly".into()), ..Found::default() },
        };
    }
    let size = reply
        .size
        .map(|[w, h]| (w, h))
        .filter(|&(w, h)| (1..=1_000_000).contains(&w) && (1..=1_000_000).contains(&h));
    if let Some(photo) = reply.photo {
        return Found { size, photo: Some(check_photo(photo, artwork, display)), ..Found::default() };
    }
    let mut tags = reply.tags.unwrap_or_default();
    for t in [&mut tags.title, &mut tags.artist, &mut tags.album, &mut tags.album_artist, &mut tags.genre] {
        *t = t.take().map(|s| s.chars().filter(|c| !c.is_control()).take(MAX_TAG_CHARS).collect());
        if t.as_deref().is_some_and(|s| s.trim().is_empty()) {
            *t = None;
        }
    }
    tags.track = tags.track.filter(|n| (1..=9999).contains(n));
    tags.disc = tags.disc.filter(|n| (1..=999).contains(n));
    tags.year = tags.year.filter(|y| (1..=9999).contains(y));
    tags.duration = tags.duration.filter(|d| d.is_finite() && *d > 0.0 && *d < 1_000_000.0);
    for g in [&mut tags.track_gain, &mut tags.album_gain] {
        *g = g.filter(|v| v.is_finite() && (-64.0..=64.0).contains(v));
    }
    for p in [&mut tags.track_peak, &mut tags.album_peak] {
        *p = p.filter(|v| v.is_finite() && *v > 0.0 && *v <= 100.0);
    }
    let picture = ["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp", "image/tiff"];
    tags.artwork = match reply.artwork_mime {
        Some(m) if !artwork.is_empty() && picture.contains(&m.as_str()) => {
            Some(Artwork { bytes: artwork, mime: Some(m) })
        }
        _ => None,
    };
    Found { tags, size, ..Found::default() }
}

/// Bound what the reader says about a photo: a real day and time, an offset
/// within UTC±14:00, a position on the Earth (not 0°, 0°, which is what a
/// camera without a fix can write), an EXIF orientation, a thumbnail only if
/// it's a JPEG of a sensible size, and a display copy only if it's a JPEG or PNG.
fn check_photo(p: PhotoReply, artwork: Vec<u8>, display: Vec<u8>) -> PhotoFound {
    let on_earth = |&(lat, lon): &(f64, f64)| {
        lat.is_finite()
            && lon.is_finite()
            && lat.abs() <= 90.0
            && lon.abs() <= 180.0
            && (lat, lon) != (0.0, 0.0)
    };
    PhotoFound {
        taken: p.taken.filter(LocalTime::valid),
        offset: p.offset.filter(|o| o.abs() <= photo::MAX_OFFSET),
        camera: clean(p.camera, MAX_CAMERA),
        location: p.location.map(|[lat, lon]| (lat, lon)).filter(on_earth),
        orientation: p.orientation.filter(|o| (1..=8).contains(o)),
        thumbnail: Some(artwork).filter(|a| a.len() <= MAX_THUMB_BYTES && a.starts_with(&[0xff, 0xd8, 0xff])),
        no_thumb: clean(p.no_thumb, 200),
        own_thumb: p.own_thumb,
        display: Some(display).filter(|d| crate::thumb::Format::of(d).is_some()),
        no_display: clean(p.no_display, 200),
    }
}

/// A line of text from the reader: no control characters, trimmed, at most
/// `max` characters; None if nothing's left.
fn clean(s: Option<String>, max: usize) -> Option<String> {
    let s: String = s?.chars().filter(|c| !c.is_control()).collect();
    let s: String = s.trim().chars().take(max).collect();
    let s = s.trim_end();
    (!s.is_empty()).then(|| s.to_owned())
}

/// Bound what the reader says about a PDF: text fields as tags are, dates from
/// year 1 to 9999, pages and sizes plausible, outline entries on pages that
/// exist, page text only if its lengths add up, and the thumbnail only if it's a
/// PNG.
fn check_pdf(r: PdfReply, artwork: Vec<u8>, text: Vec<u8>) -> PdfFound {
    if r.locked {
        return PdfFound { locked: true, ..PdfFound::default() };
    }
    const DATES: std::ops::RangeInclusive<i64> = -62_135_596_800_000..=253_402_300_799_999;
    let pages = Some(r.pages).filter(|n| (1..=MAX_PDF_PAGES).contains(n));
    let page_size = r
        .page_size
        .map(|[w, h]| (w, h))
        .filter(|&(w, h)| [w, h].iter().all(|v| v.is_finite() && (1.0..=MAX_PAGE_SIDE).contains(v)));
    let outline = r
        .outline
        .into_iter()
        .take(MAX_OUTLINE)
        .filter_map(|e| {
            Some(OutlineEntry {
                title: clean(Some(e.title), MAX_OUTLINE_TITLE)?,
                page: e.page.filter(|p| *p >= 1 && pages.is_some_and(|n| *p <= n)),
                depth: e.depth.min(MAX_OUTLINE_DEPTH),
            })
        })
        .collect();
    // Page text: only if there are no more lengths than pages, and they add up
    // to the bytes sent. Newlines stay; other control characters go.
    let lengths = &r.page_text;
    let fits = lengths.len() <= MAX_PDF_TEXT_PAGES
        && pages.is_some_and(|n| lengths.len() <= n as usize)
        && lengths.iter().map(|&l| l as u64).sum::<u64>() == text.len() as u64;
    let mut pages_text = Vec::new();
    if fits {
        let mut at = 0;
        for &l in lengths {
            let chunk = String::from_utf8_lossy(&text[at..at + l as usize]);
            at += l as usize;
            let mut t: String = chunk.chars().filter(|&c| c == '\n' || !c.is_control()).collect();
            if t.len() > MAX_PAGE_TEXT {
                let mut cut = MAX_PAGE_TEXT;
                while !t.is_char_boundary(cut) {
                    cut -= 1;
                }
                t.truncate(cut);
            }
            pages_text.push(t);
        }
    }
    let thumbnail = Some(artwork).filter(|a| a.starts_with(b"\x89PNG\r\n\x1a\n"));
    PdfFound {
        locked: false,
        title: clean(r.title, MAX_TAG_CHARS),
        author: clean(r.author, MAX_TAG_CHARS),
        subject: clean(r.subject, MAX_TAG_CHARS),
        keywords: clean(r.keywords, MAX_TAG_CHARS),
        created: r.created.filter(|d| DATES.contains(d)),
        modified: r.modified.filter(|d| DATES.contains(d)),
        pages,
        page_size,
        outline,
        text: pages_text,
        thumbnail,
    }
}

/// The document the reader made of a Word file, if it's one: only the fields one has, no
/// longer than Writer keeps, with pictures that are PNGs or JPEGs and add up to the bytes
/// sent. Writer checks what each field says, as it does for every document it opens.
fn check_word(r: &WordReply, text: &[u8], pictures: &[u8]) -> Option<docx::Writing> {
    let mut w: docx::Writing = serde_json::from_slice(text).ok()?;
    let mut rest = pictures;
    for &len in &r.pictures {
        let (one, after) = rest.split_at_checked(len as usize)?;
        w.images.push(docx::Image::of(one.to_vec())?);
        rest = after;
    }
    w.title = clean(w.title, MAX_TAG_CHARS);
    let tidy = |s: String| clean(Some(s), MAX_CAMERA);
    w.left_out = w.left_out.into_iter().take(50).filter_map(|(k, n)| Some((tidy(k)?, n))).collect();
    w.fonts = w.fonts.into_iter().take(50).filter_map(|(k, v)| Some((tidy(k)?, tidy(v)?))).collect();
    let blobs = vec!["0".repeat(64); w.images.len()];
    let long = serde_json::to_vec(&w.data(&blobs)).ok()?.len() > docx::MAX_DATA + 20_000;
    (rest.is_empty() && !long).then_some(w)
}

/// The workbook the reader made of an Excel file, if it's one: only the fields one has, and no
/// longer than Sheets keeps. Sheets checks what each cell says.
fn check_excel(text: &[u8]) -> Option<xlsx::Workbook> {
    let mut b: xlsx::Workbook = serde_json::from_slice(text).ok()?;
    for s in &mut b.sheets {
        s.name = clean(Some(std::mem::take(&mut s.name)), MAX_TAG_CHARS).unwrap_or_default();
    }
    let tidy = |k: String| clean(Some(k), MAX_CAMERA);
    b.left_out = b.left_out.into_iter().take(50).filter_map(|(k, n)| Some((tidy(k)?, n))).collect();
    let long = serde_json::to_vec(&b).ok()?.len() > xlsx::MAX_DATA + 20_000;
    (!b.sheets.is_empty() && !long).then_some(b)
}

/// Keep the shares in a list from the reader whose names could be a share's
/// (no control characters or slashes, not too long), by name, at most
/// [`MAX_SHARES`]; comments cut to [`MAX_SHARE_COMMENT`] characters.
pub fn check_shares(shares: Vec<ShareInfo>) -> Vec<ShareInfo> {
    let mut kept: Vec<ShareInfo> = shares
        .into_iter()
        .filter(|s| {
            !s.name.trim().is_empty()
                && s.name.chars().count() <= MAX_SHARE_NAME
                && !s.name.chars().any(|c| c.is_control() || c == '/' || c == '\\')
        })
        .map(|s| ShareInfo {
            comment: s.comment.chars().filter(|c| !c.is_control()).take(MAX_SHARE_COMMENT).collect(),
            name: s.name,
        })
        .collect();
    kept.sort_by_key(|s| s.name.to_lowercase());
    kept.dedup_by(|a, b| a.name == b.name);
    kept.truncate(MAX_SHARES);
    kept
}

/// The reader's side of a share list: sign in as `request` (a [`ShareLogin`],
/// as JSON) on `stream` and list the computer's shares.
pub fn answer_shares(request: &[u8], stream: std::net::TcpStream) -> Reply {
    let failed = |e: String| Reply { error: Some(e), ..Reply::default() };
    let login: ShareLogin = match serde_json::from_slice(request) {
        Ok(l) => l,
        Err(e) => return failed(format!("a bad request: {e}")),
    };
    match smb::list_shares(stream, &login.host, &login.user, &login.password) {
        Ok(mut shares) => {
            shares.truncate(MAX_SHARES);
            Reply { shares: Some(shares), ..Reply::default() }
        }
        Err(e) => failed(e),
    }
}

/// Send `bytes` on `sock` with descriptor `fd` attached.
pub fn send_fd(sock: &UnixStream, bytes: &[u8], fd: BorrowedFd) -> io::Result<()> {
    let raw = fd.as_raw_fd();
    let mut iov = libc::iovec { iov_base: bytes.as_ptr() as *mut _, iov_len: bytes.len() };
    // SAFETY: CMSG_SPACE only computes a size.
    let space = unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: msghdr is plain data; the zeroed fields are filled in below.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr() as *mut _;
    msg.msg_controllen = space as _;
    // SAFETY: the control buffer has room for one header and one descriptor.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<i32>() as u32) as _;
        std::ptr::write_unaligned(libc::CMSG_DATA(cmsg) as *mut i32, raw);
    }
    // SAFETY: sendmsg(2) with buffers that outlive the call.
    let n = unsafe { libc::sendmsg(sock.as_raw_fd(), &msg, 0) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if n as usize != bytes.len() {
        return Err(io::Error::other("a short send"));
    }
    Ok(())
}

/// Receive a message into `buf` and the descriptor sent with it. None when the
/// other end has closed.
pub fn recv_fd(sock: &UnixStream, buf: &mut [u8]) -> io::Result<Option<(usize, OwnedFd)>> {
    let mut iov = libc::iovec { iov_base: buf.as_mut_ptr() as *mut _, iov_len: buf.len() };
    // SAFETY: as in send_fd.
    let space = unsafe { libc::CMSG_SPACE(size_of::<i32>() as u32) } as usize;
    let mut control = vec![0u8; space];
    // SAFETY: as in send_fd.
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = control.as_mut_ptr() as *mut _;
    msg.msg_controllen = space as _;
    // SAFETY: recvmsg(2) into buffers that outlive the call.
    let n = unsafe { libc::recvmsg(sock.as_raw_fd(), &mut msg, 0) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    if n == 0 {
        return Ok(None);
    }
    // SAFETY: walking the control messages the kernel just wrote.
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if !cmsg.is_null() && (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS
        {
            let fd = std::ptr::read_unaligned(libc::CMSG_DATA(cmsg) as *const i32);
            return Ok(Some((n as usize, OwnedFd::from_raw_fd(fd))));
        }
    }
    Err(io::Error::other("a message without a file"))
}

/// The reader's side: answer one request, `message` (what to read and the
/// file's extension), about `file`: the reply, and the bytes that follow it (its
/// artwork, then its text).
pub fn answer(message: &[u8], file: &mut std::fs::File) -> (Reply, Vec<u8>) {
    let ext = std::str::from_utf8(message.get(1..).unwrap_or_default()).unwrap_or_default();
    let failed = |e: String| (Reply { error: Some(e), ..Reply::default() }, Vec::new());
    if let Err(e) = file.seek(SeekFrom::Start(0)) {
        return failed(e.to_string());
    }
    match message.first() {
        Some(b'a') => match audio::read(file, ext) {
            Ok(mut tags) => {
                let art = tags.artwork.take().filter(|a| a.bytes.len() <= MAX_ARTWORK as usize);
                let reply = Reply {
                    artwork: art.as_ref().map_or(0, |a| a.bytes.len() as u32),
                    artwork_mime: art.as_ref().and_then(|a| a.mime.clone()),
                    tags: Some(tags),
                    ..Reply::default()
                };
                (reply, art.map(|a| a.bytes).unwrap_or_default())
            }
            Err(e) => failed(e),
        },
        Some(b'i') => answer_image(file, ext, Heif::system),
        Some(b'p') => answer_pdf(file),
        Some(b'w') => answer_word(file),
        Some(b'x') => answer_excel(file),
        _ => failed("nothing to read".into()),
    }
}

/// Read a picture: its size, its EXIF and, for a JPEG or PNG, a thumbnail. A
/// thumbnail that can't be made (a picture too big for one, or broken past its
/// header) leaves the rest; HEIC's orientation is left out, since libheif turns
/// it upright as it decodes and its EXIF says the same again. A WebP, GIF or
/// (with libheif, which `heif` finds) HEIC is converted for showing.
fn answer_image(
    file: &mut std::fs::File,
    ext: &str,
    heif: fn() -> Option<&'static Heif>,
) -> (Reply, Vec<u8>) {
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let whole = len <= MAX_PHOTO_BYTES;
    let mut bytes = Vec::new();
    let limit = if whole { MAX_PHOTO_BYTES } else { HEAD_BYTES as u64 };
    if let Err(e) = file.take(limit).read_to_end(&mut bytes) {
        return (Reply { error: Some(e.to_string()), ..Reply::default() }, Vec::new());
    }
    let mut size = image_size(&bytes[..bytes.len().min(HEAD_BYTES)]).map(|(w, h)| [w, h]);
    let exif = photo::read_exif(&bytes).unwrap_or_default();
    let heic = matches!(ext, "heic" | "heif") || convert::Source::of(&bytes) == Some(convert::Source::Heic);
    let heif = if heic { heif() } else { None };
    let orientation = exif.orientation.filter(|o| !heic && (1..=8).contains(o));
    // A small JPEG or PNG is its own thumbnail: one made from it would be much
    // the same pixels again, re-encoded. The compositor turns it upright.
    let mut own_thumb = thumb::Format::of(&bytes).is_some()
        && len <= MAX_OWN_THUMB_BYTES
        && size.is_some_and(|[w, h]| thumb::small_enough(w, h));
    // A WebP, GIF or HEIC is converted for showing, and its thumbnail made from that.
    let (mut display, mut no_display) = (Vec::new(), None);
    let thumb = match (thumb::Format::of(&bytes), convert::Source::convertible(&bytes, heif)) {
        (Some(_), _) if !whole => Err(format!("too big to read ({} MB)", len / (1024 * 1024))),
        (Some(_), _) if own_thumb => Err(String::new()),
        (Some(_), _) => thumb::make(&bytes, orientation.unwrap_or(1)).map(|t| t.jpeg),
        (None, Some(_)) if !whole => {
            no_display = Some(format!("too big to read ({} MB)", len / (1024 * 1024)));
            Err(String::new())
        }
        (None, Some(_)) => {
            match convert::convert(&bytes, orientation.unwrap_or(1), MAX_OWN_THUMB_BYTES, heif) {
                Ok(c) if c.display.len() <= MAX_DISPLAY as usize => {
                    own_thumb = c.thumb.as_ref().is_err_and(String::is_empty);
                    // A HEIC's header isn't read for its size: its copy's is it, upright.
                    size = size.or(Some([c.width, c.height]));
                    display = c.display;
                    c.thumb
                }
                Ok(c) => {
                    no_display =
                        Some(format!("its copy is too big ({} MB)", c.display.len() / (1024 * 1024)));
                    Err(String::new())
                }
                Err(e) => {
                    no_display = Some(e);
                    Err(String::new())
                }
            }
        }
        (None, None) => Err(String::new()),
    };
    drop(bytes);
    let photo = PhotoReply {
        taken: exif.taken,
        offset: exif.offset,
        camera: exif.camera,
        location: exif.location.filter(|(a, b)| a.is_finite() && b.is_finite()).map(|(a, b)| [a, b]),
        orientation,
        no_thumb: thumb.as_ref().err().filter(|e| !e.is_empty()).cloned(),
        own_thumb,
        no_display,
    };
    let jpeg = thumb.ok().filter(|j| j.len() <= MAX_THUMB_BYTES);
    let reply = Reply {
        size,
        artwork: jpeg.as_ref().map_or(0, |j| j.len() as u32),
        artwork_mime: jpeg.as_ref().map(|_| "image/jpeg".to_owned()),
        photo: Some(photo),
        display: display.len() as u32,
        ..Reply::default()
    };
    let mut tail = jpeg.unwrap_or_default();
    tail.extend(display);
    (reply, tail)
}

/// Read a PDF: what it says about itself, its outline, a thumbnail of its first
/// page and its first pages' text, within [`MAX_PDF_TEXT`] and [`PDF_TEXT_TIME`].
fn answer_pdf(file: &mut std::fs::File) -> (Reply, Vec<u8>) {
    let failed = |e: String| (Reply { error: Some(e), ..Reply::default() }, Vec::new());
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    if size > MAX_PDF_BYTES {
        let mb = |b: u64| b / (1024 * 1024);
        return failed(format!("too big to read ({} MB, at most {} MB)", mb(size), mb(MAX_PDF_BYTES)));
    }
    let mut bytes = Vec::with_capacity(size as usize);
    if let Err(e) = file.take(MAX_PDF_BYTES).read_to_end(&mut bytes) {
        return failed(e.to_string());
    }
    let doc = match pdf::Document::open(bytes) {
        Ok(d) => d,
        Err(pdf::OpenError::Locked) => {
            let pdf = PdfReply { locked: true, ..PdfReply::default() };
            return (Reply { pdf: Some(pdf), ..Reply::default() }, Vec::new());
        }
        Err(pdf::OpenError::Invalid) => return failed("not a PDF that can be read".into()),
    };
    let info = doc.info();
    let pages = doc.page_count();
    let outline = doc
        .outline(MAX_OUTLINE)
        .into_iter()
        .map(|o| OutlineEntry { title: o.title, page: o.page, depth: o.depth })
        .collect();
    // The thumbnail first: it's the most likely to run out of memory, and then
    // nothing's been spent on the text.
    let thumbnail = doc.thumbnail_png(0, THUMBNAIL_HEIGHT).filter(|p| p.len() <= MAX_ARTWORK as usize);
    let started = Instant::now();
    let (mut text, mut lengths) = (Vec::new(), Vec::new());
    for i in 0..pages.min(MAX_PDF_TEXT_PAGES) {
        let room = (MAX_PDF_TEXT as usize).saturating_sub(text.len());
        if room == 0 || started.elapsed() > PDF_TEXT_TIME {
            break;
        }
        let mut t = doc.page_text(i).unwrap_or_default();
        let mut cut = t.len().min(MAX_PAGE_TEXT).min(room);
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        t.truncate(cut);
        lengths.push(t.len() as u32);
        text.extend_from_slice(t.as_bytes());
    }
    let pdf = PdfReply {
        locked: false,
        title: info.title,
        author: info.author,
        subject: info.subject,
        keywords: info.keywords,
        created: info.created,
        modified: info.modified,
        pages: u32::try_from(pages).unwrap_or(u32::MAX),
        page_size: doc.page_size(0).map(|(w, h)| [w, h]),
        outline,
        page_text: lengths,
    };
    let reply = Reply {
        artwork: thumbnail.as_ref().map_or(0, |t| t.len() as u32),
        artwork_mime: thumbnail.as_ref().map(|_| "image/png".to_owned()),
        text: text.len() as u32,
        pdf: Some(pdf),
        ..Reply::default()
    };
    let mut tail = thumbnail.unwrap_or_default();
    tail.extend(text);
    (reply, tail)
}

/// Read a Word file as one of Writer's documents.
fn answer_word(file: &mut std::fs::File) -> (Reply, Vec<u8>) {
    let failed = |e: String| (Reply { error: Some(e), ..Reply::default() }, Vec::new());
    let mut bytes = Vec::new();
    // One byte over, so that a bigger one is refused and not cut.
    if let Err(e) = file.take(docx::MAX_FILE as u64 + 1).read_to_end(&mut bytes) {
        return failed(e.to_string());
    }
    let mut w = match docx::read(&bytes) {
        Ok(w) => w,
        Err(e) => return failed(e.to_string()),
    };
    drop(bytes);
    let images = std::mem::take(&mut w.images);
    let mut tail = match serde_json::to_vec(&w) {
        Ok(t) if t.len() <= MAX_PDF_TEXT as usize => t,
        _ => return failed(docx::Error::TooLong.to_string()),
    };
    let text = tail.len() as u32;
    let pictures: Vec<u32> = images.iter().map(|i| i.bytes.len() as u32).collect();
    images.into_iter().for_each(|i| tail.extend(i.bytes));
    let display = tail.len() as u32 - text;
    (Reply { word: Some(WordReply { pictures }), text, display, ..Reply::default() }, tail)
}

/// Read an Excel file as one of Sheets' spreadsheets.
fn answer_excel(file: &mut std::fs::File) -> (Reply, Vec<u8>) {
    let mut bytes = Vec::new();
    // One byte over, so that a bigger one is refused and not cut.
    let read = file.take(xlsx::MAX_FILE as u64 + 1).read_to_end(&mut bytes).map_err(|e| e.to_string());
    let book = read.and_then(|_| xlsx::read(&bytes).map_err(|e| e.to_string()));
    match book.and_then(|b| serde_json::to_vec(&b).map_err(|e| e.to_string())) {
        Ok(text) => (Reply { excel: true, text: text.len() as u32, ..Reply::default() }, text),
        Err(e) => (Reply { error: Some(e), ..Reply::default() }, Vec::new()),
    }
}

/// Write `reply` and the bytes that follow it (its artwork, then its text) to `out`.
pub fn write_reply(mut out: impl Write, reply: &Reply, tail: &[u8]) -> io::Result<()> {
    let header = serde_json::to_vec(reply).map_err(io::Error::other)?;
    out.write_all(&(header.len() as u32).to_le_bytes())?;
    out.write_all(&header)?;
    out.write_all(tail)?;
    out.flush()
}

/// A reply and the bytes that follow it: its artwork, its text and its display copy.
pub type ReplyAndBytes = (Reply, Vec<u8>, Vec<u8>, Vec<u8>);

/// Read a reply, its cover art, its text and its display copy from `input`, refusing anything too big.
pub fn read_reply(mut input: impl Read) -> io::Result<ReplyAndBytes> {
    let mut len = [0u8; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len);
    if len > MAX_HEADER {
        return Err(io::Error::other(format!("a {len}-byte answer")));
    }
    let mut header = vec![0u8; len as usize];
    input.read_exact(&mut header)?;
    let reply: Reply = serde_json::from_slice(&header).map_err(io::Error::other)?;
    if reply.artwork > MAX_ARTWORK {
        return Err(io::Error::other(format!("a {}-byte cover", reply.artwork)));
    }
    if reply.text > MAX_PDF_TEXT {
        return Err(io::Error::other(format!("{} bytes of text", reply.text)));
    }
    if reply.display > MAX_DISPLAY {
        return Err(io::Error::other(format!("a {}-byte display copy", reply.display)));
    }
    let mut artwork = vec![0u8; reply.artwork as usize];
    input.read_exact(&mut artwork)?;
    let mut text = vec![0u8; reply.text as usize];
    input.read_exact(&mut text)?;
    let mut display = vec![0u8; reply.display as usize];
    input.read_exact(&mut display)?;
    Ok((reply, artwork, text, display))
}

/// importd's side: the reader process, started when first needed.
pub struct Reader {
    program: PathBuf,
    /// How long it gets for each file.
    timeout: Duration,
    running: Option<(Child, UnixStream)>,
}

impl Reader {
    /// A reader that will run `program` (`import-reader`).
    pub fn new(program: PathBuf) -> Reader {
        Reader { program, timeout: PER_FILE, running: None }
    }

    /// The same, giving it `timeout` for each file instead of [`PER_FILE`].
    pub fn with_timeout(mut self, timeout: Duration) -> Reader {
        self.timeout = timeout;
        self
    }

    /// Read `ask` from `file` (whose extension is `ext`), starting the reader if
    /// it isn't running. An error means the reader itself failed (died, hung or
    /// answered nonsense): it's stopped, so the next file gets a fresh one.
    pub fn read(&mut self, ask: Ask, file: &std::fs::File, ext: &str) -> Result<Found, String> {
        if self.running.is_none() {
            self.running = Some(self.start().map_err(|e| format!("cannot start import-reader: {e}"))?);
        }
        let (_, sock) = self.running.as_ref().expect("started");
        let mut message = vec![ask.byte()];
        message.extend(ext.bytes().filter(u8::is_ascii_alphanumeric).take(16));
        use std::os::fd::AsFd;
        let answer = send_fd(sock, &message, file.as_fd()).and_then(|()| read_reply(sock));
        match answer {
            Ok((reply, artwork, text, display)) => Ok(check(reply, artwork, text, display)),
            Err(e) => {
                let ended = self.stop_after_exit();
                let e = if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) {
                    format!("reading it took over {:.1} s", self.timeout.as_secs_f64())
                } else {
                    format!("reading it failed ({})", ended.map_or_else(|| e.to_string(), why_it_ended))
                };
                Err(e)
            }
        }
    }

    /// List the shares of the computer at the other end of `stream`, signing in
    /// as `login`. An error is the computer's answer (a refused password), or
    /// the reader failing, in which case it's stopped.
    pub fn shares(
        &mut self,
        stream: &std::net::TcpStream,
        login: &ShareLogin,
    ) -> Result<Vec<ShareInfo>, String> {
        if self.running.is_none() {
            self.running = Some(self.start().map_err(|e| format!("cannot start import-reader: {e}"))?);
        }
        let (_, sock) = self.running.as_ref().expect("started");
        let mut message = vec![b's'];
        message.extend(serde_json::to_vec(login).map_err(|e| e.to_string())?);
        if message.len() > MAX_MESSAGE {
            return Err("the user name or password is too long".into());
        }
        use std::os::fd::AsFd;
        match send_fd(sock, &message, stream.as_fd()).and_then(|()| read_reply(sock)) {
            Ok((reply, ..)) => match (reply.error, reply.shares) {
                (Some(e), _) => Err(e.chars().filter(|c| !c.is_control()).take(200).collect()),
                (None, Some(shares)) => Ok(check_shares(shares)),
                (None, None) => Err("import-reader listed no shares".into()),
            },
            Err(e) => {
                self.stop();
                Err(format!("listing the shares failed ({e})"))
            }
        }
    }

    /// Stop the reader, if it's running (at the end of an import, or after it failed).
    pub fn stop(&mut self) {
        if let Some((mut child, sock)) = self.running.take() {
            drop(sock);
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Stop the reader after its answer broke off, and how it ended if it ended by
    /// itself: its socket closes as it exits, so give it a moment to be gone.
    fn stop_after_exit(&mut self) -> Option<std::process::ExitStatus> {
        let (mut child, sock) = self.running.take()?;
        drop(sock);
        for _ in 0..20 {
            if let Ok(Some(status)) = child.try_wait() {
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = child.kill();
        let _ = child.wait();
        None
    }

    fn start(&self) -> io::Result<(Child, UnixStream)> {
        let (ours, theirs) = UnixStream::pair()?;
        ours.set_read_timeout(Some(self.timeout))?;
        ours.set_write_timeout(Some(self.timeout))?;
        let mut cmd = Command::new(&self.program);
        cmd.stdin(Stdio::from(OwnedFd::from(theirs))).stdout(Stdio::null()).current_dir("/");
        if std::env::var_os("IDEALOS_NO_SANDBOX").is_none() {
            use sandbox::{Limit, Sandbox, Spec};
            let limits = vec![
                (Limit::Memory, READER_MEMORY),
                (Limit::FileSize, 0),
                (Limit::OpenFiles, 16),
                (Limit::CoreSize, 0),
            ];
            let sb = Sandbox::prepare(&Spec::for_helper(&self.program, READER_USER, limits))?;
            if cfg!(target_os = "linux") && !sb.limits_files() {
                log::warn!("importd: this kernel has no Landlock, so import-reader has no file limits");
            }
            use std::os::unix::process::CommandExt;
            // SAFETY: enter only makes system calls, between fork and exec.
            unsafe { cmd.pre_exec(move || sb.enter()) };
        } else {
            log::warn!("importd: starting import-reader without a sandbox (IDEALOS_NO_SANDBOX)");
        }
        let child = cmd.spawn()?;
        Ok((child, ours))
    }
}

/// Why the reader ended, for a person: Rust aborts a process (SIGABRT) when an
/// allocation fails, which in the sandbox means the file asked for more than
/// [`READER_MEMORY`] (in Spike H, 0.5–3.4 GB).
fn why_it_ended(status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    match (status.signal(), status.code()) {
        (Some(libc::SIGABRT), _) => {
            format!("it needs more than the {} MB of memory a file may use", READER_MEMORY / (1024 * 1024))
        }
        (Some(signal), _) => format!("import-reader crashed on it, signal {signal}"),
        (None, Some(code)) => format!("import-reader exited with {code}"),
        (None, None) => "import-reader stopped".into(),
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_go_through_the_wire_and_are_bounded() {
        let tags = Tags {
            title: Some(format!("{}\u{7}", "x".repeat(2000))),
            artist: Some("  ".into()),
            track: Some(70_000),
            year: Some(1991),
            duration: Some(-5.0),
            track_gain: Some(-7.5),
            album_gain: Some(900.0),
            track_peak: Some(-1.0),
            album_peak: Some(1.2),
            ..Tags::default()
        };
        let reply = Reply {
            tags: Some(tags),
            artwork: 3,
            artwork_mime: Some("image/png".into()),
            ..Reply::default()
        };
        let mut wire = Vec::new();
        write_reply(&mut wire, &reply, b"png").unwrap();
        let (back, art, text, display) = read_reply(wire.as_slice()).unwrap();
        assert_eq!(back, reply);
        let found = check(back, art, text, display);
        let t = &found.tags;
        assert_eq!(
            (t.track_gain, t.album_gain, t.track_peak, t.album_peak),
            (Some(-7.5), None, None, Some(1.2))
        );
        assert_eq!(found.tags.title.as_ref().unwrap().chars().count(), MAX_TAG_CHARS);
        assert!(!found.tags.title.unwrap().contains('\u{7}'));
        assert_eq!((found.tags.artist, found.tags.track, found.tags.year), (None, None, Some(1991)));
        assert_eq!(found.tags.duration, None);
        assert_eq!(found.tags.artwork.unwrap().bytes, b"png");

        // Cover art that isn't a picture is dropped; an error is the error.
        let odd = Reply { artwork: 1, artwork_mime: Some("text/html".into()), ..Reply::default() };
        assert_eq!(check(odd, b"<".to_vec(), Vec::new(), Vec::new()).tags.artwork, None);
        let bad = Reply { error: Some("no tags".into()), ..Reply::default() };
        assert_eq!(check(bad, Vec::new(), Vec::new(), Vec::new()).problem.as_deref(), Some("no tags"));
    }

    #[test]
    fn share_lists_are_bounded() {
        let share = |name: &str, comment: &str| ShareInfo { name: name.into(), comment: comment.into() };
        let listed = vec![
            share("Photos", "pics\u{7}"),
            share("music", ""),
            share("a/b", ""),
            share("bad\u{0}", ""),
            share("  ", ""),
            share(&"x".repeat(MAX_SHARE_NAME + 1), ""),
            share("Photos", "again"),
        ];
        let kept = check_shares(listed);
        assert_eq!(kept, vec![share("music", ""), share("Photos", "pics")]);
        let many = (0..1000).map(|i| share(&format!("s{i:04}"), &"c".repeat(1000))).collect();
        let kept = check_shares(many);
        assert_eq!(kept.len(), MAX_SHARES);
        assert_eq!(kept[0].comment.len(), MAX_SHARE_COMMENT);
    }

    /// `bytes` in a file of its own under the temp directory, opened.
    fn temp_file(name: &str, bytes: &[u8]) -> (PathBuf, std::fs::File) {
        let path = std::env::temp_dir().join(format!("reader-{name}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        (path, file)
    }

    #[test]
    fn a_pdf_is_read_across_the_wire() {
        let (path, mut file) = temp_file("pdf", &pdf::sample::pdf(&pdf::sample::Spec::default()));
        let (reply, tail) = answer(b"ppdf", &mut file);
        let mut wire = Vec::new();
        write_reply(&mut wire, &reply, &tail).unwrap();
        let (back, art, text, display) = read_reply(wire.as_slice()).unwrap();
        let found = check(back, art, text, display).pdf.expect("a PDF");
        assert_eq!(found.title.as_deref(), Some("Garden Notes — Spring"));
        assert_eq!(found.author.as_deref(), Some("Ann Gärtner"));
        assert_eq!((found.pages, found.page_size), (Some(3), Some((612.0, 792.0))));
        assert_eq!(found.text, ["Beans and peas\nSow in March", "Tomatoes", "Peppers"]);
        let pages: Vec<Option<u32>> = found.outline.iter().map(|o| o.page).collect();
        assert_eq!(pages, [Some(1), Some(2), Some(3), None]);
        assert!(found.thumbnail.unwrap().starts_with(b"\x89PNG"), "a PNG thumbnail");
        assert!(!found.locked);

        let locked = pdf::sample::pdf(&pdf::sample::Spec { encrypted: true, ..pdf::sample::Spec::default() });
        let (locked_path, mut file) = temp_file("locked", &locked);
        let (reply, tail) = answer(b"ppdf", &mut file);
        let found = check(reply, tail, Vec::new(), Vec::new()).pdf.expect("a PDF");
        assert!(found.locked && found.pages.is_none() && found.text.is_empty());

        let (broken_path, mut file) = temp_file("broken", b"%PDF-1.4\nnothing here");
        let (reply, tail) = answer(b"ppdf", &mut file);
        assert_eq!(
            check(reply, tail, Vec::new(), Vec::new()).problem.as_deref(),
            Some("not a PDF that can be read")
        );
        for p in [path, locked_path, broken_path] {
            std::fs::remove_file(p).unwrap();
        }
    }

    #[test]
    fn what_a_reader_says_about_a_pdf_is_bounded() {
        let entry = |title: &str, page, depth| OutlineEntry { title: title.into(), page, depth };
        let lies = PdfReply {
            title: Some(format!("  {}\u{7}", "t".repeat(2000))),
            author: Some("\u{0}\u{1}".into()),
            created: Some(i64::MAX),
            modified: Some(1_709_294_400_000),
            pages: 2,
            page_size: Some([f32::NAN, 792.0]),
            outline: vec![
                entry("One", Some(1), 0),
                entry("Past the end", Some(9), 99),
                entry(" \u{7} ", None, 0),
            ],
            page_text: vec![3, 4],
            ..PdfReply::default()
        };
        let found = check_pdf(lies.clone(), b"GIF89a".to_vec(), b"abc\x07d\ne".to_vec());
        assert_eq!(found.title.as_ref().map(|t| t.chars().count()), Some(MAX_TAG_CHARS));
        assert_eq!((found.author, found.created, found.modified), (None, None, Some(1_709_294_400_000)));
        assert_eq!((found.pages, found.page_size), (Some(2), None));
        assert_eq!(found.outline, [entry("One", Some(1), 0), entry("Past the end", None, MAX_OUTLINE_DEPTH)]);
        assert_eq!(found.text, ["abc", "d\ne"], "control characters but newlines go");
        assert_eq!(found.thumbnail, None, "not a PNG");

        let short = check_pdf(lies.clone(), Vec::new(), b"abc".to_vec());
        assert!(short.text.is_empty(), "lengths that don't add up give no text");
        let more = PdfReply { page_text: vec![1, 1, 1], ..lies.clone() };
        assert!(
            check_pdf(more, Vec::new(), b"abc".to_vec()).text.is_empty(),
            "more pages of text than pages"
        );
        let none = PdfReply { pages: 0, ..lies };
        assert_eq!(check_pdf(none, Vec::new(), b"abcd\ne".to_vec()).pages, None);

        let big = vec![b'x'; MAX_PAGE_TEXT + 10];
        let one = PdfReply { pages: 1, page_text: vec![big.len() as u32], ..PdfReply::default() };
        assert_eq!(check_pdf(one, Vec::new(), big).text[0].len(), MAX_PAGE_TEXT);
    }

    #[test]
    fn a_photo_is_read_across_the_wire() {
        use crate::photo::sample::{self, Spec};
        let spec = Spec {
            taken: Some("2024:06:01 18:30:05"),
            offset: Some("+02:00"),
            make: Some("Canon"),
            model: Some("Canon EOS R5"),
            location: Some((48.8584, 2.2945)),
            orientation: Some(8),
        };
        let (path, mut file) = temp_file("photo", &sample::jpeg(1200, 800, &spec));
        let (reply, tail) = answer(b"ijpg", &mut file);
        let mut wire = Vec::new();
        write_reply(&mut wire, &reply, &tail).unwrap();
        let (back, art, text, display) = read_reply(wire.as_slice()).unwrap();
        let found = check(back, art, text, display);
        assert_eq!(found.size, Some((1200, 800)));
        let p = found.photo.expect("a photo");
        assert_eq!(p.taken.map(|t| (t.year, t.hour, t.second)), Some((2024, 18, 5)));
        assert_eq!(
            (p.offset, p.camera.as_deref(), p.orientation),
            (Some(120), Some("Canon EOS R5"), Some(8))
        );
        let (lat, lon) = p.location.unwrap();
        assert!((lat - 48.8584).abs() < 1e-5 && (lon - 2.2945).abs() < 1e-5);
        // Turned a quarter back (orientation 8): 256 wide, 384 tall, and the red
        // left half of the stored picture is now the bottom.
        let thumb = crate::thumb::decode_jpeg(&p.thumbnail.expect("a thumbnail"), 1).unwrap();
        assert_eq!((thumb.width, thumb.height), (256, 384));
        let px = |x: u32, y: u32| &thumb.data[((y * 256 + x) * 3) as usize..][..3];
        assert!(px(128, 370)[0] > 150 && px(128, 10)[2] > 150, "red at the bottom, blue at the top");

        // A tile no bigger than a thumbnail is its own: none is made, and the
        // reply says so across the wire. Nor is one made for a picture that would
        // keep more than half its pixels (257 x 257 shrinks only to 256 x 256).
        for (w, h) in [(240, 240), (257, 257)] {
            let (tile_path, mut file) = temp_file("tile", &sample::png(w, h, &Spec::default()));
            let (reply, tail) = answer(b"ipng", &mut file);
            let mut wire = Vec::new();
            write_reply(&mut wire, &reply, &tail).unwrap();
            let (back, art, text, display) = read_reply(wire.as_slice()).unwrap();
            let p = check(back, art, text, display).photo.unwrap();
            assert_eq!((p.own_thumb, p.thumbnail, p.no_thumb), (true, None, None), "{w} x {h}");
            std::fs::remove_file(tile_path).unwrap();
        }
        // A bigger one gets a thumbnail and isn't its own.
        assert!(!p.own_thumb, "1200 x 800 gets a thumbnail");

        // A HEIC's EXIF orientation is libheif's business, not ours.
        let (heic_path, mut file) = temp_file("heic", &sample::jpeg(64, 64, &spec));
        let (reply, _) = answer(b"iheic", &mut file);
        assert_eq!(reply.photo.unwrap().orientation, None);
        // Something that only claims to be a picture: no size, no EXIF, no thumbnail.
        let (junk_path, mut file) = temp_file("junk", b"\xff\xd8\xffnot really");
        let (reply, tail) = answer(b"ijpg", &mut file);
        let found = check(reply, tail, Vec::new(), Vec::new());
        let p = found.photo.unwrap();
        assert_eq!((found.size, p.taken, p.thumbnail.is_none()), (None, None, true));
        assert!(p.no_thumb.is_some(), "and why not");
        for p in [path, heic_path, junk_path] {
            std::fs::remove_file(p).unwrap();
        }
    }

    #[test]
    fn a_heic_is_shown_with_libheif_and_left_as_before_without() {
        use crate::heif::sample;
        let reply_for = |bytes: &[u8], heif: fn() -> Option<&'static Heif>| {
            let (path, mut file) = temp_file("heic-copy", bytes);
            let (reply, tail) = answer_image(&mut file, "heic", heif);
            std::fs::remove_file(path).unwrap();
            let mut wire = Vec::new();
            write_reply(&mut wire, &reply, &tail).unwrap();
            let (back, art, text, display) = read_reply(wire.as_slice()).unwrap();
            check(back, art, text, display)
        };
        // Without libheif: no size, no thumbnail, no copy, and no complaint.
        let found = reply_for(sample::TURNED, || None);
        let p = found.photo.unwrap();
        assert_eq!(
            (found.size, p.thumbnail, p.display, p.no_display, p.no_thumb),
            (None, None, None, None, None)
        );
        assert!(!p.own_thumb);

        if sample::heif().is_none() {
            return;
        }
        let found = reply_for(sample::TURNED, sample::heif);
        let p = found.photo.unwrap();
        // Upright, by libheif alone: its size is the turned one, and no orientation.
        assert_eq!((found.size, p.orientation, p.no_display), (Some((64, 96)), None, None));
        let copy = p.display.expect("a display copy");
        let rgb = thumb::decode_jpeg(&copy, 1).unwrap();
        assert_eq!((rgb.width, rgb.height), (64, 96));
        assert!(p.own_thumb, "the copy is small enough to be its own thumbnail");
    }

    #[test]
    fn webps_and_gifs_get_a_display_copy_and_a_thumbnail() {
        use crate::convert::sample as conv;
        let through_the_wire = |bytes: &[u8], ext: &str| {
            let (path, mut file) = temp_file(ext, bytes);
            let (reply, tail) = answer(format!("i{ext}").as_bytes(), &mut file);
            let mut wire = Vec::new();
            write_reply(&mut wire, &reply, &tail).unwrap();
            let (back, art, text, display) = read_reply(wire.as_slice()).unwrap();
            std::fs::remove_file(path).unwrap();
            check(back, art, text, display)
        };
        // A big opaque WebP: a JPEG to show, and a thumbnail.
        let found = through_the_wire(&conv::webp(900, 600, |_, _| [20, 120, 220, 255]), "webp");
        assert_eq!(found.size, Some((900, 600)));
        let p = found.photo.unwrap();
        assert!(p.display.as_ref().unwrap().starts_with(&[0xff, 0xd8, 0xff]), "a JPEG");
        let t = crate::thumb::decode_jpeg(p.thumbnail.as_ref().unwrap(), 1).unwrap();
        assert_eq!((t.width, t.height), (384, 256));
        assert!(!p.own_thumb);
        // A small GIF with see-through pixels: a PNG, its own thumbnail.
        let found = through_the_wire(&conv::gif(40, 40, &[(0, 0, 20, 40, [1, 2, 3])]), "gif");
        let p = found.photo.unwrap();
        assert!(p.display.unwrap().starts_with(b"\x89PNG"));
        assert!(p.own_thumb && p.thumbnail.is_none());
        // A broken one is still imported, by its name, with why it can't be shown.
        let mut broken = conv::webp(64, 64, |_, _| [1, 1, 1, 255]);
        broken.truncate(40);
        let p = through_the_wire(&broken, "webp").photo.unwrap();
        assert_eq!((p.display, p.thumbnail, p.own_thumb), (None, None, false));
        assert!(p.no_display.is_some());
    }

    #[test]
    fn a_word_file_is_read_across_the_wire() {
        let png = b"\x89PNG\r\n\x1a\nnot really".to_vec();
        let across = |bytes: &[u8]| {
            let (path, mut file) = temp_file("word.docx", bytes);
            let (reply, tail) = answer(b"wdocx", &mut file);
            let _ = std::fs::remove_file(path);
            let mut wire = Vec::new();
            write_reply(&mut wire, &reply, &tail).unwrap();
            read_reply(&wire[..]).unwrap()
        };
        let (reply, a, t, d) = across(include_bytes!("../../docx/tests/files/trip.docx"));
        let w = check(reply.clone(), a, t.clone(), d.clone()).word.unwrap();
        assert_eq!(w.paras[0].text(), "Trip");
        // Pictures are those that were sent, whole, and only of the kinds there are.
        let with = |lengths: &[u32], bytes: &[u8]| {
            let word = Some(WordReply { pictures: lengths.to_vec() });
            check(Reply { word, ..Reply::default() }, vec![], t.clone(), bytes.to_vec())
        };
        let two = [&png[..], &png[..]].concat();
        let n = png.len() as u32;
        assert_eq!(with(&[n, n], &two).word.unwrap().images.len(), 2);
        for (lengths, bytes) in
            [(&[n][..], &two), (&[n, n, n], &two), (&[u32::MAX], &two), (&[2, 2], &vec![0; 4])]
        {
            assert!(with(lengths, bytes).problem.is_some(), "{lengths:?}");
        }
        let word = Some(WordReply::default());
        let long = format!(
            r#"{{"page":{{"paper":"","margins":"","landscape":false,"numbers":false}},"paras":[{{"runs":[{{"text":"{}"}}]}}]}}"#,
            "x".repeat(1_000_000)
        );
        for text in ["", "{}", "[]", &long] {
            let found = check(Reply { word: word.clone(), ..Reply::default() }, vec![], text.into(), vec![]);
            assert!(found.word.is_none() && found.problem.is_some());
        }
        let (reply, a, t, d) = across(b"hello");
        assert_eq!(check(reply, a, t, d).problem.unwrap(), "it isn't a Word file, or it's damaged");
    }

    #[test]
    fn an_excel_file_is_read_across_the_wire() {
        let across = |bytes: &[u8]| {
            let (path, mut file) = temp_file("excel.xlsx", bytes);
            let (reply, tail) = answer(b"xxlsx", &mut file);
            let _ = std::fs::remove_file(path);
            let mut wire = Vec::new();
            write_reply(&mut wire, &reply, &tail).unwrap();
            let (reply, a, t, d) = read_reply(&wire[..]).unwrap();
            check(reply, a, t, d)
        };
        let book: xlsx::Workbook = serde_json::from_str(
            r#"{"sheets":[{"name":"Costs","cells":{"A1":{"v":2.5},"B1":{"v":5.0,"f":"=A1*2"}},"looks":{"A1":{"bold":true}},"widths":{}},
            {"name":"Notes","cells":{"A1":{"v":5.0,"f":"=Costs!B1"}},"looks":{},"widths":{}}]}"#,
        )
        .unwrap();
        assert_eq!(across(&xlsx::write(&book)).excel.unwrap(), book);
        assert_eq!(across(b"hello").problem.unwrap(), "it isn't an Excel file, or it's damaged");
        let long = format!(
            r#"{{"sheets":[{{"name":"","cells":{{"A1":{{"v":"{}"}}}},"looks":{{}},"widths":{{}}}}]}}"#,
            "x".repeat(1_000_000)
        );
        for text in ["", "[]", r#"{"sheets":[]}"#, r#"{"sheets":[{"name":""}]}"#, &long] {
            let found = check(Reply { excel: true, ..Reply::default() }, vec![], text.into(), vec![]);
            assert!(found.excel.is_none() && found.problem.is_some());
        }
    }

    #[test]
    fn what_a_reader_says_about_a_photo_is_bounded() {
        let lies = PhotoReply {
            taken: Some(LocalTime {
                year: 2024,
                month: 2,
                day: 30,
                hour: 0,
                minute: 0,
                second: 0,
                millis: 0,
            }),
            offset: Some(24 * 60),
            camera: Some(format!("{}\u{7}", "c".repeat(500))),
            location: Some([91.0, 0.0]),
            orientation: Some(9),
            no_thumb: None,
            own_thumb: true,
            no_display: None,
        };
        let p = check_photo(lies.clone(), b"<html>".to_vec(), b"<html>".to_vec());
        assert_eq!(
            (p.taken, p.offset, p.location, p.orientation, p.thumbnail),
            (None, None, None, None, None)
        );
        assert_eq!(p.camera.unwrap().chars().count(), MAX_CAMERA);
        assert_eq!(p.display, None, "a display copy that isn't a JPEG or PNG");
        let null_island = PhotoReply { location: Some([0.0, 0.0]), ..lies.clone() };
        assert_eq!(check_photo(null_island, Vec::new(), Vec::new()).location, None, "no fix");
        let big = vec![0xff; MAX_THUMB_BYTES + 1];
        assert_eq!(check_photo(lies, big, Vec::new()).thumbnail, None, "too big for a thumbnail");
    }

    #[test]
    fn oversized_or_unknown_replies_are_refused() {
        let text = format!("{{\"text\":{}}}", MAX_PDF_TEXT + 1);
        let mut wire = (text.len() as u32).to_le_bytes().to_vec();
        wire.extend(text.as_bytes());
        assert!(read_reply(wire.as_slice()).is_err(), "too much text");
        let mut wire = (MAX_HEADER + 1).to_le_bytes().to_vec();
        wire.resize(wire.len() + 8, b' ');
        assert!(read_reply(wire.as_slice()).is_err());
        let big = format!("{{\"artwork\":{}}}", MAX_ARTWORK + 1);
        let mut wire = (big.len() as u32).to_le_bytes().to_vec();
        wire.extend(big.as_bytes());
        assert!(read_reply(wire.as_slice()).is_err());
        let display = format!("{{\"display\":{}}}", MAX_DISPLAY + 1);
        let mut wire = (display.len() as u32).to_le_bytes().to_vec();
        wire.extend(display.as_bytes());
        assert!(read_reply(wire.as_slice()).is_err(), "too big a display copy");
        let unknown = b"{\"root\":true}";
        let mut wire = (unknown.len() as u32).to_le_bytes().to_vec();
        wire.extend(unknown);
        assert!(read_reply(wire.as_slice()).is_err());
    }

    /// A script standing in for the reader, at a new path under the temp directory.
    fn script(name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("reader-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("reader");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn a_reader_that_hangs_or_dies_fails_the_file_and_is_replaced() {
        let file = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let hang = script("hang", "sleep 5");
        let mut r = Reader::new(hang.clone()).with_timeout(Duration::from_millis(300));
        let started = std::time::Instant::now();
        let e = r.read(Ask::Audio, &file, "mp3").unwrap_err();
        assert!(e.contains("took over 0.3 s"), "{e}");
        assert!(started.elapsed() < Duration::from_secs(3), "it didn't wait for the reader");
        assert!(r.running.is_none(), "the hung reader was stopped");

        let die = script("die", "exit 1");
        let mut r = Reader::new(die.clone());
        let e = r.read(Ask::Image, &file, "png").unwrap_err();
        assert_eq!(e, "reading it failed (import-reader exited with 1)");
        assert!(r.running.is_none());
        let e = r.read(Ask::Image, &file, "png").unwrap_err();
        assert!(e.contains("reading it failed"), "a fresh one is started, and fails the same: {e}");

        // A reader that aborts, as Rust does when an allocation fails.
        let abort = script("abort", "kill -ABRT $$");
        let e = Reader::new(abort.clone()).read(Ask::Pdf, &file, "pdf").unwrap_err();
        assert_eq!(e, "reading it failed (it needs more than the 384 MB of memory a file may use)");
        for p in [hang, die, abort] {
            std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn a_file_goes_across_with_its_message() {
        let (a, b) = UnixStream::pair().unwrap();
        let path = std::env::temp_dir().join(format!("reader-fd-{}", std::process::id()));
        std::fs::write(&path, b"hello").unwrap();
        let file = std::fs::File::open(&path).unwrap();
        use std::os::fd::AsFd;
        send_fd(&a, b"imd", file.as_fd()).unwrap();
        let mut buf = [0u8; 32];
        let (n, fd) = recv_fd(&b, &mut buf).unwrap().unwrap();
        assert_eq!(&buf[..n], b"imd");
        let mut got = String::new();
        std::fs::File::from(fd).read_to_string(&mut got).unwrap();
        assert_eq!(got, "hello");
        drop(a);
        assert!(recv_fd(&b, &mut buf).unwrap().is_none());
        std::fs::remove_file(&path).unwrap();
    }
}
