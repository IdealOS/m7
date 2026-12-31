//! The Servo thread's side: the pages, what they tell their apps, and their frames.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use euclid::Scale;
use protocol::BusError;
use protocol::bus::code;
use protocol::passwords::{self as pw, SavedLogin, SavedLoginsResult};
use protocol::surface::{
    self as wire, AttachParams, EditAction, InputParams, ReleaseParams, SurfaceInput, VisibleParams,
};
use protocol::web::{
    self, FillParams, Filled, Load, LoginChoice, LoginsParams, NavigateParams, OpenParams, PageEvent,
    PageLogins, PageParams,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use servo::{
    ClipboardAction, ClipboardDelegate, Code, DeviceIntRect, DevicePoint, InputEvent, JSValue, Key, KeyState,
    KeyboardEvent, LoadStatus, Location, Modifiers, MouseButton, MouseButtonAction, MouseButtonEvent,
    MouseMoveEvent, NamedKey, RenderingContext, Servo, ServoBuilder, StringRequest, WebResourceLoad, WebView,
    WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

use crate::dropped::{self, Answer, Trail};
use crate::filter::Filter;
use crate::gl::GpuContext;
use crate::stop;
use crate::surface::{GPU_BUFFERS, Surface, checked};
use crate::{Out, Waker, error};

/// The size a page is laid out at before anything shows it.
const START_SIZE: (u32, u32) = (1024, 768);

/// What Servo tells us about one page, kept until the Servo thread passes it on.
#[derive(Default)]
struct Delegate {
    events: RefCell<Vec<PageEvent>>,
    frame: Cell<bool>,
    crashed: RefCell<Option<String>>,
    /// The view's history: its addresses, and which it's at.
    history: RefCell<(Vec<Url>, usize)>,
    filter: Filter,
}

/// A page's clipboard. Servo's own reaches for the desktop's; ours is the
/// compositor's, by way of the surface: what the page copies goes out as a
/// `clipboard` part, and a paste reads only the text the compositor sent with
/// the person's Paste. Page script never reads the clipboard (and Servo's
/// async clipboard API is off), so it needs no grant.
#[derive(Default)]
struct Clip {
    /// The text of the paste being done, until the page asks for it.
    paste: RefCell<Option<String>>,
    /// What the page copied or cut, to pass on.
    copied: RefCell<Option<String>>,
}

impl ClipboardDelegate for Clip {
    fn get_text(&self, _: WebView, request: StringRequest) {
        request.success(self.paste.borrow_mut().take().unwrap_or_default());
    }
    fn set_text(&self, _: WebView, text: String) {
        *self.copied.borrow_mut() = Some(text);
    }
}

impl WebViewDelegate for Delegate {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.frame.set(true);
    }
    fn notify_url_changed(&self, _: WebView, url: Url) {
        self.events.borrow_mut().push(PageEvent::Url { url: url.to_string() });
    }
    fn notify_page_title_changed(&self, _: WebView, title: Option<String>) {
        self.events.borrow_mut().push(PageEvent::Title { title });
    }
    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        let load = match status {
            LoadStatus::Started => Load::Started,
            LoadStatus::HeadParsed => Load::Parsed,
            LoadStatus::Complete => Load::Complete,
            // Stopped (window.stop()): as far as it'll get.
            _ => Load::Complete,
        };
        self.events.borrow_mut().push(PageEvent::Load { load });
    }
    fn notify_history_changed(&self, _: WebView, entries: Vec<Url>, current: usize) {
        let (back, forward) = (current > 0, current + 1 < entries.len());
        self.events.borrow_mut().push(PageEvent::History { back, forward });
        *self.history.borrow_mut() = (entries, current);
    }
    fn load_web_resource(&self, view: WebView, load: WebResourceLoad) {
        self.filter.load(view.url().as_ref(), load);
    }
    fn notify_crashed(&self, _: WebView, reason: String, _backtrace: Option<String>) {
        *self.crashed.borrow_mut() = Some(reason);
    }
}

struct Page {
    /// Who opened it (`app:ID`): only they may steer it or show it.
    owner: String,
    /// The `open` request, whose stream the page's events go out on.
    open: u64,
    /// None while it's dropped ([`crate::dropped`]).
    live: Option<Live>,
    /// Where it was when it was dropped.
    url: Option<Url>,
    trail: Trail,
    /// What to put back once it has loaded again.
    saved: Option<String>,
    /// Asked what to keep of it, before it's dropped.
    saving: Option<Saving>,
    /// Not to be asked before this.
    ask_after: Option<Instant>,
    /// Dropped, and wanted again, but there's no room: given up at this time.
    wanted: Option<Instant>,
    /// When it last went to a page.
    loaded: Instant,
    /// Stopped for the memory it took: it's loaded again only when asked for.
    stopped: bool,
    /// Its window has the keyboard.
    focused: bool,
    surface: Option<Surface>,
    /// What its frames cost lately, for the log.
    stats: FrameStats,
    /// Its window is minimized or on another workspace: Servo doesn't draw it,
    /// and neither do we until it can be seen again. Since when.
    hidden: Option<Instant>,
}

impl Page {
    fn url(&self) -> Option<Url> {
        self.live.as_ref().and_then(|l| l.view.url()).or_else(|| self.url.clone())
    }

    /// Let Servo's side of it go, keeping where it was and `saved`. Whether there
    /// was any.
    fn let_go(&mut self, saved: Option<String>) -> bool {
        let Some(live) = self.live.take() else { return false };
        self.url = live.view.url();
        self.saved = saved;
        self.saving = None;
        let (entries, current) = &*live.delegate.history.borrow();
        self.trail.keep(entries, *current);
        true
    }

    /// For the log.
    fn described(&self, pid: &str) -> String {
        let url = self.url().map(|u| u.to_string()).unwrap_or_default();
        let how = match (&self.live, self.hidden) {
            (None, _) if self.stopped => " (stopped)",
            (None, _) => " (dropped)",
            (_, Some(_)) => " (hidden)",
            _ => "",
        };
        format!("{pid} {url}{how}")
    }
}

/// A page as Servo has it.
struct Live {
    view: WebView,
    rc: Rc<GpuContext>,
    delegate: Rc<Delegate>,
    clip: Rc<Clip>,
}

/// The answer to [`dropped::SAVE`], once it's there.
struct Saving {
    since: Instant,
    answer: Rc<RefCell<Option<Answer>>>,
}

/// An `open` waiting for hidden pages to be dropped.
struct Waiting {
    req: u64,
    caller: String,
    params: Value,
    until: Instant,
}
/// How long one waits, and how often it's tried.
const OPEN_WAIT: Duration = Duration::from_secs(8);
const OPEN_EVERY: Duration = Duration::from_millis(500);

/// How often to look whether memory is short, and how long after dropping a page:
/// what it held is given back a while after.
const LOOK_EVERY: Duration = Duration::from_secs(2);
const LOOK_AFTER_DROP: Duration = Duration::from_secs(4);

/// How long after a page closes, or another takes over from it, its memory is given back.
const TRIM_AFTER: Duration = Duration::from_secs(2);

/// How long Servo gets to report what pages hold, once over the limit; it took up to
/// half a second.
const REPORT_WAIT: Duration = Duration::from_secs(2);

/// How long after a page is stopped its memory should be back; it took up to 3 seconds.
const STOP_WAIT: Duration = Duration::from_secs(6);

/// When to look first whether it's coming back, and how often after that.
const LOOK_STOPPED: Duration = Duration::from_secs(2);
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// How long after a page has loaded what it holds is noted.
const NOTE_AFTER: Duration = Duration::from_secs(5);

/// Over the memory limit ([`crate::budget`]).
enum Stopping {
    /// Asked Servo which page holds what.
    Asked { until: Instant, report: stop::Report },
    /// A page was stopped, and its memory should be back by `until`. When to look next,
    /// and how much was held at the last look.
    Stopped { until: Instant, look: Instant, held: u64 },
}

