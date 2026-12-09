//! Pictures from the web, for a page the html node shows: an article in Feeds,
//! an email in Mail. A page names them by `https:` (or `http:`) URL; this finds
//! them in its simple HTML tree ([`remote_srcs`]), fetches each the one safe
//! way ([`fetch_one`]), and checks what came back before it's kept
//! ([`check`]). The service keeps each picture as a cached blob, for
//! [`CACHE_DAYS`], and gives the page a map from URL to blob hash, which the
//! html node draws from like an email's inline `cid:` pictures.
//!
//! What keeps this safe:
//!
//! - **Fetched only through net-fetch** ([`fetch::helper::NetFetch`]): its own
//!   sandbox and user, TCP to port 443 only, HTTPS with certificates checked,
//!   every address it resolves to public (never the local network or the
//!   device itself), each redirect checked again, no cookies, no `Referer`.
//!   An `http:` picture is asked for as `https:`, never in the clear.
//! - **Bounded**: at most [`MAX_IMAGES`] pictures a page, [`MAX_BYTES`] each,
//!   and a size the compositor will draw ([`MAX_SIDE`], [`MAX_PIXELS`]).
//! - **Only PNG and JPEG**, told by their bytes, not the server's word, and
//!   their headers read before anything is kept. The compositor decodes them
//!   with pure-Rust decoders (the `png` and `jpeg-decoder` crates, no C
//!   libraries), off its frame loop, so a hostile file can fail to decode but
//!   can't corrupt memory.

use fetch::helper::Fetch;
use fetch::{Error, Fetched, Request};

/// The most pictures one page fetches; past it, the rest draw as boxes.
pub const MAX_IMAGES: usize = 24;
/// The largest picture fetched without being asked, in bytes. A bigger one
/// is [`Outcome::TooBig`]: the page offers to load it ([`fetch_up_to`]).
pub const MAX_BYTES: usize = 5 * 1024 * 1024;
/// The largest picture fetched when the user asks for it, in bytes.
pub const MAX_ASKED_BYTES: usize = fetch::MAX_ASKED_BODY;
/// The longest side a PNG may have: what the compositor shows.
pub const MAX_SIDE: u32 = 4096;
/// The longest side a JPEG may have. The compositor decodes a bigger JPEG
/// scaled down by up to 8, so it may be bigger than [`MAX_SIDE`].
pub const MAX_JPEG_SIDE: u32 = 4 * MAX_SIDE;
/// The most pixels a picture may have.
pub const MAX_PIXELS: u64 = 48 * 1024 * 1024;
/// The longest URL fetched.
pub const MAX_URL: usize = 2048;
/// What's asked for: only what the compositor draws, so a server that can
/// send WebP or AVIF sends JPEG or PNG instead.
pub const ACCEPT: &str = "image/png, image/jpeg;q=0.9";

/// How long a picture is kept, in days, from when it was fetched. Pictures
/// are cached blobs (see `protocol::db`'s `cache_blob`): dbd lets them go
/// after this, or when the user clears the cache in Settings, and the page
/// shows boxes for them until they're fetched again.
pub const CACHE_DAYS: i64 = 30;

/// Until when a picture fetched at `now` (ms since the epoch) is kept.
pub fn cache_until(now: i64) -> i64 {
    now.saturating_add(CACHE_DAYS * 24 * 3600 * 1000)
}

/// The kinds of picture kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

/// A picture that passed [`check`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    pub format: Format,
    pub width: u32,
    pub height: u32,
}

/// Whether `bytes` is a PNG or JPEG the compositor can show, from its first
/// bytes and its header: its kind and size, or why not.
pub fn check(bytes: &[u8]) -> Result<Checked, String> {
    check_up_to(bytes, MAX_BYTES)
}

/// [`check`], taking up to `max_bytes`.
pub fn check_up_to(bytes: &[u8], max_bytes: usize) -> Result<Checked, String> {
    if bytes.len() > max_bytes {
        return Err(format!("{} bytes is too big", bytes.len()));
    }
    let (format, width, height, max_side) = if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
        decoder.read_info().map_err(|e| format!("not a JPEG: {e}"))?;
        let info = decoder.info().ok_or("the JPEG has no size")?;
        (Format::Jpeg, u32::from(info.width), u32::from(info.height), MAX_JPEG_SIDE)
    } else if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let reader = png::Decoder::new(std::io::Cursor::new(bytes))
            .read_info()
            .map_err(|e| format!("not a PNG: {e}"))?;
        (Format::Png, reader.info().width, reader.info().height, MAX_SIDE)
    } else {
        return Err("not a PNG or a JPEG".into());
    };
    if width == 0 || height == 0 {
        return Err("the picture is empty".into());
    }
    if width.max(height) > max_side || u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("{width}x{height} is too big"));
    }
    Ok(Checked { format, width, height })
}

