//! The `print` service: finding printers on the network and printing documents on
//! them (see [`protocol::print`] for the methods).
//!
//! An app may only `ask`: printd reads the document from dbd as the app (`"as"`), so dbd
//! decides whether it may, has the compositor show the print dialog, and puts a job in
//! the queue with what the user chose; the app can go away after that. What isn't a
//! document yet the user may save as a PDF instead, which importd stores. A tool prints
//! with `print`, which shows nothing. Each
//! printer does one job at a time, and [`MAX_ACTIVE`] jobs at most are drawn at once,
//! since a page takes up to 170 MB while it's drawn. A [`job`] runs on a thread of
//! its own and says how it's going; printd itself never parses a PDF, which a
//! sandboxed `pdf-worker` does.

pub mod draw;
pub mod job;
pub mod page;

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use bus_client::activity;
use bus_client::service::{bad_request, error, parse, to_value};
use bus_client::{CallError, Client, Incoming};
use print::client::Client as Remote;
use print::find::Advert;
use print::plan::{Sides, Wanted};
use print::printer::{Media, problem};
use protocol::bus::code as bus_code;
use protocol::perm::{self, capability};
use protocol::print::{
    AskToPrintParams, AskToPrintResult, CancelPrintParams, DEFAULT_KEY, DefaultPrinter, KEPT_JOBS,
    MAX_COPIES, MAX_JOBS, PRINTABLE, Paper, PrintJob, PrintJobs, PrintParams, PrintResult, PrintSides,
    PrintState, PrinterDetails, PrinterInfo, PrinterParams, PrintersResult, SERVICE, code, method,
};
use protocol::progress::{Progress, Unit};
use protocol::scene::{self, AskPrintParams, AskPrintResult, SaveChoices};
use protocol::{BusError, Sender, db, import};
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use job::{End, Said, Work};
use pdfd::worker::Worker;

/// Most jobs drawn and sent at once.
const MAX_ACTIVE: usize = 2;
/// How long to listen for printers.
const FIND_TIME: Duration = Duration::from_millis(1500);
/// How long what was found is good for.
const FOUND_FOR: Duration = Duration::from_secs(10);
/// How long the print dialog may wait for the user.
const ASK_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// How long importd may take to store a PDF.
const SAVE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The least time between two parts of a `watch`.
const WATCH_EVERY: Duration = Duration::from_millis(100);

type Find = Arc<dyn Fn() -> io::Result<Vec<Advert>> + Send + Sync>;

/// What printd needs to know.
#[derive(Clone)]
pub struct Config {
    /// The `pdf-worker` program, and the address space each may use, in bytes.
    pub worker: PathBuf,
    pub worker_memory: u64,
    /// The `page-worker` program.
    pub page_worker: PathBuf,
    /// Looks for printers on the network.
    pub find: Find,
    /// How often a job looks at its printer, and how long that may be silent.
    pub look: Duration,
    pub patience: Duration,
}

impl Config {
    /// The device's settings, running `worker` and `page_worker`.
    pub fn new(worker: PathBuf, page_worker: PathBuf) -> Config {
        Config {
            worker,
            page_worker,
            worker_memory: pdfd::worker::WORKER_MEMORY,
            find: Arc::new(|| print::find::find(FIND_TIME)),
            look: Duration::from_secs(3),
            patience: Duration::from_secs(120),
        }
    }
}

/// A job, whose it is, and what it needs until it starts.
struct Entry {
    job: PrintJob,
    owner: String,
    cancel: Arc<AtomicBool>,
    work: Option<Work>,
}

#[derive(Default)]
struct Jobs {
    /// Oldest first.
    all: Vec<Entry>,
    last: u64,
}

/// Every job and its owner, as `watch` follows them.
type Seen = Arc<Vec<(String, PrintJob)>>;

#[derive(Default)]
struct Printers {
    found: Vec<Advert>,
    looked: Option<Instant>,
}

struct Printd {
    bus: Client,
    config: Config,
    /// Held while looking, so requests that come meanwhile share the answer.
    printers: tokio::sync::Mutex<Printers>,
    jobs: Mutex<Jobs>,
    seen: watch::Sender<Seen>,
    /// The apps granted `printers`, which see every job.
    managers: Mutex<HashSet<String>>,
    /// The apps with a print dialog up, or waiting to be.
    asking: Mutex<HashSet<String>>,
}