/// How often a page's frame costs are logged, while it draws.
const STATS_EVERY: Duration = Duration::from_secs(5);

/// A page's frames since its costs were last logged: drawing each (Servo's paint)
/// and getting it out (reading it back and copying it into shared memory, or
/// waiting for the GPU to finish drawing into a dma-buf).
struct FrameStats {
    since: Instant,
    paint: Vec<Duration>,
    out: Vec<Duration>,
}

impl FrameStats {
    fn new() -> FrameStats {
        FrameStats { since: Instant::now(), paint: Vec::new(), out: Vec::new() }
    }

    /// One line for the log, if it's time and there were frames; then start again.
    fn report(&mut self, on_gpu: bool) -> Option<String> {
        let elapsed = self.since.elapsed();
        if elapsed < STATS_EVERY {
            return None;
        }
        let line = (!self.paint.is_empty()).then(|| {
            let median = |v: &mut Vec<Duration>| {
                v.sort();
                v[v.len() / 2].as_secs_f64() * 1000.0
            };
            format!(
                "{} frames in {:.1} s: paint {:.1} ms, out {:.1} ms (medians; {})",
                self.paint.len(),
                elapsed.as_secs_f32(),
                median(&mut self.paint),
                median(&mut self.out),
                if on_gpu { "drawn into dma-bufs" } else { "read back into shared memory" }
            )
        });
        *self = FrameStats::new();
        line
    }
}

/// A call of ours to another service, waiting for its answer, and what the
/// answer is for: request `req` from `caller`, about page `page` at `origin`.
struct Pending {
    req: u64,
    caller: String,
    page: String,
    origin: String,
    step: Step,
}

enum Step {
    /// The compositor is asking for the vault's passphrase; then `matches`.
    Unlock,
    /// The vault is saying which logins are for the origin.
    Matches,
    /// The vault is giving the login to fill.
    Fill,
}

/// How long the person has to type the vault's passphrase.
const PASSPHRASE_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long the vault has to answer anything else.
const VAULT_WAIT: Duration = Duration::from_secs(10);

pub struct Host {
    servo: Servo,
    pages: HashMap<String, Page>,
    next: u64,
    /// Our calls to other services, by tag.
    calls: HashMap<u64, Pending>,
    next_call: u64,
    out: tokio::sync::mpsc::UnboundedSender<Out>,
    /// When to give the memory of closed pages back (Servo takes a page down on
    /// its own threads, shortly after it's closed).
    trim_at: Option<Instant>,
    budget: crate::budget::Budget,
    waker: Waker,
    /// What pages held as they went over the budget, a report on its way for that,
    /// and when to ask for one.
    before: stop::Before,
    before_report: Option<stop::Report>,
    before_at: Option<Instant>,
    /// Over the limit, and what's being done about it.
    stopping: Option<Stopping>,
    runaway: crate::runaway::Watch,
    waiting: Vec<Waiting>,
    /// When to look whether to drop a page, and to try `waiting` again.
    look_at: Instant,
    open_at: Instant,
    /// How many past pages a view keeps while there's room ([`crate::prefs`]), whether
    /// it does now, and when to look again.
    past_pages: i64,
    keeps_past: bool,
    past_at: Instant,
    /// The modifier keys Servo takes to be held: one state for all its pages.
    held: Modifiers,
    /// Keeps adverts and trackers out of every page.
    filter: Filter,
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, BusError> {
    serde_json::from_value(params).map_err(|e| error(code::BAD_REQUEST, e.to_string()))
}

impl Host {
    pub fn new(waker: Waker, out: tokio::sync::mpsc::UnboundedSender<Out>) -> Host {
        let prefs = crate::prefs::preferences(&[]).unwrap_or_else(|e| {
            log::warn!("browser-host: {e}; using Servo's own preferences");
            servo::Preferences::default()
        });
        let past_pages = prefs.session_history_max_length;
        let servo =
            ServoBuilder::default().preferences(prefs).event_loop_waker(Box::new(waker.clone())).build();
        let filter = Filter::default();
        servo.set_delegate(Rc::new(filter.clone()));
        let budget = crate::budget::Budget::from_env();
        log::info!(
            "browser-host: memory budget {} MB and {} MB on the GPU (no new pages over it), \
             limit {} MB and {} MB (a fresh start over it)",
            budget.memory.limit >> 20,
            budget.gpu.limit >> 20,
            budget.memory.hard >> 20,
            budget.gpu.hard >> 20
        );
        Host {
            servo,
            pages: HashMap::new(),
            next: 1,
            calls: HashMap::new(),
            next_call: 1,
            out,
            trim_at: None,
            budget,
            waker,
            before: Default::default(),
            before_report: None,
            before_at: None,
            stopping: None,
            runaway: Default::default(),
            waiting: Vec::new(),
            look_at: Instant::now(),
            open_at: Instant::now(),
            past_pages,
            keeps_past: true,
            past_at: Instant::now(),
            held: Modifiers::empty(),
            filter,
        }
    }

    /// Block adverts and trackers, or don't: from the next request on, so a page
    /// that's open shows the difference once it's loaded again.
    pub fn block_ads(&self, on: bool) {
        self.filter.set(on);
    }

    fn send(&self, id: u64, data: impl serde::Serialize) {
        let data = serde_json::to_value(data).expect("serializes");
        let _ = self.out.send(Out::Part { id, data, fds: Vec::new() });
    }

    fn respond(&self, id: u64, result: Result<Value, BusError>) {
        let _ = self.out.send(Out::Respond { id, result });
    }

    /// Request `id` from `caller`.
    pub fn request(&mut self, id: u64, caller: &str, method: &str, params: Value) {
        let result = match method {
            web::method::OPEN => match self.open(id, caller, params) {
                // Answered with parts until the page closes.
                Ok(()) => return,
                Err(e) => Err(e),
            },
            wire::method::ATTACH => match self.attach(id, caller, params) {
                Ok(()) => return,
                Err(e) => Err(e),
            },
            wire::method::RESIZE => self.resize(caller, params),
            wire::method::VISIBLE => parse::<VisibleParams>(params).and_then(|p| {
                let page = self.page(caller, &p.id)?;
                if page.hidden.is_some() == !p.visible {
                    return Ok(Value::Null);
                }
                page.hidden = (!p.visible).then(Instant::now);
                page.saving = None;
                page.wanted = None;
                log::info!("browser-host: page {} {}", p.id, if p.visible { "shown" } else { "hidden" });
                if p.visible {
                    // Whatever changed while hidden, drawn now.
                    if let Some(s) = &mut page.surface {
                        s.want_frame = true;
                    }
                    match &page.live {
                        Some(live) => live.view.show(),
                        None if page.stopped => {}
                        None => self.want(&p.id),
                    }
                } else if let Some(live) = &page.live {
                    live.view.hide();
                    // What Servo lets go of on hiding goes back to the system.
                    self.trim_at = Some(Instant::now() + TRIM_AFTER);
                }
                Ok(Value::Null)
            }),
            wire::method::RELEASE => parse::<ReleaseParams>(params).and_then(|p| {
                let page = self.page(caller, &p.id)?;
                if let Some(s) = &mut page.surface {
                    s.release(p.buffer, p.seq);
                }
                Ok(Value::Null)
            }),
            wire::method::INPUT => parse::<InputParams>(params).and_then(|p| {
                let mut held = self.held;
                let page = self.page(caller, &p.id)?;
                let steer = input(p.event);
                if let Steer::Focus(on) = steer {
                    page.focused = on;
                }
                // Dropped, so it's hidden: there's nothing to see or type in.
                let Some(live) = &page.live else { return Ok(Value::Null) };
                match steer {
                    Steer::Event(e) => {
                        if let InputEvent::Keyboard(k) = &e {
                            held = held_after(k);
                        }
                        live.view.notify_input_event(e);
                    }
                    Steer::Wheel(wheel, mods) => {
                        for e in wheel_with_modifiers(wheel, mods, held) {
                            live.view.notify_input_event(e);
                        }
                        held = Modifiers::empty();
                    }
                    Steer::Focus(on) => live.view.set_focused(on),
                    Steer::Paste(text) => {
                        *live.clip.paste.borrow_mut() = Some(text);
                        live.view.notify_input_event(InputEvent::EditingAction(ClipboardAction::Paste));
                    }
                }
                self.held = held;
                Ok(Value::Null)
            }),
            web::method::NAVIGATE => parse::<NavigateParams>(params).and_then(|p| {
                let url = web::fix_address(&p.url)
                    .and_then(|u| Url::parse(&u).ok())
                    .ok_or_else(|| error(code::BAD_REQUEST, "not an address"))?;
                let page = self.page(caller, &p.id)?;
                page.saving = None;
                if page.live.is_none() {
                    // Straight there, and what was typed in the old page isn't for it.
                    let old = page.url.replace(url.clone());
                    page.trail.keep(&old.into_iter().chain([url]).collect::<Vec<_>>(), 1);
                    page.trail.moved(2);
                    page.saved = None;
                    self.want(&p.id);
                } else {
                    self.live(caller, &p.id)?.view.load(url);
                }
                Ok(Value::Null)
            }),
            web::method::BACK | web::method::FORWARD | web::method::RELOAD => parse::<PageParams>(params)
                .and_then(|p| {
                    self.go(caller, &p.id, method)?;
                    Ok(Value::Null)
                }),
            web::method::LOGINS => match self.logins(id, caller, params) {
                // Answered once the vault has.
                Ok(()) => return,
                Err(e) => Err(e),
            },
            web::method::FILL => match self.fill(id, caller, params) {
                Ok(()) => return,
                Err(e) => Err(e),
            },
            other => Err(error(code::BAD_REQUEST, format!("web has no method {other:?}"))),
        };
        self.respond(id, result);
    }

