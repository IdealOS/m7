//! An email's pictures from the web, fetched only when the user asks.
//!
//! A picture an email loads from the web tells its sender that the email was
//! opened, when, and from what address, so Mail shows none by default. When
//! the user presses "Show pictures", the app sets the Email's
//! `showWebImages`; maild follows emails so marked that don't have their
//! `webImages` yet ([`follow`]), fetches each picture the safe way
//! (`webimage`: through the sandboxed net-fetch, HTTPS to public addresses
//! only, PNG and JPEG of a size that can be shown) and writes them by URL
//! ([`load`]), each a cached blob's hash. The html node draws them from those
//! blobs; nothing else fetches them. dbd lets them go after
//! `webimage::CACHE_DAYS`, or when the user clears the cache; Mail then offers
//! "Show pictures" again, which clears `webImages` so they're fetched anew.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fetch::helper::Fetch;
use protocol::db::Query;
use protocol::progress::Progress;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::watch;

use crate::docs::Docs;
use crate::sync::EMAIL;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// What fetches pictures: net-fetch, from beside maild's own program.
static FETCH: OnceLock<Arc<dyn Fetch + Send + Sync>> = OnceLock::new();

/// Fetch pictures with `fetch` (net-fetch, normally). Without it, emails'
/// pictures from the web and contacts' photos are never fetched.
pub fn set_fetch(fetch: Arc<dyn Fetch + Send + Sync>) {
    let _ = FETCH.set(fetch);
}

/// What [`set_fetch`] gave.
pub(crate) fn fetcher() -> Option<Arc<dyn Fetch + Send + Sync>> {
    FETCH.get().cloned()
}

/// How many times a picture that couldn't be fetched now (no network, a busy
/// server) is tried, a little apart, before the email shows a box for it.
pub const TRIES: u32 = 3;
/// How long between tries.
pub const RETRY: Duration = Duration::from_secs(20);
/// Most emails' pictures fetched in one pass.
const PER_PASS: u32 = 20;

/// The emails whose pictures were asked for and haven't been fetched.
pub fn waiting() -> Query {
    Query {
        filter: json!({"showWebImages": true, "webImages": {"$exists": false}})
            .as_object()
            .cloned()
            .unwrap_or_default(),
        fields: vec!["htmlTree".into(), "subject".into()],
        limit: Some(PER_PASS),
        ..Query::all(EMAIL)
    }
}

/// How an email's pictures are coming: none until they start.
pub type Told = watch::Sender<Option<Progress>>;

/// Fetch the pictures of every email waiting for them (see [`waiting`]),
/// telling how each email's are coming on `told(id)`, and `done(id)` when
/// they're written.
pub async fn load_waiting<D: Docs>(
    docs: &D,
    told: impl Fn(&str, &str) -> Told,
    done: impl Fn(&str),
) -> Result<(), String> {
    let Some(fetch) = FETCH.get() else { return Ok(()) };
    for email in docs.query(waiting()).await? {
        let subject = email.data.get("subject").and_then(Value::as_str).unwrap_or("");
        let told = told(&email.id, subject);
        let r = load(docs, fetch.clone(), &email.id, email.data.get("htmlTree"), RETRY, &told).await;
        drop(told);
        done(&email.id);
        r?;
    }
    Ok(())
}

