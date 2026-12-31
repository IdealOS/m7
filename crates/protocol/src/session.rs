//! session's methods on the bus: starting and stopping apps, and opening
//! documents in them.
//!
//! session claims the name `session`. `launch` starts an installed app (an `App`
//! document in the database) in its own `app-host` process, with a bus connection
//! that identifies it by its app id, or restarts it if it's running. Only trusted
//! connections (system services and tools) may call these, except that an app with
//! `service:session` may `launch` another: that starts it if it isn't running, and
//! never restarts it. If it is running, session has the compositor bring its window
//! forward (`raise_app`), which it does only while the asking app is on top. `info`,
//! which says what's running, is for anyone that reaches session (apps need
//! `service:session`).
//!
//! `open` shows a document in the app that opens its type (the `opens` of its
//! manifest), starting the app if it isn't running. The app is granted read
//! access to that one document, so a reader needs no standing grant to read
//! every PDF. An app may open only a document it can read itself. The app hears
//! of each document on its `opens` stream, which it keeps open while it runs;
//! documents opened before it asks wait for it.
//!
//! `open_url` shows a web address (`https:` or `http:`) in the app whose
//! manifest lists its scheme in `schemes` (the Web app), the same way: on its
//! `opens` stream, starting it if it isn't running. Where several apps list it
//! (Web and Web Lite), `app` picks one. No grant is needed, since
//! an address is not a document. A mail address (`mailto:`) goes to Mail, which
//! starts a message.
//!
//! `logs` reads what an app printed: session gives each app its own pipe for its
//! stdout and stderr, copies each line to the system log tagged with the app's id,
//! and keeps the app's last [`MAX_LOG_RECORDS`] records (at most
//! [`MAX_LOG_BYTES`] of text), across restarts. Asked as a streamed request, it
//! sends what it kept, then each new record as it arrives, until cancelled. An app
//! may read its own logs; another app's need the `inspect_logs` capability (the
//! Inspector), and system services and tools may read any. Apps run by hand print
//! to their own terminal, so session has nothing of theirs.
//!
//! `windows` and `saved_windows` are how the apps that were open come back after a
//! restart. The compositor reports its windows as they change, session keeps the
//! last report on disk, and a compositor that has just started asks for it back:
//! session then starts those apps again, and the compositor opens their windows
//! where they were. Only the compositor may call either.
//!
//! `shutdown` stops every app and service and ends session. On a device, where
//! init started session, it then turns the device off; anywhere else (a Mac,
//! where `tools/hosted-session` started it) only Moxon stops. `restart` does the
//! same, and then restarts the device. Only system services (the compositor's Apps
//! menu) and tools may ask for either.
//!
//! `suspend` puts the whole device to sleep, with everything as it is, and answers once
//! it's awake again. For the same callers, and only on a device that can (a laptop, not
//! the Pi); it's refused for a few seconds after waking.

use serde::{Deserialize, Serialize};

/// The name session claims.
pub const SERVICE: &str = "session";

/// session's methods.
///
/// | method   | params        | result       |
/// |----------|---------------|--------------|
/// | `launch` | [`AppParams`] | null         |
/// | `stop`   | [`AppParams`] | null         |
/// | `uninstall` | [`AppParams`] | null: the app is stopped, then removed (tools and Settings only) |
/// | `apps`   | none          | [`AppsResult`] |
/// | `info`   | none          | [`InfoResult`] |
/// | `about`  | none          | [`AboutResult`]: each binary's build, the third-party crates, the displays |
/// | `open`   | [`OpenInAppParams`] | [`OpenedIn`] |
/// | `open_url` | [`OpenUrlParams`] | [`OpenedIn`] |
/// | `opens`  | none, streamed (apps) | an [`OpenedDoc`] part per document or address |
/// | `logs`   | [`LogsParams`] | [`LogsResult`]; streamed, a [`LogsResult`] part per batch |
/// | `windows` | [`WindowLayout`] | null (the compositor only) |
/// | `kept`    | none               | [`KeptResult`]: what the asking app's windows kept, once, after a restart |
/// | `saved_windows` | none   | [`WindowLayout`]: the windows of the apps being started again (the compositor only) |
/// | `shutdown` | none        | null, then everything stops |
/// | `restart` | none         | null, then everything stops, and the device starts again |
/// | `suspend` | [`SuspendParams`] or none | [`Suspended`], once the device is awake again |
/// | `time_zone` | [`TimeZoneParams`] | null: the processes it starts from then on get `TZ` |
/// | `language` | [`LanguageParams`] | null: the processes it starts from then on get `LANG` |
pub mod method {
    pub const LAUNCH: &str = "launch";
    pub const STOP: &str = "stop";
    pub const UNINSTALL: &str = "uninstall";
    pub const APPS: &str = "apps";
    pub const INFO: &str = "info";
    pub const ABOUT: &str = "about";
    pub const OPEN: &str = "open";
    pub const OPEN_URL: &str = "open_url";
    pub const OPENS: &str = "opens";
    pub const LOGS: &str = "logs";
    pub const WINDOWS: &str = "windows";
    pub const SAVED_WINDOWS: &str = "saved_windows";
    pub const KEPT: &str = "kept";
    pub const SHUTDOWN: &str = "shutdown";
    pub const RESTART: &str = "restart";
    pub const SUSPEND: &str = "suspend";
    pub const TIME_ZONE: &str = "time_zone";
    pub const LANGUAGE: &str = "language";
}