/// The pictures `doc` names by web URL, each once, in the page's order: at
/// most [`MAX_IMAGES`], and none longer than [`MAX_URL`].
pub fn remote_srcs(doc: &simplehtml::Doc) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for node in &doc.nodes {
        if let simplehtml::Kind::Image(simplehtml::Image { src: simplehtml::ImageSrc::Remote(url), .. }) =
            &node.kind
            && url.len() <= MAX_URL
            && fetch_url(url).is_some()
            && !out.contains(url)
        {
            out.push(url.clone());
            if out.len() == MAX_IMAGES {
                break;
            }
        }
    }
    out
}

/// What's fetched for picture `src`: an `https:` URL as it is, an `http:` one
/// as `https:` (never in the clear); nothing for anything else.
pub fn fetch_url(src: &str) -> Option<String> {
    let src = src.trim();
    let scheme = src.split_once(':').map(|(s, _)| s)?;
    if scheme.eq_ignore_ascii_case("https") {
        Some(src.to_string())
    } else if scheme.eq_ignore_ascii_case("http") {
        src[5..].starts_with("//").then(|| format!("https:{}", &src[5..]))
    } else {
        None
    }
}

/// What came of fetching a picture.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// It, checked.
    Got(Vec<u8>),
    /// It can't be had: there's none, it isn't a picture that can be shown, or
    /// it may not be fetched. Not worth asking again.
    Gone(String),
    /// It couldn't be fetched now (no network, a slow or busy server): worth
    /// asking again later.
    Later(String),
    /// It's bigger than was asked for: its size in bytes, when that's known.
    /// The user may ask for it ([`fetch_up_to`] with [`MAX_ASKED_BYTES`]).
    TooBig(Option<u64>),
}

/// Fetch picture `src` with `fetch` (net-fetch, in a service) and check it.
pub fn fetch_one(fetch: &dyn Fetch, src: &str) -> Outcome {
    fetch_up_to(fetch, src, MAX_BYTES)
}

/// [`fetch_one`], taking a picture of up to `max_bytes` (at most
/// [`MAX_ASKED_BYTES`]).
pub fn fetch_up_to(fetch: &dyn Fetch, src: &str, max_bytes: usize) -> Outcome {
    fetch_inner(fetch, src, max_bytes, None)
}

/// [`fetch_up_to`], telling `progress` how the picture's coming as it comes.
pub fn fetch_up_to_with(
    fetch: &dyn Fetch,
    src: &str,
    max_bytes: usize,
    progress: &mut dyn FnMut(fetch::Progress),
) -> Outcome {
    fetch_inner(fetch, src, max_bytes, Some(progress))
}