/// Fetch the pictures from the web email `id`'s `tree` shows with `fetch`,
/// and write them to it as `webImages`: cached blobs' hashes by URL. One that can't be had
/// is left out (it draws as a box); one that couldn't be fetched now is tried
/// [`TRIES`] times, `wait` apart.
pub async fn load<D: Docs>(
    docs: &D,
    fetch: Arc<dyn Fetch + Send + Sync>,
    id: &str,
    tree: Option<&Value>,
    wait: Duration,
    told: &Told,
) -> Result<(), String> {
    let srcs = tree
        .and_then(|t| simplehtml::Doc::deserialize(t).ok())
        .map(|doc| webimage::remote_srcs(&doc))
        .unwrap_or_default();
    let total = srcs.len() as u64;
    let mut done = 0;
    told.send_replace(Some(Progress::items(done, Some(total))));
    let mut images = Map::new();
    let mut left: Vec<String> = srcs;
    for attempt in 1..=TRIES {
        let mut again = Vec::new();
        for src in left {
            let f = fetch.clone();
            let url = src.clone();
            let bytes = told.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                webimage::fetch_up_to_with(f.as_ref(), &url, webimage::MAX_BYTES, &mut |p| {
                    bytes.send_modify(|now| {
                        if let Some(now) = now {
                            now.item = Some(Box::new(p));
                        }
                    })
                })
            })
            .await
            .unwrap_or_else(|e| webimage::Outcome::Later(e.to_string()));
            if !matches!(outcome, webimage::Outcome::Later(_)) {
                done += 1;
            }
            told.send_replace(Some(Progress::items(done, Some(total))));
            match outcome {
                webimage::Outcome::Got(bytes) => {
                    let hash = docs.put_blob(bytes).await?;
                    docs.cache_blob(&hash, id, webimage::cache_until(now_ms())).await?;
                    images.insert(src, hash.into());
                }
                webimage::Outcome::Gone(why) => log::info!("maild: no picture from {src}: {why}"),
                webimage::Outcome::TooBig(_) => log::info!("maild: the picture from {src} is too big"),
                webimage::Outcome::Later(why) => {
                    log::info!("maild: couldn't fetch a picture from {src} now: {why}");
                    again.push(src);
                }
            }
        }
        left = again;
        if left.is_empty() || attempt == TRIES {
            break;
        }
        tokio::time::sleep(wait).await;
    }
    let patch = json!({"webImages": images}).as_object().cloned().unwrap_or_default();
    docs.update(id, patch).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::StoreDocs;
    use fetch::{Error, Fetched, Request, Response};
    use std::sync::Mutex;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![90u8; (w * h * 3) as usize]).unwrap();
        out
    }

    /// A pretend web: the picture, a missing one, and one whose server is
    /// down until its third try.
    #[derive(Default)]
    struct Web(Mutex<Vec<String>>);

    impl Fetch for Web {
        fn fetch(&self, req: &Request) -> Result<Fetched, Error> {
            let mut asked = self.0.lock().unwrap();
            asked.push(req.url.clone());
            let ok = |body| Ok(Fetched::Ok(Response { status: 200, body, ..Response::default() }));
            match req.url.as_str() {
                "https://shop.example/sale.png" => ok(png(20, 10)),
                "https://slow.example/hero.png"
                    if asked.iter().filter(|u| u.contains("slow")).count() >= 3 =>
                {
                    ok(png(8, 8))
                }
                "https://slow.example/hero.png" => Err(Error::Timeout),
                _ => Ok(Fetched::Ok(Response { status: 404, ..Response::default() })),
            }
        }
    }

    #[tokio::test]
    async fn an_emails_pictures_are_fetched_once_asked_for() {
        let docs = StoreDocs::new();
        let tree = serde_json::to_value(simplehtml::normalize(
            "<img src='https://shop.example/sale.png'><img src='https://shop.example/gone.png'>\
             <img src='http://slow.example/hero.png'><img src='cid:logo@shop'>",
        ))
        .unwrap();
        let mut data = json!({"from": {"address": "shop@example.com"}, "date": 1, "htmlTree": tree.clone()})
            .as_object()
            .cloned()
            .unwrap();
        let plain = docs.create(EMAIL, data.clone()).await.unwrap();
        data.insert("showWebImages".into(), true.into());
        let asked = docs.create(EMAIL, data).await.unwrap();

        // Only the email the user asked for is waiting.
        let ids: Vec<String> = docs.query(waiting()).await.unwrap().into_iter().map(|d| d.id).collect();
        assert_eq!(ids, std::slice::from_ref(&asked.id));
        assert_ne!(plain.id, asked.id);

        let web = Arc::new(Web::default());
        let told = Told::new(None);
        let heard = told.subscribe();
        load(&docs, web.clone(), &asked.id, Some(&tree), Duration::ZERO, &told).await.unwrap();
        // Three pictures from the web (not the inline one), each dealt with.
        assert_eq!(*heard.borrow(), Some(Progress::items(3, Some(3))));
        let after = docs.query(Query::all(EMAIL)).await.unwrap();
        let email = after.iter().find(|d| d.id == asked.id).unwrap();
        assert_eq!(
            email.data["webImages"],
            json!({
                "https://shop.example/sale.png": ::db::sha256::hex(&png(20, 10)),
                "http://slow.example/hero.png": ::db::sha256::hex(&png(8, 8)),
            })
        );
        // The missing one was asked for once; the slow one, as https:, till it came.
        let urls = web.0.lock().unwrap().clone();
        assert_eq!(urls.iter().filter(|u| u.contains("gone")).count(), 1);
        assert_eq!(urls.iter().filter(|u| *u == "https://slow.example/hero.png").count(), 3);
        assert!(docs.query(waiting()).await.unwrap().is_empty(), "done");
        assert!(!after.iter().find(|d| d.id == plain.id).unwrap().data.contains_key("webImages"));
        // Cached copies for the email, which its history doesn't keep.
        let store = docs.0.borrow();
        assert_eq!(
            store.cache_docs(&::db::sha256::hex(&png(20, 10))).unwrap(),
            std::slice::from_ref(&asked.id)
        );
        assert_eq!(store.cache_usage().unwrap().blobs, 2);
    }
}
