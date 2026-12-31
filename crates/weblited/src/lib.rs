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

use std::ops::ControlFlow;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::service::{error, parse, put_blob, to_value};
use bus_client::{Client, Incoming};
use fetch::helper::Fetch;
use fetch::{Fetched, Request, Response};
use protocol::BusError;
use protocol::bus::{Sender, code as bus_code};
use protocol::db::{self, CacheBlobParams, DocsResult};
use protocol::weblite::{
    MAX_POST, MAX_URL, WebLitePage, WebLiteParams, WebLitePicture, WebLiteTreeParams, code, method,
};
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use worker::{Answer, Job, MAX_IMPORTS, MAX_SHEET_BYTES, MAX_SHEETS_BYTES};

/// What `User-Agent` says.
const USER_AGENT: &str = "Moxon-WebLite/0.1";
const ACCEPT_PAGE: &str = "text/html, application/xhtml+xml, text/plain;q=0.8, */*;q=0.1";
/// What's asked for as a picture: what webimage takes, or an SVG to draw.
const ACCEPT_PICTURE: &str = "image/png, image/jpeg;q=0.9, image/svg+xml;q=0.8";
/// How long a page waits for its style sheets, which come at once: it shows
/// without those that take longer.
const SHEETS_TIME: Duration = Duration::from_secs(8);

/// How many of a page's style sheets are fetched at once: each fetch is a
/// program of its own.
const SHEETS_AT_ONCE: usize = 8;
/// How many pages, and how many pictures, are fetched at once: each fetch is
/// a process.
const PAGES_AT_ONCE: usize = 3;
const PICTURES_AT_ONCE: usize = 6;
/// How long a page's pictures are kept, in ms: a day.
/// A page at least this long has its top read and sent ahead of the whole
/// ([`first_part`]), to a caller that takes parts: reading a megabyte of HTML
/// takes the worker about half a second on a Pi, and showing it more.
const FIRST_PART_FROM: usize = 256 * 1024;
/// About how much of such a page is its top: a few screens of it.
const FIRST_PART: usize = 64 * 1024;
/// The fewest nodes that make a top worth showing: fewer, and the cut fell in
/// the page's head or a script.
const FIRST_PART_NODES: usize = 40;
/// The trees held for the compositor ([`Held`]): at most this many, and this
/// many bytes of JSON. The newest stay.
const HELD_MOST: usize = 12;
const HELD_BYTES: usize = 24 * 1024 * 1024;
const PICTURE_KEEP_MS: i64 = 24 * 60 * 60 * 1000;

/// Reads a page: the sandboxed worker, or (in tests) [`worker::work`] itself.
pub type Read = Arc<dyn Fn(&Job, &[u8]) -> Result<Answer, String> + Send + Sync>;
pub type Fetcher = Arc<dyn Fetch + Send + Sync>;

pub struct Weblited {
    fetch: Fetcher,
    read: Read,
    pages: Semaphore,
    pictures: Semaphore,
    held: std::cell::RefCell<Held>,
    /// Whether pages go without their adverts and trackers ([`webfilter`]).
    block: Arc<AtomicBool>,
}

/// Pages' trees, as JSON, held for the compositor to take (`tree`): a page
/// asked for with `held` names its tree, the app gives the name to its `html`
/// node, and the compositor asks for it here. The names can't be guessed, so
/// only who was given one has the page.
#[derive(Default)]
pub struct Held {
    trees: std::collections::VecDeque<(String, Arc<Vec<u8>>)>,
}

impl Held {
    /// Holds `tree`, letting the oldest go to make room: its name.
    pub fn keep(&mut self, tree: Vec<u8>) -> std::io::Result<String> {
        use std::io::Read as _;
        let mut random = [0u8; 16];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
        let id: String = random.iter().map(|b| format!("{b:02x}")).collect();
        self.trees.push_back((id.clone(), Arc::new(tree)));
        let bytes = |t: &std::collections::VecDeque<(String, Arc<Vec<u8>>)>| {
            t.iter().map(|(_, b)| b.len()).sum::<usize>()
        };
        while self.trees.len() > 1 && (self.trees.len() > HELD_MOST || bytes(&self.trees) > HELD_BYTES) {
            self.trees.pop_front();
        }
        Ok(id)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Vec<u8>>> {
        self.trees.iter().find(|(held, _)| held == id).map(|(_, tree)| tree.clone())
    }
}

impl Weblited {
    pub fn new(fetch: Fetcher, read: Read) -> Weblited {
        Weblited {
            fetch,
            read,
            pages: Semaphore::new(PAGES_AT_ONCE),
            pictures: Semaphore::new(PICTURES_AT_ONCE),
            held: Default::default(),
            block: Arc::new(AtomicBool::new(true)),
        }
    }