/// Serve `print` on `bus` (which has claimed it) until the bus closes.
pub async fn serve(bus: Client, config: Config) -> Result<(), String> {
    let Some(mut requests) = bus.take_requests() else { return Ok(()) };
    let seen = watch::Sender::new(Seen::default());
    activity::follow(bus.clone(), SERVICE, "jobs", seen.subscribe(), working);
    let printd = Arc::new(Printd {
        bus,
        config,
        printers: tokio::sync::Mutex::default(),
        jobs: Mutex::default(),
        seen,
        managers: Mutex::default(),
        asking: Mutex::default(),
    });
    let following = tokio::spawn(follow_grants(printd.clone()));
    // Requests that go on for long enough to be given up on.
    let mut watching: HashMap<u64, JoinHandle<()>> = HashMap::new();
    while let Some(incoming) = requests.next().await {
        match incoming {
            Incoming::Request { id, from, method, mut params, .. } => {
                let p = printd.clone();
                let who = match pdfd::caller(from.as_ref(), &mut params) {
                    Ok(who) => who,
                    Err(e) => {
                        let _ = p.bus.respond(id, Err(e)).await;
                        continue;
                    }
                };
                // A tool may name a printer by its address; a service acting for an app may not.
                let tool =
                    matches!(from, Some(Sender::Conn(_) | Sender::Service(_))) && !who.starts_with("app:");
                let who = Who { name: who, tool };
                let watches = method == protocol::print::method::WATCH;
                let asks = method == protocol::print::method::ASK;
                let task = if watches {
                    tokio::spawn(async move { p.watch(id, &who).await })
                } else {
                    tokio::spawn(async move {
                        let result = p.request(&who, &method, params).await;
                        let _ = p.bus.respond(id, result).await;
                    })
                };
                if watches || asks {
                    watching.retain(|_, w| !w.is_finished());
                    watching.insert(id, task);
                }
            }
            Incoming::Cancel { id } => {
                if let Some(w) = watching.remove(&id) {
                    w.abort();
                }
            }
        }
    }
    following.abort();
    for w in watching.values() {
        w.abort();
    }
    // Nobody's left to say how they go.
    for e in &printd.jobs().all {
        e.cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// Who's asking.
struct Who {
    /// `app:ID`, `conn:N` or `service:NAME`.
    name: String,
    /// Whether it's a tool or a system service, which may see every job.
    tool: bool,
}

impl Who {
    fn app(&self) -> Option<&str> {
        self.name.strip_prefix("app:")
    }
}

/// Taken off the list of those asking when it's dropped, however that comes about.
struct Asking<'a>(&'a Printd, &'a str);

impl Drop for Asking<'_> {
    fn drop(&mut self) {
        lock(&self.0.asking).remove(self.1);
    }
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(|e| e.into_inner())
}

/// A printer to print to.
#[derive(Debug, Clone)]
struct Target {
    id: String,
    name: String,
    uri: String,
}

fn id_of(a: &Advert) -> &str {
    a.uuid.as_deref().unwrap_or(&a.uri)
}

impl Printd {
    fn jobs(&self) -> MutexGuard<'_, Jobs> {
        lock(&self.jobs)
    }

    /// Whether `who` may see and cancel every job.
    fn sees_all(&self, who: &Who) -> bool {
        who.tool || who.app().is_some_and(|app| lock(&self.managers).contains(app))
    }

    async fn request(self: &Arc<Self>, who: &Who, method: &str, params: Value) -> Result<Value, BusError> {
        match method {
            method::PRINTERS => self.list().await.map(to_value),
            method::PRINTER => {
                let p: PrinterParams =
                    if params.is_null() { PrinterParams::default() } else { parse(params)? };
                let target = self.target(who, p.printer.as_deref()).await?;
                let uri = target.uri.clone();
                let answer = tokio::task::spawn_blocking(move || Remote::new(&uri).map(|r| r.printer()));
                let printer = answer.await.map_err(|e| error(code::UNREACHABLE, e.to_string()))?;
                let printer = printer.map_err(bad_request)?.map_err(|f| {
                    log::info!("printd: {f}");
                    error(code::UNREACHABLE, format!("{} isn't answering", target.name))
                })?;
                Ok(to_value(details(target, printer)))
            }
            method::ASK => self.ask(who, parse(params)?).await.map(to_value),
            method::PRINT if who.app().is_some() => {
                Err(error(bus_code::PERMISSION_DENIED, "apps print with ask, which shows the print dialog"))
            }
            method::PRINT => self.print(who, parse(params)?).await.map(|job| to_value(PrintResult { job })),
            method::JOBS => Ok(to_value(visible(&self.seen.borrow(), who, self.sees_all(who)))),
            method::CANCEL => self.cancel(who, parse::<CancelPrintParams>(params)?.job).map(|()| Value::Null),
            other => Err(bad_request(format!("print has no method {other:?}"))),
        }
    }

    /// The printers found lately, looking again if that was a while ago, or `again`.
    async fn find(&self, again: bool) -> Result<Vec<Advert>, BusError> {
        let mut printers = self.printers.lock().await;
        if again || printers.looked.is_none_or(|at| at.elapsed() > FOUND_FOR) {
            let find = self.config.find.clone();
            let found = tokio::task::spawn_blocking(move || find()).await;
            printers.found = found
                .map_err(|e| e.to_string())
                .and_then(|f| f.map_err(|e| e.to_string()))
                .map_err(|e| error(code::UNREACHABLE, format!("looking on the network: {e}")))?;
            printers.looked = Some(Instant::now());
        }
        Ok(printers.found.clone())
    }

    /// The printer the setting names.
    async fn chosen(&self) -> Result<Option<DefaultPrinter>, BusError> {
        let query = json!({"type": "Setting", "where": {"key": DEFAULT_KEY}});
        let found = self.bus.request(db::SERVICE, db::method::QUERY, query).await.map_err(from_bus)?;
        let found: db::DocsResult =
            serde_json::from_value(found).map_err(|e| error(bus_code::BAD_REQUEST, e.to_string()))?;
        // As other settings: the document changed last decides.
        let newest = found.docs.into_iter().max_by_key(|d| d.updated);
        Ok(newest.and_then(|d| serde_json::from_value(d.data.get("value")?.clone()).ok()))
    }

    /// The default printer's id, if there's one.
    async fn default_id(
        &self,
        found: &[Advert],
    ) -> Result<(Option<String>, Option<DefaultPrinter>), BusError> {
        let chosen = self.chosen().await?;
        if chosen.is_some() {
            return Ok((chosen.as_ref().map(|c| c.id.clone()), chosen));
        }
        let mut usable = found.iter().filter(|a| a.usable());
        let only = usable.next().filter(|_| usable.next().is_none());
        Ok((only.map(|a| id_of(a).to_owned()), None))
    }

    async fn list(&self) -> Result<PrintersResult, BusError> {
        let found = self.find(false).await?;
        let (default, chosen) = self.default_id(&found).await?;
        let printers: Vec<PrinterInfo> = found
            .into_iter()
            .map(|a| PrinterInfo {
                id: id_of(&a).to_owned(),
                default: default.as_deref() == Some(id_of(&a)),
                usable: a.usable(),
                name: a.name,
                model: a.model,
                place: a.place,
                uri: a.uri,
                color: a.color,
                duplex: a.duplex,
            })
            .collect();
        let missing_default = chosen.filter(|c| !printers.iter().any(|p| p.id == c.id));
        Ok(PrintersResult { printers, missing_default })
    }

    /// The printer `asked` for, or the default one.
    async fn target(&self, who: &Who, asked: Option<&str>) -> Result<Target, BusError> {
        if let Some(uri) = asked.filter(|a| a.contains("://"))
            && who.tool
        {
            // An address nothing advertises: its own id.
            Remote::new(uri).map_err(bad_request)?;
            let name = uri.split('/').nth(2).unwrap_or(uri).to_owned();
            return Ok(Target { id: uri.to_owned(), name, uri: uri.to_owned() });
        }
        let pick = |found: &[Advert], id: &str| {
            let by_id = found.iter().find(|a| id_of(a) == id);
            let by_name = || found.iter().find(|a| who.tool && a.name.eq_ignore_ascii_case(id));
            by_id.or_else(by_name).cloned()
        };
        // One found before is most likely still there, and says so itself if not.
        let known = self.printers.lock().await.found.clone();
        let (id, name) = match asked {
            Some(id) => (id.to_owned(), format!("{id:?}")),
            None => match self.default_id(&known).await? {
                (Some(id), Some(chosen)) => (id, chosen.name),
                _ => {
                    let (id, _) = self.default_id(&self.find(false).await?).await?;
                    let id = id.ok_or_else(|| error(code::NO_PRINTER, "there's no default printer"))?;
                    (id, "the printer".into())
                }
            },
        };
        let found = match pick(&known, &id) {
            Some(a) => a,
            None => pick(&self.find(false).await?, &id)
                .ok_or_else(|| error(code::NO_PRINTER, format!("{name} isn't on the network")))?,
        };
        if !found.usable() {
            return Err(error(code::NO_PRINTER, format!("{} can't be printed to from here yet", found.name)));
        }
        Ok(Target { id: id_of(&found).to_owned(), name: found.name, uri: found.uri })
    }

    async fn print(self: &Arc<Self>, who: &Who, p: PrintParams) -> Result<u64, BusError> {
        wanted(&p)?;
        self.room()?;
        let target = self.target(who, p.printer.as_deref()).await?;
        let document = pdfd::fetch(&self.bus, &who.name, &p.doc, PRINTABLE).await?;
        self.queue(who, target, document, &p)
    }

    /// How big a PDF's first page is, in hundredths of a millimetre: for the dialog to
    /// start with that paper. One that doesn't open says why when it's printed.
    async fn size(&self, document: &pdfd::Fetched) -> Option<(u32, u32)> {
        let blob = document.blob.try_clone().ok()?;
        let mut worker = Worker::new(self.config.worker.clone(), blob, self.config.worker_memory);
        let opened = tokio::task::spawn_blocking(move || worker.open()).await.ok()?.ok()?;
        let (w, h) = opened.page_size(1)?;
        let hundredths = |points: f32| (points / 72.0 * 2540.0).round() as u32;
        Some((hundredths(w), hundredths(h)))
    }

    /// Show the user the print dialog for a document, and print or save it as they say.
    async fn ask(self: &Arc<Self>, who: &Who, p: AskToPrintParams) -> Result<AskToPrintResult, BusError> {
        if !lock(&self.asking).insert(who.name.clone()) {
            return Err(error(bus_code::LIMIT_EXCEEDED, "its print dialog is already showing"));
        }
        let _asking = Asking(self, &who.name);
        self.room()?;
        // Read first: what's printed is what the dialog was about, whatever happens to
        // the document meanwhile.
        let (mut document, page) = match (p.doc, p.page) {
            (Some(doc), None) => (pdfd::fetch(&self.bus, &who.name, &doc, PRINTABLE).await?, None),
            (None, Some(page)) => {
                let page = page::Asked::new(&self.bus, &who.name, page).await;
                let made = page.clone().make(&self.config, pages::Paper::LETTER).await?;
                (made, Some(page))
            }
            _ => return Err(bad_request("ask takes a doc or a page")),
        };
        let name = match who.app() {
            Some(app) => self.app_name(app).await.unwrap_or_else(|| app.to_owned()),
            None => "a tool".into(),
        };
        let size = if page.is_none() && !document.picture { self.size(&document).await } else { None };
        let what = AskPrintParams {
            name: name.clone(),
            title: title(document.title.as_deref()),
            pages: document.pages,
            size,
            can_save: page.is_some(),
            sides: p.sides,
        };
        let answer = self
            .bus
            .request_timeout(scene::SERVICE, scene::method::ASK_PRINT, to_value(what), ASK_TIMEOUT)
            .await
            .map_err(from_bus)?;
        let answer = parse::<AskPrintResult>(answer)?;
        if let (Some(chosen), Some(page)) = (answer.save, &page) {
            // On its own, so it's saved even if the app goes meanwhile.
            let saving = tokio::spawn(self.clone().save(name, page.clone(), document, chosen));
            saving.await.map_err(|e| not_saved(e.to_string()))??;
            return Ok(AskToPrintResult { saved: true, ..AskToPrintResult::default() });
        }
        let Some(chosen) = answer.chosen else { return Ok(AskToPrintResult::default()) };
        // Made again for other paper, unless some pages of these were chosen.
        let paper = chosen.paper.as_deref().and_then(Media::named).map(|m| page::paper(&m));
        if let (Some(page), Some(paper), None) = (page, paper, chosen.pages)
            && !page::near(paper, pages::Paper::LETTER)
        {
            document = page.make(&self.config, paper).await?;
        }
        let p = PrintParams {
            doc: String::new(),
            printer: Some(chosen.printer),
            pages: chosen.pages,
            copies: Some(chosen.copies),
            sides: chosen.sides,
            color: Some(chosen.color),
            paper: chosen.paper,
            dpi: None,
        };
        let target = self.target(who, p.printer.as_deref()).await?;
        let job = self.queue(who, target, document, &p)?;
        Ok(AskToPrintResult { job: Some(job), ..AskToPrintResult::default() })
    }

    /// Have importd make a `Document` of what app `from` showed: `made`, its PDF for
    /// Letter paper, or another if other paper was chosen.
    async fn save(
        self: Arc<Self>,
        from: String,
        page: page::Asked,
        mut made: pdfd::Fetched,
        chosen: SaveChoices,
    ) -> Result<(), BusError> {
        let paper = Media::named(&chosen.paper).map(|m| page::paper(&m));
        let paper = paper.ok_or_else(|| not_saved(format!("{:?} isn't a paper size", chosen.paper)))?;
        if !page::near(paper, pages::Paper::LETTER) {
            made = page.make(&self.config, paper).await.map_err(|e| not_saved(e.message))?;
        }
        let params = import::SavePdfParams { title: title(made.title.as_deref()), from };
        let request = self.bus.request_with(
            import::SERVICE,
            import::method::SAVE_PDF,
            to_value(params),
            vec![made.blob],
            Some(SAVE_TIMEOUT),
        );
        request.await.map_err(|e| {
            log::warn!("printd: a PDF wasn't saved: {e}");
            not_saved(from_bus(e).message)
        })?;
        log::info!("printd: saved a PDF for the user");
        Ok(())
    }

    /// The name app `app` was installed under, if it was.
    async fn app_name(&self, app: &str) -> Option<String> {
        let q = json!({"type": "App", "where": {"id": app}, "limit": 1});
        let found = self.bus.request(db::SERVICE, db::method::QUERY, q).await.ok()?;
        found["docs"][0]["data"]["name"].as_str().map(str::to_owned)
    }

    /// Put `document` in `target`'s queue, to print as `p` says.
    fn queue(
        self: &Arc<Self>,
        who: &Who,
        target: Target,
        document: pdfd::Fetched,
        p: &PrintParams,
    ) -> Result<u64, BusError> {
        let wanted = wanted(p)?;
        let title = title(document.title.as_deref());
        let work = Work {
            uri: target.uri,
            title: title.clone(),
            blob: document.blob,
            pages: p.pages,
            wanted,
            worker: self.config.worker.clone(),
            worker_memory: self.config.worker_memory,
            look: self.config.look,
            patience: self.config.patience,
        };
        let id = {
            self.room()?;
            let mut jobs = self.jobs();
            jobs.last += 1;
            let job = PrintJob {
                id: jobs.last,
                title,
                app: who.app().map(str::to_owned),
                printer: target.id,
                printer_name: target.name,
                state: PrintState::Waiting,
                pages: 0,
                sent: 0,
                problem: None,
                error: None,
                created: now_ms(),
            };
            log::info!("printd: job {} for {} on {}", job.id, who.name, job.printer_name);
            let entry = Entry { job, owner: who.name.clone(), cancel: Arc::default(), work: Some(work) };
            jobs.all.push(entry);
            jobs.last
        };
        self.start_next();
        Ok(id)
    }

    /// Whether another job may wait.
    fn room(&self) -> Result<(), BusError> {
        let waiting = self.jobs().all.iter().filter(|e| !e.job.state.over()).count();
        if waiting >= MAX_JOBS {
            return Err(error(bus_code::LIMIT_EXCEEDED, format!("{MAX_JOBS} jobs are waiting already")));
        }
        Ok(())
    }

    /// Start the jobs that can be, and tell watchers how things are.
    fn start_next(self: &Arc<Self>) {
        let mut jobs = self.jobs();
        let mut busy: Vec<String> = jobs
            .all
            .iter()
            .filter(|e| e.work.is_none() && !e.job.state.over())
            .map(|e| e.job.printer.clone())
            .collect();
        for e in jobs.all.iter_mut() {
            if busy.len() >= MAX_ACTIVE {
                break;
            }
            if busy.contains(&e.job.printer) {
                continue;
            }
            let Some(work) = e.work.take() else { continue };
            busy.push(e.job.printer.clone());
            e.job.state = PrintState::Sending;
            let (printd, id, cancel) = (self.clone(), e.job.id, e.cancel.clone());
            let running = std::thread::Builder::new().name(format!("print-{id}")).spawn(move || {
                let hears = printd.clone();
                let end = job::run(work, &cancel, move |said| hears.said(id, said));
                printd.ended(id, end);
            });
            if let Err(err) = running {
                log::error!("printd: no thread for job {id}: {err}");
                busy.pop();
                e.job.state = PrintState::Failed;
                e.job.error = Some("printd is out of threads".into());
            }
        }
        // Only so many finished jobs are kept.
        let over = jobs.all.iter().filter(|e| e.job.state.over()).count();
        let mut extra = over.saturating_sub(KEPT_JOBS);
        jobs.all.retain(|e| {
            let drop = extra > 0 && e.job.state.over();
            extra -= usize::from(drop);
            !drop
        });
        self.show(&jobs);
    }

    fn show(&self, jobs: &Jobs) {
        self.seen.send_replace(Arc::new(jobs.all.iter().map(|e| (e.owner.clone(), e.job.clone())).collect()));
    }

    /// Job `id` says how it's going.
    fn said(&self, id: u64, said: Said) {
        let mut jobs = self.jobs();
        let Some(e) = jobs.all.iter_mut().find(|e| e.job.id == id) else { return };
        match said {
            Said::Pages(n) => e.job.pages = n,
            Said::Page => e.job.sent += 1,
            Said::Sent if e.job.state == PrintState::Sending => e.job.state = PrintState::Printing,
            Said::Sent => {}
            Said::Problem(p) => {
                log::info!("printd: job {id}: {}", p.as_deref().unwrap_or("going on"));
                e.job.problem = p;
            }
        }
        self.show(&jobs);
    }

    fn ended(self: &Arc<Self>, id: u64, end: End) {
        log::info!("printd: job {id}: {end:?}");
        if let Some(e) = self.jobs().all.iter_mut().find(|e| e.job.id == id) {
            e.job.problem = None;
            (e.job.state, e.job.error) = match end {
                End::Done => (PrintState::Done, None),
                End::Cancelled => (PrintState::Cancelled, None),
                End::Failed(why) => (PrintState::Failed, Some(why)),
            };
        }
        self.start_next();
    }

    fn cancel(self: &Arc<Self>, who: &Who, id: u64) -> Result<(), BusError> {
        let all = self.sees_all(who);
        {
            let mut jobs = self.jobs();
            // Another app's job and no job look the same.
            let e = jobs.all.iter_mut().find(|e| e.job.id == id && (all || who.name == e.owner));
            let e = e.ok_or_else(|| bad_request(format!("there's no job {id}")))?;
            if e.job.state.over() {
                return Ok(());
            }
            e.cancel.store(true, Ordering::Relaxed);
            let waiting = e.work.take().is_some();
            e.job.state = if waiting { PrintState::Cancelled } else { PrintState::Cancelling };
        }
        self.start_next();
        Ok(())
    }

    /// Send the jobs `who` may see on request `id`, now and as they change.
    async fn watch(&self, id: u64, who: &Who) {
        let mut seen = self.seen.subscribe();
        let mut told: Option<PrintJobs> = None;
        loop {
            let jobs = visible(&seen.borrow_and_update(), who, self.sees_all(who));
            if told.as_ref() != Some(&jobs) {
                if self.bus.stream(id, to_value(&jobs)).await.is_err() {
                    return;
                }
                told = Some(jobs);
                tokio::time::sleep(WATCH_EVERY).await;
            }
            if seen.changed().await.is_err() {
                return;
            }
        }
    }
}

