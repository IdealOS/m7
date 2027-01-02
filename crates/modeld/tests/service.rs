//! modeld with dbd on a real broker and a stand-in OCR engine: which Documents it
//! reads, what it writes, and that it never looks at a Document twice.

use std::fs::File;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bus_client::Client;
use busd::testing::TestBus;
use modeld::{Config, NoEngine, Ocr};
use serde_json::{Value, json};

/// Reads every page as "words on page N", except the pages it's told fail; it
/// keeps what it was asked, and checks it was handed the Document's bytes.
struct Fake {
    fail: Vec<u32>,
    asked: Mutex<Vec<Vec<u32>>>,
    /// Each time it was held or let go.
    held: Mutex<Vec<bool>>,
}

impl Fake {
    fn new(fail: &[u32]) -> Arc<Fake> {
        Arc::new(Fake { fail: fail.to_vec(), asked: Mutex::default(), held: Mutex::default() })
    }
}

impl Ocr for Fake {
    fn engine(&self) -> String {
        "fake 1".into()
    }
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
    fn hold(&self, held: bool) {
        self.held.lock().unwrap().push(held);
    }
    fn read(&self, pdf: OwnedFd, pages: &[u32]) -> Vec<Result<String, String>> {
        let mut bytes = Vec::new();
        File::from(pdf).read_to_end(&mut bytes).unwrap();
        assert!(bytes.starts_with(b"%PDF"), "modeld should hand over the Document's bytes");
        self.asked.lock().unwrap().push(pages.to_vec());
        pages
            .iter()
            .map(|p| {
                if self.fail.contains(p) {
                    Err("unreadable".into())
                } else {
                    Ok(format!("words on page {p}\n"))
                }
            })
            .collect()
    }
}

