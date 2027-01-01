//! `session`: the first process BusyBox init starts.
//!
//! It reads `/etc/moxon/session.conf`, starts each service, and restarts any that
//! exit, with exponential backoff. It also makes services' bus connections (see
//! `bus.rs`), and starts each app in a sandbox (see the `sandbox` crate): its own network
//! namespace unless it holds the `network` grant, Landlock and seccomp.
//! `MOXON_NO_SANDBOX=1` turns sandboxes off, for debugging only.
//!
//! Config format, one service per line, with optional `console` and `bus=` settings:
//!
//! ```text
//! log          /data/log/session.log
//! # name       restart   [console] [bus=ROLE]  command...
//! bus          always    bus=broker            /usr/bin/busd
//! shell        always    console               /bin/sh -l
//! compositor   always    bus=system            /usr/bin/compositor --backend kms
//! notes        always    bus=app:org.x.notes   /usr/bin/app-host notes
//! ```
//!
//! `log PATH` keeps everything session and its services print in PATH as well as
//! on the console (see `log.rs`). Each app prints into a pipe of its own, which
//! session copies there with the app's id before each line and keeps the newest
//! of, for `logs` (see `applog.rs`). A `console` service writes to the console
//! directly instead, as an interactive shell must. Without `log`, every service
//! writes to the console directly.
//!
//! `bus=broker` marks the broker, which gets session's own connection and is
//! started before the services that need it. `bus=system` and `bus=app:ID` services
//! get a connection session made and handed to the broker, with that trust. If the
//! broker exits, those services are stopped too (their connections died with it)
//! and restart as their `restart` setting says.
//!
//! Apps aren't in the config: `launch` requests on the bus (from trusted
//! connections, such as `osctl app install` or `app-host --install` at boot) start
//! `app-host --app ID` as a service with an `app:ID` connection. An app that
//! crashes is restarted like an `always` service; one that quits (its last window
//! closed, so app-host exits cleanly) stays stopped until it's launched again.
//! `stop` ends one and `apps` lists them (see
//! `protocol::session`). `MOXON_APP_HOST` overrides the app-host command.
//!
//! The apps with windows open start again after a restart (of session, the
//! compositor or the device), and the compositor puts their windows back: see
//! `windows.rs`. What was open is kept in `/data/session/windows.json` on a device,
//! or where a `windows PATH` line says; elsewhere, only while session runs.
//!
//! On SIGTERM it stops every service (SIGTERM, then SIGKILL after a grace period)
//! and exits, so init can respawn a fresh session without leaving old services
//! running. `tools/deploy-to-pi` relies on this.
//!
//! `shutdown` (the Apps menu's Shut Down) stops every service the same way, then,
//! if init started session (its parent is pid 1: a device), runs `poweroff`, which
//! has init unmount the disks and turn the device off. Otherwise (a Mac) it only
//! exits. `restart` (the Apps menu's Restart) is the same with `reboot`, after having
//! a PC's firmware start Moxon again rather than another system on it.

/// Log one line to stderr as `session: ...`, in a single write. Stderr is
/// unbuffered, so `eprintln!` with arguments can take several writes, and on the
/// shared serial console a service's own output then lands in the middle of the
/// line ("session: started " + a shell's warning + "shell (pid 245)"), which
/// tools/qemu-smoke.ts can't parse.
macro_rules! say {
    ($($arg:tt)*) => {{
        let line = format!("session: {}\n", format_args!($($arg)*));
        let _ = std::io::Write::write_all(&mut std::io::stderr(), line.as_bytes());
    }};
}

mod about;
mod applog;
mod bus;
mod killorder;
mod log;
mod open;
mod suspend;
mod users;
mod windows;

use std::os::unix::process::CommandExt;
use std::process::{Child, Command};

use protocol::bus::{BusError, Sender, code};
use protocol::perm::capability;
use protocol::session::{
    AppParams, AppsResult, InfoResult, LanguageParams, SuspendParams, TimeZoneParams, WindowLayout, method,
};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const DEFAULT_CONFIG: &str = "/etc/moxon/session.conf";
const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
/// A service that stays up this long is considered healthy again.
const HEALTHY_AFTER: Duration = Duration::from_secs(60);
/// Stop restarting a service that fails this many times in a row without becoming
/// healthy: a missing driver or a bad binary won't fix itself, and the restarts'
/// output would bury the console shell needed to find out why.
const GIVE_UP_AFTER: u32 = 5;
/// The service that shows apps' windows, by its name in the config.
const COMPOSITOR: &str = "compositor";
/// Where a device keeps what was open.
const WINDOWS_FILE: &str = "/data/session/windows.json";
/// An app that quit this soon before the compositor was seen to have exited quit
/// because its window went with it.
const QUIT_WITH_COMPOSITOR: Duration = Duration::from_secs(2);
/// How long services get to exit after SIGTERM before they are killed.
/// Interactive shells ignore SIGTERM, so the shell always takes this long.
const STOP_GRACE: Duration = Duration::from_secs(2);

static STOP: AtomicBool = AtomicBool::new(false);

/// Said once: services that have a user run as session's, since it isn't root.
static SAID_NOT_ROOT: AtomicBool = AtomicBool::new(false);

/// Whether init started session, so that it's running a device (and not on a Mac,
/// under `tools/hosted-session`): `start-session` execs session from init's
/// inittab, which makes init its parent.
fn started_by_init() -> bool {
    // SAFETY: getppid has no preconditions.
    unsafe { libc::getppid() == 1 }
}

