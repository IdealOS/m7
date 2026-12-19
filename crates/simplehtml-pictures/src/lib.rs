//! Loading [simplehtml](https://crates.io/crates/simplehtml) pages'
//! pictures: a [`Loader`] is a [`PictureLoader`] for programs that don't
//! bring their own.
//!
//! It gets a picture's bytes from where its source says:
//!
//! - `data:` URLs, always;
//! - an email's attachments, by Content-ID, from [`Loader::attachments`];
//! - local files, for first-party pages only, from under [`Loader::base`];
//! - the web (`http:` and `https:`, with the `http` feature), only as
//!   [`Loader::remote`] allows. By default never: a remote picture in an
//!   email tells its sender you opened it, so mail apps ask first.
//!
//! Then it decodes PNG, JPEG, GIF (its first frame) and WebP with the `image`
//! crate's pure-Rust decoders, within [`Limits`] on bytes, sides and pixels.
//!
//! ```
//! use simplehtml::pictures::load_all;
//! use simplehtml_pictures::{Loader, MOST_PICTURES};
//!
//! let doc = simplehtml::normalize("<img src='data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACwAAAAAAQABAAACAkQBADs='>");
//! let pictures = load_all(&doc, &Loader::default(), MOST_PICTURES);
//! assert_eq!(pictures.values().next().map(|p| (p.width, p.height)), Some((1, 1)));
//! ```

#![warn(missing_docs)]

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
use simplehtml::pictures::{Picture, PictureLoader};
use simplehtml::{ImageSrc, Profile};

pub use simplehtml::pictures;

/// The most pictures one page should load, for [`pictures::load_all`]: past
/// it, the rest draw as boxes.
pub const MOST_PICTURES: usize = 24;

/// How big a picture may be: past any of these, it isn't loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// The most bytes of a picture's file.
    pub bytes: usize,
    /// The longest side, in pixels.
    pub side: u32,
    /// The most pixels.
    pub pixels: u64,
}

impl Default for Limits {
    /// 5 MB, 8192 pixels a side, 48 million pixels.
    fn default() -> Limits {
        Limits { bytes: 5 << 20, side: 8192, pixels: 48 << 20 }
    }
}

/// Which pages' web pictures are fetched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Remote {
    /// None: they draw as boxes.
    #[default]
    Never,
    /// First-party pages' only, not email's.
    FirstParty,
    /// Every page's, email's too: when the user has said so.
    Always,
}

/// Gets and decodes pictures as the module docs say.
#[derive(Clone, Debug, Default)]
pub struct Loader {
    /// How big a picture may be.
    pub limits: Limits,
    /// Which pages' web pictures are fetched. Without the `http` feature,
    /// none are, whatever this says.
    pub remote: Remote,
    /// The folder first-party pages' relative paths are read from. A path
    /// that leads out of it isn't read, nor is any for an untrusted page.
    pub base: Option<PathBuf>,
    /// An email's attachments by Content-ID, without its angle brackets.
    /// Looked up without regard to case.
    pub attachments: HashMap<String, Vec<u8>>,
}

impl Loader {
    /// A loader for an email with these attachments (Content-ID, bytes).
    pub fn with_attachments(attachments: impl IntoIterator<Item = (String, Vec<u8>)>) -> Loader {
        let attachments =
            attachments.into_iter().map(|(cid, bytes)| (cid.to_ascii_lowercase(), bytes)).collect();
        Loader { attachments, ..Loader::default() }
    }

    /// The bytes `src` names, if policy and limits let them be had.
    pub fn bytes(&self, src: &ImageSrc, profile: Profile) -> Option<Vec<u8>> {
        let bytes = match src {
            ImageSrc::Data { base64, .. } => unbase64(base64)?,
            ImageSrc::Cid(cid) => {
                let cid = cid.trim_matches(['<', '>']).to_ascii_lowercase();
                self.attachments.get(&cid)?.clone()
            }
            ImageSrc::Relative(path) if profile == Profile::FirstParty => {
                let file = inside(self.base.as_deref()?, path)?;
                if std::fs::metadata(&file).ok()?.len() > self.limits.bytes as u64 {
                    return None;
                }
                std::fs::read(file).ok()?
            }
            ImageSrc::Remote(url) => {
                let allowed = match self.remote {
                    Remote::Never => false,
                    Remote::FirstParty => profile == Profile::FirstParty,
                    Remote::Always => true,
                };
                if !allowed {
                    return None;
                }
                fetch(url, self.limits.bytes)?
            }
            ImageSrc::Relative(_) | ImageSrc::None => return None,
        };
        (bytes.len() <= self.limits.bytes).then_some(bytes)
    }
}

impl PictureLoader for Loader {
    fn load(&self, src: &ImageSrc, profile: Profile) -> Option<Picture> {
        decode(&self.bytes(src, profile)?, &self.limits)
    }
}

/// `path`, relative to `base`, if it stays inside it (after following links).
fn inside(base: &Path, path: &str) -> Option<PathBuf> {
    let path = path.split(['?', '#']).next()?;
    let relative = Path::new(path);
    if path.is_empty()
        || relative.components().any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }
    let base = base.canonicalize().ok()?;
    let file = base.join(relative).canonicalize().ok()?;
    file.starts_with(&base).then_some(file)
}

/// A `data:` URL's base64, with or without its padding and line breaks.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    let clean: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    let clean = clean.trim_end_matches('=');
    base64::engine::general_purpose::STANDARD_NO_PAD.decode(clean).ok()
}