    /// Send a request of our own, answered in [`Host::answer`].
    fn call(&mut self, to: &'static str, method: &'static str, params: Value, timeout: Duration, p: Pending) {
        let tag = self.next_call;
        self.next_call += 1;
        self.calls.insert(tag, p);
        let _ = self.out.send(Out::Call { tag, to, method, params, timeout });
    }

    /// `logins`: what the vault has for the page's origin, which is ours to say.
    fn logins(&mut self, req: u64, caller: &str, params: Value) -> Result<(), BusError> {
        let p: LoginsParams = parse(params)?;
        // A dropped page has no form, and isn't loaded again to look for one.
        let live = self.page(caller, &p.id)?.live.as_ref();
        let Some(origin) = live.and_then(|l| l.view.url()).as_ref().and_then(crate::fill::origin_of) else {
            self.respond(req, Ok(json!(PageLogins::default())));
            return Ok(());
        };
        let pending = Pending { req, caller: caller.to_owned(), page: p.id, origin, step: Step::Unlock };
        if p.unlock {
            let ask = json!({ "setup": false });
            self.call(
                protocol::scene::SERVICE,
                protocol::scene::method::ASK_PASSPHRASE,
                ask,
                PASSPHRASE_WAIT,
                pending,
            );
        } else {
            self.matches(pending);
        }
        Ok(())
    }

    fn matches(&mut self, mut p: Pending) {
        let params = json!({ "origin": p.origin });
        p.step = Step::Matches;
        self.call(pw::SERVICE, pw::method::MATCHES, params, VAULT_WAIT, p);
    }

    /// `fill`: the login from the vault, for the page's origin, into its form.
    fn fill(&mut self, req: u64, caller: &str, params: Value) -> Result<(), BusError> {
        let p: FillParams = parse(params)?;
        let page = self.live(caller, &p.id)?;
        let origin = page
            .view
            .url()
            .as_ref()
            .and_then(crate::fill::origin_of)
            .ok_or_else(|| error(code::BAD_REQUEST, "this page can't be signed in to"))?;
        let params = json!({ "id": p.login, "origin": origin, "related": p.related });
        let pending = Pending { req, caller: caller.to_owned(), page: p.id, origin, step: Step::Fill };
        self.call(pw::SERVICE, pw::method::GET, params, VAULT_WAIT, pending);
        Ok(())
    }

    /// The answer to call `tag`.
    pub fn answer(&mut self, tag: u64, result: Result<Value, BusError>) {
        let Some(p) = self.calls.remove(&tag) else { return };
        if let Step::Unlock = p.step {
            // Unlocked or not (the prompt may have been cancelled), ask the vault.
            if let Err(e) = &result {
                log::info!("browser-host: no passphrase for page {}: {}", p.page, e.message);
            }
            return self.matches(p);
        }
        // The page went somewhere else meanwhile: what the vault said isn't for it.
        let here =
            self.page(&p.caller, &p.page).map(|page| page.url().as_ref().and_then(crate::fill::origin_of));
        match here {
            Err(e) => return self.respond(p.req, Err(e)),
            Ok(o) if o.as_deref() != Some(p.origin.as_str()) => {
                return self.respond(p.req, Err(error(code::BAD_REQUEST, "the page moved to another site")));
            }
            Ok(_) => {}
        }
        let out = self.out.clone();
        let view = match self.live(&p.caller, &p.page) {
            Ok(live) => live.view.clone(),
            Err(e) => return self.respond(p.req, Err(e)),
        };
        let req = p.req;
        let respond = move |result: Result<Value, BusError>| drop(out.send(Out::Respond { id: req, result }));
        match p.step {
            Step::Unlock => unreachable!("handled above"),
            Step::Matches => {
                let mut found = PageLogins { origin: Some(p.origin), ..Default::default() };
                match result {
                    Ok(v) => match serde_json::from_value::<SavedLoginsResult>(v) {
                        Ok(r) => {
                            let exact = r.entries.into_iter().map(|e| (e, false));
                            let related = r.related.into_iter().map(|e| (e, true));
                            found.logins = exact
                                .chain(related)
                                .map(|(e, elsewhere)| LoginChoice {
                                    id: e.id,
                                    title: e.title,
                                    username: e.username,
                                    site: e.origins.into_iter().next().filter(|_| elsewhere),
                                })
                                .collect()
                        }
                        Err(e) => return respond(Err(error("unavailable", format!("the vault said: {e}")))),
                    },
                    Err(e) if e.code == pw::code::LOCKED => found.locked = true,
                    // No vault yet: nothing saved.
                    Err(e) if e.code == pw::code::NOT_SET_UP => {}
                    Err(e) => return respond(Err(e)),
                }
                view.evaluate_javascript(crate::fill::detect_script(), move |r| {
                    found.form = matches!(r, Ok(JSValue::Boolean(true)));
                    respond(Ok(json!(found)));
                });
            }
            Step::Fill => {
                let login = match result.and_then(|v| {
                    serde_json::from_value::<SavedLogin>(v)
                        .map_err(|e| error("unavailable", format!("the vault said: {e}")))
                }) {
                    Ok(l) => l,
                    Err(e) => return respond(Err(e)),
                };
                view.evaluate_javascript(
                    crate::fill::fill_script(&login.username, &login.password),
                    move |r| {
                        respond(match r {
                            Ok(JSValue::Number(n)) => Ok(json!(Filled { fields: n.clamp(0.0, 2.0) as u32 })),
                            Ok(_) => Ok(json!(Filled { fields: 0 })),
                            Err(e) => Err(error("unavailable", format!("the page wouldn't take it: {e:?}"))),
                        })
                    },
                );
            }
        }
    }

    /// The page `id`, if it's `caller`'s.
    fn page(&mut self, caller: &str, id: &str) -> Result<&mut Page, BusError> {
        match self.pages.get_mut(id) {
            Some(p) if p.owner == caller => Ok(p),
            Some(_) => Err(error(code::PERMISSION_DENIED, "that page isn't yours")),
            None => Err(error(code::BAD_REQUEST, format!("no page {id:?}"))),
        }
    }

