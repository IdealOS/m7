//! pdfd with dbd on a real broker and the real `pdf-worker`, sandboxed: open a
//! Document, attach to its pages as the compositor would, and compare what's
//! drawn with golden images; then what's refused, and what a broken PDF or a
//! broken worker does.
//!
//! The golden images are in `testdata/`. `UPDATE_GOLDEN=1 cargo test -p pdfd`
//! writes them again from what pdfd draws now.

use std::fs::File;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use bus_client::{CallError, Client, Incoming, Stream};
use busd::testing::TestBus;
use protocol::bus::code::{BAD_REQUEST, PERMISSION_DENIED};
use protocol::pdf::{DocEvent, PageSizes, SERVICE, code};
use protocol::surface::SurfacePart;
use serde_json::{Value, json};

struct Setup {
    dir: PathBuf,
    bus: TestBus,
    /// The stand-in permd's connection, to publish grants from.
    perm: Client,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Setup {
    /// A broker, a stand-in permd granting nothing, dbd, and pdfd running `worker`.
    async fn start(name: &str, worker: PathBuf) -> Setup {
        Setup::start_with(name, pdfd::Config::new(worker)).await
    }

    /// The same, with pdfd configured as `config`.
    async fn start_with(name: &str, config: pdfd::Config) -> Setup {
        let s = Setup::without_pdfd(name).await;
        let pdf_bus = s.bus.system().await;
        pdf_bus.claim(SERVICE).await.unwrap();
        tokio::spawn(pdfd::serve(pdf_bus, config));
        s
    }

    /// All but pdfd.
    async fn without_pdfd(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("pdfd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bus = TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
        let perm = bus.system().await;
        perm.claim(protocol::perm::SERVICE).await.unwrap();
        let mut requests = perm.take_requests().unwrap();
        let publisher = perm.clone();
        tokio::spawn(async move {
            while let Some(Incoming::Request { id, .. }) = requests.next().await {
                let table = serde_json::to_value(protocol::perm::GrantsResult::default()).unwrap();
                let _ = perm.respond(id, Ok(table)).await;
            }
        });
        let db_bus = bus.system().await;
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        let db = dir.join("test.db");
        tokio::spawn(dbd::serve(db_bus, db::Store::open(&db).unwrap(), dbd::Config::beside(&db)));
        bus.system().await.request(protocol::db::SERVICE, "schemas", Value::Null).await.unwrap();
        Setup { dir, bus, perm: publisher }
    }

    /// Publish a grant table giving app `app` these rules, as permd would.
    async fn grant(&self, app: &str, rules: Value) {
        let grants: Vec<Value> = rules
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let mut g = json!({"id": i + 1, "app": app, "granted": 0, "by": "session"});
                g.as_object_mut().unwrap().extend(r.as_object().unwrap().clone());
                g
            })
            .collect();
        let table = json!({"version": 1, "grants": grants});
        self.perm.publish(protocol::perm::GRANTS_TOPIC, table).await.unwrap();
    }

    /// A Document whose bytes are `bytes`, made by a system tool: its id.
    async fn document(&self, bytes: &[u8]) -> String {
        let path = self.dir.join(format!("blob-{}", bytes.len()));
        std::fs::write(&path, bytes).unwrap();
        let tool = self.bus.system().await;
        let fd = OwnedFd::from(File::open(&path).unwrap());
        let blob =
            tool.request_with(protocol::db::SERVICE, "put_blob", Value::Null, vec![fd], None).await.unwrap();
        let hash = blob.result["hash"].as_str().unwrap().to_owned();
        let data = json!({"blob": {"$blob": hash}, "type": "application/pdf", "title": "Sample"});
        let doc = tool
            .request(protocol::db::SERVICE, "create", json!({"type": "Document", "data": data}))
            .await
            .unwrap();
        doc["id"].as_str().unwrap().to_owned()
    }
}

fn real_worker() -> PathBuf {
    env!("CARGO_BIN_EXE_pdf-worker").into()
}

async fn wait<T>(what: &str, f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(30), f).await.unwrap_or_else(|_| panic!("no {what} in 30 s"))
}

async fn event(open: &mut Stream) -> DocEvent {
    let part = wait("event", open.next()).await.expect("the stream is open").expect("a part");
    serde_json::from_value(part).unwrap()
}