    /// The held tree `tree` asks for, for the compositor alone.
    pub fn tree(&self, from: Option<&Sender>, params: Value) -> Result<Arc<Vec<u8>>, BusError> {
        if !matches!(from, Some(Sender::Service(s)) if s == protocol::scene::SERVICE) {
            return Err(error(bus_code::PERMISSION_DENIED, "only the compositor takes a held tree"));
        }
        let WebLiteTreeParams { id } = parse(params)?;
        self.held.borrow().get(&id).ok_or_else(|| error(code::GONE, "that page's tree isn't held any more"))
    }

    /// Holds `page`'s tree (`tree`, its JSON) for the compositor, and names it in the page.
    fn hold(&self, page: &mut WebLitePage, tree: Vec<u8>) -> Result<(), BusError> {
        let id = self.held.borrow_mut().keep(tree);
        page.html_held =
            Some(id.map_err(|e| error(code::UNREADABLE, format!("The page couldn't be kept: {e}.")))?);
        Ok(())
    }

    async fn handle(
        &self,
        bus: &Client,
        from: Option<&Sender>,
        method: &str,
        params: Value,
        stream: Option<u64>,
    ) -> Result<Value, BusError> {
        let turn = match method {
            method::PAGE => &self.pages,
            method::PICTURE => &self.pictures,
            other => return Err(error(bus_code::BAD_REQUEST, format!("weblite has no method {other:?}"))),
        };
        let WebLiteParams { url, held, post } = parse(params)?;
        if url.len() > MAX_URL {
            return Err(error(bus_code::BAD_REQUEST, format!("an address is at most {MAX_URL} bytes")));
        }
        if post.is_some() && method != method::PAGE {
            return Err(error(bus_code::BAD_REQUEST, "only a page may be sent a form"));
        }
        if post.as_ref().is_some_and(|p| p.len() > MAX_POST) {
            return Err(error(code::UNREACHABLE, "This form holds too much to send from Web Lite."));
        }
        let _turn = turn.acquire().await.expect("never closed");
        let (fetch, read) = (self.fetch.clone(), self.read.clone());
        let block = self.block.load(Relaxed);
        if method == method::PAGE {
            // The top of a long page, sent as a part as soon as it's read.
            let (tops, mut top) = tokio::sync::mpsc::unbounded_channel();
            let work = blocking(move || {
                let early = |page: WebLitePage, embedded: Vec<Embedded>, tree: Tree| {
                    let _ = tops.send((page, embedded, tree.json(held)));
                };
                let (page, embedded, tree) = page_and_tree(
                    &fetch,
                    &read,
                    &url,
                    post,
                    stream.is_some().then_some(&early as &Early),
                    block,
                )?;
                Ok::<_, BusError>((page, embedded, tree.json(held)))
            });
            tokio::pin!(work);
            let (mut page, embedded, tree) = loop {
                tokio::select! {
                    biased;
                    whole = &mut work => break whole??,
                    Some((mut page, embedded, tree)) = top.recv() => {
                        keep_embedded(bus, from, &mut page, embedded).await;
                        tree.put(self, &mut page)?;
                        if let Some(id) = stream {
                            let _ = bus.stream(id, to_value(page)).await;
                        }
                    }
                }
            };
            keep_embedded(bus, from, &mut page, embedded).await;
            tree.put(self, &mut page)?;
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

/// Keep the pictures `page` carries in itself, as its other pictures are kept,
/// and name their blobs in it. One that can't be kept shows its label.
async fn keep_embedded(bus: &Client, from: Option<&Sender>, page: &mut WebLitePage, embedded: Vec<Embedded>) {
    for (name, bytes) in embedded {
        let Ok(hash) = put_blob(bus, bytes).await else { continue };
        if let Some(Sender::App { app, .. }) = from
            && share(bus, &hash, app).await.is_err()
        {
            continue;
        }
        page.embedded.insert(name, hash);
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
/// Takes the top of a long page, ahead of the whole of it.
pub type Early<'a> = dyn Fn(WebLitePage, Vec<Embedded>, Tree) + Sync + 'a;

/// A page's tree, apart from the page (whose `html_tree` is null meanwhile).
pub struct Tree(Box<simplehtml::Doc>);

/// A [`Tree`] as it's sent: in the answer, or as JSON to hold.
enum TreeJson {
    Answer(Value),
    Hold(Vec<u8>),
}

impl Tree {
    /// As JSON to hold if `held`, without going through a [`Value`], which
    /// for a long page is some 70 ms on a Pi; else as the answer's value.
    fn json(self, held: bool) -> TreeJson {
        if held {
            TreeJson::Hold(serde_json::to_vec(&self.0).expect("a tree is JSON"))
        } else {
            TreeJson::Answer(to_value(&self.0))
        }
    }
}

impl TreeJson {
    fn put(self, weblited: &Weblited, page: &mut WebLitePage) -> Result<(), BusError> {
        match self {
            TreeJson::Answer(tree) => page.html_tree = tree,
            TreeJson::Hold(tree) => weblited.hold(page, tree)?,
        }
        Ok(())
    }
}

/// The top of a long page's `body`, to read ahead of the whole: about
/// [`FIRST_PART`] bytes of it, up to the end of a tag. None for a page that
/// isn't long, or whose bytes aren't ASCII where its tags are (UTF-16).
fn first_part(body: &[u8]) -> Option<&[u8]> {
    if body.len() < FIRST_PART_FROM || body.starts_with(&[0xff, 0xfe]) || body.starts_with(&[0xfe, 0xff]) {
        return None;
    }
    let end = body[..FIRST_PART].iter().rposition(|&b| b == b'>')?;
    Some(&body[..=end])
}

/// A page read by the worker, as the answer to `page`, and its tree apart.
fn answer(url: &str, mut doc: Box<simplehtml::Doc>, partial: bool) -> (WebLitePage, Vec<Embedded>, Tree) {
    let embedded = embedded::take(&mut doc);
    let pictures = if partial { Vec::new() } else { webimage::remote_srcs(&doc) };
    let forms = match doc.forms.is_empty() {
        true => Value::Null,
        false => serde_json::json!({ "forms": doc.forms, "controls": doc.controls }),
    };
    let page = WebLitePage {
        url: url.into(),
        title: doc.title.clone(),
        html_tree: Value::Null,
        html_held: None,
        forms,
        pictures,
        embedded: Default::default(),
        partial,
    };
    (page, embedded, Tree(doc))
}

/// Have the worker read all of `body`, and meanwhile its top (`top`, if
/// there's one to send ahead and someone to take it): if the top is a page by
/// itself, with the sheets `job` has so far, `early` gets it, unless the whole
/// was read first. Returns what the worker said of the whole.
fn read_with_top(
    read: &Read,
    job: &Job,
    body: &[u8],
    top: Option<&[u8]>,
    early: Option<&Early>,
    sent: &std::sync::atomic::AtomicBool,
) -> Result<Answer, String> {
    use std::sync::atomic::Ordering::SeqCst;
    let (Some(top), Some(early)) = (top, early) else { return read(job, body) };
    if sent.load(SeqCst) {
        return read(job, body);
    }
    let whole_read = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            let Ok(Answer::Page(doc)) = read(job, top) else { return };
            if doc.nodes.len() < FIRST_PART_NODES || whole_read.load(SeqCst) || sent.swap(true, SeqCst) {
                return;
            }
            let (page, embedded, tree) = answer(&job.url, doc, true);
            early(page, embedded, tree);
        });
        let whole = read(job, body);
        whole_read.store(true, SeqCst);
        whole
    })
}

/// The page at `url`, its tree in it, and the pictures it carries in itself.
/// `early`, if given, may get the top of a long page first ([`first_part`]).
pub fn page(
    fetch: &Fetcher,
    read: &Read,
    url: &str,
    early: Option<&(dyn Fn(WebLitePage, Vec<Embedded>) + Sync)>,
) -> Result<(WebLitePage, Vec<Embedded>), BusError> {
    let with_tree = |mut page: WebLitePage, tree: Tree| {
        page.html_tree = to_value(&tree.0);
        page
    };
    let early = early.map(|early| move |page, embedded, tree| early(with_tree(page, tree), embedded));
    let (page, embedded, tree) =
        page_and_tree(fetch, read, url, None, early.as_ref().map(|e| e as &Early), true)?;
    Ok((with_tree(page, tree), embedded))
}

/// The page `url` answers with when sent `post`, a form's values: as
/// [`page`], whole.
pub fn posted(
    fetch: &Fetcher,
    read: &Read,
    url: &str,
    post: &str,
) -> Result<(WebLitePage, Vec<Embedded>), BusError> {
    let (mut page, embedded, tree) = page_and_tree(fetch, read, url, Some(post.into()), None, true)?;
    page.html_tree = to_value(&tree.0);
    Ok((page, embedded))
}

/// [`page`], with the tree apart from the page.
fn page_and_tree(
    fetch: &Fetcher,
    read: &Read,
    url: &str,
    post: Option<String>,
    early: Option<&Early>,
    block: bool,
) -> Result<(WebLitePage, Vec<Embedded>, Tree), BusError> {
    let url = webimage::fetch_url(url)
        .ok_or_else(|| error(code::UNREACHABLE, "Web Lite opens only web addresses (https://)."))?;
    let r = get(fetch.as_ref(), url, ACCEPT_PAGE, post).map_err(|why| error(code::UNREACHABLE, why))?;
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
    let wanted = |url: &String| !(block && webfilter::blocks_url(url, &r.url));
    let mut job = Job { url: r.url.clone(), charset, plain, sheets: None, imports: Vec::new(), svg: false };
    let failed = |why| error(code::UNREADABLE, format!("The page couldn't be shown: {why}."));
    let top = if plain { None } else { first_part(&body) };
    let sent = std::sync::atomic::AtomicBool::new(false);
    let read_all = |job: &Job| read_with_top(read, job, &body, top, early, &sent);
    let mut answer = read_all(&job).map_err(failed)?;
    if let Answer::Sheets(urls) = answer {
        job.sheets =
            Some(style_sheets(fetch, urls.into_iter().map(|u| u.filter(wanted)).collect(), SHEETS_TIME));
        answer = read_all(&job).map_err(failed)?;
    }
    // What those sheets import, a level at a time. Each round adds to what's
    // been fetched, so there are no more rounds than imports.
    while let Answer::Imports(urls) = answer {
        let new: Vec<String> =
            urls.into_iter().filter(|u| !job.imports.iter().any(|(had, _)| had == u)).collect();
        if new.is_empty() || job.imports.len() + new.len() > MAX_IMPORTS {
            return Err(failed("its style sheets never came".into()));
        }
        let sheets =
            style_sheets(fetch, new.iter().map(|u| Some(u.clone()).filter(wanted)).collect(), SHEETS_TIME);
        job.imports.extend(new.into_iter().zip(sheets));
        answer = read(&job, &body).map_err(failed)?;
    }
    let Answer::Page(doc) = answer else { return Err(failed("its style sheets never came".into())) };
    let (mut page, embedded, tree) = self::answer(&job.url, doc, false);
    page.pictures.retain(wanted);
    Ok((page, embedded, tree))
}

/// The style sheets at `urls`, by position, a few fetched at once: `None` for
/// one that can't be had within `time`, isn't CSS or is too big, and for those
/// past [`MAX_SHEETS_BYTES`] in all.
fn style_sheets(fetch: &Fetcher, urls: Vec<Option<String>>, time: Duration) -> Vec<Option<String>> {
    let mut sheets = vec![None; urls.len()];
    let until = Instant::now() + time;
    let wanted: Vec<(usize, String)> = (urls.iter().enumerate())
        .filter_map(|(i, url)| Some((i, webimage::fetch_url(url.as_deref()?)?)))
        .collect();
    let threads = wanted.len().min(SHEETS_AT_ONCE);
    let next = Arc::new(Mutex::new(wanted.into_iter()));
    let (send, came) = std::sync::mpsc::channel();
    for _ in 0..threads {
        let (fetch, next, send) = (fetch.clone(), next.clone(), send.clone());
        // Not waited for past `time`: net-fetch's own deadline ends it.
        std::thread::spawn(move || {
            while Instant::now() < until {
                let Some((i, url)) = next.lock().unwrap().next() else { return };
                if send.send((i, style_sheet(fetch.as_ref(), url))).is_err() {
                    return;
                }
            }
        });
    }
    drop(send);
    while let Ok((i, sheet)) = came.recv_timeout(until.saturating_duration_since(Instant::now())) {
        sheets[i] = sheet;
    }
    let mut room = MAX_SHEETS_BYTES;
    for sheet in &mut sheets {
        match room.checked_sub(sheet.as_ref().map_or(0, String::len)) {
            Some(left) => room = left,
            None => *sheet = None,
        }
    }
    sheets
}

fn style_sheet(fetch: &dyn Fetch, url: String) -> Option<String> {
    let r = get(fetch, url, "text/css, */*;q=0.1", None).ok()?;
    let (kind, _) = content_type(r.content_type.as_deref().unwrap_or(""));
    let ok = matches!(kind.as_str(), "" | "text/css") && r.body.len() <= MAX_SHEET_BYTES;
    ok.then(|| String::from_utf8_lossy(&r.body).into_owned())
}

/// The picture at `url`, checked: an SVG as a PNG the worker draws of it.
pub fn picture(fetch: &Fetcher, read: &Read, url: &str) -> Result<Vec<u8>, BusError> {
    let url = webimage::fetch_url(url).ok_or_else(|| error(code::UNREACHABLE, "not a web address"))?;
    let r = get(fetch.as_ref(), url, ACCEPT_PICTURE, None).map_err(|why| error(code::UNREACHABLE, why))?;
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

/// What's at `url`, if the server gives it (sent `post`, a form's values, if
/// there are any); else why not, for the person.
fn get(fetch: &dyn Fetch, url: String, accept: &str, post: Option<String>) -> Result<Response, String> {
    let req = Request {
        url,
        accept: Some(accept.into()),
        user_agent: Some(USER_AGENT.into()),
        post,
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
    let (settings, block) = (bus.clone(), weblited.block.clone());
    tokio::task::spawn_local(async move {
        let query = json!({"type": "Setting", "where": {"key": webfilter::SETTING}});
        bus_client::live::follow(&settings, query, |docs| {
            let off = bus_client::live::setting(docs, webfilter::SETTING) == Some(&json!(false));
            block.store(!off, Relaxed);
            ControlFlow::Continue(())
        })
        .await;
    });
    // Requests being answered: when the last is done, a page and its
    // pictures have gone through, and what they took is handed back.
    let busy = Rc::new(std::cell::Cell::new(0usize));
    while let Some(incoming) = requests.next().await {
        if let Incoming::Request { id, from, method, params, stream, .. } = incoming {
            let (w, bus, busy) = (weblited.clone(), bus.clone(), busy.clone());
            busy.set(busy.get() + 1);
            tokio::task::spawn_local(async move {
                if method == method::TREE {
                    // The tree goes as a descriptor: no megabyte of JSON on the bus.
                    let file = w.tree(from.as_ref(), params).and_then(|tree| {
                        bus_client::service::memory_file(&tree)
                            .map_err(|e| error(code::UNREADABLE, format!("a file for the tree: {e}")))
                    });
                    let _ = match file {
                        Ok(fd) => bus.respond_with(id, Ok(Value::Null), vec![fd]).await,
                        Err(e) => bus.respond(id, Err(e)).await,
                    };
                } else {
                    let answer = w.handle(&bus, from.as_ref(), &method, params, stream.then_some(id)).await;
                    let _ = bus.respond(id, answer).await;
                }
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
    fn the_top_of_a_long_page_comes_ahead_of_the_whole() {
        let (fetch, quick) = weblited();
        // The whole page takes a while to read, as it does on a Pi.
        let read: Read = Arc::new(move |job: &Job, body: &[u8]| {
            if body.len() > FIRST_PART {
                std::thread::sleep(Duration::from_millis(300));
            }
            quick(job, body)
        });
        let tops = Mutex::new(Vec::new());
        let early = |page: WebLitePage, _: Vec<Embedded>| tops.lock().unwrap().push(page);
        let (whole, _) = page(&fetch, &read, "https://harbour.example/log", Some(&early)).unwrap();
        let tops = tops.into_inner().unwrap();
        let [top] = tops.as_slice() else { panic!("{} tops", tops.len()) };
        assert!(top.partial && !whole.partial);
        assert_eq!((top.url.as_str(), top.title.as_deref()), (whole.url.as_str(), Some("Harbour log")));
        assert!(top.pictures.is_empty(), "the whole page names the pictures");
        let nodes = |p: &WebLitePage| p.html_tree["nodes"].as_array().expect("nodes").len();
        assert!(nodes(top) > 100 && nodes(top) * 4 < nodes(&whole), "{} of {}", nodes(top), nodes(&whole));
        let (top_text, whole_text) = (top.html_tree.to_string(), whole.html_tree.to_string());
        assert!(top_text.contains("Entry 1:") && !top_text.contains("Entry 6000:"));
        assert!(whole_text.contains("Entry 6000:"));
        // Styled as the whole is: the sheet had come before the top was read.
        assert_eq!(top.html_tree["nodes"][3], whole.html_tree["nodes"][3]);

        // Nobody to take a top, or a short page: only the whole.
        let (alone, _) = page(&fetch, &read, "https://harbour.example/log", None).unwrap();
        assert_eq!(alone, whole);
        let none = |_: WebLitePage, _: Vec<Embedded>| panic!("a short page has no top to send ahead");
        page(&fetch, &read, "https://harbour.example/", Some(&none)).unwrap();

        // The whole read first (a top slow to read): it isn't sent after.
        let (_, quick) = weblited();
        let slow_top: Read = Arc::new(move |job: &Job, body: &[u8]| {
            if job.sheets.is_some() && body.len() <= FIRST_PART {
                std::thread::sleep(Duration::from_millis(300));
            }
            quick(job, body)
        });
        let late = |_: WebLitePage, _: Vec<Embedded>| panic!("the top came after the whole");
        page(&fetch, &slow_top, "https://harbour.example/log", Some(&late)).unwrap();
    }

    #[test]
    fn a_held_tree_is_the_compositors_to_take() {
        let (fetch, read) = weblited();
        let (whole, _) = page(&fetch, &read, "https://harbour.example/tides", None).unwrap();
        // Held, the tree is apart from the page, as the JSON the answer would carry.
        let (mut held, _, tree) =
            page_and_tree(&fetch, &read, "https://harbour.example/tides", None, None, true).unwrap();
        assert!(held.html_tree.is_null());
        let TreeJson::Hold(json) = tree.json(true) else { panic!("not to hold") };
        // (The same tree: a size's digits differ, written straight from an f32.)
        let same = |tree: Value| {
            serde_json::to_vec(&serde_json::from_value::<simplehtml::Doc>(tree).unwrap()).unwrap()
        };
        assert_eq!(same(serde_json::from_slice(&json).unwrap()), same(whole.html_tree));
        let w = Weblited::new(fetch, read);
        w.hold(&mut held, json.clone()).unwrap();
        let id = held.html_held.clone().expect("named");
        assert_eq!(id.len(), 32);

        let compositor = Sender::Service(protocol::scene::SERVICE.into());
        let ask = |from: Option<&Sender>, id: &str| w.tree(from, json!({"id": id, "as": "org.example.app"}));
        assert_eq!(*ask(Some(&compositor), &id).unwrap(), json);
        // Not an app's to take, even the one that asked for the page; nor anyone else's.
        let app = Sender::App { app: "org.example.app".into(), conn: 1 };
        assert_eq!(ask(Some(&app), &id).unwrap_err().code, bus_code::PERMISSION_DENIED);
        assert_eq!(ask(None, &id).unwrap_err().code, bus_code::PERMISSION_DENIED);
        assert_eq!(ask(Some(&compositor), "0123").unwrap_err().code, code::GONE);
    }

    /// A page's forms come with the page, held tree or not: where each would
    /// be sent, and its controls.
    #[test]
    fn a_pages_forms_come_with_it() {
        let (fetch, read) = weblited();
        let (found, _, _) =
            page_and_tree(&fetch, &read, "https://harbour.example/find", None, None, true).unwrap();
        let forms = found.forms["forms"].as_array().expect("forms");
        // The first is one a narrow page hides: still the page's, as the
        // page may be shown wider.
        assert_eq!(forms[1]["action"], "https://harbour.example/find");
        assert_eq!(forms[1]["hidden"], json!([["in", "walks"]]));
        assert_eq!(
            (forms[2]["action"].as_str(), forms[2]["method"].as_str()),
            (Some("https://harbour.example/notes"), Some("post"))
        );
        let kinds: Vec<&str> =
            found.forms["controls"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect();
        assert_eq!(
            kinds,
            ["search", "button", "search", "select", "checkbox", "button", "text_area", "button"]
        );
        // Sent as a browser sends it, it's a page like any other.
        let url = "https://harbour.example/find?in=walks&q=lighthouse&length=any&dry=yes";
        let (results, _) = page(&fetch, &read, url, None).unwrap();
        assert!(serde_json::to_string(&results.html_tree).unwrap().contains("Walks matching lighthouse"));
        // The other is posted: the answer is a page, at the address the
        // server sent it on to. Only asked for, that address has nothing.
        let (thanks, _) =
            posted(&fetch, &read, "https://harbour.example/notes", "note=Low+tide+at+six").unwrap();
        assert_eq!(thanks.url, "https://harbour.example/notes/thanks");
        assert!(serde_json::to_string(&thanks.html_tree).unwrap().contains("Low tide at six"));
        assert_eq!(
            page(&fetch, &read, "https://harbour.example/notes", None).unwrap_err().code,
            code::UNREACHABLE
        );
        // A page with none says nothing of them.
        let (plain, _) = page(&fetch, &read, "https://harbour.example/tides", None).unwrap();
        assert!(plain.forms.is_null());
        assert!(!serde_json::to_string(&plain).unwrap().contains("forms"));
    }

    #[test]
    fn the_newest_trees_are_held() {
        let mut held = Held::default();
        let ids: Vec<String> = (0..HELD_MOST + 2).map(|i| held.keep(vec![i as u8; 10]).unwrap()).collect();
        assert!(ids.iter().collect::<std::collections::HashSet<_>>().len() == ids.len(), "each its own name");
        assert!(held.get(&ids[0]).is_none() && held.get(&ids[1]).is_none(), "the oldest went");
        assert_eq!(held.get(&ids[2]).as_deref(), Some(&vec![2u8; 10]));
        // Big ones push the rest out, but the newest always stays.
        let big = held.keep(vec![0; HELD_BYTES - 5]).unwrap();
        assert!(held.get(ids.last().unwrap()).is_none());
        let bigger = held.keep(vec![0; HELD_BYTES + 1]).unwrap();
        assert!(held.get(&big).is_none() && held.get(&bigger).is_some());
    }

    #[test]
    fn where_a_long_pages_top_ends() {
        assert_eq!(first_part(b"<p>short</p>"), None);
        let long = "<p>tide</p>".repeat(FIRST_PART_FROM / 11 + 1).into_bytes();
        let top = first_part(&long).expect("long enough");
        assert!(top.len() <= FIRST_PART && top.len() > FIRST_PART - 11 && top.ends_with(b">"));
        // No tag's end in sight, or not text a byte at a time: no top.
        assert_eq!(first_part(&vec![b'a'; FIRST_PART_FROM]), None);
        let mut utf16 = vec![0xff, 0xfe];
        utf16.extend(long.iter().flat_map(|&b| [b, 0]));
        assert_eq!(first_part(&utf16), None);
    }

    #[test]
    fn a_page_comes_with_its_sheets_and_names_its_pictures() {
        let (fetch, read) = weblited();
        // Asked for in the clear, fetched securely.
        let (p, embedded) = page(&fetch, &read, "http://harbour.example/", None).unwrap();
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
        let tree = |url: &str| page(&fetch, &read, url, None).unwrap().0.html_tree["styles"].clone();
        // The same page, but for one sheet two imports deep, and one that isn't there.
        assert_ne!(tree("https://harbour.example/imports"), tree("https://harbour.example/no-imports"));
        // A worker that keeps asking for the same sheet is stopped.
        let again: Read =
            Arc::new(|_: &Job, _: &[u8]| Ok(Answer::Imports(vec!["https://harbour.example/a.css".into()])));
        assert_eq!(
            page(&fetch, &again, "https://harbour.example/", None).unwrap_err().code,
            code::UNREADABLE
        );
    }

    #[test]
    fn what_cant_be_shown_says_why() {
        let (fetch, read) = weblited();
        let why = |url: &str| page(&fetch, &read, url, None).unwrap_err();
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
    fn many_sheets_come_a_few_at_once_and_within_a_size() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        #[derive(Default)]
        struct Counts {
            now: AtomicUsize,
            most: AtomicUsize,
        }
        struct Site(Arc<Counts>);
        impl Fetch for Site {
            fn fetch(&self, req: &Request) -> Result<Fetched, fetch::Error> {
                self.0.most.fetch_max(self.0.now.fetch_add(1, SeqCst) + 1, SeqCst);
                std::thread::sleep(Duration::from_millis(5));
                self.0.now.fetch_sub(1, SeqCst);
                let size = if req.url.contains("big") { MAX_SHEET_BYTES } else { 10 };
                Ok(Fetched::Ok(Response { status: 200, body: vec![b' '; size], ..Response::default() }))
            }
        }
        let counts = Arc::new(Counts::default());
        let site: Fetcher = Arc::new(Site(counts.clone()));
        let sheets = |name: &str, n: usize| {
            let urls = (0..n).map(|i| Some(format!("https://a.example/{name}{i}.css"))).collect();
            style_sheets(&site, urls, Duration::from_secs(5))
        };
        assert!(sheets("small", worker::MAX_SHEETS).iter().all(Option::is_some));
        assert!((2..=SHEETS_AT_ONCE).contains(&counts.most.load(SeqCst)));
        // The first of them, as many as fit.
        let fit = MAX_SHEETS_BYTES / MAX_SHEET_BYTES;
        let came: Vec<bool> = sheets("big", fit + 2).iter().map(Option::is_some).collect();
        assert_eq!(came, (0..fit + 2).map(|i| i < fit).collect::<Vec<_>>());
    }

    #[test]
    fn a_page_goes_without_its_adverts() {
        let (fetch, read) = weblited();
        let site = fetch.clone();
        let asked = Arc::new(Mutex::new(Vec::new()));
        struct Seen(Fetcher, Arc<Mutex<Vec<String>>>);
        impl Fetch for Seen {
            fn fetch(&self, req: &Request) -> Result<Fetched, fetch::Error> {
                self.1.lock().unwrap().push(req.url.clone());
                self.0.fetch(req)
            }
        }
        let fetch: Fetcher = Arc::new(Seen(site, asked.clone()));
        let at = "https://harbour.example/adverts";
        let (page, _, _) = page_and_tree(&fetch, &read, at, None, None, true).unwrap();
        assert_eq!(page.pictures, ["https://harbour.example/lighthouse.png"]);
        assert_eq!(*asked.lock().unwrap(), [at, "https://harbour.example/style.css"]);
        let (page, _, _) = page_and_tree(&fetch, &read, at, None, None, false).unwrap();
        assert_eq!(page.pictures.len(), 2);
        assert!(asked.lock().unwrap().contains(&"https://cdn.taboola.com/a.css".to_string()));
    }

    #[test]
    fn content_types_come_apart() {
        assert_eq!(content_type("Text/HTML; Charset=\"UTF-8\""), ("text/html".into(), Some("UTF-8".into())));
        assert_eq!(content_type("text/css"), ("text/css".into(), None));
        assert_eq!(content_type(""), (String::new(), None));
    }
}
