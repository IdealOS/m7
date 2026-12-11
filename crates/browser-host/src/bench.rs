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
//! Options:
//!   --size WxH        the page's size in pixels (1280x800)
//!   --settle SECONDS  how long to let a page run after it loads (3)
//!   --scrolls N       wheel events of 100 pixels, 50 ms apart (40)
//!   --pref NAME=JSON  a Servo preference over browser-host's (repeatable)
//!   --smaps           list the mappings with the most resident memory at the end
//!   --profile         Servo's time profiler: where its threads spent the time, every 4 s
//!   --report          Servo's own memory report after scrolling (what about:memory shows)
//!   --wr-profiler PNG WebRender's profiler drawn over the page while scrolling; the
//!                     last frame saved as PNG (a page's number is put before .png)

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dpi::PhysicalSize;
use servo::{
    DevicePoint, InputEvent, LoadStatus, RenderingContext, ServoBuilder, WebView, WebViewBuilder,
    WebViewDelegate, WebViewPoint, WheelDelta, WheelEvent, WheelMode,
};
use url::Url;

use crate::Waker;
use crate::gl::GpuContext;

#[derive(Default)]
struct Watch {
    frames: Cell<u32>,
    /// When Servo last said a frame was ready.
    ready_at: Cell<Option<Instant>>,
    complete: Cell<bool>,
    crashed: RefCell<Option<String>>,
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
    wr_profiler: Option<String>,
    urls: Vec<Url>,
}

fn options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options {
        size: (1280, 800),
        settle: Duration::from_secs(3),
        scrolls: 40,
        prefs: Vec::new(),
        smaps: false,
        profile: false,
        report: false,
        wr_profiler: None,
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
            "--wr-profiler" => o.wr_profiler = Some(value()?),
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
    threads: u64,
}

impl Mem {
    fn now() -> Mem {
        let mut m = Mem::default();
        let Ok(status) = std::fs::read_to_string("/proc/self/status") else { return m };
        for line in status.lines() {
            let mut it = line.split_whitespace();
            let (Some(key), Some(v)) = (it.next(), it.next().and_then(|v| v.parse().ok())) else { continue };
            match key {
                "VmRSS:" => m.rss_kb = v,
                "VmHWM:" => m.hwm_kb = v,
                "RssAnon:" => m.anon_kb = v,
                "RssFile:" => m.file_kb = v,
                "RssShmem:" => m.shmem_kb = v,
                "Threads:" => m.threads = v,
                _ => {}
            }
        }
        m
    }

