//! The `weblite` service (see `protocol::weblite`): simple web pages for the
//! Web Lite app.
//!
//! weblited joins three things that each do their part apart from it: the
//! sandboxed `net-fetch` ([`fetch::helper`]) fetches the page, its style
//! sheets and its pictures; the sandboxed [`worker`] makes the page into a
//! simple HTML tree, and an SVG picture into a PNG; and [`webimage`] checks
//! the pictures.

pub mod embedded;
pub mod fake;
pub mod malloc;
pub mod sheets;
pub mod svg;
pub mod worker;

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::service::{error, parse, put_blob, to_value};
use bus_client::{Client, Incoming};
use fetch::helper::Fetch;
use fetch::{Fetched, Request, Response};
use protocol::BusError;
use protocol::bus::{Sender, code as bus_code};
use protocol::db::{self, CacheBlobParams, DocsResult};
use protocol::weblite::{MAX_URL, WebLitePage, WebLiteParams, WebLitePicture, code, method};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use worker::{Answer, Job, MAX_IMPORTS, MAX_SHEET_BYTES};

/// What `User-Agent` says.
const USER_AGENT: &str = "IdealOS-WebLite/0.1";
const ACCEPT_PAGE: &str = "text/html, application/xhtml+xml, text/plain;q=0.8, */*;q=0.1";
/// What's asked for as a picture: what webimage takes, or an SVG to draw.
const ACCEPT_PICTURE: &str = "image/png, image/jpeg;q=0.9, image/svg+xml;q=0.8";
/// How long a page waits for its style sheets, which come at once: it shows
/// without those that take longer.
const SHEETS_TIME: Duration = Duration::from_secs(8);
/// How many pages, and how many pictures, are fetched at once: each fetch is
/// a process.
const PAGES_AT_ONCE: usize = 3;
const PICTURES_AT_ONCE: usize = 6;
/// How long a page's pictures are kept, in ms: a day.
const PICTURE_KEEP_MS: i64 = 24 * 60 * 60 * 1000;

/// Reads a page: the sandboxed worker, or (in tests) [`worker::work`] itself.
pub type Read = Arc<dyn Fn(&Job, &[u8]) -> Result<Answer, String> + Send + Sync>;
pub type Fetcher = Arc<dyn Fetch + Send + Sync>;

pub struct Weblited {
    fetch: Fetcher,
    read: Read,
    pages: Semaphore,
    pictures: Semaphore,
}

impl Weblited {
    pub fn new(fetch: Fetcher, read: Read) -> Weblited {
        Weblited {
            fetch,
            read,
            pages: Semaphore::new(PAGES_AT_ONCE),
            pictures: Semaphore::new(PICTURES_AT_ONCE),
        }
    }

    async fn handle(
        &self,
        bus: &Client,
        from: Option<&Sender>,
        method: &str,
        params: Value,
    ) -> Result<Value, BusError> {
        let turn = match method {
            method::PAGE => &self.pages,
            method::PICTURE => &self.pictures,
            other => return Err(error(bus_code::BAD_REQUEST, format!("weblite has no method {other:?}"))),
        };
        let WebLiteParams { url } = parse(params)?;
        if url.len() > MAX_URL {
            return Err(error(bus_code::BAD_REQUEST, format!("an address is at most {MAX_URL} bytes")));
        }
        let _turn = turn.acquire().await.expect("never closed");
        let (fetch, read) = (self.fetch.clone(), self.read.clone());
        if method == method::PAGE {
            let (mut page, embedded) = blocking(move || page(&fetch, &read, &url)).await??;
            // The pictures it carries in itself, kept as its other pictures
            // are. One that can't be kept shows its label.
            for (name, bytes) in embedded {
                let Ok(hash) = put_blob(bus, bytes).await else { continue };
                if let Some(Sender::App { app, .. }) = from
                    && share(bus, &hash, app).await.is_err()
                {
                    continue;
                }
                page.embedded.insert(name, hash);
            }
            return Ok(to_value(page));
        }
        let bytes = blocking(move || picture(&fetch, &read, &url)).await??;
        let hash = put_blob(bus, bytes).await.map_err(|e| error(code::UNREADABLE, e))?;
        if let Some(Sender::App { app, .. }) = from {
            share(bus, &hash, app).await.map_err(|e| error(code::UNREADABLE, e))?;
        }
        Ok(to_value(WebLitePicture { hash }))
    }
}