    /// The page `id`, if it's `caller`'s, as Servo has it: loaded again if it was
    /// dropped.
    fn live(&mut self, caller: &str, id: &str) -> Result<&mut Live, BusError> {
        self.page(caller, id)?;
        let page = self.pages.get_mut(id).expect("just found");
        // Someone wants it: not the time to drop it.
        page.saving = None;
        page.wanted = None;
        page.stopped = false;
        if page.live.is_none() {
            log::info!("browser-host: page {id} loaded again");
            // If its app shows it only once it loads, it hasn't been hidden for long.
            page.hidden = page.hidden.map(|_| Instant::now());
            if let Some((part, fds)) = revive(&self.servo, &self.filter, page)?
                && let Some(s) = &page.surface
            {
                let _ = self.out.send(Out::Part { id: s.req, data: part, fds });
            }
        }
        Ok(page.live.as_mut().expect("made if it wasn't there"))
    }

    /// Load dropped page `id` again once there's room, in [`Host::load_wanted`].
    fn want(&mut self, id: &str) {
        let Some(page) = self.pages.get_mut(id) else { return };
        page.wanted = Some(Instant::now() + OPEN_WAIT);
        page.stopped = false;
        self.open_at = Instant::now();
    }

    /// Load the dropped pages that are wanted again, if there's room. If there isn't,
    /// wait a while for hidden ones to go, then tell the app.
    fn load_wanted(&mut self) {
        let now = Instant::now();
        let wanted: Vec<(String, String, Instant)> = self
            .pages
            .iter()
            .filter_map(|(pid, p)| Some((pid.clone(), p.owner.clone(), p.wanted?)))
            .collect();
        for (pid, owner, until) in wanted {
            let Err(why) = self.budget.room() else {
                if let Err(e) = self.live(&owner, &pid) {
                    log::warn!("browser-host: page {pid} didn't load again: {}", e.message);
                }
                // One at a time: what it takes shows only as it loads.
                self.open_at = now + LOOK_EVERY;
                return;
            };
            // Memory on its way back, or that could be.
            let hope = self.trim_at.is_some()
                || self.pages.values().any(|p| p.saving.is_some())
                || self.droppable(Duration::ZERO).is_some();
            if hope && now < until {
                continue;
            }
            log::warn!("browser-host: page {pid} isn't loaded again: {why}");
            let page = self.pages.get_mut(&pid).expect("just listed");
            page.wanted = None;
            let open = page.open;
            self.send(open, PageEvent::NoRoom);
        }
    }

    /// Have views keep the page they leave, for Back, only while there's room. Servo
    /// goes by this as the next page takes over.
    fn keep_past(&mut self) {
        let now = Instant::now();
        if now < self.past_at {
            return;
        }
        self.past_at = now + LOOK_EVERY;
        let room = self.budget.room_for_past();
        if room == self.keeps_past {
            return;
        }
        self.keeps_past = room;
        let pages = if room { self.past_pages } else { 0 };
        self.servo.set_preference("session_history_max_length", servo::PrefValue::Int(pages));
    }

    /// Back, forward or reload.
    fn go(&mut self, caller: &str, id: &str, method: &str) -> Result<(), BusError> {
        let page = self.page(caller, id)?;
        if page.live.is_none() {
            let here = page.url.clone();
            let there = match method {
                web::method::BACK => page.trail.back(here),
                web::method::FORWARD => page.trail.forward(here),
                _ => None,
            };
            if there.is_some() {
                page.url = there;
                page.saved = None;
            } else if method != web::method::RELOAD {
                return Ok(());
            }
            self.want(id);
            return Ok(());
        }
        let view = self.live(caller, id)?.view.clone();
        let there = match method {
            web::method::BACK if view.can_go_back() => return Ok(drop(view.go_back(1))),
            web::method::FORWARD if view.can_go_forward() => return Ok(drop(view.go_forward(1))),
            web::method::BACK | web::method::FORWARD => {
                let page = self.page(caller, id)?;
                let here = view.url();
                if method == web::method::BACK { page.trail.back(here) } else { page.trail.forward(here) }
            }
            _ => return Ok(view.reload()),
        };
        // Past what this view knows: a view of its own, or the address would be new
        // to this one's history.
        if let Some(url) = there {
            let page = self.page(caller, id)?;
            page.live = None;
            page.url = Some(url);
            page.saved = None;
            self.budget.page_closed();
            self.live(caller, id)?;
        }
        Ok(())
    }

    /// Drop hidden pages while memory is short, the one hidden longest first: ask it
    /// what to keep, and once it has said, let Servo's side of it go.
    fn drop_hidden(&mut self) {
        let now = Instant::now();
        let mut dropped = false;
        for (pid, page) in &mut self.pages {
            let Some(saving) = &page.saving else { continue };
            let answer = saving.answer.borrow_mut().take();
            let late = || Answer::Keep("it didn't answer".to_owned());
            let Some(answer) = answer.or_else(|| (now - saving.since > dropped::SAVE_WAIT).then(late)) else {
                continue;
            };
            page.saving = None;
            let saved = match answer {
                Answer::Saved(saved) => saved,
                Answer::Keep(why) => {
                    log::info!("browser-host: memory is short, but hidden page {pid} stays: {why}");
                    page.ask_after = Some(now + dropped::ASK_AGAIN);
                    continue;
                }
            };
            if !page.let_go(Some(saved)) {
                continue;
            }
            log::info!("browser-host: page {pid} dropped: hidden, and memory is short");
            dropped = true;
        }
        if dropped {
            self.look_at = now + LOOK_AFTER_DROP;
            self.trim_at = Some(now + TRIM_AFTER);
            self.budget.page_closed();
        }
        if now < self.look_at || self.pages.values().any(|p| p.saving.is_some()) {
            return;
        }
        self.look_at = now + LOOK_EVERY;
        let Some(pid) =
            self.droppable(if self.is_waited_for() { Duration::ZERO } else { dropped::HIDDEN_FOR })
        else {
            return;
        };
        if self.budget.room().is_ok() {
            return;
        }
        let page = self.pages.get_mut(&pid).expect("just picked");
        let Some(live) = &page.live else { return };
        let answer = Rc::new(RefCell::new(None));
        let to = answer.clone();
        page.saving = Some(Saving { since: now, answer });
        live.view.evaluate_javascript(dropped::SAVE, move |r| {
            *to.borrow_mut() = Some(match r {
                Ok(JSValue::String(text)) => Answer::from_text(text),
                other => Answer::Keep(format!("it couldn't say what to keep ({other:?})")),
            });
        });
    }

    /// The hidden page to drop next, of those hidden for `least`.
    fn droppable(&self, least: Duration) -> Option<String> {
        let now = Instant::now();
        let hidden = self.pages.iter().filter_map(|(pid, p)| {
            let web = p.live.as_ref()?.view.url().is_some_and(|u| matches!(u.scheme(), "http" | "https"));
            Some((pid.as_str(), p.hidden?, web && p.ask_after.is_none_or(|t| now >= t)))
        });
        dropped::pick(hidden, now, least).map(str::to_owned)
    }

    /// Whether a page waits for the memory hidden ones hold.
    fn is_waited_for(&self) -> bool {
        !self.waiting.is_empty() || self.pages.values().any(|p| p.wanted.is_some())
    }

    /// Try the `open`s waiting for memory again, and the dropped pages that are.
    fn open_waiting(&mut self) {
        if !self.is_waited_for() || Instant::now() < self.open_at {
            return;
        }
        self.open_at = Instant::now() + OPEN_EVERY;
        self.load_wanted();
        if self.open_at > Instant::now() + OPEN_EVERY {
            return;
        }
        for w in std::mem::take(&mut self.waiting) {
            if let Err(e) = self.open_by(w.req, &w.caller, w.params, w.until) {
                self.respond(w.req, Err(e));
            }
        }
    }

