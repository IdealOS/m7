//! The pictures on a timeline's posts: small copies, fetched from Bluesky's own
//! picture servers by the sandboxed net-fetch when the app asks for each.
//! [`webimage`] checks a picture's header before it's kept; nothing here
//! decodes one.

use std::sync::Arc;

use fetch::helper::Fetch;
use webimage::Outcome;

/// What fetches: net-fetch, or a pretend one.
pub type Fetcher = Arc<dyn Fetch + Send + Sync>;

/// How many are fetched at once: each fetch is a process.
pub const AT_ONCE: usize = 4;
/// How long the app that asked may read one, in ms: a day.
pub const KEEP_MS: i64 = 24 * 60 * 60 * 1000;

/// Bluesky's picture server, and where the pictures of its videos are. Nothing
/// else is fetched, so the grant to use sociald isn't one to read the web.
const PICTURES: &str = "https://cdn.bsky.app/img/";
const VIDEOS: &str = "https://video.bsky.app/";

/// The address to fetch the picture at `url` from, if it's on Bluesky's
/// servers. They send WebP, which Moxon doesn't show, unless the address ends
/// with the format, whatever a request says it accepts.
pub fn address(url: &str) -> Option<String> {
    if url.starts_with(VIDEOS) {
        return Some(url.to_string());
    }
    let (did, name) = url.strip_prefix(PICTURES)?.rsplit_once('/')?;
    let name = name.split_once('@').map_or(name, |(cid, _)| cid);
    Some(format!("{PICTURES}{did}/{name}@jpeg"))
}

/// The picture at `address`, checked; or whether it's gone for good.
pub fn fetch(fetch: &dyn Fetch, address: &str) -> Result<Vec<u8>, Missing> {
    match webimage::fetch_one(fetch, address) {
        Outcome::Got(bytes) => Ok(bytes),
        Outcome::Later(why) => Err(Missing::Now(why)),
        Outcome::Gone(why) => Err(Missing::Gone(why)),
        Outcome::TooBig(_) => Err(Missing::Gone("the picture is too big".into())),
    }
}

/// Why there's no picture: none to be had, or not now.
#[derive(Debug, PartialEq)]
pub enum Missing {
    Gone(String),
    Now(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_are_asked_for_as_jpegs_from_blueskys_servers_only() {
        let plain = "https://cdn.bsky.app/img/feed_thumbnail/plain/did:plc:a/cid";
        let jpeg = format!("{plain}@jpeg");
        assert_eq!(address(plain).as_deref(), Some(jpeg.as_str()));
        assert_eq!(address(&jpeg).as_deref(), Some(jpeg.as_str()));
        assert_eq!(address(&format!("{plain}@webp")).as_deref(), Some(jpeg.as_str()));
        let video = "https://video.bsky.app/watch/did/cid/thumbnail.jpg";
        assert_eq!(address(video).as_deref(), Some(video));
        for other in [
            "https://cdn.bsky.app.example/img/a/b",
            "https://cdn.bsky.app@evil.example/img/a/b",
            "http://cdn.bsky.app/img/a/b",
            "https://example.com/a.jpg",
            "",
        ] {
            assert_eq!(address(other), None, "{other}");
        }
    }
}