/// A page's surface, attached: its buffer, once pdfd has sent one.
struct Page {
    stream: Stream,
    buffer: Option<(File, u32, u32, u32)>,
}

impl Page {
    async fn attach(c: &Client, id: &str, width: u32, height: u32) -> Result<Page, CallError> {
        let params = json!({"id": id, "width": width, "height": height});
        let stream = c.request_stream(SERVICE, "attach", params).await?;
        Ok(Page { stream, buffer: None })
    }

    /// The next frame: (width, height, RGBA, seq).
    async fn frame(&mut self) -> (u32, u32, Vec<u8>, u64) {
        loop {
            let (part, mut fds) =
                wait("frame", self.stream.next_with_fds()).await.expect("attached").expect("a part");
            match serde_json::from_value(part).unwrap() {
                SurfacePart::Buffers { width, height, stride, count, dmabuf } => {
                    assert_eq!((count, dmabuf), (1, None), "one buffer in shared memory");
                    assert_eq!(fds.len(), 1);
                    self.buffer = Some((File::from(fds.pop().unwrap()), width, height, stride));
                }
                SurfacePart::Frame { buffer, seq } => {
                    assert_eq!(buffer, 0);
                    let (file, w, h, stride) = self.buffer.as_ref().expect("a buffer first");
                    let mut rgba = vec![0; (*stride * *h) as usize];
                    file.read_exact_at(&mut rgba, 0).unwrap();
                    return (*w, *h, rgba, seq);
                }
                SurfacePart::Clipboard { .. } => panic!("a page copies nothing"),
            }
        }
    }

    /// Whether the stream has ended (pdfd answered the attach).
    async fn ended(&mut self) -> bool {
        matches!(wait("the end", self.stream.next()).await, None | Some(Ok(Value::Null)))
    }
}

/// Compare a frame with the golden image `name`, allowing what floating point
/// does differently on another CPU: each channel within 24 levels, and at most
/// 1 pixel in 200 off at all.
fn golden(name: &str, width: u32, height: u32, rgba: &[u8]) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata").join(name);
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut enc = png::Encoder::new(File::create(&path).unwrap(), width, height);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(rgba).unwrap();
        return;
    }
    let decoder = png::Decoder::new(std::io::BufReader::new(File::open(&path).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut want = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut want).unwrap();
    assert_eq!((info.width, info.height), (width, height), "{name}'s size");
    let (mut off, mut worst) = (0, 0);
    for (a, b) in rgba.as_chunks::<4>().0.iter().zip(want.as_chunks::<4>().0) {
        let d = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max().unwrap();
        worst = worst.max(d);
        off += usize::from(d > 0);
    }
    let pixels = (width * height) as usize;
    assert!(worst <= 24 && off * 200 <= pixels, "{name}: {off} of {pixels} pixels differ, by up to {worst}");
}

fn white(rgba: &[u8], width: u32, x: u32, y: u32) -> bool {
    let i = ((y * width + x) * 4) as usize;
    rgba[i..i + 4] == [255, 255, 255, 255]
}