/// Let `app` read picture `hash`: an app reads a blob only through a document
/// it may read, so it's kept for a while as a cached copy for the app's own
/// `App` document, which every app may read. One that isn't installed (in
/// app-shot) has none, and is left as it is.
async fn share(bus: &Client, hash: &str, app: &str) -> Result<(), String> {
    let query = json!({"type": "App", "where": {"id": app}, "fields": ["id"], "limit": 1});
    let found = ask(bus, db::method::QUERY, query).await?;
    let Some(doc) = parse::<DocsResult>(found).map_err(|e| e.message)?.docs.into_iter().next() else {
        return Ok(());
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let keep = CacheBlobParams { hash: hash.into(), doc: doc.id, expires: now + PICTURE_KEEP_MS };
    ask(bus, db::method::CACHE_BLOB, to_value(keep)).await.map(|_| ())
}

async fn ask(bus: &Client, method: &str, params: Value) -> Result<Value, String> {
    bus.request(db::SERVICE, method, params).await.map_err(|e| format!("db: {e}"))
}

/// Run `f` off the bus's thread.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, BusError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| error(code::UNREADABLE, format!("loading stopped: {e}")))
}

/// A picture a page carries in itself: its name in the page's tree, and its bytes.
pub type Embedded = (String, Vec<u8>);

/// The page at `url`, with its style sheets, and the pictures it carries in
/// itself, taken out of its tree.
pub fn page(fetch: &Fetcher, read: &Read, url: &str) -> Result<(WebLitePage, Vec<Embedded>), BusError> {
    let url = webimage::fetch_url(url)
        .ok_or_else(|| error(code::UNREACHABLE, "Web Lite opens only web addresses (https://)."))?;
    let r = get(fetch.as_ref(), url, ACCEPT_PAGE).map_err(|why| error(code::UNREACHABLE, why))?;
    let (kind, charset) = content_type(r.content_type.as_deref().unwrap_or(""));
    let (body, plain) = match kind.as_str() {
        "" | "text/html" | "application/xhtml+xml" => (r.body, false),
        k if k.starts_with("text/") || k == "application/json" => (r.body, true),
        // A picture on its own is a page of just it.
        k if k.starts_with("image/") => {
            let src = r.url.replace('&', "&amp;").replace('"', "&quot;");
            (format!("<img src=\"{src}\">").into_bytes(), false)
        }
        k => return Err(error(code::UNREADABLE, format!("Web Lite can't show this kind of file ({k})."))),
    };
    let mut job = Job { url: r.url, charset, plain, sheets: None, imports: Vec::new(), svg: false };
    let failed = |why| error(code::UNREADABLE, format!("The page couldn't be shown: {why}."));
    let mut answer = read(&job, &body).map_err(failed)?;
    if let Answer::Sheets(urls) = answer {
        job.sheets = Some(style_sheets(fetch, urls, SHEETS_TIME));
        answer = read(&job, &body).map_err(failed)?;
    }
    // What those sheets import, a level at a time. Each round adds to what's
    // been fetched, so there are no more rounds than imports.
    while let Answer::Imports(urls) = answer {
        let new: Vec<String> =
            urls.into_iter().filter(|u| !job.imports.iter().any(|(had, _)| had == u)).collect();
        if new.is_empty() || job.imports.len() + new.len() > MAX_IMPORTS {
            return Err(failed("its style sheets never came".into()));
        }
        let sheets = style_sheets(fetch, new.iter().cloned().map(Some).collect(), SHEETS_TIME);
        job.imports.extend(new.into_iter().zip(sheets));
        answer = read(&job, &body).map_err(failed)?;
    }
    let Answer::Page(mut doc) = answer else { return Err(failed("its style sheets never came".into())) };
    let embedded = embedded::take(&mut doc);
    let pictures = webimage::remote_srcs(&doc);
    let page = WebLitePage {
        url: job.url,
        title: doc.title.clone(),
        html_tree: to_value(&doc),
        pictures,
        embedded: Default::default(),
    };
    Ok((page, embedded))
}

/// The style sheets at `urls`, by position, all fetched at once: `None` for
/// one that can't be had within `time`, isn't CSS or is too big.
fn style_sheets(fetch: &Fetcher, urls: Vec<Option<String>>, time: Duration) -> Vec<Option<String>> {
    let mut sheets = vec![None; urls.len()];
    let (send, came) = std::sync::mpsc::channel();
    for (i, url) in urls.into_iter().enumerate() {
        let Some(url) = url.as_deref().and_then(webimage::fetch_url) else { continue };
        let (fetch, send) = (fetch.clone(), send.clone());
        // Not waited for past `time`: net-fetch's own deadline ends it.
        std::thread::spawn(move || {
            let _ = send.send((i, style_sheet(fetch.as_ref(), url)));
        });
    }
    drop(send);
    let until = Instant::now() + time;
    while let Ok((i, sheet)) = came.recv_timeout(until.saturating_duration_since(Instant::now())) {
        sheets[i] = sheet;
    }
    sheets
}