/// Keep up with which apps are granted `printers`. They see only their own jobs until
/// the grants are known.
async fn follow_grants(printd: Arc<Printd>) {
    let mut sub = match printd.bus.subscribe(perm::GRANTS_TOPIC).await {
        Ok(sub) => sub,
        Err(e) => return log::error!("printd: can't follow grants: {e}"),
    };
    let mut newest = -1;
    let mut take = |table: Value| match serde_json::from_value::<perm::GrantsResult>(table) {
        Ok(table) if table.version < newest => {}
        Ok(table) => {
            newest = table.version;
            let all = perm::Rule::capability(capability::PRINTERS);
            let managers = table.grants.into_iter().filter(|g| g.rule == all).map(|g| g.app);
            *lock(&printd.managers) = managers.collect();
            // Their watches show more, or less, now.
            printd.seen.send_modify(|_| {});
        }
        Err(e) => log::warn!("printd: ignored grants that make no sense: {e}"),
    };
    match printd.bus.request(perm::SERVICE, perm::method::GRANTS, json!({})).await {
        Ok(table) => take(table),
        Err(e) => log::warn!("printd: can't read the grants yet: {e}"),
    }
    while let Some(p) = sub.next().await {
        if p.from == Some(Sender::Service(perm::SERVICE.into())) {
            take(p.data);
        }
    }
}