#[tokio::test]
async fn pages_are_drawn_into_their_surfaces() {
    let s = Setup::start("pages", real_worker()).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, pages, sizes } = event(&mut open).await else { panic!("not opened") };
    assert_eq!(pages, 3);
    assert_eq!(
        sizes,
        [
            PageSizes { width: 612.0, height: 792.0, count: 2 },
            PageSizes { width: 792.0, height: 612.0, count: 1 }
        ],
        "the last page is turned"
    );

    // Page 1 at a quarter of its size, and the turned page 3.
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 153, 198).await.unwrap();
    let (w, h, rgba, seq) = p1.frame().await;
    golden("page-1.png", w, h, &rgba);
    assert!(rgba.as_chunks::<4>().0.iter().any(|p| p[0] < 128), "some text is drawn");
    let mut p3 = Page::attach(&tool, &format!("{id}/3"), 198, 153).await.unwrap();
    let (w, h, rgba, _) = p3.frame().await;
    golden("page-3.png", w, h, &rgba);

    // A square: the portrait page is centred, white either side.
    let resized = json!({"id": format!("{id}/1"), "width": 100, "height": 100});
    tool.request(SERVICE, "resize", resized).await.unwrap();
    let (w, h, rgba, seq2) = p1.frame().await;
    assert_eq!((w, h), (100, 100));
    assert!(seq2 > seq);
    assert!(white(&rgba, w, 2, 50) && white(&rgba, w, 97, 50), "white margins left and right");
    tool.request(SERVICE, "release", json!({"id": format!("{id}/1"), "buffer": 0, "seq": seq2}))
        .await
        .unwrap();

    // Back at a size it was drawn at: from the cache, the same pixels.
    let back = json!({"id": format!("{id}/1"), "width": 153, "height": 198});
    tool.request(SERVICE, "resize", back).await.unwrap();
    let (_, _, again, _) = p1.frame().await;
    golden("page-1.png", 153, 198, &again);

    // Attaching page 1 again ends the first attachment: a page shows in one place.
    let mut p1b = Page::attach(&tool, &format!("{id}/1"), 153, 198).await.unwrap();
    assert!(p1.ended().await);
    p1b.frame().await;

    // Pages that aren't there.
    for bad in [format!("{id}/4"), format!("{id}/0"), "99/1".into()] {
        let e = Page::attach(&tool, &bad, 10, 10).await;
        let e = match e {
            Ok(mut p) => wait("refusal", p.stream.next()).await.unwrap().unwrap_err(),
            Err(e) => e,
        };
        assert_eq!(e.code(), BAD_REQUEST, "{bad}");
    }

    // Closing the document ends its pages' surfaces.
    drop(open);
    assert!(p3.ended().await);
    assert!(p1b.ended().await);
}

#[tokio::test]
async fn an_app_opens_only_what_it_may_read_and_shows_only_its_own() {
    let s = Setup::start("apps", real_worker()).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    // dbd decides: the app was granted nothing, and didn't make the document.
    let app = s.bus.app("org.example.reader").await;
    let e = app.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let e = refused(e).await;
    assert_eq!(e.code(), PERMISSION_DENIED, "{e}");

    // A tool's document: another app may not attach to it, even through a service.
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let e = Page::attach(&app, &format!("{id}/1"), 10, 10).await;
    assert_eq!(attach_error(e).await.code(), PERMISSION_DENIED);
    let compositor = s.bus.system().await;
    let params = json!({"id": format!("{id}/1"), "width": 10, "height": 10, "as": "org.example.reader"});
    let e = compositor.request_stream(SERVICE, "attach", params).await;
    let e = match e {
        Ok(s) => refused(s).await,
        Err(e) => e,
    };
    assert_eq!(e.code(), PERMISSION_DENIED);
    // An app can't act for anyone.
    let e = app.request(SERVICE, "release", json!({"id": "1/1", "buffer": 0, "seq": 1, "as": "x.y"})).await;
    assert_eq!(e.unwrap_err().code(), PERMISSION_DENIED);
    // Only apps and tools open documents.
    let not_a_doc =
        tool.request(protocol::db::SERVICE, "create", json!({"type": "Note", "data": {}})).await.unwrap();
    let e = tool.request_stream(SERVICE, "open", json!({"doc": not_a_doc["id"]})).await.unwrap();
    assert_eq!(refused(e).await.code(), BAD_REQUEST, "a Note isn't a Document");
}

/// What session's `open` grants: read access to one document. The app may open
/// that one, and not another, even one with the same bytes.
#[tokio::test]
async fn a_grant_of_one_document_opens_that_one_alone() {
    let s = Setup::start("one", real_worker()).await;
    let bytes = pdf::sample::pdf(&pdf::sample::Spec::default());
    let (granted, other) = (s.document(&bytes).await, s.document(&bytes).await);
    s.grant(
        "org.example.reader",
        json!([{"type": "Document", "access": ["read"], "filter": {"$id": granted}}]),
    )
    .await;
    let app = s.bus.app("org.example.reader").await;
    // dbd takes the table from the topic, so try until it has.
    let mut tries = 0;
    let (open, id) = loop {
        let mut open = app.request_stream(SERVICE, "open", json!({"doc": granted})).await.unwrap();
        match wait("answer", open.next()).await {
            Some(Ok(part)) => {
                let DocEvent::Opened { id, .. } = serde_json::from_value(part).unwrap() else { panic!() };
                break (open, id);
            }
            Some(Err(e)) if e.code() == PERMISSION_DENIED && tries < 50 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            other => panic!("not opened: {other:?}"),
        }
    };
    let mut page = Page::attach(&app, &format!("{id}/1"), 200, 260).await.unwrap();
    let (w, h, _, _) = page.frame().await;
    assert_eq!((w, h), (200, 260), "drawn for the app");
    let e = app.request_stream(SERVICE, "open", json!({"doc": other})).await.unwrap();
    assert_eq!(refused(e).await.code(), PERMISSION_DENIED, "the other document");
    drop(open);
}

