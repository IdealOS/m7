//! `browser-host --bench [OPTIONS] URL...`: what Servo costs on this machine,
//! without the bus or a compositor. For each address it times starting Servo,
//! the first frame, the load, and scrolling by the wheel, and reads the process's
//! memory and threads as it goes. It draws into the GPU context pages use (as
//! browser-host does when frames go out as dma-bufs) and waits for the GPU after
//! each frame, so paint times include the GPU's work.
//!
//! Run one address per process for a page's own memory: Servo's caches and
//! threads stay up between pages.
//!
//! A page that takes browser-host over the limit it exits at (budget.rs; set by
//! `BROWSER_HOST_MEMORY_LIMIT_MB`) is stopped there, and the result says so.
//!
//! Options:
//!   --size WxH        the page's size in pixels (1280x800)
//!   --settle SECONDS  how long to let a page run after it loads (3)
//!   --scrolls N       wheel events of 100 pixels, 50 ms apart (40)
//!   --pref NAME=JSON  a Servo preference over browser-host's (repeatable)
//!   --smaps           list the mappings with the most resident memory, the page open
//!   --profile         Servo's time profiler: where its threads spent the time, every 4 s
//!   --report          Servo's own memory report after scrolling (what about:memory shows)
//!   --pictures        each picture on the page after scrolling: its size, and the size it's shown at
//!   --experimental    Servo's experimental web features on (Google Docs needs some)
//!   --proxy URL       fetch through this proxy, trusting any certificate: for
//!                     recorded pages (tools/page-replay.ts)
//!   --shot FILE       save what the page looks like at the end, as a PNG
//!   --adverts         load adverts and trackers too, which the web service blocks
//!   --keep-open       leave each page open, hidden, as the next one opens

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    DeviceIntPoint, DeviceIntRect, DeviceIntSize, DevicePoint, InputEvent, LoadStatus, RenderingContext,
    ServoBuilder, WebResourceLoad, WebView, WebViewBuilder, WebViewDelegate, WebViewPoint, WheelDelta,
    WheelEvent, WheelMode,
};
use url::Url;

use crate::Waker;
use crate::filter::Filter;
use crate::gl::GpuContext;

#[derive(Default)]
struct Watch {
    frames: Cell<u32>,
    /// When Servo last said a frame was ready.
    ready_at: Cell<Option<Instant>>,
    complete: Cell<bool>,
    crashed: RefCell<Option<String>>,
    filter: Filter,
}

impl WebViewDelegate for Watch {
    fn notify_new_frame_ready(&self, _: WebView) {
        self.frames.set(self.frames.get() + 1);
        self.ready_at.set(Some(Instant::now()));
    }
    fn notify_load_status_changed(&self, _: WebView, status: LoadStatus) {
        if !matches!(status, LoadStatus::Started | LoadStatus::HeadParsed) {
            self.complete.set(true);
        }
    }
    fn load_web_resource(&self, view: WebView, load: WebResourceLoad) {
        self.filter.load(view.url().as_ref(), load);
    }
    fn notify_crashed(&self, _: WebView, reason: String, _: Option<String>) {
        *self.crashed.borrow_mut() = Some(reason);
    }
}

struct Options {
    size: (u32, u32),
    settle: Duration,
    scrolls: u32,
    prefs: Vec<(String, serde_json::Value)>,
    smaps: bool,
    profile: bool,
    report: bool,
    pictures: bool,
    proxy: bool,
    shot: Option<String>,
    keep_open: bool,
    adverts: bool,
    urls: Vec<Url>,
}

/// What servoshell 0.9 turns on with `--enable-experimental-web-platform-features`
/// (its `EXPERIMENTAL_PREFS`), but for WebGL 2 and WebGPU, which stay off on a device.
const EXPERIMENTAL: [&str; 19] = [
    "dom_async_clipboard_enabled",
    "dom_entries_api_enabled",
    "dom_exec_command_enabled",
    "dom_fontface_enabled",
    "dom_indexeddb_enabled",
    "dom_intersection_observer_enabled",
    "dom_navigator_protocol_handlers_enabled",
    "dom_notification_enabled",
    "dom_offscreen_canvas_enabled",
    "dom_permissions_enabled",
    "dom_sanitizer_enabled",
    "dom_storage_manager_api_enabled",
    "layout_css_aspect_ratio_enabled",
    "layout_css_backdrop_filter_enabled",
    "layout_css_columns_enabled",
    "layout_css_container_queries_enabled",
    "layout_css_ellipse_corners_enabled",
    "layout_css_font_variations_enabled",
    "layout_css_writing_mode_enabled",
];