#[cfg(feature = "http")]
fn fetch(url: &str, most: usize) -> Option<Vec<u8>> {
    let lower = url.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        return None;
    }
    let agent: ureq::Agent =
        ureq::Agent::config_builder().timeout_global(Some(std::time::Duration::from_secs(20))).build().into();
    let mut response =
        agent.get(url).header("Accept", "image/png, image/jpeg, image/gif, image/webp").call().ok()?;
    response.body_mut().with_config().limit(most as u64).read_to_vec().ok()
}

#[cfg(not(feature = "http"))]
fn fetch(_url: &str, _most: usize) -> Option<Vec<u8>> {
    None
}

/// A PNG, JPEG, GIF (its first frame) or WebP file decoded, told by its
/// bytes, not its name; None for anything else, a broken file, or one past
/// `limits`.
pub fn decode(bytes: &[u8], limits: &Limits) -> Option<Picture> {
    use image::ImageFormat;

    if bytes.len() > limits.bytes {
        return None;
    }
    let format = image::guess_format(bytes).ok()?;
    if !matches!(format, ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP) {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut caps = image::Limits::default();
    caps.max_image_width = Some(limits.side);
    caps.max_image_height = Some(limits.side);
    // The RGBA picture, and as much again for the decoder's own buffers.
    caps.max_alloc = Some(limits.pixels.saturating_mul(8));
    reader.limits(caps.clone());
    let (w, h) = reader.into_dimensions().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > limits.pixels {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(caps);
    let rgba = reader.decode().ok()?.into_rgba8();
    Some(Picture { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&vec![200; (w * h * 4) as usize]).unwrap();
        out
    }

    const GIF: &str = "R0lGODlhAQABAIAAAP///wAAACwAAAAAAQABAAACAkQBADs=";

    #[test]
    fn data_urls_and_attachments_load_for_any_page() {
        let loader = Loader::with_attachments([("Logo@Example".to_string(), png(3, 2))]);
        let data = ImageSrc::Data { mime: "image/gif".into(), base64: GIF.into() };
        for profile in [Profile::Untrusted, Profile::FirstParty] {
            assert_eq!(loader.load(&data, profile).map(|p| (p.width, p.height)), Some((1, 1)));
            let cid = ImageSrc::Cid("<logo@example>".into());
            assert_eq!(loader.load(&cid, profile).map(|p| (p.width, p.height)), Some((3, 2)));
        }
        assert_eq!(loader.load(&ImageSrc::Cid("other".into()), Profile::Untrusted), None);
    }

    #[test]
    fn email_never_fetches_unless_told_to() {
        let remote = ImageSrc::Remote("https://tracker.invalid/pixel.gif".into());
        let loader = Loader::default();
        assert_eq!(loader.bytes(&remote, Profile::Untrusted), None);
        assert_eq!(loader.bytes(&remote, Profile::FirstParty), None);
        let first = Loader { remote: Remote::FirstParty, ..Loader::default() };
        // Not even tried for email: no request is made.
        assert_eq!(first.bytes(&remote, Profile::Untrusted), None);
    }

    #[test]
    fn local_files_only_for_first_party_pages_and_inside_the_folder() {
        let dir = std::env::temp_dir().join(format!("simplehtml-pictures-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("img")).unwrap();
        std::fs::write(dir.join("img/a.png"), png(4, 4)).unwrap();
        let loader = Loader { base: Some(dir.join("img")), ..Loader::default() };
        let src = |p: &str| ImageSrc::Relative(p.into());
        assert!(loader.load(&src("a.png"), Profile::FirstParty).is_some());
        assert!(loader.load(&src("./a.png?v=2"), Profile::FirstParty).is_some());
        assert_eq!(loader.load(&src("a.png"), Profile::Untrusted), None, "never for email");
        std::fs::write(dir.join("secret.png"), png(1, 1)).unwrap();
        for escape in ["../secret.png", "/etc/hosts", "img/../../secret.png"] {
            assert_eq!(loader.load(&src(escape), Profile::FirstParty), None, "{escape}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_pictures_within_limits_decode() {
        let limits = Limits::default();
        assert!(decode(&png(10, 10), &limits).is_some());
        assert_eq!(decode(b"<svg></svg>", &limits), None, "only the four formats");
        assert_eq!(decode(&png(10, 10)[..40], &limits), None, "a broken file");
        let small = Limits { side: 8, ..limits };
        assert_eq!(decode(&png(10, 4), &small), None, "a side too long");
        let few = Limits { pixels: 50, ..limits };
        assert_eq!(decode(&png(10, 10), &few), None, "too many pixels");
        let short = Limits { bytes: 20, ..limits };
        assert_eq!(decode(&png(10, 10), &short), None, "too many bytes");
    }

    #[test]
    fn a_page_loads_each_source_once_and_no_more_than_it_may() {
        use std::cell::Cell;

        struct Counting(Cell<usize>);
        impl PictureLoader for Counting {
            fn load(&self, _: &ImageSrc, _: Profile) -> Option<Picture> {
                self.0.set(self.0.get() + 1);
                Some(Picture { width: 1, height: 1, rgba: vec![0; 4] })
            }
        }
        let html: String =
            (0..30).map(|i| format!("<img src='cid:p{}'>", i % 27)).collect::<Vec<_>>().join("");
        let doc = simplehtml::normalize(&html);
        let counting = Counting(Cell::new(0));
        let got = pictures::load_all(&doc, &counting, MOST_PICTURES);
        assert_eq!(counting.0.get(), MOST_PICTURES, "24 of the 27 sources tried");
        // The first three sources are used twice.
        assert_eq!(got.len(), MOST_PICTURES + 3);
    }
}
