//! The `model` service (see `protocol::model`): on-device models run over
//! documents in the background, one document at a time.
//!
//! Its first job is OCR. modeld follows a live query of every `Document`, and
//! for each one no `DocumentOcr` names yet it decides ([`plan`]) whether the PDF
//! has text of its own. importd already stored each page's own text as a
//! `DocumentText` when the file was imported, so a page with almost none is a
//! picture: a scan. For a scan, the [`Ocr`] engine reads the words from pictures of
//! those pages, and modeld writes each page's words as a `DocumentText` with `ocr`
//! set, so search finds them like any other page. Either way it then writes a
//! `DocumentOcr` saying what it did, which is what keeps it from looking at the
//! document again (after a restart too: the queue is the documents themselves).
//!
//! The engine runs on a blocking thread, in a worker process at idle priority, so
//! OCR only takes CPU the desktop isn't using. It keeps out of an import's way
//! altogether: the worker is held still while importd imports ([`follow_imports`]),
//! and a new document isn't looked at until the import that made it is done
//! ([`imports_done`]). importd writes a Document first and its pages' text after, so
//! one looked at in between would seem to be a scan, and be read for nothing.
//!
//! It also answers people's questions with the on-device language model
//! ([`llm`], `chat`), at normal priority, since someone is waiting.

use std::collections::{BTreeMap, HashSet};
use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub mod chat;
pub mod hold;
pub mod install;
pub mod llm;
pub mod ocr;

use bus_client::{CallError, Client};
use protocol::db::{self, Doc, DocsResult, WatchEvent};
use protocol::import::{self, ImportStatus};
use protocol::model::{MAX_OCR_PAGES, MIN_PAGE_CHARS};
use serde_json::{Value, json};
use tokio::sync::mpsc;

/// Reads words from pictures of a PDF's pages. A trait so tests (and devices with
/// no engine installed) can run modeld without one.
pub trait Ocr: Send + Sync + 'static {
    /// The engine and its version, as a `DocumentOcr` records it.
    fn engine(&self) -> String;
    /// Whether it can read anything here, and if not, why: a missing model, say.
    /// modeld records nothing while it can't, so the documents wait for it.
    fn available(&self) -> Result<(), String>;
    /// Read `pages` (from 1) of the PDF in `pdf`: one answer per page, in order.
    fn read(&self, pdf: OwnedFd, pages: &[u32]) -> Vec<Result<String, String>>;
    /// Hold still, partway through a page too, or carry on.
    fn hold(&self, _held: bool) {}
}

/// An engine that isn't there: modeld waits, and says why once.
pub struct NoEngine(pub String);

impl Ocr for NoEngine {
    fn engine(&self) -> String {
        "none".into()
    }
    fn available(&self) -> Result<(), String> {
        Err(self.0.clone())
    }
    fn read(&self, _pdf: OwnedFd, pages: &[u32]) -> Vec<Result<String, String>> {
        pages.iter().map(|_| Err(self.0.clone())).collect()
    }
}

/// What to do with a document.
#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Its PDF has text of its own, or it's locked: nothing to read.
    NotNeeded,
    /// Read these pages (from 1); `skipped` more needed it, past [`MAX_OCR_PAGES`].
    Read { pages: Vec<u32>, skipped: usize },
}

/// What to do with a document of `pages` pages whose pages had `chars` characters
/// of their own text (page from 1 to its length; a page missing had none).
///
/// A PDF is a scan when its pages average fewer than [`MIN_PAGE_CHARS`]
/// characters; then each page with fewer than that is read, the first
/// [`MAX_OCR_PAGES`] of them. A PDF with text on most pages is left alone, even if
/// a few pages are pictures: a diagram or a photo has few words to find.
pub fn plan(pages: u32, chars: &BTreeMap<u32, usize>) -> Plan {
    if pages == 0 {
        return Plan::NotNeeded;
    }
    let total: usize = chars.iter().filter(|(p, _)| (1..=pages).contains(*p)).map(|(_, c)| *c).sum();
    if total / pages as usize >= MIN_PAGE_CHARS {
        return Plan::NotNeeded;
    }
    let wanted: Vec<u32> =
        (1..=pages).filter(|p| chars.get(p).copied().unwrap_or(0) < MIN_PAGE_CHARS).collect();
    let skipped = wanted.len().saturating_sub(MAX_OCR_PAGES);
    Plan::Read { pages: wanted.into_iter().take(MAX_OCR_PAGES).collect(), skipped }
}