fn style_sheet(fetch: &dyn Fetch, url: String) -> Option<String> {
    let r = get(fetch, url, "text/css, */*;q=0.1").ok()?;
    let (kind, _) = content_type(r.content_type.as_deref().unwrap_or(""));
    let ok = matches!(kind.as_str(), "" | "text/css") && r.body.len() <= MAX_SHEET_BYTES;
    ok.then(|| String::from_utf8_lossy(&r.body).into_owned())
}

/// The picture at `url`, checked: an SVG as a PNG the worker draws of it.
pub fn picture(fetch: &Fetcher, read: &Read, url: &str) -> Result<Vec<u8>, BusError> {
    let url = webimage::fetch_url(url).ok_or_else(|| error(code::UNREACHABLE, "not a web address"))?;
    let r = get(fetch.as_ref(), url, ACCEPT_PICTURE).map_err(|why| error(code::UNREACHABLE, why))?;
    let failed = |why| error(code::UNREADABLE, why);
    let (kind, charset) = content_type(r.content_type.as_deref().unwrap_or(""));
    let bytes = if kind == "image/svg+xml" {
        let job = Job { url: r.url, charset, plain: false, sheets: None, imports: Vec::new(), svg: true };
        match read(&job, &r.body).map_err(failed)? {
            Answer::Picture(png) => png,
            _ => return Err(failed("the worker drew no picture".into())),
        }
    } else {
        r.body
    };
    webimage::check(&bytes).map_err(failed)?;
    Ok(bytes)
}

/// What's at `url`, if the server gives it; else why not, for the person.
fn get(fetch: &dyn Fetch, url: String, accept: &str) -> Result<Response, String> {
    let req = Request {
        url,
        accept: Some(accept.into()),
        user_agent: Some(USER_AGENT.into()),
        ..Request::default()
    };
    match fetch.fetch(&req) {
        Ok(Fetched::Ok(r)) if (200..300).contains(&r.status) => Ok(r),
        Ok(Fetched::Ok(r)) => Err(match r.status {
            401 | 403 => format!("The server refused to send the page ({}).", r.status),
            404 | 410 => format!("There's no page at this address ({}).", r.status),
            429 => "The server is busy. Try again in a while (429).".into(),
            500..=599 => format!("The server had a problem ({}).", r.status),
            s => format!("The server answered {s}."),
        }),
        Ok(Fetched::NotModified) => Err("The server's answer didn't make sense.".into()),
        Err(e) => Err(words(&e)),
    }
}

/// What the person sees for a failed fetch.
fn words(e: &fetch::Error) -> String {
    use fetch::Error::*;
    match e {
        BadUrl(why) => format!("This address can't be opened ({why})."),
        Dns(_) => "The server couldn't be found. Check the address, or the network.".into(),
        Forbidden(_) => "This address is on a private network, which Web Lite doesn't open.".into(),
        Connect(_) => "Couldn't connect to the server securely.".into(),
        Timeout => "The server took too long to answer.".into(),
        TooBig => "The page is too big.".into(),
        Redirects(_) => "The server redirected too many times.".into(),
        Protocol(_) => "The server's answer didn't make sense.".into(),
    }
}

/// A `Content-Type`'s kind, in lower case, and the charset it names.
fn content_type(header: &str) -> (String, Option<String>) {
    let mut parts = header.split(';');
    let kind = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let charset = parts.find_map(|p| {
        let (name, value) = p.split_once('=')?;
        name.trim().eq_ignore_ascii_case("charset").then(|| value.trim().trim_matches('"').to_owned())
    });
    (kind, charset)
}