    fn open(&mut self, req: u64, caller: &str, params: Value) -> Result<(), BusError> {
        self.open_by(req, caller, params, Instant::now() + OPEN_WAIT)
    }

    /// Open a page, waiting until `until` for hidden ones to be dropped if there's
    /// no room.
    fn open_by(&mut self, req: u64, caller: &str, params: Value, until: Instant) -> Result<(), BusError> {
        let p: OpenParams = parse(params.clone())?;
        // Apps, and tools (an app run with `app-host --bundle`): a service has no
        // window to show a page in.
        if !(caller.starts_with("app:") || caller.starts_with("conn:")) {
            return Err(error(code::PERMISSION_DENIED, "pages are opened by apps"));
        }
        if self.pages.len() >= web::MAX_PAGES {
            return Err(error(code::LIMIT_EXCEEDED, format!("{} pages are open already", web::MAX_PAGES)));
        }
        if let Err(e) = self.budget.room() {
            // Being dropped, just dropped (its memory comes back in a while), or could be.
            let hope = self.pages.values().any(|p| p.saving.is_some() || p.live.is_none())
                || self.droppable(Duration::ZERO).is_some();
            if hope && Instant::now() < until {
                self.waiting.push(Waiting { req, caller: caller.to_owned(), params, until });
                return Ok(());
            }
            log::warn!("browser-host: no new page for {caller}: {e}");
            return Err(error(code::LIMIT_EXCEEDED, format!("not enough memory for another page: {e}")));
        }
        let url = match p.url.as_deref() {
            Some(typed) => {
                web::fix_address(typed).ok_or_else(|| error(code::BAD_REQUEST, "not an address"))?
            }
            None => "about:blank".to_owned(),
        };
        let url = Url::parse(&url).map_err(|e| error(code::BAD_REQUEST, e.to_string()))?;
        let live = view(&self.servo, &self.filter, url, START_SIZE, 1.0)?;
        let id = self.next.to_string();
        self.next += 1;
        log::info!("browser-host: page {id} opened for {caller}");
        self.pages.insert(
            id.clone(),
            Page {
                owner: caller.to_owned(),
                open: req,
                live: Some(live),
                url: None,
                trail: Trail::default(),
                saved: None,
                saving: None,
                ask_after: None,
                wanted: None,
                stopped: false,
                loaded: Instant::now(),
                focused: false,
                surface: None,
                stats: FrameStats::new(),
                hidden: None,
            },
        );
        self.send(req, PageEvent::Opened { id });
        Ok(())
    }

    fn attach(&mut self, req: u64, caller: &str, params: Value) -> Result<(), BusError> {
        let p: AttachParams = parse(params)?;
        let (w, h, scale) = checked(p.width, p.height, p.scale).map_err(|e| error(code::BAD_REQUEST, e))?;
        self.live(caller, &p.id)?;
        let page = self.page(caller, &p.id)?;
        // A page is shown in one place: a new attachment ends the old.
        let old = page.surface.replace(Surface::new(req, p.dmabuf)).map(|s| s.req);
        let sized = size(page, w, h, scale);
        if let Some(old) = old {
            self.respond(old, Ok(Value::Null));
        }
        let (part, fds) = sized?;
        let _ = self.out.send(Out::Part { id: req, data: part, fds });
        Ok(())
    }

    fn resize(&mut self, caller: &str, params: Value) -> Result<Value, BusError> {
        let p: AttachParams = parse(params)?;
        let (w, h, scale) = checked(p.width, p.height, p.scale).map_err(|e| error(code::BAD_REQUEST, e))?;
        let page = self.page(caller, &p.id)?;
        let Some(surface) = &mut page.surface else {
            return Err(error(code::BAD_REQUEST, "that page isn't attached"));
        };
        let req = surface.req;
        if page.live.is_none() {
            // For when it's loaded again.
            (surface.width, surface.height, surface.scale) = (w, h, scale);
            return Ok(Value::Null);
        }
        let (part, fds) = size(page, w, h, scale)?;
        let _ = self.out.send(Out::Part { id: req, data: part, fds });
        Ok(Value::Null)
    }

    /// Request `id` ended: an `open` closes its page, an `attach` its surface.
    pub fn cancel(&mut self, id: u64) {
        self.waiting.retain(|w| w.req != id);
        if let Some(pid) = self.pages.iter().find(|(_, p)| p.open == id).map(|(k, _)| k.clone()) {
            self.close(&pid);
            return;
        }
        for page in self.pages.values_mut() {
            if page.surface.as_ref().is_some_and(|s| s.req == id) {
                page.surface = None;
            }
        }
    }

    fn close(&mut self, pid: &str) {
        if let Some(page) = self.pages.remove(pid) {
            log::info!("browser-host: page {pid} closed");
            self.trim_at = Some(Instant::now() + TRIM_AFTER);
            self.budget.page_closed();
            if let Some(s) = page.surface {
                self.respond(s.req, Ok(Value::Null));
            }
        }
    }

    /// Whether browser-host holds more memory than its limit ([`crate::budget`]), and
    /// stopping a page doesn't help: a line for the log, with how much and which
    /// pages were open.
    pub fn over_limit(&mut self) -> Option<String> {
        let over = match &self.stopping {
            Some(_) => self.stop_page()?,
            None => {
                let over = self.budget.over_limit()?;
                if !over.gpu && self.start_stopping() {
                    return None;
                }
                over
            }
        };
        let pages: Vec<String> = self.pages.iter().map(|(pid, p)| p.described(pid)).collect();
        Some(format!(
            "{over} limit. Open: {}",
            if pages.is_empty() { "no pages".to_owned() } else { pages.join(", ") }
        ))
    }

    /// The open pages Servo has, with their addresses.
    fn addresses(&self) -> impl Iterator<Item = (String, String)> {
        addresses(&self.pages)
    }

    /// Over the limit: find the page to stop. False if there's none left.
    fn start_stopping(&mut self) -> bool {
        self.stopping = None;
        let Some(last) = self.loaded_last() else { return false };
        match stop::Report::ask(&self.servo, self.waker.clone()) {
            // One page alone is the one to stop.
            Some(report) if self.addresses().nth(1).is_some() => {
                self.stopping = Some(Stopping::Asked { until: Instant::now() + REPORT_WAIT, report });
            }
            _ => self.stop(&last),
        }
        true
    }

    /// The page Servo has that loaded last.
    fn loaded_last(&self) -> Option<String> {
        let live = self.pages.iter().filter(|(_, p)| p.live.is_some());
        live.max_by_key(|(_, p)| p.loaded).map(|(pid, _)| pid.clone())
    }

    /// Get on with stopping a page. How much is held, if there's no page left to stop,
    /// or no time.
    fn stop_page(&mut self) -> Option<crate::budget::Over> {
        if let Some(over) = self.budget.desperate() {
            return Some(over);
        }
        let now = Instant::now();
        match self.stopping.as_mut()? {
            Stopping::Asked { until, report } => {
                let until = *until;
                let held = report.held(addresses(&self.pages));
                if held.is_none() && now < until {
                    return None;
                }
                let all = crate::budget::resident().unwrap_or(0);
                let grew = held.and_then(|held| stop::grew_most(&self.before, &held, all));
                match grew.or_else(|| self.loaded_last()) {
                    Some(pid) => self.stop(&pid),
                    None => self.stopping = None,
                }
                None
            }
            Stopping::Stopped { until, look, held } => {
                if now < *look {
                    return None;
                }
                *look = now + LOOK_AGAIN;
                let Some(over) = self.budget.over_now() else {
                    self.stopping = None;
                    return None;
                };
                // Still coming back.
                if std::mem::replace(held, over.held) > over.held && now < *until {
                    return None;
                }
                (!self.start_stopping()).then_some(over)
            }
        }
    }