fn not_saved(why: impl Into<String>) -> BusError {
    error(code::NOT_SAVED, why)
}

fn from_bus(e: CallError) -> BusError {
    match e {
        CallError::Bus(e) => e,
        CallError::Disconnected => error(bus_code::SERVICE_GONE, "printd lost the bus"),
    }
}

fn visible(seen: &Seen, who: &Who, all: bool) -> PrintJobs {
    let jobs = seen.iter().filter(|(owner, _)| all || who.name == *owner).map(|(_, job)| job.clone());
    PrintJobs { jobs: jobs.collect() }
}

/// What the Activity Monitor shows: the job furthest along. Not its title, which is
/// the business of the app that printed it.
fn working(seen: &Seen) -> Option<activity::Work> {
    let going = seen.iter().map(|(_, job)| job).filter(|j| !j.state.over());
    let job = going.max_by_key(|j| (j.state != PrintState::Waiting, std::cmp::Reverse(j.id)))?;
    let progress = (job.pages > 0).then(|| Progress {
        done: job.sent.into(),
        total: Some(job.pages.into()),
        unit: Unit::Items,
        ..Progress::default()
    });
    Some(activity::Work::new(format!("Printing on {}", job.printer_name), progress))
}

/// What `p` asks of the printer, if it makes sense.
pub fn wanted(p: &PrintParams) -> Result<Wanted, BusError> {
    if let Some((first, last)) = p.pages
        && (first < 1 || first > last)
    {
        return Err(bad_request(format!("{first} to {last} isn't a range of pages")));
    }
    let copies = p.copies.unwrap_or(1);
    if !(1..=MAX_COPIES).contains(&copies) {
        return Err(bad_request(format!("copies are 1 to {MAX_COPIES}, not {copies}")));
    }
    let media = p.paper.as_deref().map(|name| {
        Media::named(name).ok_or_else(|| bad_request(format!("{name:?} isn't a paper size's PWG name")))
    });
    let sides = match p.sides {
        PrintSides::One => Sides::One,
        PrintSides::Long => Sides::LongEdge,
        PrintSides::Short => Sides::ShortEdge,
    };
    Ok(Wanted { media: media.transpose()?, dpi: p.dpi, sides, color: p.color, copies })
}