fn options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        size: (1280, 800),
        settle: Duration::from_secs(3),
        scrolls: 40,
        prefs: Vec::new(),
        smaps: false,
        profile: false,
        report: false,
        pictures: false,
        proxy: false,
        shot: None,
        keep_open: false,
        adverts: false,
        urls: Vec::new(),
    };
    let mut args = args.peekable();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--size" => {
                let v = value()?;
                let (w, h) = v.split_once('x').ok_or("--size takes WxH")?;
                o.size = (w.parse().map_err(|_| "bad width")?, h.parse().map_err(|_| "bad height")?);
            }
            "--settle" => {
                o.settle = Duration::from_secs_f64(value()?.parse().map_err(|_| "--settle takes seconds")?)
            }
            "--scrolls" => o.scrolls = value()?.parse().map_err(|_| "--scrolls takes a number")?,
            "--pref" => {
                let v = value()?;
                let (name, json) = v.split_once('=').ok_or("--pref takes NAME=JSON")?;
                let json = serde_json::from_str(json).map_err(|e| format!("--pref {name}: {e}"))?;
                o.prefs.push((name.to_owned(), json));
            }
            "--smaps" => o.smaps = true,
            "--profile" => o.profile = true,
            "--report" => o.report = true,
            "--pictures" => o.pictures = true,
            "--experimental" => o.prefs.extend(EXPERIMENTAL.map(|name| (name.to_owned(), true.into()))),
            "--proxy" => {
                let proxy = value()?;
                o.proxy = true;
                for name in ["network_http_proxy_uri", "network_https_proxy_uri"] {
                    o.prefs.push((name.to_owned(), proxy.clone().into()));
                }
            }
            "--shot" => o.shot = Some(value()?),
            "--adverts" => o.adverts = true,
            "--keep-open" => o.keep_open = true,
            url => o.urls.push(Url::parse(url).map_err(|e| format!("{url}: {e}"))?),
        }
    }
    if o.urls.is_empty() {
        return Err("give an address".into());
    }
    Ok(o)
}

/// The process's memory and threads, from /proc (Linux).
#[derive(Clone, Copy, Default)]
struct Mem {
    rss_kb: u64,
    hwm_kb: u64,
    anon_kb: u64,
    file_kb: u64,
    shmem_kb: u64,
    /// Swapped out: with zram, packed in memory, and not in `rss_kb`.
    swap_kb: u64,
    /// The GPU's buffers this process has: textures, framebuffers. On a Pi they are
    /// the same memory as everything else, but no process's `rss_kb` counts them.
    gpu_kb: u64,
    threads: u64,
    /// The whole system's: what it could still give out, and what's swapped out.
    available_kb: u64,
    system_swap_kb: u64,
}

impl Mem {
    fn now() -> Mem {
        let read = |path| std::fs::read_to_string(path).unwrap_or_default();
        Mem {
            gpu_kb: crate::gpu::held().unwrap_or(0) >> 10,
            ..Mem::parse(&read("/proc/self/status"), &read("/proc/meminfo"))
        }
    }

    fn parse(status: &str, meminfo: &str) -> Mem {
        let mut m = Mem::default();
        let mut swap_free = 0;
        for line in status.lines().chain(meminfo.lines()) {
            let mut it = line.split_whitespace();
            let (Some(key), Some(v)) = (it.next(), it.next().and_then(|v| v.parse().ok())) else { continue };
            match key {
                "VmRSS:" => m.rss_kb = v,
                "VmHWM:" => m.hwm_kb = v,
                "RssAnon:" => m.anon_kb = v,
                "RssFile:" => m.file_kb = v,
                "RssShmem:" => m.shmem_kb = v,
                "VmSwap:" => m.swap_kb = v,
                "Threads:" => m.threads = v,
                "MemAvailable:" => m.available_kb = v,
                "SwapTotal:" => m.system_swap_kb = v,
                "SwapFree:" => swap_free = v,
                _ => {}
            }
        }
        m.system_swap_kb = m.system_swap_kb.saturating_sub(swap_free);
        m
    }