/// What modeld needs.
pub struct Config {
    pub ocr: Arc<dyn Ocr>,
    /// How to run the language model; `None` where there's none (tests).
    pub llm: Option<llm::WorkerSpec>,
    /// Where `install_model` fetches the language model from, and which.
    pub install: Option<install::Installer>,
}

/// Serve until the bus goes away: follow every Document and OCR the ones that
/// need it, one at a time, oldest first.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let mut tasks = Tasks(Vec::new());
    if let Some(requests) = bus.take_requests() {
        let chat =
            std::rc::Rc::new(chat::Chat::new(config.llm.clone()).installing_from(config.install.clone()));
        tasks.0.push(tokio::task::spawn_local(chat::serve(bus.clone(), requests, chat)));
    }
    // Started with everything else, it may be up before dbd.
    bus_client::service::wait_for_service(&bus, "modeld", db::SERVICE).await?;
    let done = looked_at(&bus).await?;
    let (send, mut queue) = mpsc::unbounded_channel::<Doc>();
    let mut watch = bus
        .request_stream(
            db::SERVICE,
            db::method::WATCH,
            json!({"type": "Document", "limit": db::MAX_QUERY_LIMIT, "fields": ["pages", "locked", "blob"]}),
        )
        .await
        .map_err(|e| format!("db wouldn't watch Documents: {e}"))?;
    tasks.0.push(tokio::task::spawn_local(async move {
        while let Some(part) = watch.next().await {
            let part: WatchEvent = match part.map(serde_json::from_value) {
                Ok(Ok(p)) => p,
                Ok(Err(e)) => {
                    log::warn!("modeld: a watch part it can't read: {e}");
                    continue;
                }
                Err(e) => return format!("db stopped the watch: {e}"),
            };
            let new = match part {
                WatchEvent::Initial { docs, .. } => docs,
                WatchEvent::Diff { added, .. } => added,
            };
            for doc in new {
                if send.send(doc).is_err() {
                    return "modeld's queue closed".into();
                }
            }
        }
        "db stopped the watch".into()
    }));
    tasks.0.push(tokio::task::spawn_local(follow_imports(bus.clone(), config.ocr.clone())));
    let mut done = done;
    let mut waiting_said = false;
    while let Some(doc) = queue.recv().await {
        if done.contains(&doc.id) {
            continue;
        }
        if let Err(why) = config.ocr.available() {
            if !waiting_said {
                log::warn!("modeld: OCR can't run, so scanned PDFs wait: {why}");
                waiting_said = true;
            }
            continue;
        }
        imports_done(&bus).await;
        match look_at(&bus, &config, &doc).await {
            Ok(()) => {
                done.insert(doc.id);
            }
            // The bus or db failing isn't the document's fault: leave it unrecorded
            // so it's looked at again when modeld next starts.
            Err(e) => log::warn!("modeld: document {} not looked at: {e}", doc.id),
        }
    }
    drop(tasks);
    Err("modeld's queue closed".into())
}

/// The tasks serve starts, stopped when it stops (or is dropped), so nothing of a
/// stopped modeld keeps its bus connection open.
struct Tasks(Vec<tokio::task::JoinHandle<String>>);

impl Drop for Tasks {
    fn drop(&mut self) {
        for t in &self.0 {
            t.abort();
        }
    }
}

/// How long until importd is asked again, once it couldn't be followed.
const FOLLOW_AGAIN: Duration = Duration::from_secs(5);

/// Hold `ocr` whenever an import runs. Where there's no importd nothing is held.
async fn follow_imports(bus: Client, ocr: Arc<dyn Ocr>) -> String {
    loop {
        if let Ok(mut status) = watch_imports(&bus).await {
            while let Some(running) = next_running(&mut status).await {
                ocr.hold(running);
            }
        }
        ocr.hold(false);
        tokio::time::sleep(FOLLOW_AGAIN).await;
    }
}

/// Wait until no import runs. importd's first answer is how things are now, so this
/// is sure even of an import that has only just begun.
async fn imports_done(bus: &Client) {
    if let Ok(mut status) = watch_imports(bus).await {
        while next_running(&mut status).await == Some(true) {}
    }
}