/// Most log records session keeps for one app; the oldest go first.
pub const MAX_LOG_RECORDS: usize = 500;

/// Most bytes of log text session keeps for one app; the oldest records go first.
pub const MAX_LOG_BYTES: usize = 64 * 1024;

/// Longest one log record's text gets; the rest is cut, ending in `…`.
pub const MAX_LOG_RECORD_BYTES: usize = 4 * 1024;

/// How many opened documents wait for an app that isn't listening yet; the
/// oldest go first.
pub const MAX_WAITING_OPENS: usize = 16;

/// Parameters of `suspend`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SuspendParams {
    /// The laptop's lid is closed, so nothing on USB or the network should wake it.
    #[serde(default)]
    pub lid_closed: bool,
    /// Wake again after this many seconds, to look at the battery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_after: Option<u64>,
}

/// Result of `suspend`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Suspended {
    /// How long it slept, in seconds.
    pub secs: u64,
    /// It woke because `wake_after` was up, not because of anyone.
    #[serde(default)]
    pub timed: bool,
}

/// Result of `info`: about this device and system.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InfoResult {
    /// Moxon's version.
    pub version: String,
    pub hostname: String,
    /// The kernel's name and release, such as `Linux 6.12.58`.
    pub kernel: String,
    /// The CPU architecture, such as `aarch64`.
    pub machine: String,
    /// Seconds since the system started.
    pub uptime_secs: u64,
    /// Services session is running, by name.
    pub services: Vec<String>,
    /// The hardware, such as `Raspberry Pi 4 Model B Rev 1.4` (from the device
    /// tree) or `Mac15,3`, if it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Memory: all there is and how much is free for more, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<Space>,
    /// The disk documents and files are kept on (`/data` on a device): its size
    /// and how much is free, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<Space>,
}

/// The system's binaries, which `about` describes: the ones tools/build-device-bins
/// builds (`DEVICE_BINS` in tools/_bins.sh; keep the two in step).
pub const BINARIES: [&str; 43] = [
    "session",
    "busd",
    "dbd",
    "permd",
    "secretsd",
    "passwordsd",
    "ptyd",
    "netd",
    "btd",
    "sysmond",
    "backupd",
    "importd",
    "import-reader",
    "pdfd",
    "pdf-worker",
    "page-worker",
    "printd",
    "videod",
    "audiod",
    "maild",
    "html-worker",
    "feedd",
    "feed-worker",
    "weatherd",
    "zimd",
    "zim-worker",
    "weblited",
    "weblite-worker",
    "schedd",
    "spelld",
    "remoted",
    "computersd",
    "chatd-imessage",
    "chatd-matrix",
    "remote-helper",
    "sociald",
    "net-fetch",
    "osctl",
    "compositor",
    "kms-probe",
    "share-probe",
    "decode-probe",
    "app-host",
];

/// Which branch and commit a binary was built from, and when (see
/// `protocol::build`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BuildStamp {
    /// Moxon's version, such as `0.1.0`.
    pub version: String,
    /// The git branch, such as `main` (empty if it wasn't known).
    pub branch: String,
    /// The commit, abbreviated (empty if it wasn't known).
    pub commit: String,
    /// When that commit was made, in ms since the epoch (0 if it wasn't known).
    /// When the binary itself was built is its file's time ([`BinaryInfo::modified`]).
    pub committed: i64,
}

/// One of the system's binaries, for `about`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct BinaryInfo {
    pub name: String,
    /// Where it is; none if it isn't on this system.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// A copy deployed over the image's (`/opt/moxon/bin`).
    #[serde(default)]
    pub deployed: bool,
    /// Its size, in bytes.
    #[serde(default)]
    pub bytes: u64,
    /// When the file was last changed, in ms since the epoch: when it was built
    /// (a deployed copy keeps its build's time).
    #[serde(default)]
    pub modified: i64,
    /// What it says it was built from; none for a binary without a stamp (one
    /// that doesn't use the bus, or isn't a Linux binary).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<BuildStamp>,
}

/// A crate the system is built with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CrateInfo {
    pub name: String,
    pub version: String,
}

/// A display plugged in, for `about`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DisplayInfo {
    /// The port it's plugged into, such as `HDMI-A-1`.
    pub connector: String,
    /// The display's own name, from its EDID, such as `DELL U2720Q`, if it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Its best mode, such as `3840x2160`, if known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

/// Result of `about`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AboutResult {
    /// session's own build.
    pub build: BuildStamp,
    /// Each of [`BINARIES`], found or not.
    pub binaries: Vec<BinaryInfo>,
    /// The third-party crates in the build (from Cargo.lock), by name.
    pub crates: Vec<CrateInfo>,
    /// The displays plugged in (none known off Linux).
    pub displays: Vec<DisplayInfo>,
}