    fn line(&self) -> String {
        let mb = |kb: u64| kb as f64 / 1024.0;
        format!(
            "RSS {:.0} MB (anon {:.0}, file {:.0}, shmem {:.0}), peak {:.0} MB, {} threads",
            mb(self.rss_kb),
            mb(self.anon_kb),
            mb(self.file_kb),
            mb(self.shmem_kb),
            mb(self.hwm_kb),
            self.threads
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

/// Servo's memory report, the explicit sizes summed by the first parts of their
/// paths, biggest first.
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
    while got.lock().unwrap().is_none() && asked.elapsed() < Duration::from_secs(10) {
        waker.wait(Duration::from_millis(20));
        servo.spin_event_loop();
    }
    let Some(result) = got.lock().unwrap().take() else { return "no report in 10 s".into() };
    let mut sums: Vec<(String, usize)> = Vec::new();
    let mut add = |key: String, size: usize| match sums.iter_mut().find(|(k, _)| *k == key) {
        Some((_, s)) => *s += size,
        None => sums.push((key, size)),
    };
    for report in result.results.iter().flat_map(|r| &r.reports) {
        let explicit = !matches!(report.kind, ReportKind::NonExplicitSize);
        let depth = if report.path.first().is_some_and(|p| p.starts_with("url(")) { 2 } else { 3 };
        let key = report.path.iter().take(depth).cloned().collect::<Vec<_>>().join("/");
        add(if explicit { key } else { format!("({key})") }, report.size);
    }
    sums.sort_by_key(|s| std::cmp::Reverse(s.1));
    sums.iter()
        .filter(|(_, s)| *s >= 512 * 1024)
        .map(|(k, s)| format!("  {:>7.1} MB  {k}", *s as f64 / 1048576.0))
        .collect::<Vec<_>>()
        .join("\n")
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
    let servo = ServoBuilder::default()
        .opts(opts)
        .preferences(prefs)
        .event_loop_waker(Box::new(waker.clone()))
        .build();
    let servo_ms = ms(started.elapsed());
    println!("- Servo started in {servo_ms:.0} ms: {}", Mem::now().line());

    for (page, url) in o.urls.iter().enumerate() {
        println!("\n## {url}\n");
        let rc = Rc::new(
            GpuContext::new(PhysicalSize::new(o.size.0, o.size.1)).map_err(|e| format!("no GL: {e:?}"))?,
        );
        let _ = rc.make_current();
        let watch = Rc::new(Watch::default());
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
        println!("- loaded: {}", Mem::now().line());

        // Let it run: images arrive, scripts finish, animations go on.
        let settle_from = Instant::now();
        let frames_before = paints.len();
        while settle_from.elapsed() < o.settle {
            waker.wait(Duration::from_millis(20));
            servo.spin_event_loop();
            if let Some(d) = paint(&view, &watch) {
                paints.push(d);
            }
        }
        let idle_frames = paints.len() - frames_before;
        println!(
            "- settled {:.1} s: {idle_frames} more frames ({:.1} fps idle): {}",
            o.settle.as_secs_f32(),
            idle_frames as f64 / o.settle.as_secs_f64(),
            Mem::now().line()
        );

        // Scroll: a wheel event every 50 ms, each timed until its frame is painted.
        let mut to_frame: Vec<Duration> = Vec::new();
        let mut to_ready: Vec<Duration> = Vec::new();
        let mut scroll_paints: Vec<Duration> = Vec::new();
        let mut missed = 0;
        let at = WebViewPoint::Device(DevicePoint::new(o.size.0 as f32 / 2.0, o.size.1 as f32 / 2.0));
        if o.wr_profiler.is_some() {
            view.toggle_webrender_debugging(servo::WebRenderDebugOption::Profiler);
        }
        for i in 0..o.scrolls {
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
        if let Some(png) = &o.wr_profiler {
            let path = match o.urls.len() {
                1 => png.clone(),
                _ => png.replace(".png", &format!("-{}.png", page + 1)),
            };
            let _ = rc.make_current();
            let size = rc.size2d().to_i32();
            match rc.read_to_image(servo::DeviceIntRect::from_size(size)).map(|i| i.save(&path)) {
                Some(Ok(())) => println!("- WebRender's profiler: {path}"),
                Some(Err(e)) => println!("- WebRender's profiler: couldn't save {path}: {e}"),
                None => println!("- WebRender's profiler: couldn't read the frame back"),
            }
        }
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
        let t = Instant::now();
        crate::malloc::trim();
        println!("- trimmed while open in {:.1} ms: {}", ms(t.elapsed()), Mem::now().line());
        if o.report {
            println!("- Servo's memory report:\n```\n{}\n```", memory_report(&servo, &waker));
        }
        println!("- threads: {}", thread_names());
        // One line to grep for, for tools/metrics.ts.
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
            })
        );
        drop(view);
        // Let Servo take the page down.
        let closing = Instant::now();
        while closing.elapsed() < Duration::from_secs(2) {
            waker.wait(Duration::from_millis(20));
            servo.spin_event_loop();
        }
        println!("- 2 s after closing it: {}", Mem::now().line());
        crate::malloc::trim();
        println!("- then trimmed: {}", Mem::now().line());
    }
    if o.smaps {
        println!("\n## Where the memory is\n\n```\n{}\n```", smaps_top(15));
    }
    Ok(())
}