    fn line(&self) -> String {
        let mb = |kb: u64| kb as f64 / 1024.0;
        format!(
            "RSS {:.0} MB (anon {:.0}, file {:.0}, shmem {:.0}), swapped {:.0} MB, peak {:.0} MB, GPU {:.0} MB, {} threads; \
             system {:.0} MB available, {:.0} MB swapped",
            mb(self.rss_kb),
            mb(self.anon_kb),
            mb(self.file_kb),
            mb(self.shmem_kb),
            mb(self.swap_kb),
            mb(self.hwm_kb),
            mb(self.gpu_kb),
            self.threads,
            mb(self.available_kb),
            mb(self.system_swap_kb),
        )
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn percentile(v: &mut [Duration], p: f64) -> f64 {
    if v.is_empty() {
        return f64::NAN;
    }
    v.sort();
    let i = ((v.len() - 1) as f64 * p).round() as usize;
    ms(v[i])
}

/// The threads by name, most first (names end in a number when there are many).
fn thread_names() -> String {
    let Ok(dir) = std::fs::read_dir("/proc/self/task") else { return String::new() };
    let mut counts: Vec<(String, u32)> = Vec::new();
    for t in dir.flatten() {
        let name = std::fs::read_to_string(t.path().join("comm")).unwrap_or_default();
        let name = name.trim().trim_end_matches(|c: char| c.is_ascii_digit() || c == '#' || c == '-');
        match counts.iter_mut().find(|(n, _)| n == name) {
            Some((_, c)) => *c += 1,
            None => counts.push((name.to_owned(), 1)),
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    counts.iter().map(|(n, c)| format!("{n} {c}")).collect::<Vec<_>>().join(", ")
}

/// How long to wait for Servo's memory report: every script thread adds its part when
/// it has a moment, and a page full of adverts has a hundred of them, all busy.
const REPORT_WAIT: Duration = Duration::from_secs(40);

/// Servo's memory report, summed by the first parts of the reports' paths, biggest
/// first. Sizes in parentheses are other views of memory counted elsewhere.
fn memory_report(servo: &servo::Servo, waker: &Waker) -> String {
    use servo::profile_traits::mem::{MemoryReportResult, ReportKind};
    let got: std::sync::Arc<std::sync::Mutex<Option<MemoryReportResult>>> = Default::default();
    let into = got.clone();
    let wake = waker.clone();
    let Ok(callback) = servo_base::generic_channel::GenericCallback::new(move |r| {
        if let Ok(r) = r {
            *into.lock().unwrap() = Some(r);
        }
        wake.wake();
    }) else {
        return "no callback".into();
    };
    servo.create_memory_report(callback);
    let asked = Instant::now();
    while got.lock().unwrap().is_none() && asked.elapsed() < REPORT_WAIT {
        waker.wait(Duration::from_millis(20));
        servo.spin_event_loop();
    }
    let Some(result) = got.lock().unwrap().take() else { return format!("no report in {REPORT_WAIT:?}") };
    // By part over every page first (Servo has a script thread, with a JavaScript
    // heap of its own, for each site a page has frames from), then by page.
    let mut parts = Sums::default();
    let mut pages = Sums::default();
    for report in result.results.iter().flat_map(|r| &r.reports) {
        let explicit = !matches!(report.kind, ReportKind::NonExplicitSize);
        let named = |path: &[String]| {
            let key = path.join("/");
            if explicit { key } else { format!("({key})") }
        };
        match report.path.split_first() {
            Some((page, rest)) if page.starts_with("url(") => {
                parts.add(named(&rest[..rest.len().min(3)]), report.size);
                let page: String = page.chars().take(80).collect();
                pages.add(format!("{page}/{}", rest.first().map_or("", |p| p)), report.size);
            }
            _ => parts.add(named(&report.path[..report.path.len().min(3)]), report.size),
        }
    }
    format!("{}\nby page:\n{}", parts.lines(usize::MAX), pages.lines(15))
}

/// Sizes added up by name.
#[derive(Default)]
struct Sums(Vec<(String, usize)>);

impl Sums {
    fn add(&mut self, key: String, size: usize) {
        match self.0.iter_mut().find(|(k, _)| *k == key) {
            Some((_, s)) => *s += size,
            None => self.0.push((key, size)),
        }
    }

    /// The `most` biggest of at least half a megabyte, a line each, biggest first.
    fn lines(mut self, most: usize) -> String {
        self.0.sort_by_key(|s| std::cmp::Reverse(s.1));
        self.0
            .iter()
            .filter(|(_, s)| *s >= 512 * 1024)
            .take(most)
            .map(|(k, s)| format!("  {:>7.1} MB  {k}", *s as f64 / 1048576.0))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The page's `img` elements that have loaded, a JSON line each: the address, the
/// picture's own size, the size it's shown at in the page's pixels, how far down
/// the page it is and its `object-fit`.
fn pictures(servo: &servo::Servo, waker: &Waker, view: &WebView) -> String {
    const LIST: &str = r#"Array.from(document.images).filter((i) => i.complete && i.naturalWidth > 0).map((i) => {
  const at = i.getBoundingClientRect();
  return JSON.stringify({ url: i.currentSrc || i.src, own: [i.naturalWidth, i.naturalHeight],
    shown: [Math.round(at.width), Math.round(at.height)], down: Math.round(at.top + scrollY),
    fit: getComputedStyle(i).objectFit });
}).join("\n")"#;
    let answer = Rc::new(RefCell::new(None));
    let to = answer.clone();
    view.evaluate_javascript(LIST, move |r| {
        *to.borrow_mut() = Some(match r {
            Ok(servo::JSValue::String(lines)) => lines,
            other => format!("no answer: {other:?}"),
        });
    });
    let deadline = Instant::now() + REPORT_WAIT;
    while answer.borrow().is_none() && Instant::now() < deadline {
        waker.wait(Duration::from_millis(20));
        servo.spin_event_loop();
    }
    answer.take().unwrap_or_else(|| format!("no answer in {REPORT_WAIT:?}"))
}

/// Resident memory by what's mapped, most first.
fn smaps_top(n: usize) -> String {
    let Ok(smaps) = std::fs::read_to_string("/proc/self/smaps") else { return String::new() };
    let mut by: Vec<(String, u64)> = Vec::new();
    let mut name = String::new();
    for line in smaps.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        if first.contains('-') && !first.ends_with(':') {
            // A mapping's header: range perms offset dev inode [path].
            name = line.split_whitespace().nth(5).unwrap_or("[anon]").to_owned();
        } else if first == "Rss:" {
            let kb: u64 = line.split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
            match by.iter_mut().find(|(n, _)| *n == name) {
                Some((_, k)) => *k += kb,
                None => by.push((name.clone(), kb)),
            }
        }
    }
    by.sort_by_key(|b| std::cmp::Reverse(b.1));
    by.iter()
        .take(n)
        .map(|(n, kb)| format!("  {:>7.1} MB  {n}", *kb as f64 / 1024.0))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ends the benchmark if the page has gone over the limit the web service exits at,
/// saying when, and what held the memory. Otherwise the page could take what the
/// rest of the system needs.
struct Limit<'a> {
    budget: RefCell<crate::budget::Budget>,
    options: &'a Options,
    filter: &'a Filter,
    servo: &'a servo::Servo,
    waker: &'a Waker,
}

impl Limit<'_> {
    fn check(&self, url: &Url, opened: Instant, doing: &str) {
        let Some(over) = self.budget.borrow_mut().over_limit() else { return };
        let held_mb = over.held >> 20;
        let at = ms(opened.elapsed());
        let m = Mem::now();
        println!("- over the limit while {doing}, after {at:.0} ms: {over} limit");
        println!("- then: {}", m.line());
        if !self.options.adverts {
            println!("- {} requests for adverts and trackers blocked", self.filter.blocked());
        }
        if self.options.report {
            println!("- Servo's memory report:\n```\n{}\n```", memory_report(self.servo, self.waker));
        }
        if self.options.smaps {
            println!("- where the memory is:\n```\n{}\n```", smaps_top(15));
        }
        println!(
            "\nBENCH {}",
            serde_json::json!({
                "url": url.as_str(),
                "over_limit": doing,
                "over_limit_ms": at,
                "held_mb": held_mb,
                "over_gpu_limit": over.gpu,
                "rss_mb": m.rss_kb as f64 / 1024.0,
                "peak_mb": m.hwm_kb as f64 / 1024.0,
                "swap_mb": m.swap_kb as f64 / 1024.0,
                "gpu_mb": m.gpu_kb as f64 / 1024.0,
                "available_mb": m.available_kb as f64 / 1024.0,
                "system_swap_mb": m.system_swap_kb as f64 / 1024.0,
                "threads": m.threads,
            })
        );
        std::process::exit(0);
    }
}

pub fn run(args: impl Iterator<Item = String>) -> Result<(), String> {
    let o = options(args)?;
    println!("# browser-host --bench, {}x{}", o.size.0, o.size.1);
    let before = Mem::now();
    println!("- before Servo: {}", before.line());
    let waker = Waker::default();
    let started = Instant::now();
    let prefs = crate::prefs::preferences(&o.prefs)?;
    let mut opts = servo::Opts::default();
    if o.profile {
        opts.time_profiling = Some(servo::OutputOptions::Stdout(4.0));
    }
    // The proxy serves every site under a certificate of its own.
    opts.ignore_certificate_errors = o.proxy;
    let servo = ServoBuilder::default()
        .opts(opts)
        .preferences(prefs)
        .event_loop_waker(Box::new(waker.clone()))
        .build();
    let servo_ms = ms(started.elapsed());
    let idle = Mem::now();
    println!("- Servo started in {servo_ms:.0} ms: {}", idle.line());

    let filter = Filter::default();
    filter.set(!o.adverts);
    servo.set_delegate(Rc::new(filter.clone()));
    let limit = Limit {
        budget: RefCell::new(crate::budget::Budget::from_env()),
        options: &o,
        filter: &filter,
        servo: &servo,
        waker: &waker,
    };
    let mut open = Vec::new();
    for url in &o.urls {
        println!("\n## {url}\n");
        let rc = Rc::new(
            GpuContext::new(PhysicalSize::new(o.size.0, o.size.1)).map_err(|e| format!("no GL: {e:?}"))?,
        );
        let _ = rc.make_current();
        let watch = Rc::new(Watch { filter: filter.clone(), ..Default::default() });
        let opened = Instant::now();
        let view = WebViewBuilder::new(&servo, rc.clone()).url(url.clone()).delegate(watch.clone()).build();

        let mut paints: Vec<Duration> = Vec::new();
        // Servo's part of each paint, before waiting for the GPU.
        let cpu_paints: RefCell<Vec<Duration>> = RefCell::new(Vec::new());
        let mut seen = 0;
        let mut first_frame = None;
        let mut loaded = None;
        // Paint what's new; how long it took, if anything was.
        let mut paint = |view: &WebView, watch: &Watch| -> Option<Duration> {
            if watch.frames.get() == seen {
                return None;
            }
            seen = watch.frames.get();
            let _ = rc.make_current();
            let t = Instant::now();
            view.paint();
            let cpu = t.elapsed();
            rc.finish();
            rc.present();
            cpu_paints.borrow_mut().push(cpu);
            Some(t.elapsed())
        };
        let deadline = opened + Duration::from_secs(60);
        while loaded.is_none() && Instant::now() < deadline {
            limit.check(url, opened, "loading");
            waker.wait(Duration::from_millis(20));
            servo.spin_event_loop();
            if let Some(d) = paint(&view, &watch) {
                paints.push(d);
                first_frame.get_or_insert(opened.elapsed());
            }
            if watch.complete.get() {
                loaded = Some(opened.elapsed());
            }
            if let Some(why) = watch.crashed.borrow().as_ref() {
                return Err(format!("{url} crashed: {why}"));
            }
        }
        let ff = first_frame.map(ms).unwrap_or(f64::NAN);
        let ld = loaded.map(ms).unwrap_or(f64::NAN);
        println!("- first frame {ff:.0} ms, loaded {ld:.0} ms, {} frames by then", paints.len());
        let at_load = Mem::now();
        println!("- loaded: {}", at_load.line());

        // Let it run: images arrive, scripts finish, animations go on.
        let settle_from = Instant::now();
        let frames_before = paints.len();
        while settle_from.elapsed() < o.settle {
            limit.check(url, opened, "settling");
            waker.wait(Duration::from_millis(20));
            servo.spin_event_loop();
            if let Some(d) = paint(&view, &watch) {
                paints.push(d);
            }
        }
        let idle_frames = paints.len() - frames_before;
        let settled = Mem::now();
        println!(
            "- settled {:.1} s: {idle_frames} more frames ({:.1} fps idle): {}",
            o.settle.as_secs_f32(),
            idle_frames as f64 / o.settle.as_secs_f64(),
            settled.line()
        );

        // Scroll: a wheel event every 50 ms, each timed until its frame is painted.
        let mut to_frame: Vec<Duration> = Vec::new();
        let mut to_ready: Vec<Duration> = Vec::new();
        let mut scroll_paints: Vec<Duration> = Vec::new();
        let mut missed = 0;
        let at = WebViewPoint::Device(DevicePoint::new(o.size.0 as f32 / 2.0, o.size.1 as f32 / 2.0));
        for i in 0..o.scrolls {
            limit.check(url, opened, "scrolling");
            // Down for the first half, back up for the rest.
            let dy = if i < o.scrolls / 2 { -100.0 } else { 100.0 };
            let delta = WheelDelta { x: 0.0, y: dy, z: 0.0, mode: WheelMode::DeltaPixel };
            let sent = Instant::now();
            view.notify_input_event(InputEvent::Wheel(WheelEvent::new(delta, at, servo::Modifiers::empty())));
            let mut done = false;
            while sent.elapsed() < Duration::from_millis(50) {
                waker.wait(Duration::from_millis(2));
                servo.spin_event_loop();
                if let Some(d) = paint(&view, &watch) {
                    if !done {
                        to_frame.push(sent.elapsed());
                        if let Some(r) = watch.ready_at.get() {
                            to_ready.push(r.saturating_duration_since(sent));
                        }
                        done = true;
                    }
                    scroll_paints.push(d);
                }
            }
            if !done {
                missed += 1;
            }
        }
        println!(
            "- scroll: {} wheels, {} without a frame in 50 ms; wheel to frame p50 {:.1} ms, p90 {:.1} ms \
             (Servo ready p50 {:.1} ms); paint p50 {:.1} ms, p90 {:.1} ms, max {:.1} ms",
            o.scrolls,
            missed,
            percentile(&mut to_frame, 0.5),
            percentile(&mut to_frame, 0.9),
            percentile(&mut to_ready, 0.5),
            percentile(&mut scroll_paints, 0.5),
            percentile(&mut scroll_paints, 0.9),
            percentile(&mut scroll_paints, 1.0),
        );
        let mut cpu = cpu_paints.borrow().clone();
        println!(
            "- all paints: {} frames, p50 {:.1} ms, p90 {:.1} ms, max {:.1} ms (before the GPU wait: p50 {:.1} ms, p90 {:.1} ms)",
            paints.len() + scroll_paints.len(),
            percentile(&mut paints.iter().chain(&scroll_paints).copied().collect::<Vec<_>>(), 0.5),
            percentile(&mut paints.iter().chain(&scroll_paints).copied().collect::<Vec<_>>(), 0.9),
            percentile(&mut paints.iter().chain(&scroll_paints).copied().collect::<Vec<_>>(), 1.0),
            percentile(&mut cpu, 0.5),
            percentile(&mut cpu, 0.9),
        );
        let after = Mem::now();
        println!("- after scrolling: {}", after.line());
        if !o.adverts {
            println!("- {} requests for adverts and trackers blocked", filter.blocked());
        }
        let t = Instant::now();
        crate::malloc::trim();
        let trim_ms = ms(t.elapsed());
        let trimmed = Mem::now();
        println!("- trimmed while open in {trim_ms:.1} ms: {}", trimmed.line());
        if o.report {
            println!("- Servo's memory report:\n```\n{}\n```", memory_report(&servo, &waker));
        }
        if o.pictures {
            println!("- pictures:\n```\n{}\n```", pictures(&servo, &waker, &view));
        }
        if o.smaps {
            println!("- where the memory is:\n```\n{}\n```", smaps_top(15));
        }
        println!("- threads: {}", thread_names());
        // One line to grep for, for tools/metrics.ts.
        let mb = |kb: u64| kb as f64 / 1024.0;
        println!(
            "\nBENCH {}",
            serde_json::json!({
                "url": url.as_str(),
                "servo_start_ms": servo_ms,
                "first_frame_ms": ff,
                "load_ms": ld,
                "idle_fps": idle_frames as f64 / o.settle.as_secs_f64(),
                "wheel_to_frame_p50_ms": percentile(&mut to_frame, 0.5),
                "wheel_to_frame_p90_ms": percentile(&mut to_frame, 0.9),
                "wheel_to_ready_p50_ms": percentile(&mut to_ready, 0.5),
                "scroll_paint_p50_ms": percentile(&mut scroll_paints, 0.5),
                "scroll_paint_p90_ms": percentile(&mut scroll_paints, 0.9),
                "scroll_missed": missed,
                "rss_mb": after.rss_kb as f64 / 1024.0,
                "anon_mb": after.anon_kb as f64 / 1024.0,
                "peak_mb": after.hwm_kb as f64 / 1024.0,
                "threads": after.threads,
                "loaded": loaded.is_some(),
                "idle_rss_mb": mb(idle.rss_kb),
                "loaded_rss_mb": mb(at_load.rss_kb),
                "settled_rss_mb": mb(settled.rss_kb),
                "trimmed_rss_mb": mb(trimmed.rss_kb),
                "swap_mb": mb(after.swap_kb),
                "gpu_mb": mb(after.gpu_kb),
                "available_mb": mb(after.available_kb),
                "system_swap_mb": mb(after.system_swap_kb),
            })
        );
        if let Some(file) = &o.shot {
            let size = DeviceIntSize::new(o.size.0 as i32, o.size.1 as i32);
            let _ = rc.make_current();
            view.paint();
            let saved = rc
                .read_to_image(DeviceIntRect::from_origin_and_size(DeviceIntPoint::zero(), size))
                .ok_or("no pixels".to_owned())
                .and_then(|image| image.save(file).map_err(|e| e.to_string()));
            match saved {
                Ok(()) => println!("- picture in {file}"),
                Err(e) => println!("- no picture: {e}"),
            }
            rc.present();
        }
        if o.keep_open {
            view.hide();
            open.push((view, rc, watch));
            continue;
        }
        // The GPU context too, or its buffers would count as not given back.
        drop(view);
        drop(rc);
        // Let Servo take the page down.
        let closing = Instant::now();
        while closing.elapsed() < Duration::from_secs(2) {
            waker.wait(Duration::from_millis(20));
            servo.spin_event_loop();
        }
        println!("- 2 s after closing it: {}", Mem::now().line());
        crate::malloc::trim();
        println!("- then trimmed: {}", Mem::now().line());
        while closing.elapsed() < crate::gpu::TRIM_AFTER {
            waker.wait(Duration::from_millis(20));
            servo.spin_event_loop();
        }
        println!("- {:.0} s after closing it: {}", closing.elapsed().as_secs_f64(), Mem::now().line());
        crate::gpu::trim();
        println!("- then the GPU trimmed: {}", Mem::now().line());
    }
    if o.keep_open {
        println!("\n- {} pages open: {}", open.len(), Mem::now().line());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_read_for_the_process_and_the_system() {
        let status = "VmHWM:\t  300 kB\nVmRSS:\t  200 kB\nVmSwap:\t  40 kB\nThreads:\t7\n";
        let meminfo = "MemTotal: 2000 kB\nMemAvailable: 900 kB\nSwapTotal: 500 kB\nSwapFree: 380 kB\n";
        let m = Mem::parse(status, meminfo);
        assert_eq!((m.rss_kb, m.hwm_kb, m.swap_kb, m.threads), (200, 300, 40, 7));
        assert_eq!((m.available_kb, m.system_swap_kb), (900, 120));
        assert_eq!(Mem::parse("", "").system_swap_kb, 0, "no swap, or not Linux");
    }

    #[test]
    fn a_proxy_is_for_http_and_https_and_experimental_names_exist() {
        let args = ["--proxy", "http://127.0.0.1:8099", "--experimental", "about:blank"];
        let o = options(args.into_iter().map(String::from)).unwrap();
        assert!(o.proxy);
        let p = crate::prefs::preferences(&o.prefs).unwrap();
        assert_eq!(p.network_http_proxy_uri, "http://127.0.0.1:8099");
        assert_eq!(p.network_https_proxy_uri, "http://127.0.0.1:8099");
        assert!(p.dom_intersection_observer_enabled && !p.dom_webgpu_enabled);
    }
}