/// How much of something there is, and how much of it is free, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Space {
    pub total: u64,
    pub free: u64,
}

/// The one app that may ask session to uninstall another: Settings.
pub const SETTINGS_APP: &str = "org.moxon-os.settings";

/// Params of `launch`, `stop` and `uninstall`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppParams {
    /// The app id, such as `org.moxon-os.notes`.
    pub app: String,
}

/// The apps' windows as the compositor has them: params of `windows`, and result
/// of `saved_windows`. Desktop widgets and floating windows aren't in it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WindowLayout {
    /// The workspace shown, from 1.
    pub workspace: u32,
    /// Bottom to top.
    pub windows: Vec<WindowPlace>,
}

impl WindowLayout {
    /// Give the windows of the system's own apps the apps' new ids (#1596): a layout
    /// kept before they were renamed opens the same apps again.
    pub fn rename_apps(&mut self) {
        for w in &mut self.windows {
            if let Some(new) = crate::renamed::app(&w.app) {
                w.app = new;
            }
        }
    }
}

/// Where one of an app's windows is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WindowPlace {
    /// The app's id.
    pub app: String,
    /// Which of the app's windows it is, in the order they opened, from 0.
    pub nth: u32,
    /// Its frame's top left corner, in logical pixels: for a maximized window,
    /// where it goes back to.
    pub x: f32,
    pub y: f32,
    /// Its content area's size, likewise.
    pub width: u32,
    pub height: u32,
    pub workspace: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub maximized: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub minimized: bool,
    /// What the app keeps with it (`keep_window`), for `kept` to hand back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

/// Result of `kept`: what each window the asking app had before the restart was
/// keeping, in the order they opened (`None` for one that kept nothing). Empty if
/// the app was started any other way, or has asked already.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct KeptResult {
    pub windows: Vec<Option<String>>,
}

/// Params of `time_zone`, which only system services and tools may send (the
/// compositor does, following the `time.zone` setting).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TimeZoneParams {
    /// An IANA time zone's name, such as `Europe/Paris`, that the device's
    /// zoneinfo database has; `None` for the device's own (`/etc/localtime`).
    pub zone: Option<String>,
}

/// Params of `language`, which only system services and tools may send (the
/// compositor does, following the `language.locale` setting).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LanguageParams {
    /// A BCP 47 locale tag, such as `de-DE`: apps format dates and numbers, and
    /// sort text, its way. They see it as `LANG` (`de_DE.UTF-8`). `None` for
    /// the default (session's own `LANG`, or `en-US` without one).
    pub locale: Option<String>,
}

/// Params of `open`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenInAppParams {
    /// The document's id.
    pub doc: String,
    /// Where in it to go, in a form its app understands (a link's fragment,
    /// such as `page=3&text=Sow%20in%20March` for a PDF), at most [`MAX_AT`]
    /// bytes. Handed to the app as it is, in [`OpenedDoc::at`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The app to open it in, by id, when more than one opens its type ("Open
    /// with"): it must list the document's type in its manifest's `opens`.
    /// Without it, the first such app by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// The longest place in a document (`at`) that `open` takes.
pub const MAX_AT: usize = 2048;

/// Params of `open_url`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenUrlParams {
    /// An `https:`, `http:` or `mailto:` address, or a Settings section
    /// (`settings:` and its name), at most [`MAX_URL`] bytes.
    pub url: String,
    /// The app to open it in, by id, when more than one opens such addresses
    /// (Web and Web Lite): it must list the scheme in its manifest's `schemes`.
    /// Without it, the first such app by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// The longest address `open_url` takes.
pub const MAX_URL: usize = 4096;

/// Result of `open` and `open_url`: the app it was opened in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenedIn {
    pub app: String,
}

/// A part of an app's `opens` stream: a document to show, or (from
/// `open_url`) a web address or a Settings section, with `doc` and `type`
/// empty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenedDoc {
    pub doc: String,
    /// The document's type, such as `Document`.
    #[serde(rename = "type")]
    pub doc_type: String,
    /// The web address opened, for `open_url`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Where in the document to go, as `open` was asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

/// Result of `apps`: the apps session is running.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AppsResult {
    pub running: Vec<String>,
}

/// Params of `logs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LogsParams {
    /// The app id, such as `org.moxon-os.notes`.
    pub app: String,
}

/// Result of `logs`, and each part of its stream: records, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LogsResult {
    pub records: Vec<LogRecord>,
}

/// One thing an app printed: a log call (`console.log`, with a stack trace's
/// lines joined to it), a line of other output, or session's note that it
/// started or exited.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LogRecord {
    /// Counts up by one for each record of the app since session started, so a
    /// gap means records were dropped in between.
    pub seq: u64,
    /// When session read it, in milliseconds since the Unix epoch (on a Pi
    /// whose clock isn't set yet, since 1970 plus the time since boot).
    pub at_ms: u64,
    pub level: LogLevel,
    /// Without a trailing newline. Several lines for a stack trace.
    pub text: String,
}

/// How a record came to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
    /// Output that isn't a log call: a line printed straight to stdout or
    /// stderr, such as a crash's message.
    Print,
    /// session's own note about the app: started, exited.
    Session,
}