async fn refused(mut s: Stream) -> CallError {
    match wait("refusal", s.next()).await {
        Some(Err(e)) => e,
        other => panic!("not refused: {other:?}"),
    }
}

async fn attach_error(p: Result<Page, CallError>) -> CallError {
    match p {
        Ok(p) => refused(p.stream).await,
        Err(e) => e,
    }
}

#[tokio::test]
async fn a_locked_or_broken_pdf_or_worker_fails_to_open() {
    let s = Setup::start("broken", real_worker()).await;
    let tool = s.bus.system().await;
    let open = |doc: String| {
        let tool = tool.clone();
        async move { refused(tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await }
    };
    let locked =
        s.document(&pdf::sample::pdf(&pdf::sample::Spec { encrypted: true, ..Default::default() })).await;
    assert_eq!(open(locked).await.code(), code::LOCKED);
    let junk = s.document(b"%PDF-1.7\nnot really").await;
    assert_eq!(open(junk).await.code(), code::UNREADABLE);

    // A worker that dies at once: the document fails to open, and says why.
    let dying = s.dir.join("dying-worker");
    std::fs::write(&dying, "#!/bin/sh\nexit 3\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&dying, std::fs::Permissions::from_mode(0o755)).unwrap();
    let s2 = Setup::start("dying", dying).await;
    let doc = s2.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s2.bus.system().await;
    let e = refused(tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap()).await;
    assert_eq!(e.code(), code::UNREADABLE);
    assert!(e.to_string().contains("exited with 3"), "{e}");
}

/// A page that needs more memory than a worker has fails alone: the worker is
/// started again, and the next page draws. Pages that keep failing close the
/// document. (Only Linux enforces a process's address space.)
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_page_that_kills_the_worker_fails_alone() {
    let config = pdfd::Config {
        worker_memory: 64 * 1024 * 1024,
        // Big pages are slow too: here only what fails is of interest.
        slow_after: Duration::from_secs(600),
        ..pdfd::Config::new(real_worker())
    };
    let s = Setup::start_with("memory", config).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    // A page fitted into 4096 x 4096 is 3165 x 4096: 52 MB of pixels, copied
    // once, which a worker with 64 MB of address space can't have.
    let _big = Page::attach(&tool, &format!("{id}/2"), 4096, 4096).await.unwrap();
    match event(&mut open).await {
        DocEvent::Failed { page: 2, reason } => assert!(reason.contains("64 MB"), "{reason}"),
        other => panic!("{other:?}"),
    }
    let mut small = Page::attach(&tool, &format!("{id}/1"), 153, 198).await.unwrap();
    let (w, h, rgba, _) = small.frame().await;
    golden("page-1.png", w, h, &rgba);
    // Two more in a row, after one: the document closes.
    let _b1 = Page::attach(&tool, &format!("{id}/3"), 4096, 4096).await.unwrap();
    assert!(matches!(event(&mut open).await, DocEvent::Failed { page: 3, .. }));
    let _b2 = Page::attach(&tool, &format!("{id}/2"), 4096, 4095).await.unwrap();
    assert!(matches!(event(&mut open).await, DocEvent::Failed { page: 2, .. }));
    let _b3 = Page::attach(&tool, &format!("{id}/3"), 4095, 4096).await.unwrap();
    assert!(matches!(event(&mut open).await, DocEvent::Failed { page: 3, .. }));
    assert!(matches!(event(&mut open).await, DocEvent::Crashed { .. }));
    assert!(matches!(wait("the end", open.next()).await, None | Some(Ok(Value::Null))));
    assert!(small.ended().await);
}

#[tokio::test]
async fn the_pages_shown_share_a_budget_of_memory() {
    // Room for two 153 x 198 pages (121 KB each), not three.
    let config = pdfd::Config { buffer_bytes: 300_000, ..pdfd::Config::new(real_worker()) };
    let s = Setup::start_with("budget", config).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 153, 198).await.unwrap();
    p1.frame().await;
    let mut p2 = Page::attach(&tool, &format!("{id}/2"), 153, 198).await.unwrap();
    p2.frame().await;
    let e = attach_error(Page::attach(&tool, &format!("{id}/3"), 153, 198).await).await;
    assert_eq!(e.code(), protocol::bus::code::LIMIT_EXCEEDED);
    // Growing one past it is refused too; shrinking one makes room.
    let grow = json!({"id": format!("{id}/2"), "width": 300, "height": 400});
    assert_eq!(
        tool.request(SERVICE, "resize", grow).await.unwrap_err().code(),
        protocol::bus::code::LIMIT_EXCEEDED
    );
    let shrink = json!({"id": format!("{id}/2"), "width": 50, "height": 50});
    tool.request(SERVICE, "resize", shrink).await.unwrap();
    let mut p3 = Page::attach(&tool, &format!("{id}/3"), 153, 198).await.unwrap();
    p3.frame().await;
}

/// A page not drawn in time is said to be slow, until it's drawn or taken away;
/// one shown from the cache never is.
#[tokio::test]
async fn a_slow_page_is_said_to_be() {
    let config = pdfd::Config { slow_after: Duration::ZERO, ..pdfd::Config::new(real_worker()) };
    let s = Setup::start_with("slow", config).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 1224, 1584).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 1 });
    p1.frame().await;
    assert_eq!(event(&mut open).await, DocEvent::Drawn { page: 1 });

    // Scrolled away before it's drawn (at a size it can't have been drawn ahead at).
    let p2 = Page::attach(&tool, &format!("{id}/2"), 1020, 1320).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 2 });
    drop(p2);
    assert_eq!(event(&mut open).await, DocEvent::Drawn { page: 2 });

    // Page 1 again, from the cache: the next page said to be slow is page 3.
    drop(p1);
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 1224, 1584).await.unwrap();
    p1.frame().await;
    let _p3 = Page::attach(&tool, &format!("{id}/3"), 1584, 1224).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 3 });
}