fn details(target: Target, p: print::printer::Printer) -> PrinterDetails {
    let takes = |raster: &str| p.raster_types.iter().any(|t| t == raster);
    let two_sided = [(PrintSides::Long, Sides::LongEdge), (PrintSides::Short, Sides::ShortEdge)];
    let two_sided = two_sided.into_iter().filter(|(_, s)| p.sides.iter().any(|x| x == s.keyword()));
    PrinterDetails {
        id: target.id,
        name: target.name,
        color: takes("srgb_8"),
        sides: std::iter::once(PrintSides::One).chain(two_sided.map(|(s, _)| s)).collect(),
        copies: if p.job_attributes.iter().any(|a| a == "copies") { p.copies.min(MAX_COPIES) } else { 1 },
        paper: p
            .media
            .iter()
            .map(|m| Paper { name: m.name.clone(), width: m.width, height: m.height })
            .collect(),
        loaded: p.media_ready.iter().map(|m| m.name.clone()).collect(),
        usual: p.media_default.as_ref().map(|m| m.name.clone()),
        stopped: p.stopped,
        problems: p.reasons.iter().map(|r| problem(r)).collect(),
    }
}

/// A document's title, to show: one line, and not too long.
fn title(of: Option<&str>) -> String {
    let t: String = of.unwrap_or_default().chars().filter(|c| !c.is_control()).take(200).collect();
    if t.trim().is_empty() { "Untitled".into() } else { t }
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}