async fn watch_imports(bus: &Client) -> Result<bus_client::Stream, CallError> {
    bus.request_stream(import::SERVICE, import::method::WATCH, Value::Null).await
}

/// Whether an import runs, as importd next says; `None` once it says no more.
async fn next_running(status: &mut bus_client::Stream) -> Option<bool> {
    let part = status.next().await?.ok()?;
    match serde_json::from_value::<ImportStatus>(part) {
        Ok(s) => Some(s.running),
        Err(e) => {
            log::warn!("modeld: an import status it can't read: {e}");
            None
        }
    }
}

/// The ids of the Documents a DocumentOcr names: those already looked at.
async fn looked_at(bus: &Client) -> Result<HashSet<String>, String> {
    let found: DocsResult = db_call(
        bus,
        db::method::QUERY,
        json!({"type": "DocumentOcr", "limit": db::MAX_QUERY_LIMIT, "fields": ["document"]}),
    )
    .await?;
    Ok(found.docs.iter().filter_map(|d| link_id(d.data.get("document"))).collect())
}

fn link_id(v: Option<&Value>) -> Option<String> {
    v?.get("$link")?.as_str().map(str::to_owned)
}

/// Decide what `doc` needs, do it, and record it in a DocumentOcr.
async fn look_at(bus: &Client, config: &Config, doc: &Doc) -> Result<(), String> {
    let started = Instant::now();
    let pages = doc.data.get("pages").and_then(Value::as_u64).unwrap_or(0) as u32;
    let locked = doc.data.get("locked").and_then(Value::as_bool).unwrap_or(false);
    let plan = if locked { Plan::NotNeeded } else { plan(pages, &own_text(bus, &doc.id).await?) };
    let (read, skipped) = match plan {
        Plan::NotNeeded => return record(bus, doc, json!({"status": "not-needed"}), started).await,
        Plan::Read { pages, skipped } => (pages, skipped),
    };
    let Some(hash) = doc.data.get("blob").and_then(|b| b.get("$blob")).and_then(Value::as_str) else {
        return record(bus, doc, json!({"status": "failed", "error": "the Document has no blob"}), started)
            .await;
    };
    let blob = get_blob(bus, hash).await?;
    log::info!("modeld: reading {} page(s) of document {} with OCR", read.len(), doc.id);
    let ocr = config.ocr.clone();
    let asked = read.clone();
    let answers = tokio::task::spawn_blocking(move || ocr.read(blob, &asked))
        .await
        .map_err(|e| format!("the OCR thread failed: {e}"))?;
    // Reading takes minutes. Deleted meanwhile, its words aren't to be kept.
    let still: Result<Doc, String> = db_call(bus, db::method::GET, json!({"id": doc.id})).await;
    if let Err(e) = still {
        log::info!("modeld: document {} went while it was read: {e}", doc.id);
        return Ok(());
    }
    let mut got = Vec::new();
    let mut errors = Vec::new();
    for (page, answer) in read.iter().zip(
        answers.into_iter().chain(std::iter::repeat_with(|| Err("the engine gave no answer".to_owned()))),
    ) {
        match answer {
            Ok(text) => {
                let text = clip(text.trim());
                if !text.is_empty() {
                    let data =
                        json!({"document": {"$link": doc.id}, "page": page, "text": text, "ocr": true});
                    let _: Doc =
                        db_call(bus, db::method::CREATE, json!({"type": "DocumentText", "data": data}))
                            .await?;
                }
                got.push(*page);
            }
            Err(e) => errors.push(format!("page {page}: {e}")),
        }
    }
    let mut result = json!({"pages": got, "engine": config.ocr.engine()});
    if skipped > 0 {
        result["skipped"] = json!(skipped);
    }
    if got.is_empty() {
        result["status"] = json!("failed");
    } else {
        result["status"] = json!("done");
    }
    if !errors.is_empty() {
        let shown: Vec<&str> = errors.iter().take(3).map(String::as_str).collect();
        let more = if errors.len() > 3 { format!(" (and {} more)", errors.len() - 3) } else { String::new() };
        result["error"] = json!(format!("{}{more}", shown.join("; ")));
    }
    record(bus, doc, result, started).await
}