extern "C" fn on_sigterm(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn install_sigterm_handler() {
    // SAFETY: the handler only stores to an atomic, which is async-signal-safe.
    unsafe { libc::signal(libc::SIGTERM, on_sigterm as *const () as libc::sighandler_t) };
}

#[derive(Debug, Clone, PartialEq)]
enum Restart {
    Always,
    Never,
    /// Only after a failure: launched apps, which quit cleanly when their last
    /// window closes.
    OnFailure,
}

#[derive(Debug, Clone, PartialEq)]
struct ServiceSpec {
    name: String,
    restart: Restart,
    /// Writes to the console itself, not through the log (an interactive shell).
    console: bool,
    bus: bus::Role,
    /// Who it runs as, and the folders that are its own ([`users`]).
    own: users::Own,
    argv: Vec<String>,
}

#[derive(Debug, PartialEq)]
struct Config {
    /// Where to keep a copy of everything printed, if anywhere.
    log: Option<std::path::PathBuf>,
    /// Where to keep which windows are open, if it says.
    windows: Option<std::path::PathBuf>,
    services: Vec<ServiceSpec>,
}

struct Service {
    spec: ServiceSpec,
    child: Option<Child>,
    /// Whether it has been started at least once (`never` services start once).
    launched: bool,
    started: Instant,
    backoff: Duration,
    next_start: Instant,
    /// Start again as soon as it exits, without backoff (a relaunched app).
    relaunch: bool,
    /// Forget it once it exits (a stopped app).
    removed: bool,
    /// Failures in a row since it was last healthy.
    failures: u32,
    /// Failed `GIVE_UP_AFTER` times in a row: not restarted until a `launch`
    /// request or a new session.
    given_up: bool,
    /// When it last exited.
    ended: Option<Instant>,
}

impl Service {
    fn new(spec: ServiceSpec, now: Instant) -> Service {
        Service {
            spec,
            child: None,
            launched: false,
            started: now,
            backoff: Duration::ZERO,
            next_start: now,
            relaunch: false,
            removed: false,
            failures: 0,
            given_up: false,
            ended: None,
        }
    }
}

/// What the name of a service that uninstalls an app begins with, before its id.
const UNINSTALL: &str = "uninstall ";

/// The command that runs one app, before `--app ID`.
fn app_host_command() -> Vec<String> {
    if let Ok(cmd) = std::env::var("MOXON_APP_HOST") {
        return cmd.split_whitespace().map(str::to_owned).collect();
    }
    // On the device, dev-exec prefers a freshly deployed binary in /opt/moxon.
    let dev_exec = "/usr/libexec/moxon/dev-exec";
    if std::path::Path::new(dev_exec).exists() {
        return vec![dev_exec.into(), "app-host".into()];
    }
    vec!["app-host".into()]
}

/// What a request to `session` should do.
#[derive(Debug, PartialEq)]
enum Action {
    /// Answered already; nothing to start or stop.
    None,
    /// Signal this running service's process to exit.
    Terminate(usize),
    /// Ask the compositor to bring running app `app`'s window forward for the
    /// app `asker`.
    Raise { app: String, asker: String },
    /// Stop everything and end session, then turn the device off if init
    /// started it (`shutdown`).
    ShutDown,
    /// The same, but start the device again (`restart`).
    Restart,
    /// Put the device to sleep, with a laptop's lid closed or not, and answer when it's
    /// awake again (`suspend`).
    Suspend(SuspendParams),
}

/// What follows once everything has stopped, on a device.
#[derive(Debug, Clone, Copy)]
enum Ending {
    PowerOff,
    Restart,
}

/// Have a PC's firmware start Moxon again, rather than another system that's first in
/// its boot order. `reboot` does this itself on the PC image, but a build of session on an
/// older image needs it here. It never holds a restart up: a problem is logged, and it
/// gets a few seconds.
fn boot_again() {
    if !std::path::Path::new("/sys/firmware/efi").is_dir() {
        return;
    }
    let dev = "/opt/moxon/bin/osctl";
    let osctl = if std::path::Path::new(dev).exists() { dev } else { "osctl" };
    match Command::new("timeout").args(["5", osctl, "boot", "again"]).output() {
        Ok(o) if o.status.success() => say!("{}", String::from_utf8_lossy(&o.stdout).trim()),
        Ok(o) => say!(
            "the firmware chooses what starts next: {} ({})",
            String::from_utf8_lossy(&o.stderr).trim(),
            o.status
        ),
        Err(e) => say!("the firmware chooses what starts next: {e}"),
    }
}

/// Apply request `method` with `params` from `from` to the services: add an app
/// service, mark one to relaunch or stop. Returns the answer and what to do.
fn apply_request(
    services: &mut Vec<Service>,
    from: Option<&Sender>,
    method: &str,
    params: Value,
    app_host: &[String],
    now: Instant,
) -> (Result<Value, BusError>, Action) {
    let refuse = |code: &str, message: String| (Err(BusError { code: code.into(), message }), Action::None);
    if method == method::INFO {
        let services = services.iter().filter(|s| s.child.is_some()).map(|s| s.spec.name.clone()).collect();
        return (Ok(serde_json::to_value(info(services)).expect("serializes")), Action::None);
    }
    if method == method::ABOUT {
        return (Ok(serde_json::to_value(about::about()).expect("serializes")), Action::None);
    }
    // Apps may not stop each other, nor start one again; system services and
    // tools may. An app (that may reach session at all, which the broker
    // checks: `service:session`) may only start an app that isn't running, or
    // have a running one's window brought forward, as Settings opens Database.
    let asker = match from {
        Some(Sender::App { app, .. }) => Some(app),
        _ => None,
    };
    // And Settings alone may have one uninstalled.
    let settings = asker.is_some_and(|a| a == protocol::session::SETTINGS_APP);
    if !matches!(from, Some(Sender::Service(_) | Sender::Conn(_)))
        && !(asker.is_some() && method == method::LAUNCH)
        && !(settings && method == method::UNINSTALL)
    {
        return refuse(code::PERMISSION_DENIED, "only system services and tools may manage apps".into());
    }
    let find = |services: &[Service], app: &str| {
        services.iter().position(|s| s.spec.bus == bus::Role::App(app.into()) && !s.removed)
    };
    match method {
        method::APPS => {
            let running = services
                .iter()
                .filter(|s| matches!(s.spec.bus, bus::Role::App(_)) && !s.removed && s.child.is_some())
                .map(|s| s.spec.name.clone())
                .collect();
            (Ok(serde_json::to_value(AppsResult { running }).expect("serializes")), Action::None)
        }
        method::LAUNCH | method::STOP => {
            let Ok(AppParams { app }) = serde_json::from_value::<AppParams>(params) else {
                return refuse(code::BAD_REQUEST, format!("{method} takes {{\"app\": \"<app id>\"}}"));
            };
            if bus::Role::parse(&format!("app:{app}")).is_err() || !valid_app_id(&app) {
                return refuse(code::BAD_REQUEST, format!("{app:?} is not an app id"));
            }
            let found = find(services, &app);
            match (method, found) {
                (method::LAUNCH, Some(i)) => {
                    // Never started again for an app: its window comes forward,
                    // if it has one yet and the compositor finds the asker on top.
                    if let Some(asker) = asker
                        && services[i].child.is_some()
                    {
                        return (Ok(Value::Null), Action::Raise { app, asker: asker.clone() });
                    }
                    let svc = &mut services[i];
                    svc.backoff = Duration::ZERO;
                    svc.next_start = now;
                    svc.failures = 0;
                    svc.given_up = false;
                    // An app that quit starts again.
                    svc.launched = false;
                    if svc.child.is_some() {
                        svc.relaunch = true;
                        (Ok(Value::Null), Action::Terminate(i))
                    } else {
                        (Ok(Value::Null), Action::None)
                    }
                }
                (method::LAUNCH, None) => {
                    let mut argv = app_host.to_vec();
                    argv.extend(["--app".into(), app.clone()]);
                    let spec = ServiceSpec {
                        name: app.clone(),
                        restart: Restart::OnFailure,
                        console: false,
                        bus: bus::Role::App(app),
                        own: Default::default(),
                        argv,
                    };
                    services.push(Service::new(spec, now));
                    (Ok(Value::Null), Action::None)
                }
                (_, Some(i)) => {
                    services[i].removed = true;
                    let running = services[i].child.is_some();
                    (Ok(Value::Null), if running { Action::Terminate(i) } else { Action::None })
                }
                (_, None) => refuse("not_found", format!("app {app} isn't running")),
            }
        }
        method::UNINSTALL => {
            let Ok(AppParams { app }) = serde_json::from_value::<AppParams>(params) else {
                return refuse(code::BAD_REQUEST, "uninstall takes {\"app\": \"<app id>\"}".into());
            };
            if bus::Role::parse(&format!("app:{app}")).is_err() || !valid_app_id(&app) {
                return refuse(code::BAD_REQUEST, format!("{app:?} is not an app id"));
            }
            if app == protocol::session::SETTINGS_APP {
                return refuse(code::BAD_REQUEST, "Settings can't be uninstalled".into());
            }
            // Stopped first, then removed by app-host, on a system connection:
            // session itself only starts and stops things. What it finds (an app
            // that came with the system stays) is in the log.
            let stop = match find(services, &app) {
                Some(i) => {
                    services[i].removed = true;
                    if services[i].child.is_some() { Action::Terminate(i) } else { Action::None }
                }
                None => Action::None,
            };
            let mut argv = app_host.to_vec();
            argv.extend(["--uninstall".into(), app.clone()]);
            let spec = ServiceSpec {
                name: format!("{UNINSTALL}{app}"),
                restart: Restart::Never,
                console: false,
                bus: bus::Role::System,
                own: Default::default(),
                argv,
            };
            services.push(Service::new(spec, now));
            (Ok(Value::Null), stop)
        }
        method::SHUTDOWN => (Ok(Value::Null), Action::ShutDown),
        method::RESTART => (Ok(Value::Null), Action::Restart),
        method::SUSPEND => {
            let params = if params.is_null() { json!({}) } else { params };
            let Ok(params) = serde_json::from_value::<SuspendParams>(params) else {
                return refuse(code::BAD_REQUEST, "suspend takes {\"lid_closed\": <true or false>}".into());
            };
            (Ok(Value::Null), Action::Suspend(params))
        }
        method::TIME_ZONE => {
            let Ok(TimeZoneParams { zone }) = serde_json::from_value::<TimeZoneParams>(params) else {
                return refuse(
                    code::BAD_REQUEST,
                    "time_zone takes {\"zone\": \"<IANA name>\" or null}".into(),
                );
            };
            if let Some(z) = &zone
                && !known_zone(std::path::Path::new(ZONEINFO), z)
            {
                return refuse(code::BAD_REQUEST, format!("{z:?} is not a time zone this device knows"));
            }
            say!(
                "processes started from now on run in {}",
                zone.as_deref().unwrap_or("the device's time zone")
            );
            *TIME_ZONE.lock().unwrap_or_else(|e| e.into_inner()) = zone;
            (Ok(Value::Null), Action::None)
        }
        method::LANGUAGE => {
            let Ok(LanguageParams { locale }) = serde_json::from_value::<LanguageParams>(params) else {
                return refuse(
                    code::BAD_REQUEST,
                    "language takes {\"locale\": \"<BCP 47 tag>\" or null}".into(),
                );
            };
            let lang = match locale.as_deref().map(posix_lang) {
                None => None,
                Some(Some(lang)) => Some(lang),
                Some(None) => {
                    return refuse(
                        code::BAD_REQUEST,
                        format!("{:?} is not a locale tag", locale.unwrap_or_default()),
                    );
                }
            };
            say!("processes started from now on use {}", locale.as_deref().unwrap_or("the default language"));
            *LANGUAGE.lock().unwrap_or_else(|e| e.into_inner()) = lang;
            (Ok(Value::Null), Action::None)
        }
        other => refuse(code::BAD_REQUEST, format!("session has no method {other:?}")),
    }
}

/// Do what opening documents needs: send session's requests, answer and stream
/// to apps, and start the app a document was opened in if it isn't running.
fn carry_out(
    link: &mut bus::Link,
    opens: &mut open::Opens,
    services: &mut Vec<Service>,
    app_host: &[String],
    mut todo: VecDeque<open::Do>,
) {
    while let Some(next) = todo.pop_front() {
        match next {
            open::Do::Call { job, to, method, params } => match link.call(to, method, params) {
                Ok(call) => opens.sent(call, job),
                Err(e) => todo.extend(opens.failed(job, format!("cannot reach {to}: {e}"))),
            },
            open::Do::Respond { id, result } => {
                if let Err(e) = link.respond(id, result) {
                    say!("cannot answer an open: {e}");
                }
            }
            open::Do::Part { id, data } => {
                if let Err(e) = link.part(id, data) {
                    say!("cannot send an opened document: {e}");
                }
            }
            open::Do::Launch(app) => {
                let running = services
                    .iter()
                    .any(|s| s.spec.bus == bus::Role::App(app.clone()) && !s.removed && s.child.is_some());
                if !running {
                    let me = Sender::Service(protocol::session::SERVICE.into());
                    let (answer, _) = apply_request(
                        services,
                        Some(&me),
                        method::LAUNCH,
                        json!({"app": app}),
                        app_host,
                        Instant::now(),
                    );
                    if let Err(e) = answer {
                        say!("cannot start {app} to open a document: {}", e.message);
                    }
                }
            }
        }
    }
}

/// About this device, for `info`.
fn info(services: Vec<String>) -> InfoResult {
    // SAFETY: uname fills in a zeroed struct of NUL-terminated strings.
    let (hostname, kernel, machine) = unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) == 0 {
            let s = |f: &[libc::c_char]| std::ffi::CStr::from_ptr(f.as_ptr()).to_string_lossy().into_owned();
            (s(&u.nodename), format!("{} {}", s(&u.sysname), s(&u.release)), s(&u.machine))
        } else {
            Default::default()
        }
    };
    // CLOCK_MONOTONIC counts from boot on Linux (not across suspend).
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime into a timespec.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    InfoResult {
        version: std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|text| release_version(&text))
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").into()),
        hostname,
        kernel,
        machine,
        uptime_secs: t.tv_sec as u64,
        services,
        model: model(),
        memory: memory(),
        disk: disk(),
    }
}