    /// Stop page `pid`: Servo's side of it goes, and its app is told.
    fn stop(&mut self, pid: &str) {
        let Some(page) = self.pages.get_mut(pid) else { return };
        log::warn!("browser-host: over the memory limit: stopping page {}", page.described(pid));
        page.let_go(None);
        page.wanted = None;
        page.stopped = true;
        let open = page.open;
        self.send(open, PageEvent::Stopped);
        self.trim_at = Some(Instant::now() + TRIM_AFTER);
        self.budget.page_closed();
        self.stopping = Some(Stopping::Stopped {
            until: Instant::now() + STOP_WAIT,
            look: Instant::now() + LOOK_STOPPED,
            held: u64::MAX,
        });
    }

    /// Note what each page holds, when it's time: [`stop::grew_most`] goes by it.
    fn note_held(&mut self) {
        if let Some(held) = self.before_report.as_ref().and_then(|r| r.held(self.addresses())) {
            self.before = stop::Before { pages: held, all: crate::budget::resident().unwrap_or(0) };
            self.before_report = None;
        }
        if self.before_at.is_some_and(|t| Instant::now() >= t) {
            self.before_at = None;
            // One page alone is the one to stop.
            if self.budget.memory.is_over() && self.addresses().nth(1).is_some() {
                self.before_report = stop::Report::ask(&self.servo, self.waker.clone());
            }
        }
    }

    /// Whether closed pages are still running, with no page open ([`crate::runaway`]).
    pub fn ran_away(&mut self) -> bool {
        if self.pages.is_empty() {
            self.runaway.no_pages(Instant::now(), crate::runaway::cpu_time())
        } else {
            self.runaway.pages_open();
            false
        }
    }