/// Once a page is drawn, so are the next, before they're asked for; and a file
/// opened again shows the pages it had, to whoever may read it.
#[tokio::test]
async fn pages_are_ready_ahead_and_when_a_file_is_opened_again() {
    let config = pdfd::Config { slow_after: Duration::ZERO, ..pdfd::Config::new(real_worker()) };
    let s = Setup::start_with("ahead", config).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 1224, 1584).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 1 });
    let (_, _, first, _) = p1.frame().await;
    assert_eq!(event(&mut open).await, DocEvent::Drawn { page: 1 });
    // Give it time to draw page 2, which is never slow then. Page 3 is turned, so
    // it isn't drawn ahead.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut p2 = Page::attach(&tool, &format!("{id}/2"), 1224, 1584).await.unwrap();
    p2.frame().await;
    let mut p3 = Page::attach(&tool, &format!("{id}/3"), 1584, 1224).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 3 }, "not page 2");
    p3.frame().await;
    drop(open);
    assert!(p1.ended().await && p2.ended().await && p3.ended().await);

    // An app that may not read the document gets nothing of it.
    let app = s.bus.app("org.example.reader").await;
    let e = app.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    assert_eq!(refused(e).await.code(), PERMISSION_DENIED);

    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 1224, 1584).await.unwrap();
    let (_, _, again, _) = p1.frame().await;
    assert!(first == again, "the same picture");
    // At a size it never had: the first page said to be slow, so page 1 wasn't.
    let _p3 = Page::attach(&tool, &format!("{id}/3"), 1500, 1159).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 3 });
}