/// The version of a release image, from its `/etc/os-release`
/// (image/board/common/post-build.sh). None for any other system's file: a dev
/// image has Buildroot's.
fn release_version(os_release: &str) -> Option<String> {
    let value = |key: &str| {
        let line = os_release.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='))?;
        Some(line.trim_matches('"').to_owned())
    };
    if value("ID")? == "moxon" { value("VERSION_ID") } else { None }
}

/// The hardware's model: the device tree's on Linux (a Raspberry Pi's), the
/// `hw.model` sysctl on a Mac.
fn model() -> Option<String> {
    let text = if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/device-tree/model").ok()?
    } else {
        sysctl_string("hw.model")?
    };
    let text = text.trim_end_matches('\0').trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// All the memory there is and how much is free for more: from /proc/meminfo
/// (`MemTotal` and `MemAvailable`) on Linux. Only the total on a Mac (the
/// `hw.memsize` sysctl), where what's free takes more than a sysctl to tell.
fn memory() -> Option<protocol::session::Space> {
    if cfg!(target_os = "linux") {
        meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
    } else {
        let total = sysctl_u64("hw.memsize")?;
        Some(protocol::session::Space { total, free: 0 })
    }
}

/// `MemTotal` and `MemAvailable` from /proc/meminfo's text, in bytes.
fn meminfo(text: &str) -> Option<protocol::session::Space> {
    let field = |name: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
            .and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok())
            .map(|kb| kb * 1024)
    };
    Some(protocol::session::Space { total: field("MemTotal")?, free: field("MemAvailable").unwrap_or(0) })
}

/// The size of the disk documents are kept on, and what's free on it: /data on
/// a device, else the home directory's.
fn disk() -> Option<protocol::session::Space> {
    let path = if std::path::Path::new("/data").is_dir() {
        "/data".to_owned()
    } else {
        std::env::var("HOME").ok()?
    };
    let c = std::ffi::CString::new(path).ok()?;
    // SAFETY: statvfs fills in a zeroed struct for a NUL-terminated path.
    let st = unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut st) != 0 {
            return None;
        }
        st
    };
    let block = st.f_frsize;
    // The block counts are u32 on macOS and u64 on Linux: From takes either, and
    // is a no-op on Linux.
    #[allow(clippy::useless_conversion)]
    let (blocks, free) = (u64::from(st.f_blocks), u64::from(st.f_bavail));
    Some(protocol::session::Space { total: blocks * block, free: free * block })
}