    /// Let Servo run, then pass on what the pages said and send new frames.
    pub fn run(&mut self) {
        self.servo.spin_event_loop();
        if self.trim_at.is_some_and(|t| Instant::now() >= t) {
            self.trim_at = None;
            crate::malloc::trim();
        }
        self.budget.trim_gpu();
        self.keep_past();
        self.drop_hidden();
        self.open_waiting();
        if !self.pages.is_empty()
            && let Some(over) = self.budget.check()
        {
            let pages: Vec<String> = self.pages.iter().map(|(pid, p)| p.described(pid)).collect();
            log::warn!(
                "browser-host: {over} budget; no new pages until it's back under. Open: {}",
                pages.join(", ")
            );
            self.before_at = Some(Instant::now());
        }
        self.note_held();
        let mut crashed = Vec::new();
        let mut parts = Vec::new();
        for (pid, page) in &mut self.pages {
            let Some(live) = &page.live else { continue };
            for mut event in live.delegate.events.borrow_mut().drain(..) {
                match &mut event {
                    // Back and Forward go on past this view's own history.
                    PageEvent::History { back, forward } => {
                        page.trail.moved(live.delegate.history.borrow().0.len());
                        *back |= page.trail.has_before();
                        *forward |= page.trail.has_after();
                    }
                    // The page before has been let go, or some of it.
                    PageEvent::Load { load: Load::Parsed } => {
                        page.loaded = Instant::now();
                        self.trim_at = Some(Instant::now() + TRIM_AFTER);
                    }
                    PageEvent::Load { load: Load::Complete } => {
                        self.trim_at = Some(Instant::now() + TRIM_AFTER);
                        self.before_at = Some(Instant::now() + NOTE_AFTER);
                        if let Some(saved) = page.saved.take() {
                            live.view.evaluate_javascript(dropped::restore_script(&saved), |r| {
                                if let Err(e) = r {
                                    log::warn!("browser-host: a page isn't as it was left: {e:?}");
                                }
                            });
                        }
                    }
                    _ => {}
                }
                parts.push((page.open, serde_json::to_value(event).expect("serializes")));
            }
            // A copy goes to the compositor showing the page: it keeps the clipboard.
            if let Some(text) = live.clip.copied.borrow_mut().take()
                && let Some(s) = &page.surface
            {
                let part = wire::SurfacePart::Clipboard { text };
                parts.push((s.req, serde_json::to_value(part).expect("serializes")));
            }
            if let Some(reason) = live.delegate.crashed.borrow_mut().take() {
                log::warn!("browser-host: page {pid} crashed: {reason}");
                parts.push((page.open, json!({"event": "crashed", "reason": reason})));
                crashed.push((pid.clone(), page.open));
                continue;
            }
            if live.delegate.frame.take()
                && let Some(s) = &mut page.surface
            {
                s.want_frame = true;
            }
            if page.hidden.is_none()
                && page.surface.as_ref().is_some_and(|s| s.want_frame && s.has_free_buffer())
                && let Some(frame) = paint(page)
            {
                let _ = self.out.send(Out::Frame { id: frame.req, data: frame.part, fence: frame.fence });
            }
            let on_gpu = page.surface.as_ref().is_some_and(|s| s.on_gpu);
            if let Some(line) = page.stats.report(on_gpu) {
                log::info!("browser-host: page {pid}: {line}");
            }
        }
        for (id, data) in parts {
            let _ = self.out.send(Out::Part { id, data, fds: Vec::new() });
        }
        for (pid, open) in crashed {
            self.close(&pid);
            self.respond(open, Ok(Value::Null));
        }
    }
}

/// The pages Servo has, with their addresses.
fn addresses(pages: &HashMap<String, Page>) -> impl Iterator<Item = (String, String)> {
    pages.iter().filter_map(|(pid, p)| {
        let url = p.live.as_ref()?.view.url()?;
        Some((pid.clone(), url.to_string()))
    })
}

/// A view of `url`, `size` pixels large, `scale` of them to a CSS pixel.
fn view(servo: &Servo, filter: &Filter, url: Url, size: (u32, u32), scale: f32) -> Result<Live, BusError> {
    let rc = GpuContext::new(PhysicalSize::new(size.0, size.1))
        .map_err(|e| error("unavailable", format!("no GL for a page: {e:?}")))?;
    let rc = Rc::new(rc);
    let _ = rc.make_current();
    let delegate = Rc::new(Delegate { filter: filter.clone(), ..Default::default() });
    let clip = Rc::new(Clip::default());
    let view = WebViewBuilder::new(servo, rc.clone())
        .url(url)
        .hidpi_scale_factor(Scale::new(scale))
        .delegate(delegate.clone())
        .clipboard_delegate(clip.clone())
        .build();
    Ok(Live { view, rc, delegate, clip })
}

/// The part announcing a surface's buffers, and their descriptors.
type Announced = (Value, Vec<std::os::fd::OwnedFd>);

/// Load a dropped `page` again, as it was shown before, with new buffers to announce
/// if it's attached.
fn revive(servo: &Servo, filter: &Filter, page: &mut Page) -> Result<Option<Announced>, BusError> {
    let url = page.url.clone().ok_or_else(|| error("unavailable", "the page has no address"))?;
    let shown = page.surface.as_ref().map(|s| (s.width, s.height, s.scale)).filter(|s| s.0 > 0 && s.1 > 0);
    let (w, h, scale) = shown.unwrap_or((START_SIZE.0, START_SIZE.1, 1.0));
    let live = view(servo, filter, url, (w, h), scale)?;
    if page.focused {
        live.view.set_focused(true);
    }
    if page.hidden.is_some() {
        live.view.hide();
    }
    page.live = Some(live);
    shown.map(|_| size(page, w, h, scale)).transpose()
}

/// Lay `page` out at `w` by `h` pixels, `scale` of them to a CSS pixel, with new
/// buffers: the part announcing them, and their descriptors. Dma-bufs Servo draws
/// into, where the compositor takes them and the GPU can share them; otherwise
/// shared memory, which frames are copied into.
fn size(page: &mut Page, w: u32, h: u32, scale: f32) -> Result<Announced, BusError> {
    let surface = page.surface.as_mut().expect("attached");
    let live = page.live.as_ref().expect("loaded");
    let changed = (surface.width, surface.height, surface.scale) != (w, h, scale);
    if changed {
        // The webview resizes its rendering context, and lays the page out again
        // only if that context's size changed: so not `live.rc.resize` first.
        live.view.resize(PhysicalSize::new(w, h));
        live.view.set_hidpi_scale_factor(Scale::new(scale));
    }
    if surface.dmabuf {
        match live.rc.share(GPU_BUFFERS) {
            Ok(gpu) => return Ok(surface.resize_gpu(w, h, scale, gpu)),
            Err(e) => {
                log::warn!("browser-host: frames go through shared memory: {e}");
                // Once is enough to know: this page's frames are copied from now on.
                surface.dmabuf = false;
                live.rc.unshare();
            }
        }
    }
    surface.resize(w, h, scale).map_err(|e| error("unavailable", format!("no shared memory: {e}")))
}

/// A frame drawn: the attachment to tell, the part saying which buffer, and the
/// dma-buf to wait on before telling (None when it's been copied out already).
struct Painted {
    req: u64,
    part: Value,
    fence: Option<std::os::fd::OwnedFd>,
}

/// Draw `page`'s latest frame into a free buffer of its surface.
fn paint(page: &mut Page) -> Option<Painted> {
    let surface = page.surface.as_mut()?;
    let live = page.live.as_ref()?;
    live.rc.make_current().ok()?;
    if surface.on_gpu {
        // Straight into a dma-buf the compositor will show as it is.
        let buffer = surface.free_buffer()?;
        live.rc.draw_into(Some(buffer));
        let started = Instant::now();
        live.view.paint();
        let painted = Instant::now();
        // Not waiting for the GPU here: the frame goes out once it's done
        // ([`Out::Frame`]), and Servo carries on meanwhile.
        live.rc.flush();
        live.rc.present();
        page.stats.paint.push(painted - started);
        page.stats.out.push(painted.elapsed());
        return Some(Painted { req: surface.req, part: surface.drawn(buffer), fence: live.rc.fence(buffer) });
    }
    live.rc.draw_into(None);
    let started = Instant::now();
    live.view.paint();
    let painted = Instant::now();
    let size = live.rc.size2d().to_i32();
    let image = live.rc.read_to_image(DeviceIntRect::from_size(size));
    live.rc.present();
    let image = image?;
    let part = match surface.put(image.width(), image.height(), image.as_raw()) {
        Ok(part) => Some(Painted { req: surface.req, part: part?, fence: None }),
        Err(e) => {
            log::warn!("browser-host: couldn't write a frame: {e}");
            None
        }
    };
    page.stats.paint.push(painted - started);
    page.stats.out.push(painted.elapsed());
    part
}

/// What a surface's input does to its page.
enum Steer {
    Event(InputEvent),
    /// Scroll with these modifier keys held (see [`wheel_with_modifiers`]).
    Wheel(WheelEvent, Modifiers),
    Focus(bool),
    /// Paste this text where the page's caret is.
    Paste(String),
}

/// The modifier the page's own shortcuts take for Command: Servo reads Command
/// on a Mac and Ctrl elsewhere.
const SHORTCUT: Modifiers = if cfg!(target_os = "macos") { Modifiers::META } else { Modifiers::CONTROL };

fn modifiers(mods: wire::Mods) -> Modifiers {
    let mut m = Modifiers::empty();
    m.set(Modifiers::SHIFT, mods.shift);
    m.set(Modifiers::CONTROL, mods.ctrl);
    m.set(Modifiers::ALT, mods.alt);
    m.set(Modifiers::META, mods.logo);
    m
}

/// The modifier keys, as Servo names them.
const MODIFIER_KEYS: [(Modifiers, NamedKey, Code); 4] = [
    (Modifiers::SHIFT, NamedKey::Shift, Code::ShiftLeft),
    (Modifiers::CONTROL, NamedKey::Control, Code::ControlLeft),
    (Modifiers::ALT, NamedKey::Alt, Code::AltLeft),
    (Modifiers::META, NamedKey::Meta, Code::MetaLeft),
];

/// The modifier keys Servo takes to be held once it has had key event `k`: those
/// the event says are held, then the key itself if it's one of them (as Servo's
/// `Constellation::update_active_keybord_modifiers`).
fn held_after(k: &KeyboardEvent) -> Modifiers {
    let mut held = k.event.modifiers;
    if let Some((m, ..)) = MODIFIER_KEYS.iter().find(|(_, name, _)| k.event.key == Key::Named(*name)) {
        held.set(*m, k.event.state == KeyState::Down);
    }
    held
}

/// The key events that take Servo from holding `held` to holding `want`.
fn modifier_keys(mut held: Modifiers, want: Modifiers) -> Vec<InputEvent> {
    let mut events = Vec::new();
    for (m, name, code) in MODIFIER_KEYS {
        if held.contains(m) == want.contains(m) {
            continue;
        }
        held.toggle(m);
        let state = if want.contains(m) { KeyState::Down } else { KeyState::Up };
        events.push(InputEvent::Keyboard(KeyboardEvent::new_without_event(
            state,
            Key::Named(name),
            code,
            Location::Left,
            held,
            false,
            false,
        )));
    }
    events
}

/// What to send Servo to scroll by `wheel` with `mods` held, when it takes `held`
/// to be: the page's wheel event says which modifiers are held, but Servo knows
/// that only from key events, and a [`WheelEvent`] can't say.
///
/// So we press and release the modifier keys ourselves: the compositor doesn't
/// tell surfaces when one goes down or up, only what's held with a key or the
/// wheel. For the same reason they're released again straight after, or a later
/// click would look like a Ctrl+click. Once surfaces get real key releases
/// (issue #124), this should send those on instead.
fn wheel_with_modifiers(wheel: WheelEvent, mods: Modifiers, held: Modifiers) -> Vec<InputEvent> {
    let mut events = modifier_keys(held, mods);
    events.push(InputEvent::Wheel(wheel));
    events.extend(modifier_keys(mods, Modifiers::empty()));
    events
}

fn input(event: SurfaceInput) -> Steer {
    let at = |x: f32, y: f32| WebViewPoint::Device(DevicePoint::new(x, y));
    Steer::Event(match event {
        SurfaceInput::Move { x, y } => InputEvent::MouseMove(MouseMoveEvent::new(at(x, y))),
        SurfaceInput::Button { x, y, button, pressed } => {
            let action = if pressed { MouseButtonAction::Down } else { MouseButtonAction::Up };
            let button = match button {
                wire::Button::Left => MouseButton::Primary,
                wire::Button::Middle => MouseButton::Auxiliary,
                wire::Button::Right => MouseButton::Secondary,
            };
            InputEvent::MouseButton(MouseButtonEvent::new(action, button, at(x, y)))
        }
        // Servo's positive deltas reveal what's above and to the left: the other
        // way to the web's.
        SurfaceInput::Wheel { x, y, dx, dy, mods } => {
            let delta =
                WheelDelta { x: -f64::from(dx), y: -f64::from(dy), z: 0.0, mode: WheelMode::DeltaPixel };
            let mods = modifiers(mods);
            // With Shift, this turns a wheel's up and down into left and right.
            return Steer::Wheel(WheelEvent::new(delta, at(x, y), mods), mods);
        }
        SurfaceInput::Key { key, pressed, mods } => {
            let state = if pressed { KeyState::Down } else { KeyState::Up };
            let key = if key.chars().count() == 1 {
                Key::Character(key)
            } else {
                Key::Named(key.parse::<NamedKey>().unwrap_or(NamedKey::Unidentified))
            };
            InputEvent::Keyboard(KeyboardEvent::new_without_event(
                state,
                key,
                Code::Unidentified,
                Location::Standard,
                modifiers(mods),
                false,
                false,
            ))
        }
        SurfaceInput::Focus { on } => return Steer::Focus(on),
        SurfaceInput::Edit { action, text } => match action {
            EditAction::Copy => InputEvent::EditingAction(ClipboardAction::Copy),
            EditAction::Cut => InputEvent::EditingAction(ClipboardAction::Cut),
            EditAction::Paste => return Steer::Paste(text.unwrap_or_default()),
            // Servo takes select-all only as its shortcut.
            EditAction::SelectAll => InputEvent::Keyboard(KeyboardEvent::new_without_event(
                KeyState::Down,
                Key::Character("a".into()),
                Code::KeyA,
                Location::Standard,
                SHORTCUT,
                false,
                false,
            )),
        },
    })
}

#[cfg(test)]
#[path = "host_short.rs"]
mod short;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn surface_input_becomes_servo_input() {
        let (w, m) = wheel(wire::Mods::default());
        assert_eq!((w.delta.x, w.delta.y), (0.0, -30.0), "down the page is Servo's negative y");
        assert_eq!(m, Modifiers::empty());
        let (w, m) = wheel(wire::Mods { ctrl: true, ..wire::Mods::default() });
        assert_eq!((w.delta.x, w.delta.y, m), (0.0, -30.0, Modifiers::CONTROL));
        let (w, m) = wheel(wire::Mods { shift: true, ..wire::Mods::default() });
        assert_eq!((w.delta.x, w.delta.y, m), (-30.0, 0.0, Modifiers::SHIFT), "Shift scrolls sideways");
        let Steer::Event(InputEvent::Keyboard(k)) = input(SurfaceInput::Key {
            key: "ArrowLeft".into(),
            pressed: true,
            mods: wire::Mods { shift: true, ..wire::Mods::default() },
        }) else {
            panic!()
        };
        assert_eq!(k.event.key, Key::Named(NamedKey::ArrowLeft));
        assert!(k.event.modifiers.contains(Modifiers::SHIFT));
        let Steer::Event(InputEvent::Keyboard(k)) =
            input(SurfaceInput::Key { key: "é".into(), pressed: false, mods: wire::Mods::default() })
        else {
            panic!()
        };
        assert_eq!((k.event.key, k.event.state), (Key::Character("é".into()), KeyState::Up));
        assert!(matches!(input(SurfaceInput::Focus { on: true }), Steer::Focus(true)));
    }