/// Zooming draws nothing ahead, until another page is turned to.
#[tokio::test]
async fn nothing_is_drawn_ahead_while_zooming() {
    let config = pdfd::Config { slow_after: Duration::ZERO, ..pdfd::Config::new(real_worker()) };
    let s = Setup::start_with("zoom", config).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
    let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
    let mut p1 = Page::attach(&tool, &format!("{id}/1"), 816, 1056).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 1 });
    p1.frame().await;
    assert_eq!(event(&mut open).await, DocEvent::Drawn { page: 1 });
    let zoom = json!({"id": format!("{id}/1"), "width": 1224, "height": 1584});
    tool.request(SERVICE, "resize", zoom).await.unwrap();
    p1.frame().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    let _p2 = Page::attach(&tool, &format!("{id}/2"), 1224, 1584).await.unwrap();
    assert_eq!(event(&mut open).await, DocEvent::Slow { page: 2 }, "it wasn't ready");
}

/// A closed file's pages are kept only so long.
#[tokio::test]
async fn a_closed_files_pages_are_forgotten_in_time() {
    let config = pdfd::Config {
        slow_after: Duration::ZERO,
        keep: Duration::from_millis(50),
        ..pdfd::Config::new(real_worker())
    };
    let s = Setup::start_with("keep", config).await;
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    for _ in 0..2 {
        let mut open = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await.unwrap();
        let DocEvent::Opened { id, .. } = event(&mut open).await else { panic!("not opened") };
        let mut p1 = Page::attach(&tool, &format!("{id}/1"), 1224, 1584).await.unwrap();
        assert_eq!(event(&mut open).await, DocEvent::Slow { page: 1 }, "drawn afresh each time");
        p1.frame().await;
        drop(open);
        assert!(p1.ended().await);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// The pages drawn for a document are given back to the system when it closes,
/// not kept in the allocator's heaps. This runs the program, as its `main` is what
/// sets the allocator up.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[tokio::test]
async fn a_closed_document_leaves_no_memory_behind() {
    struct Program(std::process::Child);
    impl Drop for Program {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let s = Setup::without_pdfd("closed").await;
    let program = std::process::Command::new(env!("CARGO_BIN_EXE_pdfd"))
        .arg("--socket")
        .arg(&s.bus.socket)
        .arg("--worker")
        .arg(real_worker())
        .args(["--keep-secs", "0"])
        .spawn()
        .unwrap();
    let program = Program(program);
    let status = format!("/proc/{}/status", program.0.id());
    // Its own memory in KB, not the buffers it shares.
    let own = || {
        let status = std::fs::read_to_string(&status).unwrap();
        let line = status.lines().find_map(|l| l.strip_prefix("RssAnon:")).unwrap();
        line.trim().trim_end_matches(" kB").parse::<u64>().unwrap()
    };
    let doc = s.document(&pdf::sample::pdf(&pdf::sample::Spec::default())).await;
    let tool = s.bus.system().await;
    let mut tries = 0;
    let (open, id) = loop {
        // Until it has claimed its name.
        if let Ok(mut open) = tool.request_stream(SERVICE, "open", json!({"doc": doc})).await
            && let Some(Ok(part)) = wait("answer", open.next()).await
        {
            let DocEvent::Opened { id, .. } = serde_json::from_value(part).unwrap() else { panic!() };
            break (open, id);
        }
        tries += 1;
        assert!(tries < 200, "pdfd never answered");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    let before = own();
    // Each page through the Reader's zoom steps: glibc, left to itself, kept 60 MB.
    let mut pages = Vec::new();
    for n in 1..=3 {
        let mut page = Page::attach(&tool, &format!("{id}/{n}"), 816, 1056).await.unwrap();
        page.frame().await;
        for (width, height) in [(1020, 1320), (1224, 1584), (1632, 2112), (2448, 3168), (816, 1056)] {
            let params = json!({"id": format!("{id}/{n}"), "width": width, "height": height});
            tool.request(SERVICE, "resize", params).await.unwrap();
            page.frame().await;
        }
        pages.push(page);
    }
    let open_kb = own();
    assert!(open_kb > before + 30_000, "the pages are cached: {before} KB, then {open_kb} KB");
    drop(open);
    for page in &mut pages {
        assert!(page.ended().await);
    }
    // Its pages are forgotten just after.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = own();
    eprintln!("own memory: {before} KB opened, {open_kb} KB with pages, {after} KB closed");
    assert!(after < before + 10_000, "{before} KB before any page, {open_kb} KB with them, {after} KB after");
}