fn fetch_inner(
    fetch: &dyn Fetch,
    src: &str,
    max_bytes: usize,
    progress: Option<&mut dyn FnMut(fetch::Progress)>,
) -> Outcome {
    let Some(url) = fetch_url(src).filter(|_| src.len() <= MAX_URL) else {
        return Outcome::Gone("not a web address".into());
    };
    let max_bytes = max_bytes.min(MAX_ASKED_BYTES);
    let req = Request {
        url,
        accept: Some(ACCEPT.into()),
        max_body: (max_bytes > fetch::MAX_BODY).then_some(max_bytes),
        progress: progress.is_some(),
        ..Request::default()
    };
    let fetched = match progress {
        Some(progress) => fetch.fetch_with_progress(&req, progress),
        None => fetch.fetch(&req),
    };
    match fetched {
        Ok(Fetched::Ok(r)) if r.status == 200 && r.body.len() > max_bytes => {
            Outcome::TooBig(Some(r.body.len() as u64))
        }
        Ok(Fetched::Ok(r)) if r.status == 200 => match check_up_to(&r.body, max_bytes) {
            Ok(_) => Outcome::Got(r.body),
            Err(why) => Outcome::Gone(why),
        },
        Ok(Fetched::Ok(r)) if r.status == 408 || r.status == 429 || r.status >= 500 => {
            Outcome::Later(format!("the server answered {}", r.status))
        }
        Ok(Fetched::Ok(r)) => Outcome::Gone(format!("the server answered {}", r.status)),
        Ok(Fetched::NotModified) => Outcome::Later("the server said it hadn't changed".into()),
        Err(Error::TooBig) => Outcome::TooBig(None),
        Err(e @ (Error::Dns(_) | Error::Connect(_) | Error::Timeout)) => Outcome::Later(format!("{e:?}")),
        Err(e) => Outcome::Gone(format!("{e:?}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fetch::Response;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![90u8; (w * h * 3) as usize]).unwrap();
        out
    }

    #[test]
    fn only_pngs_and_jpegs_of_a_size_that_can_be_shown_pass() {
        assert_eq!(check(&png(30, 20)), Ok(Checked { format: Format::Png, width: 30, height: 20 }));
        assert!(check(&png(MAX_SIDE + 1, 1)).unwrap_err().contains("too big"));
        // A header that claims a huge picture is refused before anything decodes it.
        let mut huge = png(1, 1);
        huge[16..20].copy_from_slice(&40_000u32.to_be_bytes());
        huge[20..24].copy_from_slice(&40_000u32.to_be_bytes());
        assert!(check(&huge).is_err());
        // A GIF, an SVG, HTML: not kept, whatever the server called them.
        assert!(check(b"GIF89a\x01\x00\x01\x00").is_err());
        assert!(check(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
        assert!(check(b"\x89PNG\r\n\x1a\nnonsense").is_err());
        assert!(check(&[0xff, 0xd8, 0xff, 0xe0, 0, 0]).is_err());
        assert!(check(&vec![0u8; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn a_pages_web_pictures_are_found_once_each() {
        let doc = simplehtml::normalize_at(
            r#"<img src="https://a.example/1.png"><img src="/2.jpg"><img src="https://a.example/1.png">
               <img src="cid:x@y"><img src="ftp://a.example/3.png"><img src="data:image/png;base64,iVBO">"#,
            Some("http://a.example/feed"),
            &simplehtml::Limits::default(),
        );
        assert_eq!(remote_srcs(&doc), ["https://a.example/1.png", "http://a.example/2.jpg"]);
        let many: String = (0..40).map(|i| format!("<img src='https://a.example/{i}.png'>")).collect();
        assert_eq!(remote_srcs(&simplehtml::normalize(&many)).len(), MAX_IMAGES);
    }

    #[test]
    fn http_pictures_are_fetched_as_https() {
        assert_eq!(fetch_url("http://a.example/x.png").as_deref(), Some("https://a.example/x.png"));
        assert_eq!(fetch_url("HTTPS://a.example/x.png").as_deref(), Some("HTTPS://a.example/x.png"));
        assert_eq!(fetch_url("javascript:alert(1)"), None);
        assert_eq!(fetch_url("http:x.png"), None);
        assert_eq!(fetch_url("file:///etc/passwd"), None);
    }

    struct Web(Result<Fetched, Error>, std::sync::Mutex<Vec<Request>>);

    impl Fetch for Web {
        fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
            self.1.lock().unwrap().push(req.clone());
            self.0.clone()
        }
    }

    fn answer(status: u16, body: Vec<u8>) -> Result<Fetched, Error> {
        Ok(Fetched::Ok(Response { status, body, ..Response::default() }))
    }

    #[test]
    fn a_fetch_says_whether_to_ask_again() {
        let web = Web(answer(200, png(4, 4)), Default::default());
        assert_eq!(fetch_one(&web, "http://a.example/x.png"), Outcome::Got(png(4, 4)));
        let asked = web.1.lock().unwrap()[0].clone();
        assert_eq!((asked.url.as_str(), asked.accept.as_deref()), ("https://a.example/x.png", Some(ACCEPT)));
        let gone =
            |r| matches!(fetch_one(&Web(r, Default::default()), "https://a.example/x"), Outcome::Gone(_));
        let later =
            |r| matches!(fetch_one(&Web(r, Default::default()), "https://a.example/x"), Outcome::Later(_));
        assert!(gone(answer(200, b"<html>".to_vec())), "a page, not a picture");
        assert!(gone(answer(404, vec![])));
        assert!(gone(Err(Error::Forbidden("10.0.0.1".into()))), "the local network");
        assert!(later(answer(503, vec![])));
        assert!(later(answer(429, vec![])));
        assert!(later(Err(Error::Timeout)));
        assert!(later(Err(Error::Dns("no network".into()))));
        assert!(!gone(answer(200, png(4, 4))));
    }

    #[test]
    fn a_big_picture_waits_to_be_asked_for() {
        let at = |r, max| fetch_up_to(&Web(r, Default::default()), "https://a.example/x.jpg", max);
        assert_eq!(at(Err(Error::TooBig), MAX_BYTES), Outcome::TooBig(None));
        assert_eq!(
            at(answer(200, vec![0; MAX_BYTES + 1]), MAX_BYTES),
            Outcome::TooBig(Some(MAX_BYTES as u64 + 1))
        );
        // Asked for: a bigger body is asked of net-fetch, and taken.
        let mut big = png(4, 4);
        big.resize(12 << 20, 0);
        let web = Web(answer(200, big.clone()), Default::default());
        assert_eq!(fetch_up_to(&web, "https://a.example/x.png", MAX_ASKED_BYTES), Outcome::Got(big));
        assert_eq!(web.1.lock().unwrap()[0].max_body, Some(MAX_ASKED_BYTES));
        // Not asked for: net-fetch's own limit.
        let web = Web(answer(200, png(4, 4)), Default::default());
        fetch_one(&web, "https://a.example/x.png");
        assert_eq!(web.1.lock().unwrap()[0].max_body, None);
    }
}