/// The text of each page of `doc` that importd stored, as a character count.
async fn own_text(bus: &Client, doc: &str) -> Result<BTreeMap<u32, usize>, String> {
    let found: DocsResult = db_call(
        bus,
        db::method::QUERY,
        json!({"type": "DocumentText", "where": {"document": {"$link": doc}}, "limit": db::MAX_QUERY_LIMIT, "fields": ["page", "text", "ocr"]}),
    )
    .await?;
    let mut chars = BTreeMap::new();
    for t in found.docs {
        // OCR'd text from an earlier run doesn't make the PDF one with text.
        if t.data.get("ocr").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let (Some(page), Some(text)) =
            (t.data.get("page").and_then(Value::as_u64), t.data.get("text").and_then(Value::as_str))
        else {
            continue;
        };
        *chars.entry(page as u32).or_insert(0) += text.trim().chars().count();
    }
    Ok(chars)
}

/// The longest text one DocumentText holds, in bytes (its schema's limit).
const MAX_TEXT_BYTES: usize = 65_536;

/// `text` cut to [`MAX_TEXT_BYTES`] at a character boundary.
fn clip(text: &str) -> String {
    if text.len() <= MAX_TEXT_BYTES {
        return text.to_owned();
    }
    let mut end = MAX_TEXT_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

/// Write the DocumentOcr for `doc`, with the fields in `result`.
async fn record(bus: &Client, doc: &Doc, mut result: Value, started: Instant) -> Result<(), String> {
    result["document"] = json!({"$link": doc.id});
    result["seconds"] = json!((started.elapsed().as_secs_f64() * 10.0).round() / 10.0);
    log::info!("modeld: document {}: OCR {}", doc.id, result["status"]);
    let _: Doc = db_call(bus, db::method::CREATE, json!({"type": "DocumentOcr", "data": result})).await?;
    Ok(())
}

async fn get_blob(bus: &Client, hash: &str) -> Result<OwnedFd, String> {
    let mut reply = bus
        .request_with(db::SERVICE, db::method::GET_BLOB, json!({"hash": hash}), Vec::new(), None)
        .await
        .map_err(|e| format!("db's get_blob: {e}"))?;
    reply.fds.pop().ok_or_else(|| "db sent no blob".into())
}

async fn db_call<T: serde::de::DeserializeOwned>(
    bus: &Client,
    method: &str,
    params: Value,
) -> Result<T, String> {
    let v = bus.request(db::SERVICE, method, params).await.map_err(|e| match e {
        CallError::Bus(e) => format!("db's {method}: {}", e.message),
        CallError::Disconnected => "modeld lost the bus".into(),
    })?;
    serde_json::from_value(v).map_err(|e| format!("db's {method} answer: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(pairs: &[(u32, usize)]) -> BTreeMap<u32, usize> {
        pairs.iter().copied().collect()
    }

    #[test]
    fn a_pdf_with_its_own_text_needs_no_ocr() {
        assert_eq!(plan(3, &chars(&[(1, 2000), (2, 1800), (3, 40)])), Plan::NotNeeded);
    }

    #[test]
    fn a_scan_has_every_textless_page_read() {
        assert_eq!(plan(3, &chars(&[])), Plan::Read { pages: vec![1, 2, 3], skipped: 0 });
        // A stamp or a page number isn't text enough; a real page in a scan isn't read again.
        assert_eq!(plan(3, &chars(&[(1, 12), (2, 120)])), Plan::Read { pages: vec![1, 3], skipped: 0 });
    }

    #[test]
    fn a_long_scan_is_read_up_to_the_limit() {
        let n = MAX_OCR_PAGES as u32 + 20;
        let Plan::Read { pages, skipped } = plan(n, &chars(&[])) else { panic!("should be read") };
        assert_eq!(pages.len(), MAX_OCR_PAGES);
        assert_eq!(pages[0], 1);
        assert_eq!(skipped, 20);
    }

    #[test]
    fn no_pages_means_nothing_to_read() {
        assert_eq!(plan(0, &chars(&[])), Plan::NotNeeded);
        // Text said to be on pages the document doesn't have doesn't count.
        assert_eq!(plan(1, &chars(&[(9, 5000)])), Plan::Read { pages: vec![1], skipped: 0 });
    }

    #[test]
    fn text_is_clipped_at_a_character_boundary() {
        let long = "é".repeat(MAX_TEXT_BYTES);
        let clipped = clip(&long);
        assert!(clipped.len() <= MAX_TEXT_BYTES);
        assert!(clipped.chars().all(|c| c == 'é'));
        assert_eq!(clip("short"), "short");
    }
}