struct Setup {
    dir: PathBuf,
    bus: TestBus,
    tool: Client,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Setup {
    /// A broker and dbd, with no modeld yet.
    async fn start(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("modeld-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::task::spawn_local(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        let tool = bus.system().await;
        tool.request(protocol::db::SERVICE, "schemas", Value::Null).await.unwrap();
        Setup { dir, bus, tool }
    }

    /// Start modeld with `ocr`; abort the handle to stop it.
    async fn modeld(&self, ocr: Arc<dyn Ocr>) -> tokio::task::JoinHandle<Result<(), String>> {
        self.modeld_with(ocr, None).await
    }

    async fn modeld_with(
        &self,
        ocr: Arc<dyn Ocr>,
        llm: Option<modeld::llm::WorkerSpec>,
    ) -> tokio::task::JoinHandle<Result<(), String>> {
        self.modeld_installing(ocr, llm, None).await
    }

    async fn modeld_installing(
        &self,
        ocr: Arc<dyn Ocr>,
        llm: Option<modeld::llm::WorkerSpec>,
        install: Option<modeld::install::Installer>,
    ) -> tokio::task::JoinHandle<Result<(), String>> {
        let bus = self.bus.system().await;
        // A modeld just stopped gives the name back once the broker sees it gone.
        for _ in 0..100 {
            if bus.claim(protocol::model::SERVICE).await.is_ok() {
                return tokio::task::spawn_local(modeld::serve(bus, Config { ocr, llm, install }));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("model never came free");
    }

    async fn create(&self, doc_type: &str, data: Value) -> String {
        let doc =
            self.tool.request(protocol::db::SERVICE, "create", json!({"type": doc_type, "data": data})).await;
        doc.unwrap()["id"].as_str().unwrap().to_owned()
    }

    /// A Document of `pages` pages, with these pages' own text as importd would
    /// store it: its id.
    async fn document(&self, pages: u32, text: &[(u32, &str)], extra: Value) -> String {
        let path = self.dir.join(format!("blob-{}", rand_name()));
        std::fs::write(&path, format!("%PDF-1.7 a stand-in {}", path.display())).unwrap();
        let fd = OwnedFd::from(File::open(&path).unwrap());
        let blob =
            self.tool.request_with(protocol::db::SERVICE, "put_blob", Value::Null, vec![fd], None).await;
        let hash = blob.unwrap().result["hash"].as_str().unwrap().to_owned();
        let mut data = json!({"blob": {"$blob": hash}, "type": "application/pdf", "pages": pages});
        data.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let id = self.create("Document", data).await;
        for (page, words) in text {
            self.create("DocumentText", json!({"document": {"$link": id}, "page": page, "text": words}))
                .await;
        }
        id
    }

    async fn query(&self, doc_type: &str, filter: Value) -> Vec<Value> {
        let found = self
            .tool
            .request(
                protocol::db::SERVICE,
                "query",
                json!({"type": doc_type, "where": filter, "limit": 1000}),
            )
            .await
            .unwrap();
        found["docs"].as_array().unwrap().iter().map(|d| d["data"].clone()).collect()
    }

    /// The DocumentOcr for `doc`, once modeld has written it.
    async fn ocr_record(&self, doc: &str) -> Value {
        for _ in 0..300 {
            if let Some(r) = self.query("DocumentOcr", json!({"document": {"$link": doc}})).await.pop() {
                return r;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("no DocumentOcr for {doc} in 6 s");
    }

    /// The text of each page of `doc` that OCR wrote, by page.
    async fn ocr_text(&self, doc: &str) -> Vec<(u64, String)> {
        let mut pages: Vec<(u64, String)> = self
            .query("DocumentText", json!({"document": {"$link": doc}, "ocr": true}))
            .await
            .iter()
            .map(|t| (t["page"].as_u64().unwrap(), t["text"].as_str().unwrap().to_owned()))
            .collect();
        pages.sort();
        pages
    }
}

fn rand_name() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

fn run(f: impl Future<Output = ()>) {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, f);
}

#[test]
fn a_scan_is_read_and_a_pdf_with_text_is_left_alone() {
    run(async {
        let s = Setup::start("scan").await;
        // Made before modeld starts: the backlog, found by the live query's first part.
        let scan = s.document(2, &[], json!({})).await;
        let text = s.document(1, &[(1, &"real words ".repeat(20))], json!({})).await;
        let fake = Fake::new(&[]);
        s.modeld(fake.clone()).await;

        let r = s.ocr_record(&scan).await;
        assert_eq!(r["status"], "done");
        assert_eq!(r["pages"], json!([1, 2]));
        assert_eq!(r["engine"], "fake 1");
        assert!(r["seconds"].is_number());
        let pages = s.ocr_text(&scan).await;
        assert_eq!(pages, vec![(1, "words on page 1".into()), (2, "words on page 2".into())]);

        let r = s.ocr_record(&text).await;
        assert_eq!(r["status"], "not-needed");
        assert!(s.ocr_text(&text).await.is_empty());
        assert_eq!(fake.asked.lock().unwrap().clone(), vec![vec![1, 2]], "only the scan was read");

        // One made while modeld runs comes through the live query's later parts.
        let later = s.document(1, &[(1, "p. 3")], json!({})).await;
        assert_eq!(s.ocr_record(&later).await["status"], "done");
        assert_eq!(s.ocr_text(&later).await, vec![(1, "words on page 1".into())]);
    });
}

/// importd, as far as modeld sees it: `watch` says whether an import runs, now and
/// each time that changes.
async fn imports(bus: Client, running: tokio::sync::watch::Receiver<bool>) {
    use bus_client::Incoming;
    bus.claim(protocol::import::SERVICE).await.unwrap();
    let mut requests = bus.take_requests().unwrap();
    while let Some(incoming) = requests.next().await {
        let Incoming::Request { id, method, .. } = incoming else { continue };
        assert_eq!(method, "watch");
        let (bus, mut running) = (bus.clone(), running.clone());
        tokio::task::spawn_local(async move {
            loop {
                let status = protocol::import::ImportStatus {
                    running: *running.borrow_and_update(),
                    ..Default::default()
                };
                if bus.stream(id, serde_json::to_value(status).unwrap()).await.is_err()
                    || running.changed().await.is_err()
                {
                    return;
                }
            }
        });
    }
}

#[test]
fn ocr_keeps_out_of_an_imports_way() {
    run(async {
        let s = Setup::start("import").await;
        let (running, follow) = tokio::sync::watch::channel(true);
        tokio::task::spawn_local(imports(s.bus.system().await, follow));
        bus_client::service::wait_for_service(&s.tool, "test", protocol::import::SERVICE).await.unwrap();
        let fake = Fake::new(&[]);
        s.modeld(fake.clone()).await;

        // As importd makes them: the Document, and its page's text a while after.
        let text = s.document(1, &[], json!({})).await;
        let scan = s.document(1, &[], json!({})).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(s.query("DocumentOcr", json!({})).await.is_empty(), "not looked at during the import");
        let words = "real words ".repeat(20);
        s.create("DocumentText", json!({"document": {"$link": text}, "page": 1, "text": words})).await;
        assert_eq!(fake.held.lock().unwrap().last(), Some(&true), "what it was reading is held");

        running.send(false).unwrap();
        assert_eq!(s.ocr_record(&text).await["status"], "not-needed", "it isn't taken for a scan");
        assert_eq!(s.ocr_record(&scan).await["status"], "done");
        assert_eq!(fake.asked.lock().unwrap().len(), 1);
        assert_eq!(fake.held.lock().unwrap().last(), Some(&false), "and carries on");
    });
}

/// Reads nothing until it's told to go on, having said it began.
struct Slow {
    began: tokio::sync::Notify,
    go_on: Mutex<std::sync::mpsc::Receiver<()>>,
}

impl Ocr for Slow {
    fn engine(&self) -> String {
        "slow 1".into()
    }
    fn available(&self) -> Result<(), String> {
        Ok(())
    }
    fn read(&self, _: OwnedFd, pages: &[u32]) -> Vec<Result<String, String>> {
        self.began.notify_one();
        self.go_on.lock().unwrap().recv().unwrap();
        pages.iter().map(|p| Ok(format!("words on page {p}"))).collect()
    }
}

#[test]
fn a_pdf_deleted_while_its_read_leaves_no_words() {
    run(async {
        let s = Setup::start("deleted").await;
        let pdf = s.document(1, &[], json!({})).await;
        let (go, go_on) = std::sync::mpsc::channel();
        let slow = Arc::new(Slow { began: tokio::sync::Notify::new(), go_on: Mutex::new(go_on) });
        s.modeld(slow.clone()).await;
        slow.began.notified().await;
        s.tool.request(protocol::db::SERVICE, "erase", json!({"ids": [pdf]})).await.unwrap();
        // The next one is read after it, so by then it's done with.
        let next = s.document(1, &[], json!({})).await;
        go.send(()).unwrap();
        go.send(()).unwrap();
        assert_eq!(s.ocr_record(&next).await["status"], "done");
        assert!(s.ocr_text(&pdf).await.is_empty());
        assert_eq!(s.query("DocumentOcr", json!({})).await.len(), 1);
    });
}

#[test]
fn a_locked_pdf_is_not_read_and_failures_are_recorded() {
    run(async {
        let s = Setup::start("locked").await;
        let locked = s.document(3, &[], json!({"locked": true})).await;
        let half = s.document(2, &[], json!({})).await;
        let none = s.document(1, &[], json!({})).await;
        let fake = Fake::new(&[1]);
        s.modeld(fake.clone()).await;

        assert_eq!(s.ocr_record(&locked).await["status"], "not-needed");

        let r = s.ocr_record(&half).await;
        assert_eq!(r["status"], "done", "a page read is better than none");
        assert_eq!(r["pages"], json!([2]));
        assert_eq!(r["error"], "page 1: unreadable");
        assert_eq!(s.ocr_text(&half).await, vec![(2, "words on page 2".into())]);

        let r = s.ocr_record(&none).await;
        assert_eq!(r["status"], "failed");
        assert_eq!(r["pages"], json!([]));
    });
}

#[test]
fn a_document_is_looked_at_once_and_waits_while_there_is_no_engine() {
    run(async {
        let s = Setup::start("once").await;
        let seen = s.document(2, &[], json!({})).await;
        s.create("DocumentOcr", json!({"document": {"$link": seen}, "status": "failed", "error": "earlier"}))
            .await;
        let waiting = s.document(1, &[], json!({})).await;

        // With no engine, nothing is recorded: the scan waits for one.
        let first = s.modeld(Arc::new(NoEngine("not installed".into()))).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(s.query("DocumentOcr", json!({"document": {"$link": waiting}})).await.is_empty());
        first.abort();

        // A modeld with an engine (as after an install and a restart) reads the one
        // that waited, and leaves the one recorded earlier alone.
        let fake = Fake::new(&[]);
        s.modeld(fake.clone()).await;
        assert_eq!(s.ocr_record(&waiting).await["status"], "done");
        assert_eq!(fake.asked.lock().unwrap().clone(), vec![vec![1]]);
        let records = s.query("DocumentOcr", json!({"document": {"$link": seen}})).await;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["error"], "earlier");
    });
}

/// Started before dbd (session starts every service at once), modeld waits
/// for it instead of exiting, and reads Documents once it's up.
#[test]
fn modeld_started_before_db_waits_for_it() {
    run(async {
        let dir = std::env::temp_dir().join(format!("modeld-before-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let model = bus.system().await;
        model.claim(protocol::model::SERVICE).await.unwrap();
        let fake = Fake::new(&[]);
        let modeld = tokio::task::spawn_local(modeld::serve(
            model,
            Config { ocr: fake.clone(), llm: None, install: None },
        ));
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!modeld.is_finished(), "modeld waits for dbd, not exits");

        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::task::spawn_local(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        let tool = bus.system().await;
        tool.request(protocol::db::SERVICE, "schemas", Value::Null).await.unwrap();
        let s = Setup { dir, bus, tool };
        let scan = s.document(1, &[], json!({})).await;
        assert_eq!(s.ocr_record(&scan).await["status"], "done");
        assert!(!modeld.is_finished());
    });
}

/// A chat's streamed parts and its end.
async fn chat(tool: &Client, params: Value) -> (Vec<Value>, Result<Value, String>) {
    streamed(tool, "chat", params).await
}

/// A streamed request's parts and its end.
async fn streamed(tool: &Client, method: &str, params: Value) -> (Vec<Value>, Result<Value, String>) {
    let mut stream = match tool.request_stream(protocol::model::SERVICE, method, params).await {
        Ok(s) => s,
        Err(e) => return (vec![], Err(e.to_string())),
    };
    let mut parts = vec![];
    while let Some(part) = stream.next().await {
        match part {
            Ok(p) => parts.push(p),
            Err(e) => return (parts, Err(e.to_string())),
        }
    }
    (parts, Ok(stream.result().cloned().unwrap_or(Value::Null)))
}

fn said(parts: &[Value]) -> String {
    parts.iter().filter_map(|p| p["text"].as_str()).collect()
}

/// The model's bytes, served from memory.
struct Served(Vec<u8>);

impl modeld::install::Source for Served {
    fn open(&self, _: &modeld::install::Download) -> Result<Box<dyn Read + Send>, String> {
        Ok(Box::new(std::io::Cursor::new(self.0.clone())))
    }
}

#[test]
fn install_model_fetches_the_model_and_status_says_so() {
    run(async {
        let s = Setup::start("install").await;
        let body = vec![3u8; 300_000];
        let sha: String = {
            use sha2::Digest;
            sha2::Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect()
        };
        let download = modeld::install::Download {
            name: "test",
            url: "",
            file: "test-q4_0.gguf",
            sha256: Box::leak(sha.into_boxed_str()),
            size: body.len() as u64,
        };
        let models = s.dir.join("models");
        let spec = modeld::llm::WorkerSpec {
            program: PathBuf::from("no-worker"),
            library: PathBuf::from("no-library"),
            models: models.clone(),
        };
        let installer = modeld::install::Installer { source: Arc::new(Served(body.clone())), download };
        s.modeld_installing(Fake::new(&[]), Some(spec), Some(installer)).await;

        let status = s.tool.request(protocol::model::SERVICE, "chat_status", Value::Null).await.unwrap();
        assert_eq!(status["model"], Value::Null);
        assert_eq!(
            status["download"],
            json!({"file": "test-q4_0.gguf", "size": 300_000, "installed": false})
        );

        // Only streamed.
        let plain = s.tool.request(protocol::model::SERVICE, "install_model", Value::Null).await;
        assert!(plain.unwrap_err().to_string().contains("bad_request"));

        let (parts, end) = streamed(&s.tool, "install_model", Value::Null).await;
        assert_eq!(end.unwrap(), json!({"model": "test-q4_0.gguf"}));
        let last = parts.last().expect("progress");
        assert_eq!(last["progress"]["done"], 300_000, "{parts:?}");
        assert_eq!(std::fs::read(models.join("llm/test-q4_0.gguf")).unwrap(), body);

        let status = s.tool.request(protocol::model::SERVICE, "chat_status", Value::Null).await.unwrap();
        assert_eq!(status["model"], "test-q4_0.gguf");
        assert_eq!(status["download"]["installed"], true);
        assert_eq!(status["installing"], false);
    });
}

#[test]
fn chat_says_when_there_is_no_model() {
    run(async {
        let s = Setup::start("chat-none").await;
        s.modeld(Fake::new(&[])).await;
        let status = s.tool.request(protocol::model::SERVICE, "chat_status", Value::Null).await.unwrap();
        assert_eq!(status, json!({"model": null, "loaded": false, "installing": false}));
        let (_, end) = chat(&s.tool, json!({"messages": [{"role": "user", "content": "Hi"}]})).await;
        assert!(end.unwrap_err().contains("no_model"));
        // The conversation has to end with the person, and the request be streamed.
        let ends_with_answer = json!({"messages": [{"role": "user", "content": "Hi"}, {"role": "assistant", "content": "Hello"}]});
        assert!(chat(&s.tool, ends_with_answer).await.1.unwrap_err().contains("bad_request"));
        let not_streamed = s
            .tool
            .request(
                protocol::model::SERVICE,
                "chat",
                json!({"messages": [{"role": "user", "content": "Hi"}]}),
            )
            .await;
        assert!(not_streamed.is_err());
        let email = json!({"from": "Shop <deals@shop.example>", "subject": "Sale", "text": "50% off"});
        let classified = s.tool.request(protocol::model::SERVICE, "classify_email", email).await;
        assert!(classified.unwrap_err().to_string().contains("no_model"));
        let sql =
            s.tool.request(protocol::model::SERVICE, "write_sql", json!({"question": "jazz songs"})).await;
        assert!(sql.unwrap_err().to_string().contains("no_model"));
        let sum = s.tool.request(protocol::model::SERVICE, "summarize", json!({"text": "Some text."})).await;
        assert!(sum.unwrap_err().to_string().contains("no_model"));
        let wrong = s.tool.request(protocol::model::SERVICE, "classify_email", json!({"subject": "x"})).await;
        assert!(wrong.unwrap_err().to_string().contains("bad_request"));
    });
}

/// With a real model: `MOXON_LLM_LIBRARY=…/libmoxon-llm.dylib
/// MOXON_LLM_MODELS=DIR` (a DIR/llm/*.gguf), else skipped.
#[test]
fn chat_answers_continues_and_stops_with_a_real_model() {
    let (Some(library), Some(models)) =
        (std::env::var_os("MOXON_LLM_LIBRARY"), std::env::var_os("MOXON_LLM_MODELS"))
    else {
        eprintln!("skipped: set MOXON_LLM_LIBRARY and MOXON_LLM_MODELS to chat with a real model");
        return;
    };
    run(async move {
        let s = Setup::start("chat-real").await;
        let spec = modeld::llm::WorkerSpec {
            program: PathBuf::from(env!("CARGO_BIN_EXE_llm-worker")),
            library: library.into(),
            models: models.into(),
        };
        s.modeld_with(Fake::new(&[]), Some(spec)).await;
        let status = s.tool.request(protocol::model::SERVICE, "chat_status", Value::Null).await.unwrap();
        assert!(status["model"].is_string());
        assert_eq!(status["loaded"], false);

        let first = json!([{"role": "user", "content": "What is the capital of France? One word."}]);
        let (parts, end) = chat(&s.tool, json!({"messages": first, "max_tokens": 32})).await;
        let end = end.unwrap();
        assert_eq!(parts[0], json!("loading"), "loaded on first use");
        assert!(parts.contains(&json!("writing")));
        let answer = said(&parts);
        assert!(answer.contains("Paris"), "{answer}");
        assert!(end["tokens"].as_u64().unwrap() > 0);
        let read_first = end["read"].as_u64().unwrap();

        // The next turn reads only what's new: not the conversation again.
        let next = json!([
            {"role": "user", "content": "What is the capital of France? One word."},
            {"role": "assistant", "content": answer},
            {"role": "user", "content": "And of Italy?"}
        ]);
        let (parts, end) = chat(&s.tool, json!({"messages": next})).await;
        let end = end.unwrap();
        assert_ne!(parts[0], json!("loading"), "still loaded");
        assert!(end["read"].as_u64().unwrap() < read_first, "{end}");

        // Stopping an answer (dropping its request) leaves the model ready for the next.
        let long = json!([{"role": "user", "content": "Write a long story about a lighthouse."}]);
        let mut stream =
            s.tool.request_stream(protocol::model::SERVICE, "chat", json!({"messages": long})).await.unwrap();
        while let Some(Ok(p)) = stream.next().await {
            if p.get("text").is_some() {
                break;
            }
        }
        drop(stream);
        let (parts, end) = chat(&s.tool, json!({"messages": first, "max_tokens": 32})).await;
        end.unwrap();
        assert!(said(&parts).contains("Paris"));
        let status = s.tool.request(protocol::model::SERVICE, "chat_status", Value::Null).await.unwrap();
        assert_eq!(status["loaded"], true);
        // An email sorted, with the model already loaded.
        let email = json!({
            "from": "Big Shoe Store <deals@shoes.example>",
            "subject": "48 hours only: 40% off every running shoe",
            "text": "Our winter sale starts now. Use code RUN40 at checkout. Unsubscribe here: https://shoes.example/u",
        });
        let class = s.tool.request(protocol::model::SERVICE, "classify_email", email).await.unwrap();
        assert_eq!(class["category"], "promotions", "{class}");

        // A question turned into SQL for dbd's views.
        let q = json!({"question": "Show me all songs before 1960 that are jazz"});
        let written = s.tool.request(protocol::model::SERVICE, "write_sql", q).await.unwrap();
        let sql = written["sql"].as_str().unwrap().to_lowercase();
        assert!(sql.starts_with("select") && sql.contains("from tracks"), "{sql}");
        assert!(sql.contains("jazz") && sql.contains("1960"), "{sql}");

        // A summary of a short notice.
        let notice = "Maple Court Apartments\n\nDear residents, the water will be shut off on Tuesday, March 4, from 9 am to 1 pm while the boiler is replaced. Please store some water beforehand. Laundry rooms will be closed during the work. Questions go to the office at 555-0100.";
        let summary =
            s.tool.request(protocol::model::SERVICE, "summarize", json!({"text": notice})).await.unwrap();
        let summary = summary["summary"].as_str().unwrap().to_lowercase();
        assert!(summary.contains("water") && summary.split_whitespace().count() <= 90, "{summary}");
    });
}