#[cfg(target_os = "macos")]
fn sysctl_raw(name: &str) -> Option<Vec<u8>> {
    let c = std::ffi::CString::new(name).ok()?;
    let mut len: libc::size_t = 0;
    // SAFETY: the first call only asks for the length; the second fills a buffer that long.
    unsafe {
        if libc::sysctlbyname(c.as_ptr(), std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        let mut buf = vec![0u8; len];
        if libc::sysctlbyname(c.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) != 0 {
            return None;
        }
        buf.truncate(len);
        Some(buf)
    }
}

#[cfg(not(target_os = "macos"))]
fn sysctl_raw(_name: &str) -> Option<Vec<u8>> {
    None
}

fn sysctl_string(name: &str) -> Option<String> {
    Some(String::from_utf8_lossy(&sysctl_raw(name)?).into_owned())
}

fn sysctl_u64(name: &str) -> Option<u64> {
    Some(u64::from_ne_bytes(sysctl_raw(name)?.get(..8)?.try_into().ok()?))
}

/// Where the time zones are, by IANA name.
const ZONEINFO: &str = "/usr/share/zoneinfo";

/// The time zone the processes session starts run in, as `TZ` (the `time.zone`
/// setting's, which the compositor passes on); the device's own while `None`.
static TIME_ZONE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The `LANG` the processes session starts get (the `language.locale` setting's,
/// as [`posix_lang`] spells it, which the compositor passes on); session's own while `None`.
static LANGUAGE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// A BCP 47 tag (`de-DE`, `zh-Hant-TW`) as a POSIX locale for `LANG`
/// (`de_DE.UTF-8`, `zh_Hant_TW.UTF-8`), or `None` if it isn't shaped like one:
/// a language of 2 or 3 letters, then subtags of 1 to 8 letters or digits.
fn posix_lang(tag: &str) -> Option<String> {
    let mut parts = tag.split('-');
    let language = parts.next()?;
    let ok = tag.len() <= 35
        && (2..=3).contains(&language.len())
        && language.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
    ok.then(|| format!("{}.UTF-8", tag.replace('-', "_")))
}

/// Whether `name` is a time zone in `zoneinfo`: a relative path of plain names
/// (letters, digits, `_`, `-`, `+`), such as `America/Los_Angeles`, to a file.
fn known_zone(zoneinfo: &std::path::Path, name: &str) -> bool {
    name.len() <= 64
        && name.split('/').all(|part| {
            !part.is_empty()
                && !part.starts_with(['.', '-'])
                && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
        })
        && zoneinfo.join(name).is_file()
}

/// Reverse-DNS app ids, as the broker checks them.
fn valid_app_id(id: &str) -> bool {
    id.split('.').count() >= 2
        && id.split('.').all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn parse_config(text: &str) -> Result<Config, String> {
    let mut specs = Vec::new();
    let (mut log, mut windows) = (None, None);
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let mut words = line.split_whitespace();
        if let Some(rest) = line.strip_prefix("log").filter(|r| r.starts_with(char::is_whitespace)) {
            let path = rest.trim();
            if !path.starts_with('/') || path.contains(char::is_whitespace) {
                return Err(format!("line {}: expected `log /absolute/path`", n + 1));
            }
            if log.replace(std::path::PathBuf::from(path)).is_some() {
                return Err(format!("line {}: only one log", n + 1));
            }
            continue;
        }
        // A path: a service may be called windows.
        if let Some(path) = line.strip_prefix("windows").map(str::trim).filter(|p| p.starts_with('/')) {
            if path.contains(char::is_whitespace) || windows.is_some() {
                return Err(format!("line {}: expected one `windows /absolute/path`", n + 1));
            }
            windows = Some(std::path::PathBuf::from(path));
            continue;
        }
        let (Some(name), Some(restart)) = (words.next(), words.next()) else {
            return Err(format!("line {}: expected `name restart command...`", n + 1));
        };
        let restart = match restart {
            "always" => Restart::Always,
            "never" => Restart::Never,
            other => return Err(format!("line {}: restart must be always or never, not {other}", n + 1)),
        };
        let mut words = words.peekable();
        let mut console = false;
        let mut role = bus::Role::None;
        let mut own = users::Own::default();
        loop {
            match words.peek() {
                Some(&"console") => console = true,
                Some(w) if own.take(w).map_err(|e| format!("line {}: {e}", n + 1))? => {}
                Some(w) if w.starts_with("bus=") => {
                    role = bus::Role::parse(&w["bus=".len()..]).map_err(|e| format!("line {}: {e}", n + 1))?
                }
                _ => break,
            }
            words.next();
        }
        let argv: Vec<String> = words.map(str::to_owned).collect();
        if argv.is_empty() {
            return Err(format!("line {}: missing command", n + 1));
        }
        if specs.iter().any(|s: &ServiceSpec| s.name == name) {
            return Err(format!("line {}: duplicate service {name}", n + 1));
        }
        if role == bus::Role::Broker && specs.iter().any(|s: &ServiceSpec| s.bus == bus::Role::Broker) {
            return Err(format!("line {}: only one service can be bus=broker", n + 1));
        }
        own.check().map_err(|e| format!("line {}: {e}", n + 1))?;
        specs.push(ServiceSpec { name: name.to_owned(), restart, console, bus: role, own, argv });
    }
    Ok(Config { log, windows, services: specs })
}

/// Next backoff after a crash: reset if the service had been healthy, else double.
fn next_backoff(current: Duration, ran_for: Duration) -> Duration {
    if ran_for >= HEALTHY_AFTER { MIN_BACKOFF } else { (current * 2).clamp(MIN_BACKOFF, MAX_BACKOFF) }
}

impl Service {
    /// Start the service, with its bus connection if it has one. Starting the
    /// broker replaces `link`.
    fn start(&mut self, link: &mut Option<bus::Link>, log: Option<&log::Log>, logs: &applog::Shared) {
        let mut new_link = None;
        let inherit = match &self.spec.bus {
            bus::Role::None => None,
            bus::Role::Broker => match bus::Link::new() {
                Ok((l, inherit)) => {
                    new_link = Some(l);
                    Some(inherit)
                }
                Err(e) => {
                    say!("cannot make busd's connection: {e}");
                    None
                }
            },
            role => match link.as_mut().map(|l| l.connection_for(&self.spec.name, role)) {
                Some(Ok(inherit)) => Some(inherit),
                Some(Err(e)) => {
                    say!("cannot make {}'s bus connection: {e}", self.spec.name);
                    None
                }
                None => {
                    say!("starting {} without a bus connection: busd isn't running", self.spec.name);
                    None
                }
            },
        };
        let mut cmd = Command::new(&self.spec.argv[0]);
        cmd.args(&self.spec.argv[1..]);
        if let Some(user) = self.spec.own.user {
            // SAFETY: geteuid(2) takes nothing and can't fail.
            if unsafe { libc::geteuid() } == 0 {
                for problem in self.spec.own.prepare() {
                    say!("{}: couldn't give it its folder {problem}", self.spec.name);
                }
                self.spec.own.apply(&mut cmd);
            } else if !SAID_NOT_ROOT.swap(true, Ordering::Relaxed) {
                say!("{} runs as session's user, not user {user}: session isn't root", self.spec.name);
            }
        }
        if let Some(zone) = TIME_ZONE.lock().unwrap_or_else(|e| e.into_inner()).as_deref() {
            cmd.env("TZ", zone);
        }
        if let Some(lang) = LANGUAGE.lock().unwrap_or_else(|e| e.into_inner()).as_deref() {
            // These would win over LANG.
            cmd.env("LANG", lang).env_remove("LC_ALL").env_remove("LC_MESSAGES");
        }
        // Everything else inherits session's stdout and stderr: the log's pipe.
        if self.spec.console
            && let Some(log) = log
        {
            match (log.console(), log.console()) {
                (Ok(out), Ok(err)) => {
                    cmd.stdout(out).stderr(err);
                }
                (Err(e), _) | (_, Err(e)) => say!("{}: no console of its own: {e}", self.spec.name),
            }
        }
        // An app prints into a pipe of its own, for its logs.
        if let bus::Role::App(app) = &self.spec.bus {
            match app_output(app, logs) {
                Ok((out, err)) => {
                    cmd.stdout(out).stderr(err);
                }
                Err(e) => say!("{}: no logs of its own, printing to session's: {e}", self.spec.name),
            }
        }
        let sandbox = match &self.spec.bus {
            bus::Role::App(app) if std::env::var_os("MOXON_NO_SANDBOX").is_none() => {
                let network = link.as_ref().is_some_and(|l| l.has_network(app));
                let dir = sandbox::runtime_dir(app);
                let spec =
                    sandbox::Spec::for_app(std::path::Path::new(&self.spec.argv[0]), dir.clone(), network)
                        .as_user(sandbox::app_user(app));
                match sandbox::Sandbox::prepare(&spec) {
                    Ok(s) if !s.limits_files() && cfg!(target_os = "linux") => {
                        // Without Landlock an app could read every file on the
                        // device, so it doesn't start. MOXON_NO_SANDBOX is the
                        // way to run apps on such a kernel, knowingly.
                        say!(
                            "not starting {}: this kernel has no Landlock, so its sandbox would have no file limits (MOXON_NO_SANDBOX=1 runs apps without sandboxes)",
                            self.spec.name
                        );
                        self.schedule_restart(Duration::ZERO);
                        return;
                    }
                    Ok(s) => {
                        cmd.current_dir(&dir)
                            .env("HOME", &dir)
                            .env("TMPDIR", &dir)
                            .env("MOXON_APP_DIR", &dir);
                        Some(s)
                    }
                    Err(e) => {
                        say!("cannot make {}'s sandbox: {e}", self.spec.name);
                        self.schedule_restart(Duration::ZERO);
                        return;
                    }
                }
            }
            bus::Role::App(_) => {
                say!("starting {} without a sandbox (MOXON_NO_SANDBOX)", self.spec.name);
                None
            }
            _ => None,
        };
        let fd = inherit.as_ref().map(|inherit| {
            cmd.env(inherit.env, inherit.raw().to_string());
            cmd.env(inherit.old_env(), inherit.raw().to_string());
            inherit.raw()
        });
        if fd.is_some() || sandbox.is_some() {
            // SAFETY: the closure runs in the child between fork and exec and only
            // makes system calls (fcntl, and the sandbox's), which are
            // async-signal-safe.
            unsafe {
                cmd.pre_exec(move || {
                    // Descriptors are created close-on-exec; let this one through.
                    if let Some(fd) = fd
                        && libc::fcntl(fd, libc::F_SETFD, 0) == -1
                    {
                        return Err(std::io::Error::last_os_error());
                    }
                    if let Some(s) = &sandbox {
                        s.enter()?;
                    }
                    Ok(())
                });
            }
        }
        // Our copy of the child's end closes when `inherit` drops after the spawn.
        let app = match &self.spec.bus {
            bus::Role::App(app) => Some(app.as_str()),
            _ => None,
        };
        match spawn_noted(logs, app, || cmd.spawn()) {
            Ok(child) => {
                say!("started {} (pid {})", self.spec.name, child.id());
                killorder::apply(child.id(), killorder::score(&self.spec.name, &self.spec.bus));
                self.child = Some(child);
                self.started = Instant::now();
                if new_link.is_some() {
                    *link = new_link;
                }
            }
            Err(e) => {
                say!("cannot start {}: {e}", self.spec.name);
                self.schedule_restart(Duration::ZERO);
            }
        }
    }

    /// After a failure (`ran_for` is how long it was up): schedule the next start
    /// with backoff, or give up once it has failed `GIVE_UP_AFTER` times in a row.
    /// What to do once the service has exited (`success`: with status 0).
    fn exited(&mut self, success: bool, ran_for: Duration) {
        if self.relaunch {
            self.relaunch = false;
            self.next_start = Instant::now();
        } else if self.removed {
        } else if self.spec.restart == Restart::Always {
            self.schedule_restart(ran_for);
        } else if self.spec.restart == Restart::OnFailure && !success {
            self.schedule_restart(ran_for);
            // Started again once the backoff is over.
            self.launched = false;
        }
    }

    fn schedule_restart(&mut self, ran_for: Duration) {
        self.failures = if ran_for >= HEALTHY_AFTER { 1 } else { self.failures + 1 };
        if self.failures >= GIVE_UP_AFTER {
            self.given_up = true;
            say!(
                "{} failed {} times in a row; not restarting it. To try again: kill $(pidof session)",
                self.spec.name,
                self.failures
            );
            return;
        }
        self.backoff = next_backoff(self.backoff, ran_for);
        self.next_start = Instant::now() + self.backoff;
    }

    /// Add session's note about this app to its logs.
    fn note(&self, logs: &applog::Shared, text: String) {
        if let bus::Role::App(app) = &self.spec.bus {
            applog::lock(logs).push(app, protocol::session::LogLevel::Session, text, applog::now_ms());
        }
    }

    fn running(&mut self) -> bool {
        self.child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)))
    }
}

/// Start a process with `spawn` and, for app `app`, add "started (pid N)" to its
/// logs. The app may print the moment it runs, and the thread reading its pipe
/// would keep that before the note if the note came after the spawn, so the
/// logs stay locked from before the spawn until the note is in.
fn spawn_noted(
    logs: &applog::Shared,
    app: Option<&str>,
    spawn: impl FnOnce() -> std::io::Result<std::process::Child>,
) -> std::io::Result<std::process::Child> {
    let Some(app) = app else { return spawn() };
    let mut store = applog::lock(logs);
    let child = spawn()?;
    let text = format!("started (pid {})", child.id());
    store.push(app, protocol::session::LogLevel::Session, text, applog::now_ms());
    Ok(child)
}

/// A pipe for app `app` to print into, as its stdout and stderr, with a thread
/// keeping what it prints in `logs`. The thread ends once the app (and anything
/// it started) has closed the pipe; if the app doesn't start, that's when the
/// command holding the other ends drops.
fn app_output(
    app: &str,
    logs: &applog::Shared,
) -> std::io::Result<(std::process::Stdio, std::process::Stdio)> {
    let (read, write) = std::io::pipe()?;
    let write2 = write.try_clone()?;
    applog::spawn_reader(app.to_owned(), read, logs.clone())?;
    Ok((write.into(), write2.into()))
}