    /// The wheel turned down the page with `mods` held.
    fn wheel(mods: wire::Mods) -> (WheelEvent, Modifiers) {
        match input(SurfaceInput::Wheel { x: 1.0, y: 2.0, dx: 0.0, dy: 30.0, mods }) {
            Steer::Wheel(w, m) => (w, m),
            _ => panic!(),
        }
    }

    /// What Servo gets for a wheel turn with `mods` held, when it takes `held` to
    /// be: each event's name, and the modifiers the page sees with it.
    fn scrolled(mods: wire::Mods, held: Modifiers) -> Vec<(String, Modifiers)> {
        let (w, m) = wheel(mods);
        let mut now = held;
        let sent = wheel_with_modifiers(w, m, held)
            .iter()
            .map(|e| match e {
                InputEvent::Keyboard(k) => {
                    now = held_after(k);
                    assert_eq!(k.event.modifiers, now, "a key event says what's held once it's done");
                    let Key::Named(name) = k.event.key else { panic!() };
                    (format!("{name} {}", if k.event.state == KeyState::Down { "down" } else { "up" }), now)
                }
                InputEvent::Wheel(_) => ("wheel".to_owned(), now),
                _ => panic!(),
            })
            .collect();
        assert_eq!(now, Modifiers::empty(), "nothing is left held");
        sent
    }

    #[test]
    fn a_wheel_event_reaches_servo_with_its_modifiers_held() {
        let none = Modifiers::empty();
        let sent = |events: &[(&str, Modifiers)]| -> Vec<(String, Modifiers)> {
            events.iter().map(|(e, m)| ((*e).to_owned(), *m)).collect()
        };
        let ctrl = wire::Mods { ctrl: true, ..wire::Mods::default() };
        let shift = wire::Mods { shift: true, ..wire::Mods::default() };
        // A plain wheel is only that.
        assert_eq!(scrolled(wire::Mods::default(), none), sent(&[("wheel", none)]));
        assert_eq!(
            scrolled(ctrl, none),
            sent(&[
                ("Control down", Modifiers::CONTROL),
                ("wheel", Modifiers::CONTROL),
                ("Control up", none)
            ])
        );
        assert_eq!(
            scrolled(shift, none),
            sent(&[("Shift down", Modifiers::SHIFT), ("wheel", Modifiers::SHIFT), ("Shift up", none)])
        );
        // Several at once go down and up one at a time.
        let both = Modifiers::SHIFT | Modifiers::CONTROL;
        assert_eq!(
            scrolled(wire::Mods { shift: true, ..ctrl }, none),
            sent(&[
                ("Shift down", Modifiers::SHIFT),
                ("Control down", both),
                ("wheel", both),
                ("Shift up", Modifiers::CONTROL),
                ("Control up", none)
            ])
        );
        // One held already isn't pressed again; one that shouldn't be is let go.
        assert_eq!(
            scrolled(ctrl, Modifiers::CONTROL),
            sent(&[("wheel", Modifiers::CONTROL), ("Control up", none)])
        );
        assert_eq!(
            scrolled(ctrl, Modifiers::SHIFT),
            sent(&[
                ("Shift up", none),
                ("Control down", Modifiers::CONTROL),
                ("wheel", Modifiers::CONTROL),
                ("Control up", none)
            ])
        );
    }

    #[test]
    fn a_plain_wheel_after_a_shortcut_or_a_capital_is_plain() {
        // Servo goes on taking what a key event said was held to be, as no event
        // says it was released.
        let last_key = |event| match input(event) {
            Steer::Event(InputEvent::Keyboard(k)) => held_after(&k),
            _ => panic!(),
        };
        let shift = wire::Mods { shift: true, ..wire::Mods::default() };
        let held = last_key(SurfaceInput::Key { key: "A".into(), pressed: false, mods: shift });
        assert_eq!(held, Modifiers::SHIFT);
        let sent = scrolled(wire::Mods::default(), held);
        assert_eq!(
            sent,
            [("Shift up".to_owned(), Modifiers::empty()), ("wheel".to_owned(), Modifiers::empty())]
        );
        let held = last_key(SurfaceInput::Edit { action: EditAction::SelectAll, text: None });
        assert_eq!(held, SHORTCUT);
        let sent = scrolled(wire::Mods::default(), held);
        assert_eq!((sent.len(), &sent[1]), (2, &("wheel".to_owned(), Modifiers::empty())));
        // A modifier key itself, should one be sent.
        let key = |pressed| SurfaceInput::Key { key: "Shift".into(), pressed, mods: wire::Mods::default() };
        assert_eq!(last_key(key(true)), Modifiers::SHIFT);
        assert_eq!(last_key(key(false)), Modifiers::empty());
    }

    #[test]
    fn edit_commands_become_servos_clipboard_actions() {
        let edit =
            |action, text: Option<&str>| input(SurfaceInput::Edit { action, text: text.map(str::to_owned) });
        assert!(matches!(
            edit(EditAction::Copy, None),
            Steer::Event(InputEvent::EditingAction(ClipboardAction::Copy))
        ));
        assert!(matches!(
            edit(EditAction::Cut, None),
            Steer::Event(InputEvent::EditingAction(ClipboardAction::Cut))
        ));
        // A paste brings its text; with none (an old compositor), an empty one.
        assert!(matches!(edit(EditAction::Paste, Some("hi")), Steer::Paste(t) if t == "hi"));
        assert!(matches!(edit(EditAction::Paste, None), Steer::Paste(t) if t.is_empty()));
        // Select all as the page's own shortcut, Command on a Mac and Ctrl elsewhere.
        let Steer::Event(InputEvent::Keyboard(k)) = edit(EditAction::SelectAll, None) else { panic!() };
        assert_eq!((k.event.key, k.event.modifiers), (Key::Character("a".into()), SHORTCUT));
    }
}