/// Serve on `bus`, which must already have claimed `weblite`, until it closes.
/// Call it inside a [`tokio::task::LocalSet`].
pub async fn serve(bus: Client, weblited: Weblited) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let weblited = Rc::new(weblited);
    // Requests being answered: when the last is done, a page and its
    // pictures have gone through, and what they took is handed back.
    let busy = Rc::new(std::cell::Cell::new(0usize));
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, from, method, params, .. } = incoming {
            let (w, bus, busy) = (weblited.clone(), bus.clone(), busy.clone());
            busy.set(busy.get() + 1);
            tokio::task::spawn_local(async move {
                let answer = w.handle(&bus, from.as_ref(), &method, params).await;
                let _ = bus.respond(id, answer).await;
                busy.set(busy.get() - 1);
                if busy.get() == 0 {
                    malloc::trim();
                }
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn weblited() -> (Fetcher, Read) {
        (Arc::new(fake::Site), Arc::new(|job: &Job, body: &[u8]| Ok(worker::work(job, body))))
    }

    #[test]
    fn a_page_comes_with_its_sheets_and_names_its_pictures() {
        let (fetch, read) = weblited();
        // Asked for in the clear, fetched securely.
        let (p, embedded) = page(&fetch, &read, "http://harbour.example/").unwrap();
        // Its two drawings come with it, drawn, and are named in its tree.
        assert_eq!(
            embedded.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(),
            ["embedded:0", "embedded:1"]
        );
        assert!(embedded.iter().all(|(_, png)| webimage::check(png).is_ok()));
        let tree = p.html_tree.to_string();
        assert!(tree.contains("embedded:1") && !tree.contains("<svg"), "no markup in the tree");
        assert_eq!(p.url, "https://harbour.example/");
        assert_eq!(p.title.as_deref(), Some("Harbour Walks"));
        // Its photo, and the picture an icon's mask is cut from.
        assert_eq!(
            p.pictures,
            ["https://harbour.example/lighthouse.png", "https://harbour.example/ferry.svg"]
        );
        let unstyled = worker::work(
            &Job {
                url: p.url.clone(),
                charset: None,
                plain: false,
                sheets: Some(vec![]),
                imports: Vec::new(),
                svg: false,
            },
            fake::HOME.as_bytes(),
        );
        let Answer::Page(unstyled) = unstyled else { panic!("asked for sheets again") };
        assert_ne!(p.html_tree["styles"], to_value(&unstyled)["styles"], "the sheet was used");
        assert!(picture(&fetch, &read, &p.pictures[0]).unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn a_sheet_brings_what_it_imports() {
        let (fetch, read) = weblited();
        let tree = |url: &str| page(&fetch, &read, url).unwrap().0.html_tree["styles"].clone();
        // The same page, but for one sheet two imports deep, and one that isn't there.
        assert_ne!(tree("https://harbour.example/imports"), tree("https://harbour.example/no-imports"));
        // A worker that keeps asking for the same sheet is stopped.
        let again: Read =
            Arc::new(|_: &Job, _: &[u8]| Ok(Answer::Imports(vec!["https://harbour.example/a.css".into()])));
        assert_eq!(page(&fetch, &again, "https://harbour.example/").unwrap_err().code, code::UNREADABLE);
    }

    #[test]
    fn what_cant_be_shown_says_why() {
        let (fetch, read) = weblited();
        let why = |url: &str| page(&fetch, &read, url).unwrap_err();
        assert_eq!(why("https://harbour.example/none").code, code::UNREACHABLE);
        assert!(why("https://harbour.example/none").message.contains("404"));
        assert_eq!(why("https://harbour.example/tides.zip").code, code::UNREADABLE);
        assert_eq!(why("https://nowhere.example/").code, code::UNREACHABLE);
        assert_eq!(why("file:///etc/passwd").code, code::UNREACHABLE);
        assert!(picture(&fetch, &read, "https://harbour.example/").is_err(), "a page isn't a picture");
        assert!(picture(&fetch, &read, "https://harbour.example/broken.svg").is_err(), "nor is a broken SVG");
        assert!(picture(&fetch, &read, "https://harbour.example/buoy.svg").unwrap().starts_with(b"\x89PNG"));
    }

    #[test]
    fn a_page_doesnt_wait_for_a_slow_sheet() {
        struct Slow;
        impl Fetch for Slow {
            fn fetch(&self, req: &Request) -> Result<Fetched, fetch::Error> {
                if req.url.ends_with("slow.css") {
                    std::thread::sleep(Duration::from_secs(5));
                }
                Ok(Fetched::Ok(Response { status: 200, body: b"p{}".to_vec(), ..Response::default() }))
            }
        }
        let urls = ["slow", "fast"].map(|n| Some(format!("https://a.example/{n}.css")));
        let got = style_sheets(&(Arc::new(Slow) as Fetcher), urls.into(), Duration::from_millis(500));
        assert_eq!(got, [None, Some("p{}".to_string())]);
    }

    #[test]
    fn content_types_come_apart() {
        assert_eq!(content_type("Text/HTML; Charset=\"UTF-8\""), ("text/html".into(), Some("UTF-8".into())));
        assert_eq!(content_type("text/css"), ("text/css".into(), None));
        assert_eq!(content_type(""), (String::new(), None));
    }
}