/// The compositor exited, and every app's window with it. The apps still running,
/// and those that quit for want of a window, start again with the next one, except
/// the ones in `drop`, which are closed.
fn restart_apps(services: &mut [Service], drop: &[String], now: Instant) {
    for svc in services.iter_mut().filter(|s| !s.removed) {
        let bus::Role::App(app) = &svc.spec.bus else { continue };
        let running = svc.child.as_ref();
        if drop.contains(app) {
            svc.removed = true;
        } else if running.is_some() {
            svc.relaunch = true;
            svc.launched = false;
        } else if svc.ended.is_some_and(|t| now.duration_since(t) < QUIT_WITH_COMPOSITOR) {
            svc.launched = false;
            svc.next_start = now;
        }
        if let Some(child) = running {
            // SAFETY: plain kill(2) on a pid we spawned and have not yet reaped.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        }
    }
}

/// Whether apps can start: the compositor, if there is one, is up and has said
/// where their windows go.
fn compositor_ready(services: &[Service], keeper: &windows::Keeper) -> bool {
    services
        .iter()
        .find(|s| s.spec.name == COMPOSITOR)
        .is_none_or(|s| keeper.ready(s.child.is_some().then(|| s.started.elapsed())))
}

/// Whether the services that run once, such as installing the bundled apps, are
/// done: an app started before that would run as it was, or start twice.
fn set_up(services: &[Service]) -> bool {
    services
        .iter()
        .filter(|s| s.spec.restart == Restart::Never && !s.spec.console && s.spec.name != COMPOSITOR)
        .all(|s| s.launched && s.child.is_none())
}

/// The compositor's `windows` and `saved_windows`.
fn windows_request(
    keeper: &mut windows::Keeper,
    from: Option<&Sender>,
    method: &str,
    params: Value,
) -> Result<Value, BusError> {
    let refuse = |code: &str, message: String| Err(BusError { code: code.into(), message });
    if !matches!(from, Some(Sender::Service(s)) if s == protocol::scene::SERVICE) {
        return refuse(code::PERMISSION_DENIED, format!("only the compositor may ask for {method}"));
    }
    if method == method::SAVED_WINDOWS {
        return Ok(json!(keeper.asked()));
    }
    match serde_json::from_value::<WindowLayout>(params) {
        Ok(layout) => {
            keeper.report(layout, Instant::now());
            Ok(Value::Null)
        }
        Err(e) => refuse(code::BAD_REQUEST, format!("windows: {e}")),
    }
}

/// `kept`: what the asking app's windows kept before the restart.
fn kept_request(keeper: &mut windows::Keeper, from: Option<&Sender>) -> Result<Value, BusError> {
    let Some(Sender::App { app, .. }) = from else {
        let message = "only an app's windows keep anything".to_owned();
        return Err(BusError { code: code::PERMISSION_DENIED.into(), message });
    };
    Ok(json!(protocol::session::KeptResult { windows: keeper.take_kept(app) }))
}

/// Ask every running service to exit, wait up to `STOP_GRACE`, then kill the rest.
fn stop_all(services: &mut [Service]) {
    for svc in services.iter_mut() {
        if let Some(child) = &svc.child {
            // SAFETY: plain kill(2) on a pid we spawned and have not yet reaped.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        }
    }
    let deadline = Instant::now() + STOP_GRACE;
    while Instant::now() < deadline && services.iter_mut().any(Service::running) {
        std::thread::sleep(Duration::from_millis(50));
    }
    for svc in services.iter_mut() {
        if let Some(mut child) = svc.child.take() {
            if matches!(child.try_wait(), Ok(None)) {
                say!("killing {}", svc.spec.name);
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

/// The broker exited, and every connection it held died with it: stop the services
/// that had one, so they restart (with new connections) as their config says.
fn stop_bus_services(services: &mut [Service]) {
    for svc in services.iter_mut().filter(|s| s.spec.bus.adopted()) {
        if let Some(child) = &svc.child {
            say!("stopping {}: its bus connection closed with busd", svc.spec.name);
            // SAFETY: plain kill(2) on a pid we spawned and have not yet reaped.
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
        }
    }
}

fn main() {
    if std::env::args().nth(1).as_deref() == Some(drive_guard::ARGUMENT) {
        let compositor = std::env::args().nth(2).and_then(|pid| pid.parse().ok()).filter(|&pid| pid > 1);
        return drive_guard::run(compositor, std::env::args().skip(3).collect());
    }
    let path = std::env::args().nth(1).unwrap_or_else(|| DEFAULT_CONFIG.to_owned());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        say!("cannot read {path}: {e}; falling back to a shell");
        "shell always /bin/sh -l\n".to_owned()
    });
    let config = parse_config(&text).unwrap_or_else(|e| {
        say!("{path}: {e}");
        std::process::exit(1);
    });
    // When memory runs out, session goes last (see killorder).
    killorder::apply(std::process::id(), killorder::SESSION);
    // And the kernel stops a program rather than let the desktop thrash. Only on a
    // device: a developer's machine keeps its own settings.
    if started_by_init() {
        match killorder::keep_working_memory(std::path::Path::new(killorder::WORKING_MEMORY_FILE)) {
            Ok(Some(was)) => say!(
                "memory in use is now kept for {} ms (it was {was}): a program is stopped before the desktop thrashes",
                killorder::WORKING_MEMORY_MS
            ),
            Ok(None) => {}
            Err(e) => {
                say!("memory in use isn't protected, so running out of memory can freeze the desktop: {e}")
            }
        }
    }
    let specs = config.services;
    let device = (started_by_init() && std::path::Path::new("/data").is_dir()).then(|| WINDOWS_FILE.into());
    let mut keeper = windows::Keeper::load(config.windows.or(device));
    let log = config.log.and_then(|path| match log::Log::start(&path) {
        Ok(log) => {
            say!("logging to {}", path.display());
            Some(log)
        }
        Err(e) => {
            say!("cannot log to {}: {e}; the console only", path.display());
            None
        }
    });

    install_sigterm_handler();
    let now = Instant::now();
    let mut services: Vec<Service> = specs.into_iter().map(|spec| Service::new(spec, now)).collect();
    let app_host = app_host_command();

    // session's connection to the broker, while the broker runs.
    let mut link: Option<bus::Link> = None;
    // Documents being opened in apps, and the apps listening for them.
    let mut opens = open::Opens::default();
    // What each app printed, and the `logs` streams following it.
    let logs = applog::Shared::default();
    let mut followers = applog::Followers::default();
    // The broker comes first, so the services after it can get connections.
    services.sort_by_key(|s| s.spec.bus != bus::Role::Broker);
    let has_broker = services.iter().any(|s| s.spec.bus == bus::Role::Broker);

    // Set by a `shutdown` or `restart` request: stop as for SIGTERM, then turn the
    // device off, or start it again.
    let mut ending: Option<Ending> = None;
    let mut suspend = suspend::Suspend::new(started_by_init());
    // A polling loop is enough for a handful of services.
    loop {
        if ending.is_some() || STOP.load(Ordering::Relaxed) {
            let why = match ending {
                Some(Ending::PowerOff) => "shutting down",
                Some(Ending::Restart) => "restarting",
                None => "SIGTERM",
            };
            say!("{why}, stopping services");
            keeper.stopping(services.iter_mut().any(|s| s.spec.name == COMPOSITOR && s.running()));
            stop_all(&mut services);
            // Before the log closes, so that it says how this went.
            if matches!(ending, Some(Ending::Restart)) && started_by_init() {
                boot_again();
            }
            if let Some(log) = log {
                log.finish();
            }
            if let Some(ending) = ending.filter(|_| started_by_init()) {
                // BusyBox's poweroff and reboot signal init, which runs the inittab's
                // shutdown lines (unmounting the disks), then turns the power off or
                // starts again. They return at once, before init respawns session.
                let command = match ending {
                    Ending::PowerOff => "poweroff",
                    Ending::Restart => "reboot",
                };
                say!("running {command}");
                if let Err(e) = Command::new(command).status() {
                    say!("cannot run {command}: {e}");
                }
            }
            return;
        }
        if link.as_mut().is_some_and(|l| !l.poll()) {
            link = None;
            // Every app's stream went with the broker.
            opens = open::Opens::default();
            followers.clear();
        }
        if let Some(l) = link.as_mut() {
            let mut todo = VecDeque::new();
            for (call, answer) in l.take_replies() {
                todo.extend(opens.reply(call, answer));
            }
            for id in l.take_cancelled() {
                opens.cancelled(id);
                followers.cancelled(id);
            }
            for req in l.take_requests() {
                if req.method == method::OPEN {
                    todo.extend(opens.open(req.id, req.from.as_ref(), req.params));
                    continue;
                }
                if req.method == method::OPEN_URL {
                    todo.extend(opens.open_url(req.id, req.from.as_ref(), req.params));
                    continue;
                }
                if req.method == method::OPENS {
                    todo.extend(opens.listen(req.id, req.from.as_ref(), req.stream));
                    continue;
                }
                if matches!(req.method.as_str(), method::WINDOWS | method::SAVED_WINDOWS) {
                    let answer = windows_request(&mut keeper, req.from.as_ref(), &req.method, req.params);
                    if let Err(e) = l.respond(req.id, answer) {
                        say!("cannot answer {}: {e}", req.method);
                    }
                    continue;
                }
                if req.method == method::KEPT {
                    let answer = kept_request(&mut keeper, req.from.as_ref());
                    if let Err(e) = l.respond(req.id, answer) {
                        say!("cannot answer kept: {e}");
                    }
                    continue;
                }
                if req.method == method::LOGS {
                    let inspects = |app: &str| l.has(app, capability::INSPECT_LOGS);
                    let answer = followers.request(
                        &applog::lock(&logs),
                        req.id,
                        req.from.as_ref(),
                        req.params,
                        req.stream,
                        &inspects,
                    );
                    let sent = match answer {
                        applog::Answer::Respond(result) => l.respond(req.id, result),
                        applog::Answer::Part(data) => l.part(req.id, data),
                    };
                    if let Err(e) = sent {
                        say!("cannot answer logs: {e}");
                    }
                    continue;
                }
                let (mut answer, action) = apply_request(
                    &mut services,
                    req.from.as_ref(),
                    &req.method,
                    req.params,
                    &app_host,
                    Instant::now(),
                );
                match action {
                    Action::ShutDown => ending = Some(Ending::PowerOff),
                    Action::Restart => ending = Some(Ending::Restart),
                    _ => {}
                }
                if let Action::Suspend(params) = &action {
                    suspend.compositor = services
                        .iter()
                        .find(|s| s.spec.name == COMPOSITOR)
                        .and_then(|s| Some(s.child.as_ref()?.id()));
                    // Nothing else is done meanwhile: everything is asleep.
                    answer = match suspend.sleep(std::path::Path::new("/"), params) {
                        Ok(slept) => Ok(json!(slept)),
                        Err(message) => Err(BusError { code: "unavailable".into(), message }),
                    };
                }
                if let Action::Terminate(i) = action
                    && let Some(child) = &services[i].child
                {
                    // SAFETY: plain kill(2) on a pid we spawned and have not yet reaped.
                    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                }
                if let Action::Raise { app, asker } = action {
                    let params = json!(protocol::scene::RaiseAppParams { app, asker });
                    // Its answer, whether the window was raised, changes nothing here.
                    if let Err(e) =
                        l.call(protocol::scene::SERVICE, protocol::scene::method::RAISE_APP, params)
                    {
                        say!("cannot ask the compositor to raise an app: {e}");
                    }
                }
                if let Err(e) = &answer {
                    say!("refused {} from {:?}: {}", req.method, req.from, e.message);
                }
                if let Err(e) = l.respond(req.id, answer) {
                    say!("cannot answer {}: {e}", req.method);
                }
            }
            carry_out(l, &mut opens, &mut services, &app_host, todo);
            let inspects = |app: &str| l.has(app, capability::INSPECT_LOGS);
            let out = followers.poll(&applog::lock(&logs), &inspects);
            for out in out {
                let sent = match out {
                    applog::Out::Part(id, data) => l.part(id, data),
                    applog::Out::End(id, e) => l.respond(id, Err(e)),
                };
                if let Err(e) = sent {
                    say!("cannot send logs: {e}");
                }
            }
        }
        keeper.tick(Instant::now());
        let ready = compositor_ready(&services, &keeper);
        for app in keeper.take_apps(ready && link.is_some() && set_up(&services), Instant::now()) {
            // One that starts at boot, or with the new compositor, is on its way.
            if services.iter().any(|s| {
                s.spec.bus == bus::Role::App(app.clone()) && !s.removed && (s.child.is_some() || !s.launched)
            }) {
                continue;
            }
            say!("opening {app} again, as it was before the restart");
            let me = Sender::Service(protocol::session::SERVICE.into());
            let params = json!({"app": app});
            let (answer, _) =
                apply_request(&mut services, Some(&me), method::LAUNCH, params, &app_host, Instant::now());
            if let Err(e) = answer {
                say!("cannot open {app} again: {}", e.message);
            }
        }
        let mut broker_gone = false;
        let mut compositor_gone = false;
        for svc in &mut services {
            if let Some(child) = &mut svc.child {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let ran_for = svc.started.elapsed();
                        say!("{} exited ({status}) after {ran_for:?}", svc.spec.name);
                        svc.note(&logs, format!("exited ({status}) after {:.1}s", ran_for.as_secs_f64()));
                        svc.child = None;
                        svc.ended = Some(Instant::now());
                        svc.exited(status.success(), ran_for);
                        if svc.spec.bus == bus::Role::Broker {
                            broker_gone = true;
                        }
                        compositor_gone |= svc.spec.name == COMPOSITOR;
                    }
                    Ok(None) => {}
                    Err(e) => say!("wait {}: {e}", svc.spec.name),
                }
            } else if Instant::now() >= svc.next_start
                && !svc.removed
                && !svc.given_up
                && (svc.spec.restart == Restart::Always || !svc.launched)
                // A bus service waits while the broker is down, rather than start
                // without the connection it needs.
                && !(svc.spec.bus.adopted() && has_broker && link.is_none())
                // And an app for the compositor, which its windows need.
                && (ready || !matches!(svc.spec.bus, bus::Role::App(_)))
            {
                svc.start(&mut link, log.as_ref(), &logs);
                svc.launched = true;
            }
        }
        if compositor_gone {
            let drop = keeper.compositor_gone().err().unwrap_or_default();
            restart_apps(&mut services, &drop, Instant::now());
        }
        if broker_gone {
            link = None;
            stop_bus_services(&mut services);
        }
        services.retain(|s| !(s.removed && s.child.is_none()));
        // An uninstall runs once, and is then forgotten.
        services.retain(|s| !(s.spec.name.starts_with(UNINSTALL) && s.launched && s.child.is_none()));
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_zones_are_plain_names_of_zoneinfo_files() {
        let dir = std::env::temp_dir().join(format!("session-zones-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("America")).unwrap();
        std::fs::write(dir.join("America/Los_Angeles"), b"TZif").unwrap();
        std::fs::write(dir.join("Etc+1"), b"TZif").unwrap();
        assert!(known_zone(&dir, "America/Los_Angeles"));
        assert!(known_zone(&dir, "Etc+1"));
        assert!(!known_zone(&dir, "America"), "a folder");
        assert!(!known_zone(&dir, "Europe/Paris"), "not there");
        for bad in
            ["", "/etc/passwd", "America/../America/Los_Angeles", "America//Los_Angeles", ".hidden", "a b"]
        {
            assert!(!known_zone(&dir, bad), "{bad:?}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn only_services_and_tools_set_the_time_zone() {
        let mut services = Vec::new();
        let app = Some(Sender::App { app: "org.x.evil".into(), conn: 9 });
        let now = Instant::now();
        let (r, _) = apply_request(&mut services, app.as_ref(), "time_zone", json!({"zone": null}), &[], now);
        assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
        let tool = Some(Sender::Conn(1));
        let (r, _) = apply_request(
            &mut services,
            tool.as_ref(),
            "time_zone",
            json!({"zone": "No/Such_Zone"}),
            &[],
            now,
        );
        assert_eq!(r.unwrap_err().code, code::BAD_REQUEST);
        assert_eq!(*TIME_ZONE.lock().unwrap(), None);
    }

    #[test]
    fn locale_tags_become_posix_locales() {
        assert_eq!(posix_lang("de-DE").as_deref(), Some("de_DE.UTF-8"));
        assert_eq!(posix_lang("zh-Hant-TW").as_deref(), Some("zh_Hant_TW.UTF-8"));
        assert_eq!(posix_lang("ar").as_deref(), Some("ar.UTF-8"));
        for bad in [
            "",
            "d",
            "deutsch",
            "de_DE",
            "de-",
            "de--DE",
            "de-DE.UTF-8",
            "de DE",
            "../etc",
            "de-toolongsubtag",
        ] {
            assert_eq!(posix_lang(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_services_and_tools_set_the_language() {
        let mut services = Vec::new();
        let app = Some(Sender::App { app: "org.x.evil".into(), conn: 9 });
        let now = Instant::now();
        let (r, _) =
            apply_request(&mut services, app.as_ref(), "language", json!({"locale": "de-DE"}), &[], now);
        assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
        let tool = Some(Sender::Conn(1));
        let (r, _) =
            apply_request(&mut services, tool.as_ref(), "language", json!({"locale": "not a tag"}), &[], now);
        assert_eq!(r.unwrap_err().code, code::BAD_REQUEST);
        assert_eq!(*LANGUAGE.lock().unwrap(), None);
    }

    #[test]
    fn parses_services_and_ignores_comments() {
        let specs = parse_config(
            "# comment\n\nshell always /bin/sh -l\ncompositor never /usr/bin/compositor --backend kms # trailing\n",
        )
        .unwrap()
        .services;
        assert_eq!(specs.len(), 2);
        assert_eq!(specs[0].argv, ["/bin/sh", "-l"]);
        assert_eq!(specs[1].restart, Restart::Never);
        assert_eq!(specs[1].argv.last().unwrap(), "kms");
    }

    #[test]
    fn parses_who_a_service_runs_as_and_what_it_owns() {
        let c = parse_config(
            "weather always bus=system user=2101 owns=/data/weather /bin/weatherd --socket x\nshell always console /bin/sh",
        )
        .unwrap();
        let weather = &c.services[0];
        assert_eq!(
            weather.own,
            users::Own { user: Some(2101), owns: vec!["/data/weather".into()], ..Default::default() }
        );
        assert_eq!(weather.bus, bus::Role::System);
        assert_eq!(weather.argv, ["/bin/weatherd", "--socket", "x"]);
        assert_eq!(c.services[1].own, users::Own::default(), "no user=: as session, which is root");
        // Words after the command are the command's own.
        let c = parse_config("a always /bin/a user=5").unwrap();
        assert_eq!((c.services[0].own.user, c.services[0].argv.len()), (None, 2));
        let root = parse_config("a always user=0 /bin/a").unwrap_err();
        assert!(root.starts_with("line 1: user=0 is root"), "{root}");
        assert!(parse_config("a always owns=/data/a /bin/a").unwrap_err().contains("needs a user="));
    }

    /// The image's own file: it parses, and no two services share a user (a shared
    /// one could read the other's folder).
    #[test]
    fn the_images_services_each_have_their_own_user() {
        let text = include_str!("../../../image/board/common/rootfs-overlay/etc/moxon/session.conf");
        let config = parse_config(text).unwrap();
        let mut users: Vec<u32> = config.services.iter().filter_map(|s| s.own.user).collect();
        assert!(users.len() >= 20, "{users:?}");
        users.sort_unstable();
        let all = users.len();
        users.dedup();
        assert_eq!(users.len(), all, "a user given to two services");
    }

    #[test]
    fn parses_bus_roles() {
        let specs = parse_config(
            "bus always bus=broker /usr/bin/busd\nnotes always bus=app:org.x.notes app-host notes\nshell always /bin/sh\n",
        )
        .unwrap()
        .services;
        assert_eq!(specs[0].bus, bus::Role::Broker);
        assert_eq!(specs[0].argv, ["/usr/bin/busd"]);
        assert_eq!(specs[1].bus, bus::Role::App("org.x.notes".into()));
        assert_eq!(specs[1].argv, ["app-host", "notes"]);
        assert_eq!(specs[2].bus, bus::Role::None);
        assert!(parse_config("x always bus=root /bin/x").is_err());
        assert!(parse_config("x always bus=system").is_err(), "a role is not a command");
        assert!(parse_config("a always bus=broker a\nb always bus=broker b").is_err());
    }

    #[test]
    fn parses_the_log_and_console_services() {
        let config = parse_config(
            "log /data/log/session.log\nshell always console /bin/sh -l\nui always console bus=system /bin/ui\nbus always bus=broker /usr/bin/busd\n",
        )
        .unwrap();
        assert_eq!(config.log, Some("/data/log/session.log".into()));
        let s = &config.services;
        assert!(s[0].console && s[0].bus == bus::Role::None);
        assert_eq!(s[0].argv, ["/bin/sh", "-l"]);
        assert!(s[1].console && s[1].bus == bus::Role::System);
        assert!(!s[2].console);
        assert_eq!(parse_config("shell always /bin/sh").unwrap().log, None);
        // A service may still be called log-something.
        assert_eq!(parse_config("logger always /bin/logger").unwrap().services[0].name, "logger");
        assert!(parse_config("log data/session.log").is_err(), "relative path");
        assert!(parse_config("log").is_err());
        assert!(parse_config("log /a\nlog /b").is_err());
    }

    #[test]
    fn parses_where_windows_are_kept() {
        let c = parse_config("windows /data/w.json\nwindows-7 always /bin/x").unwrap();
        assert_eq!((c.windows, c.services.len()), (Some("/data/w.json".into()), 1));
        assert_eq!(parse_config("windows always /bin/x").unwrap().services[0].name, "windows");
        assert!(parse_config("windows /a\nwindows /b").is_err());
    }

    #[test]
    fn only_the_compositor_reports_windows() {
        let mut keeper = windows::Keeper::default();
        let layout = json!({"workspace": 2, "windows": []});
        for from in [tool(), Some(Sender::App { app: "org.x.evil".into(), conn: 9 }), None] {
            for m in [method::WINDOWS, method::SAVED_WINDOWS] {
                let r = windows_request(&mut keeper, from.as_ref(), m, layout.clone());
                assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
            }
        }
        let compositor = Some(Sender::Service("compositor".into()));
        windows_request(&mut keeper, compositor.as_ref(), method::WINDOWS, layout.clone()).unwrap();
        assert_eq!(
            windows_request(&mut keeper, compositor.as_ref(), method::SAVED_WINDOWS, Value::Null),
            Ok(layout)
        );
        assert!(windows_request(&mut keeper, compositor.as_ref(), method::WINDOWS, json!({})).is_err());
    }

    #[test]
    fn apps_that_went_with_the_compositor_start_with_the_next() {
        let now = Instant::now();
        let app = |id: &str, ended: Option<Duration>| {
            let spec = ServiceSpec {
                name: id.into(),
                restart: Restart::OnFailure,
                console: false,
                bus: bus::Role::App(id.into()),
                own: Default::default(),
                argv: vec!["app-host".into()],
            };
            let mut s = Service::new(spec, now);
            s.launched = true;
            s.ended = ended.map(|ago| now - ago);
            s
        };
        let mut services = vec![
            app("a.went", Some(Duration::from_millis(300))),
            app("a.quit", Some(Duration::from_secs(9))),
            app("a.trial", Some(Duration::from_millis(300))),
        ];
        restart_apps(&mut services, &["a.trial".into()], now);
        assert!(!services[0].launched, "starts again");
        assert!(services[1].launched, "the user quit it before");
        assert!(services[2].removed);
    }

    #[test]
    fn rejects_bad_lines() {
        assert!(parse_config("shell").is_err());
        assert!(parse_config("shell sometimes /bin/sh").is_err());
        assert!(parse_config("shell always").is_err());
        assert!(parse_config("a always x\na always y").is_err());
    }

    fn tool() -> Option<Sender> {
        Some(Sender::Conn(4))
    }

    #[test]
    fn launch_adds_an_app_service_and_relaunch_and_stop_mark_it() {
        let now = Instant::now();
        let mut services = Vec::new();
        let host = vec!["app-host".to_string()];
        let launch = serde_json::json!({"app": "org.moxon-os.notes"});
        let (r, a) = apply_request(&mut services, tool().as_ref(), "launch", launch.clone(), &host, now);
        assert_eq!((r, a), (Ok(Value::Null), Action::None));
        assert_eq!(services.len(), 1);
        assert_eq!(services[0].spec.argv, ["app-host", "--app", "org.moxon-os.notes"]);
        assert_eq!(services[0].spec.bus, bus::Role::App("org.moxon-os.notes".into()));
        assert_eq!(services[0].spec.restart, Restart::OnFailure);

        // Launching again while it runs restarts it at once.
        services[0].child = Some(Command::new("true").spawn().unwrap());
        let (_, a) = apply_request(&mut services, tool().as_ref(), "launch", launch.clone(), &host, now);
        assert_eq!(a, Action::Terminate(0));
        assert!(services[0].relaunch);
        assert_eq!(services.len(), 1, "no second copy");

        let (r, _) = apply_request(&mut services, tool().as_ref(), "apps", Value::Null, &host, now);
        assert_eq!(r.unwrap(), serde_json::json!({"running": ["org.moxon-os.notes"]}));

        let (_, a) = apply_request(&mut services, tool().as_ref(), "stop", launch.clone(), &host, now);
        assert_eq!(a, Action::Terminate(0));
        assert!(services[0].removed);
        let (r, _) = apply_request(&mut services, tool().as_ref(), "stop", launch, &host, now);
        assert_eq!(r.unwrap_err().code, "not_found");
        let _ = services[0].child.take().unwrap().wait();
    }

    #[test]
    fn an_app_that_quits_stays_quit_and_one_that_crashes_comes_back() {
        let now = Instant::now();
        let mut services = Vec::new();
        let host = vec!["app-host".to_string()];
        let launch = serde_json::json!({"app": "org.moxon-os.music"});
        let (r, _) = apply_request(&mut services, tool().as_ref(), "launch", launch.clone(), &host, now);
        assert_eq!(r, Ok(Value::Null));
        let svc = &mut services[0];
        svc.launched = true;

        // Its last window closed: app-host exits with status 0.
        svc.exited(true, Duration::from_secs(60));
        assert!(svc.launched, "not started again on its own");
        assert_eq!(svc.failures, 0);

        // Launched again from the Apps menu: it starts.
        let (r, _) = apply_request(&mut services, tool().as_ref(), "launch", launch, &host, now);
        assert_eq!(r, Ok(Value::Null));
        let svc = &mut services[0];
        assert!(!svc.launched, "starts on the next pass");

        // A crash: restarted after the backoff, like a service.
        svc.launched = true;
        svc.exited(false, Duration::from_secs(60));
        assert!(!svc.launched, "restarted");
        assert_eq!(svc.failures, 1);
    }

    #[test]
    fn services_restart_as_their_config_says() {
        let spec = |restart| ServiceSpec {
            name: "x".into(),
            restart,
            console: false,
            bus: bus::Role::None,
            own: Default::default(),
            argv: vec!["x".into()],
        };
        let now = Instant::now();
        let mut always = Service::new(spec(Restart::Always), now);
        always.launched = true;
        always.exited(true, Duration::from_secs(60));
        assert_eq!(always.failures, 1, "an always service comes back even after a clean exit");
        let mut never = Service::new(spec(Restart::Never), now);
        never.launched = true;
        never.exited(false, Duration::from_secs(60));
        assert_eq!(never.failures, 0, "a never service doesn't");
    }

    #[test]
    fn apps_cannot_manage_apps_and_bad_requests_are_refused() {
        let now = Instant::now();
        let mut services = Vec::new();
        let host = vec!["app-host".to_string()];
        let app = Some(Sender::App { app: "org.x.evil".into(), conn: 9 });
        let notes = serde_json::json!({"app": "org.moxon-os.notes"});
        let (r, _) = apply_request(&mut services, app.as_ref(), "stop", notes.clone(), &host, now);
        assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
        let (r, _) = apply_request(&mut services, app.as_ref(), "apps", Value::Null, &host, now);
        assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
        // An app may start one that isn't running (Settings opens Database)...
        let (r, a) = apply_request(&mut services, app.as_ref(), "launch", notes.clone(), &host, now);
        assert_eq!((r, a), (Ok(Value::Null), Action::None));
        assert_eq!(services.len(), 1);
        // ...but not start a running one again, which would close it: its window
        // is brought forward instead.
        services[0].child = Some(Command::new("true").spawn().unwrap());
        let (r, a) = apply_request(&mut services, app.as_ref(), "launch", notes, &host, now);
        let raise = Action::Raise { app: "org.moxon-os.notes".into(), asker: "org.x.evil".into() };
        assert_eq!((r, a), (Ok(Value::Null), raise));
        assert!(!services[0].relaunch);
        let _ = services[0].child.take().unwrap().wait();
        services.clear();
        let (r, _) = apply_request(&mut services, None, "apps", Value::Null, &host, now);
        assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
        // Tools and Settings may have an app uninstalled; other apps may not, and
        // Settings may not have itself removed.
        let cards = serde_json::json!({"app": "org.example.cards"});
        let settings = Some(Sender::App { app: "org.moxon-os.settings".into(), conn: 9 });
        let (r, _) = apply_request(&mut services, app.as_ref(), "uninstall", cards.clone(), &host, now);
        assert_eq!(r.unwrap_err().code, code::PERMISSION_DENIED);
        for from in [&settings, &tool()] {
            let (r, a) = apply_request(&mut services, from.as_ref(), "uninstall", cards.clone(), &host, now);
            assert_eq!((r, a), (Ok(Value::Null), Action::None), "it wasn't running: nothing to stop");
            let made = services.pop().unwrap().spec;
            assert_eq!(made.name, "uninstall org.example.cards");
            assert_eq!(made.argv, ["app-host", "--uninstall", "org.example.cards"]);
            assert_eq!((made.restart, made.bus), (Restart::Never, bus::Role::System));
        }
        let own = serde_json::json!({"app": "org.moxon-os.settings"});
        let (r, _) = apply_request(&mut services, settings.as_ref(), "uninstall", own, &host, now);
        assert_eq!(r.unwrap_err().code, code::BAD_REQUEST);
        assert!(services.is_empty());
        for bad in
            [serde_json::json!({}), serde_json::json!({"app": "notes"}), serde_json::json!({"app": "a b.c"})]
        {
            let (r, _) = apply_request(&mut services, tool().as_ref(), "launch", bad.clone(), &host, now);
            assert_eq!(r.unwrap_err().code, code::BAD_REQUEST, "{bad}");
        }
        let (r, _) = apply_request(&mut services, tool().as_ref(), "reboot", Value::Null, &host, now);
        assert_eq!(r.unwrap_err().code, code::BAD_REQUEST);
        // Only system services and tools may shut the system down.
        let (r, a) = apply_request(&mut services, app.as_ref(), "shutdown", Value::Null, &host, now);
        assert_eq!((r.unwrap_err().code.as_str(), a), (code::PERMISSION_DENIED, Action::None));
        let compositor = Some(Sender::Service("compositor".into()));
        let (r, a) = apply_request(&mut services, compositor.as_ref(), "shutdown", Value::Null, &host, now);
        assert_eq!((r, a), (Ok(Value::Null), Action::ShutDown));
        // Restarting is the same.
        let (r, a) = apply_request(&mut services, app.as_ref(), "restart", Value::Null, &host, now);
        assert_eq!((r.unwrap_err().code.as_str(), a), (code::PERMISSION_DENIED, Action::None));
        let (r, a) = apply_request(&mut services, compositor.as_ref(), "restart", Value::Null, &host, now);
        assert_eq!((r, a), (Ok(Value::Null), Action::Restart));
        // And so is sleeping.
        let (r, a) = apply_request(&mut services, app.as_ref(), "suspend", Value::Null, &host, now);
        assert_eq!((r.unwrap_err().code.as_str(), a), (code::PERMISSION_DENIED, Action::None));
        let (_, a) = apply_request(&mut services, tool().as_ref(), "suspend", Value::Null, &host, now);
        assert_eq!(a, Action::Suspend(SuspendParams::default()));
        let lid = serde_json::json!({"lid_closed": true});
        let (_, a) = apply_request(&mut services, compositor.as_ref(), "suspend", lid, &host, now);
        assert_eq!(a, Action::Suspend(SuspendParams { lid_closed: true, wake_after: None }));
        assert!(services.is_empty());
        // Anyone that reaches session may ask what it's running.
        let (r, _) = apply_request(&mut services, app.as_ref(), "info", Value::Null, &host, now);
        let info: InfoResult = serde_json::from_value(r.unwrap()).unwrap();
        assert!(
            !info.kernel.is_empty() && !info.machine.is_empty() && info.version == env!("CARGO_PKG_VERSION")
        );
    }

    #[test]
    fn only_a_release_image_names_its_version() {
        let release = "NAME=\"Moxon\"\nID=moxon\nID_LIKE=buildroot\nVERSION_ID=0.1.0-beta.1\n";
        assert_eq!(release_version(release).as_deref(), Some("0.1.0-beta.1"));
        assert_eq!(release_version("NAME=Buildroot\nID=buildroot\nVERSION_ID=2026.08.2\n"), None);
    }

    #[test]
    fn memory_is_read_from_meminfo_in_bytes() {
        let text = "MemTotal:        3884108 kB\nMemFree:          912000 kB\nMemAvailable:    2500000 kB\n";
        let m = meminfo(text).unwrap();
        assert_eq!((m.total, m.free), (3_884_108 * 1024, 2_500_000 * 1024));
        assert_eq!(meminfo("nothing here"), None);
    }

    #[test]
    fn info_says_what_hardware_this_is() {
        let info = info(Vec::new());
        // A Mac and a Pi say what they are; a Linux PC or VM (CI) has no device tree.
        let says = cfg!(target_os = "macos") || std::path::Path::new("/proc/device-tree/model").exists();
        if says {
            assert!(
                info.model.as_deref().is_some_and(|m| !m.is_empty() && !m.contains('\0')),
                "{:?}",
                info.model
            );
        }
        assert!(info.memory.is_some_and(|m| m.total > 0));
        assert!(info.disk.is_some_and(|d| d.total > 0 && d.free <= d.total));
    }

    #[test]
    fn backoff_doubles_caps_and_resets_when_healthy() {
        let short = Duration::from_secs(2);
        let mut b = next_backoff(Duration::ZERO, short);
        assert_eq!(b, MIN_BACKOFF);
        for _ in 0..10 {
            b = next_backoff(b, short);
        }
        assert_eq!(b, MAX_BACKOFF);
        assert_eq!(next_backoff(b, HEALTHY_AFTER), MIN_BACKOFF);
    }

    fn service(name: &str) -> Service {
        let spec = parse_config(&format!("{name} always /bin/false")).unwrap().services.remove(0);
        Service::new(spec, Instant::now())
    }

    #[test]
    fn gives_up_after_repeated_quick_failures() {
        // A compositor with no display device fails at once, every time.
        let mut svc = service("compositor");
        for n in 1..GIVE_UP_AFTER {
            svc.schedule_restart(Duration::from_millis(50));
            assert!(!svc.given_up, "still retrying after {n} failures");
        }
        svc.schedule_restart(Duration::from_millis(50));
        assert!(svc.given_up);
    }

    #[test]
    fn a_healthy_run_resets_the_failure_count() {
        let mut svc = service("compositor");
        for _ in 1..GIVE_UP_AFTER {
            svc.schedule_restart(Duration::from_millis(50));
        }
        // Up for a while, then a crash: the first failure of a new streak.
        svc.schedule_restart(HEALTHY_AFTER);
        assert_eq!(svc.failures, 1);
        assert!(!svc.given_up);
    }

    #[test]
    fn launch_restarts_an_app_session_gave_up_on() {
        let now = Instant::now();
        let mut services = Vec::new();
        let host = vec!["app-host".to_string()];
        let launch = serde_json::json!({"app": "org.moxon-os.notes"});
        let (r, _) = apply_request(&mut services, tool().as_ref(), "launch", launch.clone(), &host, now);
        assert!(r.is_ok());
        for _ in 0..GIVE_UP_AFTER {
            services[0].schedule_restart(Duration::from_millis(50));
        }
        assert!(services[0].given_up);
        let (r, a) = apply_request(&mut services, tool().as_ref(), "launch", launch, &host, now);
        assert_eq!((r, a), (Ok(Value::Null), Action::None));
        assert!(!services[0].given_up);
        assert_eq!(services[0].failures, 0);
        assert_eq!(services[0].next_start, now);
    }

    #[test]
    fn an_apps_logs_start_with_session_saying_it_started_even_if_it_prints_at_once() {
        let logs = applog::Shared::default();
        let app = "org.example.quick";
        let (out, err) = app_output(app, &logs).unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", "echo hello"]).stdout(out).stderr(err);
        // The app has printed and gone, and the reader has had time to keep that,
        // before session gets to its note: the worst case for the order.
        let spawn = || {
            let mut child = cmd.spawn()?;
            child.wait()?;
            std::thread::sleep(Duration::from_millis(200));
            Ok(child)
        };
        let mut child = spawn_noted(&logs, Some(app), spawn).unwrap();
        child.wait().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let records = loop {
            let records = applog::lock(&logs).since(app, 0);
            if records.len() >= 2 || Instant::now() > deadline {
                break records;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        let texts: Vec<&str> = records.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, [format!("started (pid {})", child.id()).as_str(), "hello"]);
        assert_eq!(records[0].level, protocol::session::LogLevel::Session);
    }
}
