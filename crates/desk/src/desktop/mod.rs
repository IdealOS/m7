//! The desktop: the scene, layout, window manager, pointer and keyboard, app
//! windows, widgets, the shell and the clipboard, driven by input from a backend
//! and by requests from the bus.
//!
//! Both backends own one and feed it; it says what to send back over the bus.
//! Widgets are driven here, in the compositor, without a round trip to the app
//! (the "thick compositor" rule): typing, caret movement, sliders, scrolling and
//! menus happen immediately, and the app hears the results as events (`change`
//! with a value, `submit`, `range`). A text field bound to a document edits it
//! through `dbd` directly. Keeping all of this free of I/O means the whole path
//! from a click or a key to the scene and the app is tested without a display.
//!
//! This file holds the `Desktop` state, building it, laying it out and drawing it.
//! Its methods for each area are in a file of their own (`pointer`, `keys`, `actions`, `text`,
//! `lists`, `focus`, `menus`, `workspaces`, `frames`, `effects`, `requests`,
//! `system`, `bound`, `surfaces`, `prompts` and `images`), each an `impl Desktop`
//! block. A method used from another of those files is `pub(super)`.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use glyphon::FontSystem;
use protocol::bus::code;
use protocol::keymap::{Bindings, Keymap, ModKeys, PointerKeys, PointerMods, Profile};
use protocol::perm::{AppGrants, GrantsResult, capability};
use protocol::scene::{AskComputerParams, InspectMemory, InspectWindow, PromptParams, method};
use protocol::{BusError, Clipboard, Commit, NodeId, NodeKind, OpenWindowParams, Props, SceneOp, Sender};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::apps::{Apps, Asked, Reply};
use crate::background::{self, Background};
use crate::cursor::Shape;
use crate::demo::{DESKTOP, DESKTOP_PHOTO, TOP_BAR};
use crate::input::{Input, Key, Mods, Typing};
use crate::layout::{DIVIDER, Layout};
use crate::media;
use crate::node_drag::{self, Moving, NodeDrag};
use crate::printing;
use crate::prompt;
use crate::reorder::{self, Reorder};
use crate::scene::{ROOT, Rect, Scene, num};
use crate::scrub::{self, Scrub};
use crate::seat::{Effect, Seat};
use crate::selection::{self, Selection};
use crate::sharing::Sharing;
use crate::shell::{self, BAR_HEIGHT, WORKSPACES};
use crate::sleep::{self, Sleep};
use crate::snowcap::Cap;
use crate::snowfall::{Edge, Landing, Snowfall};
use crate::surface;
use crate::table;
use crate::terminal;
use crate::textedit::{Edit, Move, Splice};
use crate::texthistory::{Kind, TextHistory};
use crate::theme;
use crate::wm::{self, WindowManager};
use editmenu::EditCmd;
use readtext::{ReadSel, Spot, TextClick, Unit};

mod actions;
mod bound;
mod choosing;
mod cliphistory;
mod closing;
mod control;
mod desktop_widgets;
mod devices;
mod document;
mod editmenu;
mod effects;
mod emoji;
mod exports;
mod find;
mod floating;
mod focus;
mod frames;
mod fullscreen;
mod holds;
mod html;
mod images;
mod keymaps;
mod keys;
mod listening;
mod lists;
mod menus;
mod objects;
mod pie;
mod pointer;
mod prompts;
mod readtext;
mod recording;
mod requests;
mod returning;
mod richcopy;
mod shortcuts;
mod shots;
mod speaking;
mod surfaces;
mod system;
mod text;
mod workspaces;

pub use choosing::Kept as KeptShot;
pub use devices::{Connected, DEVICE_PREFIX};
pub use exports::Job as ExportJob;
pub use keymaps::{CHOSEN_KEY as KEYMAP_CHOSEN_KEY, PROFILE_PREFIX as KEYMAP_PROFILE_PREFIX};
pub use recording::FilmJob;
pub use shots::{Job as ShotJob, KeepJob as KeepShotJob, Shot};

/// A request (or a cancel) addressed to the compositor, or the answer to one the
/// compositor sent.
#[derive(Debug)]
pub enum Call {
    Request {
        id: u64,
        from: Option<Sender>,
        method: String,
        params: Value,
        stream: bool,
    },
    Cancel {
        id: u64,
    },
    /// A `screenshot` request, with the descriptor to write the PNG to.
    Screenshot {
        id: u64,
        from: Option<Sender>,
        params: Value,
        fd: Option<std::os::fd::OwnedFd>,
    },
    /// The answer to [`Out::Request`] `token`.
    Reply {
        token: u64,
        result: Result<Value, BusError>,
    },
    /// The bytes of blob `hash`, asked for with [`Out::FetchBlob`] for `app`.
    Blob {
        hash: String,
        app: Option<String>,
        result: Result<Vec<u8>, String>,
    },
    /// The page tree `id` held by `service`, asked for with [`Out::FetchTree`]
    /// for `app`: read and parsed off this thread, not yet checked.
    Tree {
        service: String,
        id: String,
        app: Option<String>,
        result: Result<Box<simplehtml::Doc>, String>,
    },
    /// permd published a new grant table.
    Grants(GrantsResult),
    /// The `appearance.theme` setting is now dark (or light).
    Theme {
        dark: bool,
    },
    /// The `appearance.reduce_motion` setting changed.
    ReduceMotion {
        on: bool,
    },
    /// The `display.buffered_windows` setting changed.
    BufferedWindows {
        on: bool,
    },
    /// The `display.buffered_opaque` setting changed.
    BufferedOpaque {
        on: bool,
    },
    /// The `display.buffered_direct_resize` setting changed.
    BufferedDirectResize {
        on: bool,
    },
    /// The `desktop.background` setting changed: its value, `None` without one.
    Background {
        value: Option<Value>,
    },
    /// The `display.late_input` setting changed.
    LateInput {
        on: bool,
    },
    /// The `display.gpu_overlap` setting changed.
    GpuOverlap {
        on: bool,
    },
    /// The `display.background_plane` setting changed.
    BackgroundPlane {
        on: bool,
    },
    /// The `display.window_shadows` setting changed.
    WindowShadows {
        on: bool,
    },
    /// The `display.curve_text_overlay` setting changed.
    CurveTextOverlay {
        on: bool,
    },
    /// The `display.curve_text_from` setting changed: text drawn from its curves
    /// from this many physical px up, `None` for the default
    /// ([`crate::curves::THRESHOLD`]).
    CurveTextFrom {
        px: Option<f32>,
    },
    /// The `input.reverse_scroll` setting changed.
    ReverseScroll {
        on: bool,
    },
    /// The `appearance.minimize_effect` setting changed.
    /// The windows of the apps session is starting again, from before a restart
    /// (its answer to `saved_windows`).
    SavedWindows {
        layout: protocol::session::WindowLayout,
    },
    MinimizeEffect {
        how: crate::winanim::MinimizeEffect,
    },
    /// The `input.scroll_speed` setting changed: how many times its usual step
    /// the scroll wheel scrolls.
    ScrollSpeed {
        speed: f32,
    },
    /// The user's keymap profiles changed, or which one is in use (none said is
    /// the first shipped one). `doc` is the setting that says so.
    Keymaps {
        chosen: Option<String>,
        doc: Option<String>,
        profiles: Vec<Profile>,
    },
    /// What the user set for keyboards and macro pads changed: all of it, by device id.
    DeviceKeys {
        keys: std::collections::BTreeMap<String, protocol::pad::DeviceKeys>,
    },
    /// An app was installed, changed or removed: every app's own keys, from its
    /// package, by app id.
    AppKeymaps {
        keymaps: Vec<(String, Bindings)>,
    },
    /// The `desktop.grain` setting changed: how much still grain goes over the
    /// background, 0 to 1.
    BackgroundGrain {
        grain: f32,
    },
    /// The `time.zone` setting changed: the IANA name of the zone the clock
    /// shows, `None` for the device's own.
    TimeZone {
        name: Option<String>,
    },
    /// The `location.place` setting changed: where the device is (degrees north
    /// and east), as Settings > Location keeps it for the weather; `None` for no place.
    Location {
        at: Option<(f32, f32)>,
    },
    /// The `input.caps_lock_is_control` setting changed.
    CapsLockControl {
        on: bool,
    },
    /// The `input.tap_to_click` setting changed.
    TapToClick {
        on: bool,
    },
    /// The `input.key_repeat_delay` or `input.key_repeat_rate` setting changed:
    /// how long a key is held before it repeats, and how many times a second.
    KeyRepeat {
        delay: std::time::Duration,
        rate: f32,
    },
    /// The `input.pointer_speed` or `input.pointer_acceleration` setting changed:
    /// how a mouse moves the pointer.
    PointerMotion {
        motion: crate::input::PointerMotion,
    },
    /// The `window.close_grace_ms` setting changed: how long an app has to answer
    /// when it's asked to close a window.
    CloseGrace {
        grace: std::time::Duration,
    },
    /// The `appearance.candy_cane_title_bars` setting changed.
    CandyCaneTitleBars {
        on: bool,
    },
    /// The `desktop.pie_menu` setting changed.
    PieMenu {
        on: bool,
    },
    /// The `appearance.text_weight` setting changed: how much heavier dark text is
    /// drawn, 0 to 2.
    TextWeight {
        weight: f32,
    },
    /// The `appearance.font_weight` setting changed: what text of weight 400 is drawn at.
    FontWeight {
        weight: u16,
    },
    /// The `display.sleep_after_minutes` setting changed: how long without input
    /// before the display sleeps by itself, `None` for never (see [`crate::sleep::after_from`]).
    SleepAfter {
        after: Option<Duration>,
    },
    /// The `power.sleep_after_minutes` setting changed: how long without input before a
    /// laptop on battery sleeps, `None` for never (see [`crate::idle`]).
    IdleSleep {
        after: Option<Duration>,
    },
    /// The `display.night_shift` setting changed (see [`crate::night`]).
    NightShift {
        setting: crate::night::Setting,
    },
    /// The `display.brightness` setting changed, and the document that holds it (see
    /// [`crate::panel`]).
    Brightness {
        percent: Option<u8>,
        doc: Option<String>,
    },
    /// The `display.gamma` setting changed.
    Gamma {
        gamma: f32,
    },
    /// The `display.color_correction` setting changed (see [`crate::monitor`]).
    ColorCorrection {
        on: bool,
    },
    /// The `StyleSheet` documents now: each target (`system`, `app:<id>`) and its
    /// edits, newest per target.
    StyleSheets {
        sheets: Vec<(String, String)>,
    },
    /// A screen frame for terminal node `node`, asked for with [`Out::Attach`].
    Screen {
        node: NodeId,
        frame: Value,
    },
    /// Terminal node `node`'s session ended (or couldn't be attached).
    ScreenEnd {
        node: NodeId,
    },
    /// A part of surface node `node`'s attachment ([`protocol::surface::SurfacePart`]),
    /// with the descriptors that came with it, asked for with [`Out::AttachSurface`].
    SurfacePart {
        node: NodeId,
        part: Value,
        fds: Vec<std::os::fd::OwnedFd>,
    },
    /// A frame of a surface the app draws itself, in the shared memory that came
    /// with it ([`protocol::surface::DrawSurfaceParams`]).
    DrawSurface {
        id: u64,
        from: Option<Sender>,
        params: Value,
        fds: Vec<std::os::fd::OwnedFd>,
    },
    /// Surface node `node`'s attachment ended (or couldn't be made).
    SurfaceEnd {
        node: NodeId,
    },
    /// A part of the live query following bound text field `node`'s document
    /// (a [`protocol::db::WatchEvent`]), asked for with [`Out::Follow`].
    Doc {
        node: NodeId,
        event: Value,
    },
    /// What audiod is playing now (a part of its `watch` stream), or `None` when
    /// audiod went away.
    Audio(Option<Box<protocol::audio::AudioStatus>>),
    /// Whether backups need looking at, as backupd says.
    BackupProblem(bool),
    /// Whether the disk documents are kept on is nearly full ([`crate::disk_space`]).
    DiskLow(bool),
    /// The battery as the top bar shows it, or `None` without one.
    Battery(Option<crate::battery::Shown>),
}

impl Call {
    /// What kind of call this is, for a log line: a request's method
    /// (`commit`), or else the variant's name (`Theme`, `Grants`).
    pub fn name(&self) -> String {
        use std::fmt::Write;
        /// Keeps the first word written to it: a derived `Debug` writes the
        /// variant's name first, and stops at this writer's first error.
        struct Word(String);
        impl Write for Word {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                let end = s.find(|c: char| !c.is_alphanumeric()).unwrap_or(s.len());
                self.0.push_str(&s[..end]);
                if end < s.len() { Err(std::fmt::Error) } else { Ok(()) }
            }
        }
        if let Call::Request { method, .. } = self {
            return method.clone();
        }
        let mut word = Word(String::new());
        let _ = write!(word, "{self:?}");
        word.0
    }
}

/// An open `inspect_highlight` request: its bus id, and the node it boxes.
#[derive(Debug, Clone, Copy)]
struct Highlight {
    id: u64,
    node: protocol::scene::InspectPicked,
}

/// An open `inspect_pick` request.
#[derive(Debug, Clone, Copy)]
struct Picking {
    /// Its bus id.
    id: u64,
    /// Whether the overlay's hover box was on before, to put it back after.
    hover_was: bool,
}

/// A question in the compositor's trusted prompt layer.
#[derive(Debug)]
enum Ask {
    /// permd's `prompt` request `id`: may an app have what it asked for?
    Perm { id: u64, params: PromptParams },
    /// computersd's `ask_computer` request `id`: may another computer do what it asks?
    Computer { id: u64, params: AskComputerParams },
    /// May the computer that connected to screen sharing from `address` watch?
    /// `id` is the backend's for the connection.
    Viewer { id: u64, address: String },
    /// The Apps menu's Restart: start the device again?
    Restart,
    /// The Apps menu's Shut Down: shut the system down?
    ShutDown,
    /// A note that the battery is low.
    LowBattery { percent: u8 },
    /// A note that it's nearly empty, and the device about to shut down.
    EmptyBattery,
    /// An app menu's About: the app's name, id and version (`None` when it's
    /// not installed, so there's none to tell).
    About { name: String, app: Option<String>, version: Option<String> },
    /// `ask_passphrase` request `id`: the password vault's passphrase, from the
    /// person, handed to passwordsd here.
    Passphrase(Box<Passphrase>),
    /// `ask_print` request `id`: the print dialog, for `print`.
    Print { id: u64, dialog: Box<printing::Dialog> },
}

/// A passphrase prompt as it's being typed into.
pub(super) struct Passphrase {
    pub id: u64,
    /// Who asked, as the prompt names them.
    pub who: String,
    /// Choosing the first passphrase (typed twice) rather than unlocking.
    pub setup: bool,
    /// Choosing another with the recovery code, after "Forgot It…".
    pub reset: bool,
    /// Whether the recovery code can reset the passphrase, once passwordsd has said.
    pub can_reset: Option<bool>,
    /// The passphrase (and again, to set up), or the recovery code, the new passphrase
    /// and that again, to reset.
    pub fields: [Secret; prompt::MAX_FIELDS],
    /// Which fields' buttons were pressed to show what's typed.
    pub shown: [bool; prompt::MAX_FIELDS],
    /// The field typing goes to, or one past them for "Forgot It…".
    pub focus: usize,
    /// What happened last: an error (true), or what's going on (false).
    pub status: Option<(String, bool)>,
    /// Sent to passwordsd, waiting for its answer: typing waits too.
    pub busy: bool,
}

impl std::fmt::Debug for Passphrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Passphrase").field("id", &self.id).field("setup", &self.setup).finish_non_exhaustive()
    }
}

/// Typed secret text, zeroed when it's dropped or cleared.
#[derive(Default)]
pub(super) struct Secret(String);

impl Secret {
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub fn chars(&self) -> usize {
        self.0.chars().count()
    }
    pub fn push(&mut self, c: char) {
        // Room for it first, so the String never moves its old bytes and leaves
        // a copy behind.
        if self.0.len() + c.len_utf8() > self.0.capacity() {
            let mut bigger = String::with_capacity((self.0.capacity() * 2).max(64));
            bigger.push_str(&self.0);
            self.clear();
            self.0 = bigger;
        }
        self.0.push(c);
    }
    pub fn pop(&mut self) {
        let Some(c) = self.0.pop() else { return };
        // Zero the bytes the character took, now past the end.
        let len = self.0.len();
        // SAFETY: the bytes after `len` are spare capacity the String no longer
        // reads; writing zeros there (and putting the length back) keeps it valid.
        unsafe {
            let v = self.0.as_mut_vec();
            v.set_len(len + c.len_utf8());
            v[len..].fill(0);
            v.set_len(len);
        }
    }
    pub fn clear(&mut self) {
        // SAFETY: zero bytes are valid UTF-8, and the length goes to 0 after.
        unsafe { self.0.as_mut_vec().fill(0) };
        self.0.clear();
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.clear();
    }
}

impl Ask {
    /// The `prompt`, `ask_computer` or `ask_print` request this answers, which its
    /// service may give up on.
    fn given_up(&self) -> Option<u64> {
        match self {
            Ask::Perm { id, .. } | Ask::Computer { id, .. } | Ask::Print { id, .. } => Some(*id),
            Ask::Viewer { .. }
            | Ask::Restart
            | Ask::ShutDown
            | Ask::About { .. }
            | Ask::Passphrase(_)
            | Ask::LowBattery { .. }
            | Ask::EmptyBattery => None,
        }
    }
}

/// What to send over the bus.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// A part of a streamed answer (a window event).
    Part { id: u64, data: Value },
    /// The answer to request `id`, ending it.
    Respond { id: u64, result: Result<Value, BusError> },
    /// A request of the compositor's own (loading a bound field, listing apps,
    /// launching one). Its answer comes back as [`Call::Reply`] with `token`; 0
    /// means the answer isn't needed.
    Request { token: u64, to: String, method: String, params: Value },
    /// Have `speech` say something (`params` for `speak`). Answered as a request is,
    /// but only once it has all been heard, so it may take minutes.
    Speak { token: u64, params: Value },
    /// Read blob `hash` (an image) from `db`, as app `app` if given; it comes
    /// back as [`Call::Blob`].
    FetchBlob { hash: String, app: Option<String> },
    /// Take the page tree `id` that `service` holds (its `tree` method), as
    /// app `app` if given; it comes back as [`Call::Tree`].
    FetchTree { service: String, id: String, app: Option<String> },
    /// Write a file off this thread, store it in `db`, and answer request `id` with
    /// where it is.
    Export { id: u64, job: Box<exports::Job> },
    /// Write a screenshot off this thread, after those before it, and answer request
    /// `id` once it's whole.
    Screenshot { id: u64, job: Box<shots::Job> },
    /// Code a picture the user took as a PNG off this thread, in turn with those, and
    /// have importd keep it; what it says (a [`KeptShot`]) comes back as [`Call::Reply`]
    /// with `token`.
    KeepShot { token: u64, job: Box<shots::KeepJob> },
    /// Have audiod write what it's playing to `pipe`, until the other end is closed.
    TapSound { pipe: recording::SoundPipe },
    /// Have importd keep a recording of the screen, once the last of it is written; what it
    /// says comes back as [`Call::Reply`] with `token`.
    KeepFilm { token: u64, job: Box<recording::FilmJob> },
    /// Read the source app `app` was installed with, and answer request `id` with
    /// its files' names and the text of `file`, if given (see [`crate::source`]).
    ReadSource { id: u64, app: String, file: Option<String> },
    /// Attach terminal node `node` to its pty session (`params` for `attach`);
    /// frames come back as [`Call::Screen`].
    Attach { node: NodeId, params: Value },
    /// Follow bound text field `node`'s document with a live query (`params`
    /// for `db watch`); its parts come back as [`Call::Doc`].
    Follow { node: NodeId, params: Value },
    /// Attach surface node `node` to its session at service `service` (`params`
    /// for `attach`); parts come back as [`Call::SurfacePart`].
    AttachSurface { node: NodeId, service: String, params: Value },
    /// Stop the attachment for terminal or surface node `node`, or the live
    /// query for bound text field `node`.
    Detach { node: NodeId },
}

/// A surface's dma-buf frame that a newer one replaced: buffer `buffer` of node
/// `node`'s, as frame `seq`. See [`Desktop::take_replaced`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ReplacedFrame {
    pub node: NodeId,
    pub buffer: u32,
    pub seq: u64,
}

/// Most bytes of decoded images kept that no image node shows. Shown ones are
/// always kept (each is at most 4096 by 4096).
pub const IMAGE_CACHE_BYTES: usize = 128 * 1024 * 1024;
/// How long a decoded image no node shows is kept, in case one shows it again
/// (a window closed and opened, a list scrolled away and back). After it the
/// pixels are dropped, and decoded again from the blob if they're wanted.
pub const IDLE_IMAGE_KEEP: Duration = Duration::from_secs(60);
/// How often idle images are looked for.
const IDLE_IMAGE_SWEEP: Duration = Duration::from_secs(15);

/// An html node's doc, and the pictures its size attributes fix in it, with
/// the height per width those give (see [`crate::html::fixed_pictures`]).
type FixedPictures = (std::sync::Arc<simplehtml::Doc>, std::sync::Arc<HashMap<String, f32>>);

/// The most tinted pictures kept, and the most bytes of them: past either
/// they're all dropped, and made again as they're drawn.
const MOST_TINTED: usize = 256;
const MOST_TINTED_BYTES: usize = 8 * 1024 * 1024;

/// Gives a picture item its pixels, if they're decoded. One named as a
/// tinted copy ([`crate::image::tinted_blob`]) gets that copy, made the first
/// time and kept while the picture it's made from is the same.
fn fill_pixels(
    images: &HashMap<String, Cached>,
    tinted: &mut HashMap<String, (std::sync::Arc<crate::image::Image>, std::sync::Arc<crate::image::Image>)>,
    item: &mut crate::scene::ImageItem,
) {
    let Some((blob, tint)) = crate::image::tint_of(&item.blob) else {
        if let Some(c) = images.get(&item.blob) {
            (item.pixels, item.shared) = (c.image.clone(), c.shared.clone());
        }
        return;
    };
    let Some(from) = images.get(blob).and_then(|c| c.image.as_ref()) else { return };
    if let Some((of, copy)) = tinted.get(&item.blob)
        && std::sync::Arc::ptr_eq(of, from)
    {
        item.pixels = Some(copy.clone());
        return;
    }
    let bytes: usize = tinted.values().map(|(_, copy)| copy.rgba.len()).sum();
    if tinted.len() >= MOST_TINTED || bytes + from.rgba.len() > MOST_TINTED_BYTES {
        tinted.clear();
    }
    // One too big to be an icon isn't drawn: a mask that size cuts a
    // picture or a gradient, which a tint can't stand for.
    if let Some(copy) = crate::image::tinted(from, tint).map(std::sync::Arc::new) {
        tinted.insert(item.blob.clone(), (from.clone(), copy.clone()));
        item.pixels = Some(copy);
    }
}

/// A decoded image, and when it was last wanted, for evicting.
struct Cached {
    image: Option<std::sync::Arc<crate::image::Image>>,
    /// A surface's frame in a dma-buf, in place of decoded pixels.
    shared: Option<std::sync::Arc<surface::SharedBuffer>>,
    used: u64,
    /// The picture's own size, upright: `image` may be smaller, decoded to the
    /// size it's shown at.
    natural: (u32, u32),
    /// Whether the blob could be decoded bigger than `image` (a JPEG scaled
    /// down while decoding), should an image node showing it grow.
    can_grow: bool,
    /// When no node was first seen to show it, since one last did
    /// ([`Desktop::expire_idle_images`]).
    idle_since: Option<Instant>,
}

impl Cached {
    /// A surface's frame, as it came.
    fn frame(
        image: Option<std::sync::Arc<crate::image::Image>>,
        shared: Option<std::sync::Arc<surface::SharedBuffer>>,
        (w, h): (u32, u32),
        used: u64,
    ) -> Cached {
        Cached { image, shared, used, natural: (w, h), can_grow: false, idle_since: None }
    }

    /// Whether these pixels look sharp at `need` (or can't get any sharper).
    fn covers(&self, need: Option<(u32, u32)>) -> bool {
        let Some(img) = &self.image else { return true };
        match need {
            Some((w, h)) => !self.can_grow || (img.width >= w && img.height >= h),
            None => !self.can_grow,
        }
    }
}

/// What an answer to one of the compositor's requests is for.
enum Pending {
    /// The document behind a bound text field.
    Bind(NodeId),
    /// An edit to a bound text field's document, in its undo history's group.
    Splice { node: NodeId, group: u64 },
    /// Undoing one of a bound text field's change sets (Command-Z, or redo).
    Undo { node: NodeId, group: u64 },
    /// The document behind a bound text field again, after db refused one of
    /// its edits and the shown text stopped matching it.
    Resync(NodeId),
    /// The installed apps, for the launcher menu: under the Apps button, or at
    /// this point (a secondary click on the desktop).
    Launcher { at: Option<(f32, f32)> },
    /// The installed app `app`, for window `window`'s About: its name and version.
    About { window: u64, app: String },
    /// The installed app `app`, which is recording from the microphone: its name.
    Listener { app: String },
    /// passwordsd's answer to the passphrase that `ask_passphrase` request `id` gave it.
    Passphrase { id: u64 },
    /// The vault's status, for the passphrase prompt of that request.
    Vault { id: u64 },
    /// The printers, for the print dialog of `ask_print` request `id`.
    Printers { id: u64 },
    /// What printer `printer` can do, for that dialog.
    Printer { id: u64, printer: String },
    /// Clipboard history's clips past the most it keeps, to delete.
    OldClips,
    /// importd keeping a picture the user took of the screen.
    Kept,
    /// importd keeping a recording of the screen, which stopped by itself if `cut_short`.
    Filmed { cut_short: bool },
    /// Saying a part of the selected text aloud.
    Speech,
    /// session putting the machine to sleep; it answers once that's awake again.
    Suspend,
    /// The battery, read to see whether it's running out.
    Battery,
    /// When the next alarm is, just before the machine sleeps.
    NextAlarm,
    /// Whether a service has something on that an idle laptop should stay awake for.
    Idle(crate::idle::Question),
}

/// A bound text field following its document (see `Desktop::follows`).
#[derive(Default)]
struct Follow {
    /// Edits sent to db and not yet answered.
    in_flight: u32,
    /// The newest change set db made from the field's own edits.
    own: i64,
    /// The newest text that arrived while it couldn't be shown yet, and the
    /// change set it's as of.
    held: Option<(String, Option<i64>)>,
    /// db refused one of the field's edits, so the shown text has something the
    /// document doesn't, and offsets taken from it would land in the wrong
    /// place. No edits are sent until the document has been read again (once
    /// the edits in flight are answered) and its text shown.
    stale: bool,
}

impl Follow {
    /// Whether text as of change set `as_of` takes in all of the field's own
    /// answered edits. Parts and answers travel separately, so a part made
    /// before an edit can arrive after the edit's answer; shown, it would take
    /// back what was typed meanwhile. (Text from a db that doesn't say what it's
    /// as of is taken as current.)
    fn current(&self, as_of: Option<i64>) -> bool {
        self.in_flight == 0 && as_of.is_none_or(|a| a >= self.own)
    }
}

/// A pointer interaction in progress.
enum Drag {
    Slider(NodeId),
    /// A node whose app listens for `track`, held: the app hears where, from the
    /// node's top left, and did last at `at`, with these modifiers.
    Track {
        node: NodeId,
        at: Tracked,
    },
    /// A number field held, then dragged to change it (see `scrub`).
    Scrub(Scrub),
    /// Selecting a text field's or area's text with the pointer, by `unit`, from
    /// `origin` (the characters a double or triple click chose).
    Text {
        node: NodeId,
        unit: Unit,
        origin: (usize, usize),
    },
    /// Selecting read-only text (a page's, a selectable label's) with the
    /// pointer, by `unit`, from `origin` (the word or paragraph a double or
    /// triple click chose). Pressed on a link (`link`) and not yet moved from
    /// `from`: let go there, it follows the link.
    ReadText {
        node: NodeId,
        link: Option<usize>,
        from: (f32, f32),
        unit: Unit,
        origin: (Spot, Spot),
    },
    Split(NodeId),
    /// Dragging content to scroll it; `velocity` (pixels per second) carries on
    /// when it's let go.
    Scroll {
        node: NodeId,
        last: f32,
        velocity: f32,
    },
    /// Resizing an app window by `edges`, from where the pointer was (`from`), its
    /// content size then, and where its frame was (left and top edges move it).
    /// `last` is a new size the app hasn't been told yet, and `told` when it was
    /// last told one: the app hears at most one every [`LIVE_RESIZE`] during the
    /// drag, and the final one when it ends.
    Resize {
        window: u64,
        frame: NodeId,
        edges: Edges,
        from: (f32, f32),
        size: (u32, u32),
        pos: (f32, f32),
        last: Option<Reply>,
        told: Option<Instant>,
    },
    /// Dragging a scroll view's thumb, `grab` pixels below its top.
    Thumb {
        node: NodeId,
        grab: f32,
    },
    /// Dragging a table's sideways thumb, `grab` pixels in from its left.
    ThumbX {
        node: NodeId,
        grab: f32,
    },
    /// The button that opened a menu or a select's list is still held: letting go
    /// over an item chooses it, if the pointer moved.
    Menu {
        from: (f32, f32),
    },
    /// A row of a reorderable virtual list held, then dragged (see `reorder`).
    Reorder(Reorder),
    /// An app's node held, then dragged with the nodes that go with it (see
    /// `node_drag`).
    Nodes(NodeDrag),
    /// A press on a canvas being edited, then dragging its objects, a handle or a
    /// path's point (see `objects`).
    Canvas(Box<objects::CanvasDrag>),
    /// A canvas with `pan` held, moving its view with the pointer, which was last at
    /// `last` (on the canvas), while it's in the top window (`window`).
    Pan {
        canvas: NodeId,
        window: NodeId,
        last: (f32, f32),
    },
    /// Dragging the divider at table `list`'s column `col`'s right edge, from
    /// `from` (the pointer's x then), with the columns as they were then,
    /// laid out across `width`.
    Column {
        list: NodeId,
        col: usize,
        from: f32,
        start: Vec<table::Column>,
        width: f32,
    },
    /// A line between the columns of a table in a document, moved from `from` (the pointer's
    /// x then).
    TableEdge {
        node: NodeId,
        edge: crate::flow::ColumnEdge,
        from: f32,
        moved: bool,
    },
    /// A sortable column's title held: letting go on it sorts by it.
    Header {
        list: NodeId,
        col: usize,
    },
    /// Selecting a terminal's cells with the pointer, from `origin` (the word
    /// or row a double or triple click chose), by cells (`words` 0), words (1)
    /// or rows (2).
    Cells {
        node: NodeId,
        origin: (terminal::Place, terminal::Place),
        words: u8,
    },
}

/// Where a node tracked was last pressed, and what the modifiers held asked.
type Tracked = ((f32, f32), PointerMods);

/// Nodes a drag left where they were dropped, until their app answers the drop
/// (its next commit to `window`) or `until`: then they go to the places it gives
/// them, sliding there from where they were let go.
struct Settling {
    window: u64,
    nodes: Vec<NodeId>,
    until: Instant,
    /// Wait until the app's props agree with what's shown (an edit's), not just for
    /// its next commit.
    agree: bool,
    /// A copy was dragged: what stands where the nodes were, until they're back.
    stand_ins: Vec<NodeId>,
}

/// How long dropped nodes wait for their app's answer before sliding back: an
/// app that refuses a drop changes nothing, so sends no answer.
/// How many of the things a scroll view has shown (`place`) it keeps the place in.
const MAX_SCROLL_PLACES: usize = 64;

const SETTLE: Duration = Duration::from_millis(120);

/// Which edges of a window a resize moves.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Edges {
    left: bool,
    right: bool,
    top: bool,
    bottom: bool,
}

impl Edges {
    fn cursor(self) -> Shape {
        match (self.left || self.right, self.top || self.bottom) {
            (true, false) => Shape::ResizeEw,
            (false, true) => Shape::ResizeNs,
            _ if (self.left && self.top) || (self.right && self.bottom) => Shape::ResizeNwse,
            _ => Shape::ResizeNesw,
        }
    }
}

/// The part of a window's layers its snow cap is (see [`crate::scene::Layer::key`]):
/// one no dialog's is.
const CAP_PART: u32 = u32::MAX;
/// The draw-list key of snow knocked off windows: over them all.
const BURST_KEY: (NodeId, u32) = (NodeId::MAX - 1, 0);

/// How far inside and outside a window's edge the pointer can be and still resize
/// it (mostly outside, so a scrollbar at the edge stays usable), and how far along
/// an edge its corners reach.
const EDGE_IN: f32 = 3.0;
const EDGE_OUT: f32 = 5.0;
const CORNER: f32 = 16.0;
/// How far the pointer must move, holding the button that opened a list, before
/// letting go chooses the item under it.
const DRAG_TO_CHOOSE: f32 = 4.0;
/// A menu's text size, and the space either side of its options.
const MENU_TEXT: f32 = 14.0;
const MENU_PAD: f32 = 12.0;

/// What the pointer is over, for hover states and the cursor.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Over {
    Nothing,
    Edge(Edges),
    Control(NodeId),
    Divider(NodeId, bool),
    Thumb(NodeId),
    Title(u64),
    /// A divider between a table's columns.
    Column(NodeId),
    /// Text the pointer selects or edits.
    Text,
    /// A number to drag.
    Number,
    /// A canvas being edited, with the cursor for what's there.
    Editing(Shape),
    /// A link in a page.
    Link,
}

/// An open popup menu.
struct Menu {
    labels: Vec<String>,
    values: Vec<String>,
    /// Each item's submenu, as its items' (label, value): empty for a plain item.
    subs: Vec<Items>,
    highlight: usize,
    rect: Rect,
    purpose: MenuFor,
    /// The submenu open beside it, if any.
    sub: Option<Submenu>,
    /// Where everything is if it's a pie menu, rather than a list.
    pie: Option<pie::Pie>,
}

/// A submenu's items, as (label, value).
type Items = Vec<(String, String)>;

/// A submenu, open beside the item of its menu that it belongs to.
struct Submenu {
    /// The item it belongs to.
    of: usize,
    labels: Vec<String>,
    values: Vec<String>,
    highlight: usize,
    rect: Rect,
    /// Whether the arrow keys move in it, rather than in its menu.
    active: bool,
}

/// A marked stretch (`marks`) of text area `node`: characters `from` to `to`.
#[derive(Clone, Copy, PartialEq)]
struct Mark {
    node: NodeId,
    from: usize,
    to: usize,
}

#[derive(Clone, Copy)]
enum MenuFor {
    Select(NodeId),
    Menu(NodeId),
    /// A node's context menu (`context_menu`), opened by a secondary click.
    Context(NodeId),
    /// A secondary click on text (a text field or area, a terminal, read-only
    /// text): its Edit commands, then `context`'s own items, if a node there
    /// has a context menu. On a marked stretch of a text area whose app offers
    /// a menu for those (`mark_menu`), its items for `mark` come first.
    Edit {
        context: Option<NodeId>,
        mark: Option<Mark>,
    },
    /// The Apps menu, opened at a point on the desktop (a secondary click there)
    /// or under the Apps button (none): a widget chosen from it goes there.
    Launcher {
        at: Option<(f32, f32)>,
    },
    /// The emoji whose names match what's typed in a text area.
    Emoji(NodeId),
    /// An app window's app menu, from the button at its title bar's right end.
    App(u64),
}

/// The Apps menu's "Sleep" item's value. App ids are reverse domain names, so
/// none can be this.
const SLEEP_ITEM: &str = ":sleep";
/// Its "Screenshot" item's.
const SCREENSHOT_ITEM: &str = ":screenshot";
/// The value of its "Record Screen" item, or "Stop Recording".
const RECORD_ITEM: &str = ":record";
/// The Apps menu's "Restart" item's value.
const RESTART_ITEM: &str = ":restart";
/// The Apps menu's "Shut Down" item's value.
const SHUT_DOWN_ITEM: &str = ":shutdown";
/// The start of an Apps menu submenu item's value; its category follows.
const CATEGORY_ITEM: &str = ":category:";
/// The start of the value of a widget in the Apps menu's Widgets submenu: the
/// app's id follows, then `/` and the widget's (see [`widget_item`]).
const WIDGET_ITEM: &str = ":widget:";
/// The Apps menu's submenu of the widgets apps offer.
const WIDGETS_MENU: &str = "Widgets";
/// An app menu's "About" item's value; the app's own items' values are their
/// labels, so it starts with a character none of those can be told apart by.
const ABOUT_ITEM: &str = "\u{0}about";

/// Whether `s` looks like a blob's name: 64 lowercase hex digits (SHA-256).
/// The services an html node's `docFrom` may name: those that hold pages'
/// trees for the compositor to take with their `tree` method.
const TREE_SERVICES: [&str; 1] = [protocol::weblite::SERVICE];

fn is_blob_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Scene ids the desktop itself uses for overlays, above every other range. Each
/// overlay has its own 10,000, and [`prompt::PROMPT`] has `+ 20_000`: a shared id
/// would make one overlay's nodes replace another's, and share its styling.
const MENU: NodeId = 1 << 40;
/// An open submenu: a root child of its own (so it casts its own shadow), in the
/// menu's range.
const SUBMENU: NodeId = MENU + 5_000;
const SWITCHER: NodeId = (1 << 40) + 10_000;
/// The line showing where a dragged row would drop, and the outline on the row.
const DROP: NodeId = (1 << 40) + 30_000;
const ROW: f32 = 28.0;
/// How long an app has to answer when it's asked to close a window, without the
/// setting `window.close_grace_ms`, and the least and most that can say.
const CLOSE_GRACE: std::time::Duration = std::time::Duration::from_millis(1000);
const CLOSE_GRACES_MS: (f64, f64) = (100.0, 60_000.0);

/// The time a `window.close_grace_ms` setting's value asks for.
pub fn close_grace_from(value: Option<&Value>) -> std::time::Duration {
    match value.and_then(Value::as_f64) {
        Some(ms) => std::time::Duration::from_millis(ms.clamp(CLOSE_GRACES_MS.0, CLOSE_GRACES_MS.1) as u64),
        None => CLOSE_GRACE,
    }
}

/// How long the window switcher stays up after Alt+Tab.
const SWITCHER_SHOWS: Duration = Duration::from_millis(1200);
/// During a resize, the app is told its new size at most this often, so a layout
/// that depends on the size follows the drag rather than jumping at the end,
/// without its script redoing it for every pointer move.
pub const LIVE_RESIZE: Duration = Duration::from_millis(100);
/// A canvas's zoom is settled once it hasn't changed for this long: then its
/// picture is drawn sharp at the new zoom (see [`crate::canvas_plane`]).
pub const ZOOM_SETTLES: Duration = Duration::from_millis(150);
/// One that hasn't changed for this long has stopped: its curves are drawn sharp,
/// some each frame, and it settles once they all are...
const ZOOM_STOPS: Duration = Duration::from_millis(40);
/// ...or after this long.
const ZOOM_GIVES_UP: Duration = Duration::from_secs(2);
/// An animated background pauses while less than this share of the desktop shows.
const COVERED: f32 = 0.05;
/// How long the window manager's own motion takes: windows sliding in on a
/// workspace switch.
const MOVE: Duration = Duration::from_millis(180);
/// How far windows slide in when switching workspaces.
const SLIDE: f32 = 48.0;
/// How long a click on a shader node keeps it drawing every frame, for an
/// effect that plays out from it (a ripple).
const SHADER_CLICK: Duration = Duration::from_secs(6);
/// How long a new window waits for its app's first frame before its frame and
/// title fade in without it.
const REVEAL_WAIT: Duration = Duration::from_millis(300);
/// How far an arrow key scrolls a list the keyboard moves.
const SCROLL_STEP: f32 = 40.0;
/// How soon a second press on a list's row must follow the first to be a
/// double-click, which activates the row.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

pub struct Desktop {
    pub scene: Scene,
    /// Building draw lists since [`Desktop::take_phases`] last took it.
    draw_work: crate::stats::Work,
    pub wm: WindowManager,
    pub seat: Seat,
    pub apps: Apps,
    pub layout: Layout,
    pub clipboard: Clipboard,
    pub workspace: u32,
    focus: Option<NodeId>,
    edits: HashMap<NodeId, Edit>,
    /// Read-only text's selections (see `readtext`), by node.
    read_sels: HashMap<NodeId, ReadSel>,
    /// What each `html` page's app was last told is selected in it (empty
    /// for nothing), so it's told only of changes.
    told_selection: HashMap<NodeId, String>,
    /// What each html page is asked to find (see `find`), by node.
    finds: HashMap<NodeId, find::Finding>,
    /// Where Shift-Up and Shift-Down keep the caret across lines in read-only
    /// text: the node, and the x it started at.
    read_goal: Option<(NodeId, f32)>,
    /// The last press on text, for double and triple clicks.
    text_click: Option<TextClick>,
    /// Bound text fields following their documents, and for each, how many of
    /// its edits db hasn't answered yet, the newest change set they made, and
    /// the newest text that arrived meanwhile. Text that arrives while edits are
    /// in flight, or that's older than their change sets, can be older than
    /// what's shown, so it waits.
    follows: HashMap<NodeId, Follow>,
    /// Bound text fields' undo histories (see `texthistory`).
    histories: HashMap<NodeId, TextHistory>,
    /// The caret and selection each text widget last told its app, as [anchor, caret].
    selects_told: HashMap<NodeId, (usize, usize)>,
    /// The page the caret was on, and how many there were, as each document's app was
    /// last told.
    pages_told: HashMap<NodeId, (usize, usize, Option<usize>)>,
    drag: Option<Drag>,
    settling: Option<Settling>,
    /// Canvases being exported, waiting for their pictures.
    exports: Vec<exports::Export>,
    /// The canvas object last clicked, and when: a second click opens its points.
    object_click: Option<(NodeId, Instant)>,
    /// The control the pointer is over, which shows its `:hover` style.
    hovered: Option<NodeId>,
    /// The app window whose title bar the pointer is over, and the one being
    /// dragged by it.
    hovered_title: Option<u64>,
    /// The table with a row under the pointer (`_hover_row`).
    hovered_table: Option<NodeId>,
    /// The node under the pointer whose app listens for `hover`.
    hover_heard: Option<NodeId>,
    pressed_title: Option<u64>,
    /// The app window that's active (frontmost), whose title bar shows it.
    active_window: Option<u64>,
    /// The scroll view whose thumb is hovered or dragged.
    thumb: Option<NodeId>,
    /// The list row last pressed without modifiers, and when: a second press
    /// there soon after is a double-click.
    last_click: Option<(NodeId, usize, Instant)>,
    /// The pointer image to show.
    cursor: Shape,
    /// What Ctrl-K last cut, for Ctrl-Y to put back (Emacs's kill ring, one deep).
    kill_ring: String,
    /// When the user last pressed a key or the pointer: an app may raise its
    /// window soon after (`raise_window`).
    last_asked: Option<Instant>,
    /// The pointer is a finger on a touchscreen, so dragging content scrolls it.
    /// No backend reports touch input yet.
    pub touch: bool,
    /// Each app window's content area: its app, and the sheet it opened with.
    window_styles: HashMap<NodeId, (Option<String>, Option<std::sync::Arc<crate::style::Sheet>>)>,
    /// Edits to apps' sheets (`StyleSheet` documents), by app id.
    style_edits: HashMap<String, std::sync::Arc<crate::style::Sheet>>,
    /// Scroll views still moving after a drag, with their speed.
    coasting: Vec<(NodeId, f32)>,
    last_tick: Option<Instant>,
    /// What the desktop shows (the `desktop.background` setting).
    background: Background,
    /// How much still grain goes over it, 0 to 1 (the `desktop.grain` setting).
    background_grain: f32,
    /// Its animation time, for the animated kinds.
    background_clock: background::Clock,
    /// It changed and isn't on the desktop's nodes yet (the desktop may not exist).
    background_pending: bool,
    /// The launch key launched the assistant: show its floating window when it
    /// opens, rather than hiding it.
    summon_pending: bool,
    /// It moved on since the last frame was drawn: that frame is the background's.
    background_stepped: bool,
    /// What the background's frames cost, for the Inspector.
    background_meter: crate::stats::BackgroundMeter,
    /// Snow settled on windows' tops (epic #285), by frame, with the frame's rect
    /// the cap was last fitted to.
    snow_caps: HashMap<NodeId, (Cap, Rect)>,
    /// Where falling snow was at the last step, to land it on windows.
    snowfall: Snowfall,
    /// Each cap's quads as last drawn, with the depths and frame rect they were
    /// drawn for: drawn again only when one changes.
    cap_quads: HashMap<NodeId, (Vec<f32>, Rect, Vec<crate::scene::QuadItem>)>,
    /// The window being moved, watched for shakes, with when the drag started.
    shaking: Option<(NodeId, crate::shake::Shake, Instant)>,
    /// Snow knocked off windows, flying.
    burst: crate::snowburst::Burst,
    /// Windows hide all of the desktop, as of the last draw list: an animated
    /// background pauses.
    desktop_covered: bool,
    /// An animated background pauses while a window is moved or resized. On but to
    /// measure what it costs (drag-bench --keep-animating).
    background_drag_pause: bool,
    /// How many pixels a second an animated background may redraw, on a slow
    /// GPU (see [`background::within_budget`]); `None`, as often as it changes.
    animation_budget: Option<f64>,
    /// The screen's physical pixels, as of the last draw list: what an animated
    /// background's change costs about as much as redrawing, however much of the
    /// desktop shows (where little shows, the windows over it are redrawn too, as
    /// damage is a few rects).
    background_pixels: f64,
    /// The background is drawn on a plane of its own (#716), at this scale of the
    /// screen's: it costs only its own pixels at that scale, and the windows'
    /// frames nothing, so it doesn't pause while a window is moved.
    background_on_plane: Option<f32>,
    menu: Option<Menu>,
    /// The text area and the character where an emoji's name starts that Escape put
    /// the list away for: it stays away until another is typed.
    emoji_dismissed: Option<(NodeId, usize)>,
    switcher_until: Option<Instant>,
    /// The window that fills the screen, if one does.
    full_screen: Option<fullscreen::FullScreen>,
    /// The window the user's last key or press was meant for, and when.
    asked_of: Option<(NodeId, Instant)>,
    pending: HashMap<u64, Pending>,
    /// The selected text being said aloud (see `speaking`).
    speaking: Option<speaking::Speaking>,
    /// The web page asked for its selection, to say it.
    asked_page: Option<speaking::AskedPage>,
    next_token: u64,
    /// What audiod last said it's playing, for the media control and keys.
    audio: Option<Box<protocol::audio::AudioStatus>>,
    /// Who is recording from the microphone, for the top bar's sign.
    listening: listening::Listening,
    /// Whether the top bar says backups need looking at.
    backup_problem: bool,
    /// The disk documents are kept on is nearly full.
    disk_low: bool,
    /// The battery as the top bar shows it.
    battery: Option<crate::battery::Shown>,
    /// The volume Mute took away, for the next Mute to give back.
    muted_from: Option<f64>,
    outbox: Vec<Out>,
    /// Screenshots waiting for the backend, where it reads them back from the display
    /// (`captures`).
    shots: Vec<Shot>,
    /// Those the user took, which wait for a frame that no longer shows the choosing.
    next_shots: Vec<Shot>,
    /// What of the screen to take is being chosen.
    choosing: Option<choosing::Choosing>,
    /// How many screenshots are waiting or being written.
    shot_places: shots::Place,
    captures: bool,
    /// Recording the screen.
    recording: recording::Recording,
    /// Whether the Apps menu has Restart: on a device, not in a window on a Mac.
    restarts: bool,
    /// The lid and sleep of a machine that can suspend; elsewhere Sleep only turns the
    /// display off.
    lid: Option<crate::lid::Lid>,
    /// Watches for the battery running out.
    low_battery: crate::low_battery::Guard,
    /// Sleeping by itself on battery.
    idle: crate::idle::Idle,
    /// schedd was asked for the next alarm, for the sleep that's due.
    alarm_asked: bool,
    /// When videod last drew a frame of a video.
    video_at: Option<Instant>,
    /// Decoded images by blob hash; `None` while one is loading or if it failed.
    images: HashMap<String, Cached>,
    /// Pictures drawn all in one colour (a page's mask icons), by their
    /// [`crate::image::tinted_blob`] names: the picture each was made from,
    /// to make it again when that one changes, and the copy.
    tinted: HashMap<String, (std::sync::Arc<crate::image::Image>, std::sync::Arc<crate::image::Image>)>,
    /// When shader nodes' clock (`seconds()`) started.
    shader_epoch: Instant,
    /// The time held still (see [`Desktop::hold_time`]): what the menu bar's
    /// clock shows, and the seconds shaders and the background stand at.
    held_time: Option<(SystemTime, f32)>,
    /// The last press of the pointer: where (logical px) and when.
    last_press: Option<((f32, f32), Instant)>,
    /// Each shader node's last click on it, for its effect's `lab.click`.
    shader_clicks: HashMap<NodeId, ((f32, f32), Instant)>,
    /// Whether a shader node on screen wants drawing every frame.
    shader_live: bool,
    /// Which apps were allowed which blobs (`None` is a system window). An image
    /// node shows its blob only once its app was.
    blob_ok: std::collections::HashSet<(Option<String>, String)>,
    /// The held tree (service and id) each html node's page came from, for
    /// those given a `docFrom`; and the ones being fetched, by app.
    html_doc_from: HashMap<NodeId, (String, String)>,
    fetching_trees: std::collections::HashSet<(Option<String>, String, String)>,
    /// Blob fetches in flight, by who they're for.
    fetching: std::collections::HashSet<(Option<String>, String)>,
    /// Html nodes' pictures fetched only once near the view, not yet wanted:
    /// by Content-ID, relative path or URL in lower case (#1045).
    lazy_pictures: HashMap<NodeId, std::collections::HashSet<String>>,
    /// Html nodes' pictures whose size attributes fix their boxes, with the
    /// height per width those give, for the doc they were found in
    /// ([`crate::html::fixed_pictures`]).
    fixed_pictures: HashMap<NodeId, FixedPictures>,
    /// The sizes in the headers of pictures that have come for an app and aren't
    /// decoded yet: an html page lays out at them, so that each is decoded at the
    /// size it's shown at.
    header_sizes: HashMap<(Option<String>, String), (u32, u32)>,
    /// Blobs being decoded off this thread, until each is shown.
    decodes: crate::decode::Decodes,
    /// Blobs that arrived, their size set on their image nodes, to be decoded
    /// next frame for the size layout then gives those nodes.
    arrived: Vec<(String, Option<String>, Vec<u8>)>,
    /// Most bytes and images of new pixels shown (so uploaded) a frame.
    upload_budget: (usize, usize),
    /// Pictures bigger than this many bytes are uploaded a strip at a time before
    /// they're shown ([`Desktop::set_strip_uploads`]); they wait in `held`.
    strip_uploads: Option<usize>,
    held: Vec<crate::decode::Ready>,
    uses: u64,
    /// When idle images were last looked for, and whether any were waiting
    /// out their minute then ([`Desktop::expire_idle_images`]).
    images_swept: Option<(Instant, bool)>,
    /// Every app's grants, as permd last published them.
    pub grants: HashMap<String, AppGrants>,
    grants_version: i64,
    /// Prompts waiting; the first is shown.
    prompts: std::collections::VecDeque<Ask>,
    /// Screen sharing: on or off, who watches, who waits to (see [`crate::sharing`]).
    sharing: Sharing,
    /// Whether the display sleeps (see [`crate::sleep`]); the backends follow it.
    sleep: Sleep,
    /// The scroll wheel turned around (`input.reverse_scroll`).
    reverse_scroll: bool,
    /// How windows minimize (`appearance.minimize_effect`).
    pub minimize_effect: crate::winanim::MinimizeEffect,
    /// The Apps menu opens as a pie menu (the `desktop.pie_menu` setting).
    pie_menu: bool,
    /// Which keys Mod and Sys are, as the keymap profile in use says.
    mod_keys: ModKeys,
    /// Which modifiers ask what of the pointer, as that profile says too.
    pointer_keys: PointerKeys,
    /// The chords that ask for actions.
    keymap: Keymap,
    /// The profiles and apps' keys it's made from.
    keymaps: keymaps::Keymaps,
    /// Keyboards with keys of their own, and macro pads.
    devices: devices::Devices,
    /// How many times its usual step the scroll wheel scrolls (`input.scroll_speed`).
    scroll_speed: f32,
    /// The time zone the menu bar's clock shows (`time.zone`); the device's own without it.
    time_zone: Option<jiff::tz::TimeZone>,
    /// Where the user is, as the globe background faces it: the
    /// `location.place` setting's place and the time zone's city.
    home_place: Option<(f32, f32)>,
    zone_city: Option<(f32, f32)>,
    /// Caps Lock is another Control key (`input.caps_lock_is_control`); the
    /// backend reads it, as it turns keys into input.
    caps_lock_control: bool,
    /// Tapping a touchpad clicks (`input.tap_to_click`); the KMS backend sets it on
    /// each touchpad.
    tap_to_click: bool,
    /// How long a key is held before it repeats, and how many times a second
    /// (`input.key_repeat_delay`, `input.key_repeat_rate`); the KMS backend
    /// reads it, as it repeats keys itself.
    key_repeat: (std::time::Duration, f32),
    /// How a mouse moves the pointer (`input.pointer_speed`,
    /// `input.pointer_acceleration`); the KMS backend reads it, as it sets up
    /// the devices.
    pointer_motion: crate::input::PointerMotion,
    /// The actions held, by the keys down for them (see `holds`).
    holds: Vec<holds::Hold>,
    /// The keys down in surfaces, which hear when they come up.
    surface_keys: Vec<(NodeId, Key)>,
    shown_prompt: Option<prompt::Shown>,
    allow_focused: bool,
    /// Terminal nodes' screens and sessions.
    terms: HashMap<NodeId, terminal::View>,
    /// The last press on a terminal, for double and triple clicks: the node,
    /// the cell, how many presses in a row, and when.
    term_click: Option<(NodeId, terminal::Place, u8, Instant)>,
    /// Surface nodes' sessions and buffers.
    surfaces: HashMap<NodeId, surface::View>,
    /// The surfaces apps draw themselves, by app ([`crate::apps::owner_name`]) and
    /// id: the `offer_surface` request each is, whose parts tell the app about it.
    offers: HashMap<(String, String), u64>,
    /// The bytes of each root child's buffers (a window's frame's) as last drawn,
    /// which the backend passes on from its renderer: for the inspector.
    buffer_bytes: HashMap<NodeId, u64>,
    /// The surface a button went down on, which gets the pointer until it's let go.
    surface_press: Option<NodeId>,
    /// Screen pixels per logical pixel (2 on a Retina display), for surfaces'
    /// sizes: a page is drawn at the screen's own resolution.
    pixel_scale: f32,
    /// The renderer can sample dma-bufs in place, so surfaces may send them.
    dmabuf: bool,
    /// Dma-buf frames a newer one replaced, as (node, buffer, seq): handed back to
    /// their services by [`Desktop::frames_done`], once the GPU can't be reading them.
    replaced: Vec<(NodeId, u32, u64)>,
    /// The layout inspector's overlay (see [`crate::inspect`]).
    pub inspector: crate::inspect::Inspector,
    /// The open `inspect_pick` request, waiting for the user to click a node.
    picking: Option<Picking>,
    /// The open `inspect_highlight` request, boxing the node chosen in the Inspector.
    highlight: Option<Highlight>,
    /// The press a pick took: its release goes nowhere either.
    swallow_release: bool,
    /// Windows are drawn into buffers of their own (see [`crate::buffered`]): the
    /// `display.buffered_windows` setting, or `--buffered` until it's read. The
    /// backends' renderers follow it.
    buffered: bool,
    /// While buffered, copy opaque parts of buffers without blending: the
    /// `display.buffered_opaque` setting, or `--buffered-opaque`.
    buffered_opaque: bool,
    /// While buffered, draw a window being resized straight onto the screen: the
    /// `display.buffered_direct_resize` setting, or `--buffered-resize direct`.
    buffered_direct_resize: bool,
    /// The KMS backend flips to a frame once it's submitted, overlapping the next
    /// frame's CPU work with its GPU work: the `display.gpu_overlap` setting, or
    /// `--gpu-overlap` until it's read.
    gpu_overlap: bool,
    /// The KMS backend starts a frame as late as it can, to draw it from newer input:
    /// the `display.late_input` setting, or `--late-input` until it's read.
    late_input: bool,
    /// The KMS backend shows the frame on an overlay plane over the background (the
    /// `display.background_plane` setting, or `--background-plane` until it's read;
    /// on by default).
    background_plane: bool,
    /// Tint text by how it's drawn (the `display.curve_text_overlay` setting).
    /// The backends' renderers follow it.
    curve_overlay: bool,
    night: crate::night::NightShift,
    /// The monitor and the matrix that corrects for it, once the backend has read
    /// its EDID; the matrix is used with `color_correction` on.
    monitor: Option<crate::monitor::Monitor>,
    correction: Option<crate::night::Matrix>,
    color_correction: bool,
    /// The backlight and the gamma table.
    panel: crate::panel::Panel,
    /// Text from this many physical px up is drawn from its curves.
    curve_threshold: f32,
    text_weight: f32,
    /// The frames of the last whole second, for the `screen` method.
    frame_stats: protocol::scene::FrameStats,
    gpu_memory: protocol::scene::CompositorGpuMemory,
    /// Whether `inspect_input` may feed input in: off unless the backend was
    /// started with `--inject`.
    injected_input: bool,
    /// The computer whose mouse and keyboard control this one, if any.
    control: Option<control::Control>,
    /// The pointer went back to that computer, so it isn't shown here until it moves.
    pointer_away: bool,
    /// New windows' frames held back until their app's first commit, each with
    /// when it fades in without one.
    revealing: HashMap<NodeId, Instant>,
    /// Canvases being zoomed, each with when its zoom last changed: marked
    /// `_zooming` until [`ZOOM_SETTLES`] after, so the renderer shows their
    /// picture scaled meanwhile and draws it sharp once they stop (see
    /// [`crate::canvas_plane`]).
    zooming: HashMap<NodeId, Instant>,
    /// The last frame drew curves of theirs soft that it could draw sharp.
    soft: bool,
    /// Windows whose apps were asked to close them, and haven't answered.
    closing: HashMap<u64, closing::Closing>,
    /// Scripts' requests waiting to hear how those end.
    asked_closes: Vec<closing::AskedCloses>,
    /// How long they have to (`window.close_grace_ms`).
    close_grace: std::time::Duration,
    /// Where windows were before a restart, and telling session where they are.
    returning: returning::Returning,
}

impl Desktop {
    /// An empty desktop for a `w` by `h` screen, measuring text with the system's
    /// fonts plus the bundled UI font.
    pub fn new(w: f32, h: f32) -> Desktop {
        Desktop::with_fonts(w, h, crate::fonts::system())
    }

    /// Like [`Desktop::new`] with the given fonts (tests use the bundled font only).
    pub fn with_fonts(w: f32, h: f32, fonts: FontSystem) -> Desktop {
        let mut apps = Apps::new();
        apps.set_work_area(0.0, BAR_HEIGHT, w, h - BAR_HEIGHT);
        let mut scene = Scene::new();
        // The permission prompt keeps the built-in look, whatever a sheet's edits do.
        scene.pin_builtin(prompt::PROMPT);
        scene.pin_builtin(prompt::PROMPT_LIST);
        Desktop {
            scene,
            wm: WindowManager::under(BAR_HEIGHT),
            seat: Seat::new(w, h),
            apps,
            layout: Layout::new(fonts),
            draw_work: crate::stats::Work::default(),
            clipboard: Clipboard::default(),
            workspace: 1,
            focus: None,
            edits: HashMap::new(),
            read_sels: HashMap::new(),
            told_selection: HashMap::new(),
            finds: HashMap::new(),
            read_goal: None,
            text_click: None,
            follows: HashMap::new(),
            histories: HashMap::new(),
            selects_told: HashMap::new(),
            pages_told: HashMap::new(),
            holds: Vec::new(),
            surface_keys: Vec::new(),
            drag: None,
            settling: None,
            exports: Vec::new(),
            object_click: None,
            hovered: None,
            hovered_title: None,
            hovered_table: None,
            hover_heard: None,
            pressed_title: None,
            active_window: None,
            thumb: None,
            last_click: None,
            cursor: Shape::Arrow,
            touch: false,
            kill_ring: String::new(),
            last_asked: None,
            window_styles: HashMap::new(),
            style_edits: HashMap::new(),
            coasting: Vec::new(),
            last_tick: None,
            background: Background::Theme,
            background_grain: 0.0,
            background_clock: background::Clock::default(),
            background_pending: false,
            summon_pending: false,
            background_stepped: false,
            snow_caps: HashMap::new(),
            snowfall: Snowfall::default(),
            cap_quads: HashMap::new(),
            shaking: None,
            burst: crate::snowburst::Burst::default(),
            background_meter: crate::stats::BackgroundMeter::default(),
            desktop_covered: false,
            background_drag_pause: true,
            background_on_plane: None,
            animation_budget: None,
            background_pixels: 0.0,
            menu: None,
            emoji_dismissed: None,
            switcher_until: None,
            full_screen: None,
            asked_of: None,
            pending: HashMap::new(),
            speaking: None,
            asked_page: None,
            next_token: 1,
            audio: None,
            listening: Default::default(),
            backup_problem: false,
            disk_low: false,
            battery: None,
            muted_from: None,
            outbox: Vec::new(),
            shots: Vec::new(),
            next_shots: Vec::new(),
            choosing: None,
            shot_places: shots::Place::default(),
            captures: false,
            recording: Default::default(),
            restarts: false,
            lid: None,
            low_battery: Default::default(),
            idle: Default::default(),
            alarm_asked: false,
            video_at: None,
            images: HashMap::new(),
            tinted: HashMap::new(),
            shader_epoch: Instant::now(),
            held_time: None,
            last_press: None,
            shader_clicks: HashMap::new(),
            shader_live: false,
            blob_ok: Default::default(),
            html_doc_from: Default::default(),
            fetching_trees: Default::default(),
            fetching: Default::default(),
            lazy_pictures: HashMap::new(),
            fixed_pictures: HashMap::new(),
            header_sizes: HashMap::new(),
            decodes: Default::default(),
            arrived: Vec::new(),
            upload_budget: (crate::decode::UPLOAD_BYTES, crate::decode::MAX_UPLOADS),
            strip_uploads: None,
            held: Vec::new(),
            uses: 0,
            images_swept: None,
            grants: HashMap::new(),
            grants_version: -1,
            prompts: Default::default(),
            sharing: Sharing::new(crate::sharing::DEFAULT_PORT),
            control: None,
            pointer_away: false,
            sleep: Sleep::default(),
            reverse_scroll: false,
            minimize_effect: crate::winanim::MinimizeEffect::default(),
            returning: returning::Returning::default(),
            scroll_speed: 1.0,
            mod_keys: ModKeys::MAC,
            pointer_keys: PointerKeys::default(),
            keymap: Keymap::system(),
            keymaps: keymaps::Keymaps::new(),
            devices: devices::Devices::default(),
            pie_menu: false,
            time_zone: None,
            home_place: None,
            zone_city: None,
            caps_lock_control: false,
            tap_to_click: true,
            key_repeat: (
                std::time::Duration::from_millis(crate::key_repeat::DEFAULT_DELAY_MS as u64),
                crate::key_repeat::DEFAULT_RATE,
            ),
            pointer_motion: crate::input::PointerMotion::default(),
            shown_prompt: None,
            allow_focused: false,
            terms: HashMap::new(),
            term_click: None,
            surfaces: HashMap::new(),
            offers: HashMap::new(),
            buffer_bytes: HashMap::new(),
            surface_press: None,
            pixel_scale: 1.0,
            dmabuf: false,
            replaced: Vec::new(),
            inspector: Default::default(),
            picking: None,
            highlight: None,
            swallow_release: false,
            buffered: false,
            buffered_opaque: false,
            buffered_direct_resize: false,
            gpu_overlap: true,
            late_input: false,
            background_plane: true,
            curve_overlay: false,
            night: crate::night::NightShift::default(),
            monitor: None,
            correction: None,
            color_correction: false,
            panel: crate::panel::Panel::new(),
            curve_threshold: crate::curves::THRESHOLD,
            text_weight: crate::curves::DEFAULT_WEIGHT,
            frame_stats: protocol::scene::FrameStats::default(),
            gpu_memory: Default::default(),
            injected_input: false,
            revealing: HashMap::new(),
            zooming: HashMap::new(),
            soft: false,
            closing: HashMap::new(),
            asked_closes: Vec::new(),
            close_grace: CLOSE_GRACE,
        }
    }

    /// What each root child's buffers take, by its node, as the renderer drew
    /// them last (`Renderer::buffer_bytes_by_root`): the backend's to pass on
    /// after drawing, for the inspector.
    pub fn set_buffer_bytes(&mut self, by_root: HashMap<NodeId, u64>) {
        self.buffer_bytes = by_root;
    }

    /// What window `window` takes in the compositor: its nodes, its buffer, its
    /// pictures' pixels and its surfaces' frames (see [`InspectMemory`]).
    fn window_memory(&self, window: u64) -> InspectMemory {
        let Some(frame) = self.apps.frame_of(window) else { return InspectMemory::default() };
        let mut m = InspectMemory {
            buffer: self.buffer_bytes.get(&frame).copied().unwrap_or(0),
            ..Default::default()
        };
        let mut blobs = std::collections::HashSet::new();
        let mut stack = vec![frame];
        while let Some(id) = stack.pop() {
            let Some(node) = self.scene.node(id) else { continue };
            m.nodes += 1;
            stack.extend(&node.children);
            match node.kind {
                NodeKind::Image => {
                    let blob = node.props.get("blob").and_then(Value::as_str);
                    if let Some(blob) = blob.filter(|b| blobs.insert(*b)) {
                        let image = self.images.get(blob).and_then(|c| c.image.as_ref());
                        m.images += image.map_or(0, |i| i.rgba.len() as u64);
                    }
                }
                NodeKind::Surface => m.surfaces += self.surfaces.get(&id).map_or(0, surface::View::bytes),
                _ => {}
            }
        }
        m
    }

    /// [`crate::inspect::window_info`], with what the window takes.
    fn window_info(&self, window: u64, active: Option<NodeId>) -> Option<InspectWindow> {
        let mut info = crate::inspect::window_info(&self.scene, &self.apps, window, active)?;
        info.memory = self.window_memory(window);
        Some(info)
    }

    /// Whether windows are drawn into buffers of their own.
    /// Whether the renderer can sample dma-bufs in place
    /// ([`crate::headless::Offscreen::dmabuf_import`]): surfaces attached from now
    /// on are offered them, so a service drawing on the GPU sends its frames
    /// without a copy.
    pub fn set_dmabuf_import(&mut self, on: bool) {
        self.dmabuf = on;
    }

    /// Every frame drawn so far has finished on the GPU, so it reads no dma-buf a
    /// surface has since replaced: hand those back to their services, to draw into
    /// again. A backend calls this after each frame it waits for.
    pub fn frames_done(&mut self) {
        let frames = self.take_replaced();
        self.release_frames(frames);
    }

    /// The dma-buf frames replaced since the last call, for a backend that has to
    /// hold them longer than [`Desktop::frames_done`] does: one showing on a display
    /// plane is read until the display flips past it. Hand them back with
    /// [`Desktop::release_frames`].
    pub fn take_replaced(&mut self) -> Vec<ReplacedFrame> {
        std::mem::take(&mut self.replaced)
            .into_iter()
            .map(|(node, buffer, seq)| ReplacedFrame { node, buffer, seq })
            .collect()
    }

    /// Hand frames from [`Desktop::take_replaced`] back to their services.
    pub fn release_frames(&mut self, frames: Vec<ReplacedFrame>) {
        for ReplacedFrame { node, buffer, seq } in frames {
            let Some(view) = self.surfaces.get(&node) else { continue };
            let params = view.params(json!({"buffer": buffer, "seq": seq}));
            let service = view.service.clone();
            self.request(None, &service, protocol::surface::method::RELEASE, params);
        }
    }

    pub fn buffered_windows(&self) -> bool {
        self.buffered
    }

    /// The colour matrix the screen shows through now, if any: Night Shift's, then
    /// the monitor's correction.
    pub fn tint(&self) -> Option<crate::night::Matrix> {
        let correction = self.correction.filter(|_| self.color_correction);
        match (self.night.matrix(), correction) {
            (Some(n), Some(c)) => Some(crate::monitor::then(&n, &c)),
            (n, c) => n.or(c),
        }
    }

    /// The monitor the backend shows this on.
    pub fn set_monitor(&mut self, monitor: Option<crate::monitor::Monitor>) {
        self.correction = monitor.as_ref().and_then(crate::monitor::Monitor::correction);
        self.monitor = monitor;
        self.scene.mark_dirty();
    }

    /// What the backend's display can do: its backlight's level now, where it has one,
    /// and whether it has a gamma table.
    pub fn set_panel(&mut self, brightness: Option<u8>, has_gamma: bool) {
        self.panel.brightness = brightness;
        self.panel.has_gamma = has_gamma;
    }

    /// The backlight's level as it should be, where there is one.
    pub fn brightness(&self) -> Option<u8> {
        self.panel.brightness
    }

    /// The gamma to show the picture with, 1 for as it is.
    pub fn gamma(&self) -> f32 {
        self.panel.gamma
    }

    /// A brightness key: a step from where it is, said on screen and kept as the setting.
    fn step_brightness(&mut self, up: bool) {
        let Some(now) = self.panel.brightness else {
            return log::info!("desktop: a brightness key, but the display has no backlight to set");
        };
        let percent = crate::panel::stepped(now, up);
        self.panel.brightness = Some(percent);
        let (method, params) = match &self.panel.doc {
            Some(doc) => ("update", json!({"id": doc, "patch": {"value": percent}})),
            None => {
                let data = json!({"key": crate::panel::BRIGHTNESS_KEY, "value": percent});
                ("create", json!({"type": "Setting", "data": data}))
            }
        };
        self.request(None, protocol::db::SERVICE, method, params);
        self.show_note(&format!("Brightness {percent}%"));
    }

    /// Correct colours for the monitor, or not.
    pub fn set_color_correction(&mut self, on: bool) {
        if on != self.color_correction {
            self.color_correction = on;
            self.scene.mark_dirty();
        }
    }

    /// Whether text is tinted by how it's drawn (see [`crate::curves`]).
    pub fn curve_overlay(&self) -> bool {
        self.curve_overlay
    }

    /// Tint text by how it's drawn, or not, from the next frame: redrawn whole.
    pub fn set_curve_overlay(&mut self, on: bool) {
        if on != self.curve_overlay {
            self.curve_overlay = on;
            self.scene.mark_dirty();
        }
    }

    /// From how many physical px text is drawn from its curves.
    pub fn curve_threshold(&self) -> f32 {
        self.curve_threshold
    }

    /// Draw text from its curves from `px` physical px up (`None`: the default,
    /// [`crate::curves::THRESHOLD`]), from the next frame: redrawn whole.
    pub fn set_curve_threshold(&mut self, px: Option<f32>) {
        let px = px.filter(|p| *p >= 0.0).unwrap_or(crate::curves::THRESHOLD);
        if px != self.curve_threshold {
            self.curve_threshold = px;
            self.scene.mark_dirty();
        }
    }

    /// How much heavier dark text is drawn, 0 to 1.
    pub fn text_weight(&self) -> f32 {
        self.text_weight
    }

    /// Draw dark text heavier, from the next frame: redrawn whole.
    pub fn set_text_weight(&mut self, weight: f32) {
        if weight != self.text_weight {
            self.text_weight = weight;
            self.scene.mark_dirty();
        }
    }

    /// The backends' frame counts for the last whole second, which apps read
    /// with `screen`.
    pub fn set_frame_stats(&mut self, stats: protocol::scene::FrameStats) {
        self.frame_stats = stats;
    }

    /// The GPU memory the renderer and the display hold, which tools and sysmond read
    /// with `gpu_memory`: the backends' to pass on about once a second. The surfaces'
    /// shared frames are added here, as the desktop holds those, whether the GPU or
    /// a display plane shows them.
    pub fn set_gpu_memory(&mut self, mut held: protocol::scene::CompositorGpuMemory) {
        held.surfaces += self.surfaces.values().map(surface::View::shared_bytes).sum::<u64>();
        self.gpu_memory = held.summed();
    }

    /// The backends' last frame drew curves of a canvas being zoomed soft, that
    /// more frames would draw sharp ([`crate::render::FrameStats::soft`]).
    pub fn set_soft(&mut self, soft: bool) {
        self.soft = soft;
    }

    /// Draw windows into buffers of their own, or not, from the next frame: redrawn
    /// whole, so it shows at once.
    /// Let tools feed pointer and keyboard input in with `inspect_input`. The
    /// backends call this with `--inject`, which is off unless given.
    pub fn allow_injected_input(&mut self, on: bool) {
        self.injected_input = on;
    }

    pub fn set_buffered_windows(&mut self, on: bool) {
        if on != self.buffered {
            self.buffered = on;
            self.scene.mark_dirty();
        }
    }

    /// Let the next frame's CPU work overlap this one's GPU work (see [`Call::GpuOverlap`]).
    /// The picture is the same, so nothing is redrawn for it.
    pub fn set_gpu_overlap(&mut self, on: bool) {
        self.gpu_overlap = on;
    }

    /// Start frames as late as they can be (see [`crate::pacing`]).
    pub fn set_late_input(&mut self, on: bool) {
        self.late_input = on;
    }

    pub fn late_input(&self) -> bool {
        self.late_input
    }

    /// Whether the KMS backend flips to a frame once it's submitted.
    pub fn gpu_overlap(&self) -> bool {
        self.gpu_overlap
    }

    /// Show the frame on an overlay plane over the background (see
    /// [`Call::BackgroundPlane`]). The picture is the same, so nothing is redrawn.
    pub fn set_background_plane(&mut self, on: bool) {
        self.background_plane = on;
    }

    /// Whether the KMS backend shows the frame over a background plane.
    pub fn background_plane(&self) -> bool {
        self.background_plane
    }

    /// While buffered, copy the opaque parts of windows' buffers without blending.
    /// The picture is the same, so nothing is redrawn for it.
    pub fn set_buffered_opaque(&mut self, on: bool) {
        self.buffered_opaque = on;
    }

    /// While buffered, draw a window being resized straight onto the screen.
    pub fn set_buffered_direct_resize(&mut self, on: bool) {
        self.buffered_direct_resize = on;
    }

    /// How the backends' renderers draw while buffered, this frame: which choices
    /// are on, and the window being resized, if it's to be drawn straight on.
    pub fn buffering(&self) -> crate::render::Buffering {
        let resizing = match &self.drag {
            Some(Drag::Resize { frame, .. }) if self.buffered_direct_resize => Some(*frame),
            _ => None,
        };
        crate::render::Buffering {
            opaque: self.buffered_opaque,
            direct: resizing.into_iter().collect(),
            ..Default::default()
        }
    }

    /// The screen is `w` by `h` (at startup, or after a resize): keep the pointer,
    /// maximized windows and the shell in step.
    pub fn set_screen(&mut self, w: f32, h: f32) {
        self.seat.set_bounds(w, h);
        self.apps.set_work_area(0.0, BAR_HEIGHT, w, h - BAR_HEIGHT);
        for reply in self.apps.refill_screen(&mut self.scene, (w, h)) {
            self.send(Some(reply));
        }
        for reply in self.apps.fit_heights(&mut self.scene) {
            self.send(Some(reply));
        }
        shell::install(&mut self.scene, w, self.workspace);
        let clock = shell::clock_text(self.wall_clock(), self.time_zone.as_ref());
        shell::set_clock(&mut self.scene, &clock);
        // install puts the media control back as it started: hidden.
        shell::set_media(&mut self.scene, media::shown(self.audio.as_deref()).as_ref());
        shell::set_backup_notice(&mut self.scene, self.backup_problem);
        shell::set_disk_notice(&mut self.scene, self.disk_low);
        shell::set_battery(&mut self.scene, w, self.battery);
        self.show_listening();
        self.show_prompt();
    }

    /// What [`Desktop::tick`] has for the bus (a resizing app's new size). Input
    /// and calls return theirs directly.
    pub fn take_outs(&mut self) -> Vec<Out> {
        self.drain()
    }

    fn drain(&mut self) -> Vec<Out> {
        self.check_full_screen();
        self.end_lapsed_holds();
        self.end_lapsed_pan();
        if self.sharing.take_changed() {
            self.show_sharing();
        }
        std::mem::take(&mut self.outbox)
    }

    fn send(&mut self, reply: Option<Reply>) {
        if let Some(r) = reply {
            self.outbox.push(part(r));
        }
    }

    fn event(&mut self, node: NodeId, event: &str, value: Value) {
        let reply = self.apps.event(node, event, Some(value));
        self.send(reply);
    }

    fn request(&mut self, pending: Option<Pending>, to: &str, method: &str, params: Value) {
        let token = match pending {
            Some(p) => {
                let t = self.next_token;
                self.next_token += 1;
                self.pending.insert(t, p);
                t
            }
            None => 0,
        };
        self.outbox.push(Out::Request { token, to: to.into(), method: method.into(), params });
    }

    fn set(&mut self, id: NodeId, v: Value) {
        self.scene.apply(SceneOp::Set { id, props: props(v) });
    }

    fn prop<'a>(&'a self, id: NodeId, key: &str) -> Option<&'a Value> {
        self.scene.node(id)?.props.get(key)
    }

    /// Screen pixels per logical pixel; surfaces are sized in screen pixels.
    pub fn set_pixel_scale(&mut self, scale: f32) {
        if scale > 0.0 && scale != self.pixel_scale {
            self.pixel_scale = scale;
            self.size_surfaces();
        }
    }

    fn kind(&self, id: NodeId) -> Option<NodeKind> {
        self.scene.node(id).map(|n| n.kind)
    }

    /// Lay out the scene if it changed, and update what depends on layout:
    /// scroll extents, split dividers, virtual lists' visible rows.
    pub fn relayout(&mut self) {
        // Hiding a window needn't lay anything out, so before the check below.
        self.show_surfaces();
        // Pictures scrolled near the view.
        self.want_near_pictures();
        // While a window is being resized, html pages are laid out only as far
        // as can be seen; however the resize ends, they're laid out whole after.
        let live = matches!(self.drag, Some(Drag::Resize { .. }));
        if self.layout.live_resize && !live {
            self.layout.settle(&mut self.scene);
        }
        self.layout.live_resize = live;
        if !self.scene.needs_layout() {
            return;
        }
        // Title bars as tall as the sheet says, before laying windows out.
        self.fit_title_bars();
        // A list placed by its own props is in no layout tree, but changing it
        // (its `count`, `_scroll_row`) needs what follows all the same, as does
        // a scroll view asked to scroll (`_scroll_y`).
        let marks = self.scene.layout_marks();
        let touched: Vec<NodeId> = if marks.all {
            self.scene.ids().collect()
        } else {
            marks.deep.iter().chain(&marks.shallow).copied().collect()
        };
        let lists: Vec<NodeId> = touched
            .iter()
            .copied()
            .filter(|&id| matches!(self.kind(id), Some(NodeKind::Vlist | NodeKind::Scroll)))
            .collect();
        self.layout.run(&mut self.scene);
        // A new page laid out only down to its first screen: the rest in the
        // next frame, which this asks for.
        self.layout.finish(&mut self.scene);
        self.want_near_pictures();
        // Text areas whose text, marks or size may have changed place their
        // marks again (`marks`, character ranges, become `_marks`, rects).
        let touched_areas: Vec<NodeId> =
            touched.iter().copied().filter(|&id| self.kind(id) == Some(NodeKind::TextArea)).collect();
        let touched_canvases = touched.clone();
        let areas: HashSet<NodeId> = (touched.into_iter().chain(self.scene.last_laid().iter().copied()))
            .filter(|&id| {
                self.kind(id) == Some(NodeKind::TextArea)
                    && text::MARKS
                        .iter()
                        .any(|(a, b)| self.prop(id, a).is_some() || self.prop(id, b).is_some())
            })
            .collect();
        for area in areas {
            self.show_marks(area);
        }
        // Those that hold a document show the part of it that's in view, and so do
        // those whose pages have a thing put on them, or pinned elsewhere.
        let on_pages: Vec<NodeId> = (touched_canvases.iter())
            .filter_map(|&id| {
                self.scene.on_document(id).or_else(|| self.scene.on_document(self.scene.parent(id)?))
            })
            .collect();
        let documents: HashSet<NodeId> = (touched_areas.iter().chain(self.scene.last_laid()))
            .copied()
            .filter(|&id| self.layout.flow(id).is_some())
            .chain(on_pages)
            .collect();
        for area in documents {
            self.show_document(area);
        }
        // Text areas with line numbers number what shows now (and those that
        // stopped having them put them away).
        let tasked: Vec<NodeId> = (touched_areas.iter().chain(self.scene.last_laid()))
            .copied()
            .filter(|&id| self.prop(id, "syntax").is_some() || self.prop(id, "_tasks").is_some())
            .collect();
        let numbered: Vec<NodeId> = (touched_areas.into_iter().chain(self.scene.last_laid().iter().copied()))
            .filter(|&id| self.prop(id, "lineNumbers").is_some() || self.prop(id, "_gutter").is_some())
            .collect();
        for area in numbered {
            self.show_gutter(area);
        }
        // Checkboxes over the tasks that show, now the numbers have their room.
        for area in tasked {
            self.show_tasks(area);
        }
        self.size_terminals();
        self.size_surfaces();
        self.size_images();
        // Pages laid out again find again what they were asked to find.
        self.refind();
        // The focused text widget may have been focused before it was laid out (a
        // dialog's first field, as the dialog opens), or changed size: put its
        // caret and scroll right for the size it has now.
        if let Some(f) = self.focus
            && matches!(self.kind(f), Some(NodeKind::TextField | NodeKind::TextArea))
            && self.edits.contains_key(&f)
        {
            self.show_caret(f);
        }
        // Only what was just laid out can have changed size, and the lists changed.
        let laid: HashSet<NodeId> = self.scene.last_laid().iter().copied().collect();
        let ids: Vec<(NodeId, NodeKind)> = (self.scene.last_laid().iter().copied())
            .chain(lists.into_iter().filter(|id| !laid.contains(id)))
            .filter_map(|id| self.kind(id).map(|k| (id, k)))
            .filter(|(_, k)| matches!(k, NodeKind::Scroll | NodeKind::Split | NodeKind::Vlist))
            .collect();
        for (id, kind) in ids {
            match kind {
                NodeKind::Scroll => {
                    // It shows something else now (`place` changed): how far
                    // the last was scrolled is kept, and this one starts
                    // where it was left, or at its top. Before the content's
                    // new length moves anything.
                    let place = self.prop(id, "place").and_then(Value::as_str).map(str::to_string);
                    let last = self.prop(id, "_place").and_then(Value::as_str).map(str::to_string);
                    if place != last {
                        let mut places = match self.prop(id, "_places") {
                            Some(Value::Object(m)) => m.clone(),
                            _ => serde_json::Map::new(),
                        };
                        let had = last.is_some();
                        if let Some(last) = last {
                            let now = self.prop(id, "_scroll").and_then(Value::as_f64).unwrap_or(0.0);
                            places.insert(last, json!(now));
                        }
                        let to =
                            place.as_ref().and_then(|p| places.get(p)).and_then(Value::as_f64).unwrap_or(0.0);
                        while places.len() > MAX_SCROLL_PLACES {
                            let Some(first) = places.keys().find(|k| Some(*k) != place.as_ref()).cloned()
                            else {
                                break;
                            };
                            places.remove(&first);
                        }
                        self.set(id, json!({"_place": place, "_places": places}));
                        // Not at first (there's nothing to leave), nor over
                        // a place the app asked for with it.
                        let asked = self.prop(id, "_scroll_y").is_some_and(|v| !v.is_null());
                        if had && !asked {
                            self.set(id, json!({"_scroll_y": to}));
                        }
                    }
                    let content = self.scene.scroll_content(id).map_or(0.0, |c| c.1);
                    let before = self.prop(id, "_content").and_then(Value::as_f64);
                    let hold = self.prop(id, "_scroll_hold").and_then(Value::as_bool) == Some(true);
                    if before != Some(content as f64) {
                        self.set(id, json!({"_content": content}));
                    }
                    if hold {
                        self.set(id, json!({"_scroll_hold": null}));
                    }
                    // Content added above what shows leaves it where it is. Else
                    // back within the content, if that got shorter or the view taller.
                    let added = if hold { content - before.unwrap_or(0.0) as f32 } else { 0.0 };
                    self.scroll_by(id, added);
                    // A point the app asked to see, at the top (as near as the
                    // content allows).
                    if let Some(y) = self.prop(id, "_scroll_y").and_then(Value::as_f64) {
                        self.set(id, json!({"_scroll_y": null}));
                        let now = self.prop(id, "_scroll").and_then(Value::as_f64).unwrap_or(0.0);
                        self.scroll_by(id, (y.max(0.0) - now) as f32);
                    }
                    self.scroll_near_top(id);
                }
                NodeKind::Split => {
                    let vertical = self.prop(id, "vertical").and_then(Value::as_bool) == Some(true);
                    let panes = self.scene.node(id).map(|n| n.children.clone()).unwrap_or_default();
                    let hidden = |c: &NodeId| self.prop(*c, "hidden").and_then(Value::as_bool) == Some(true);
                    let first = panes.first().and_then(|&c| self.scene.layout_rect(c));
                    if panes.iter().any(hidden) {
                        // The other pane has all the room, and nothing to divide.
                        if self.prop(id, "_divider").is_some_and(|v| !v.is_null()) {
                            self.set(id, json!({"_divider": null}));
                        }
                    } else if let Some(r) = first {
                        let at = if vertical { r.y + r.h } else { r.x + r.w };
                        if self.prop(id, "_divider").and_then(Value::as_f64) != Some(at as f64) {
                            self.set(id, json!({"_divider": at}));
                        }
                    }
                }
                _ => {
                    // A row the app asked to see, at the top.
                    if let Some(row) = self.prop(id, "_scroll_row").and_then(Value::as_f64) {
                        self.set(id, json!({"_scroll_row": null}));
                        let h = num(&self.scene.node(id).expect("exists").props, "row_height", 28.0).max(1.0);
                        let now = num(&self.scene.node(id).expect("exists").props, "_scroll", 0.0);
                        self.scroll_by(id, row.max(0.0) as f32 * h - now);
                    }
                    // A selection the app chose: scrolled just enough to show
                    // its first row, as the keyboard moving to it would.
                    if let Some(row) = self.prop(id, "_reveal_row").and_then(Value::as_u64) {
                        self.set(id, json!({"_reveal_row": null}));
                        self.scroll_to_row(id, row as usize);
                    }
                    // Back within its rows, if it got shorter (a search narrowing
                    // a scrolled list): scroll_by clamps, then reports the rows.
                    self.scroll_by(id, 0.0);
                    // Back within its columns, if it got wider.
                    self.scroll_x_by(id, 0.0);
                }
            }
        }
    }

    /// Make window `window` tall enough that its scroll views show all their
    /// content, so one picture shows the whole window (`app-shot` does this).
    /// Only the outermost scroll views count; one whose height doesn't follow the
    /// window's stays as it is. It can end up taller than the screen, which the
    /// picture's then is too. Returns the event telling the app its new size, if
    /// it changed.
    pub fn fit_window_to_content(&mut self, window: u64) -> Vec<Out> {
        let mut reply = None;
        let mut before = f32::INFINITY;
        loop {
            self.relayout();
            let Some(content) = self.apps.content_of(window) else { break };
            let hidden = self.outer_scrolls(content).into_iter().filter_map(|id| {
                let shown = self.scene.layout_rect(id)?.h;
                Some(self.scene.scroll_content(id)?.1 - shown)
            });
            let extra = hidden.fold(0.0, f32::max).ceil();
            // Done, or growing the window didn't show more (the view has a set height).
            if extra < 1.0 || extra >= before {
                break;
            }
            before = extra;
            let Some((w, h)) = self.apps.size_of(window) else { break };
            match self.apps.resize_past_screen(&mut self.scene, window, w, h + extra as u32) {
                Some(r) => reply = Some(r),
                None => break,
            }
        }
        self.send(reply);
        self.drain()
    }

    /// Move window `window` to (`x`, `y`) and size its content `w` by `h`
    /// logical pixels, as dragging and resizing it would: for pictures of a
    /// desktop arranged just so (app-host's desktop-shot example).
    pub fn place_window(&mut self, window: u64, x: f32, y: f32, w: u32, h: u32) -> Vec<Out> {
        if let Some(frame) = self.apps.frame_of(window) {
            self.set(frame, json!({"x": x, "y": y}));
        }
        let reply = self.apps.resize(&mut self.scene, window, w, h);
        self.send(reply);
        self.drain()
    }

    /// Hold time still, for pictures that come out the same every time
    /// (app-host's desktop-shot example): the menu bar's clock shows `wall`, and
    /// animated shaders and the animated background stand at `seconds`.
    pub fn hold_time(&mut self, wall: SystemTime, seconds: f32) {
        self.held_time = Some((wall, seconds));
        if self.scene.node(TOP_BAR).is_some() {
            shell::set_clock(&mut self.scene, &shell::clock_text(wall, self.time_zone.as_ref()));
        }
        self.scene.mark_dirty();
    }

    /// What time the menu bar's clock shows: now, unless it's held.
    pub(super) fn wall_clock(&self) -> SystemTime {
        self.held_time.map_or_else(SystemTime::now, |(wall, _)| wall)
    }

    /// The scroll views under `id` that aren't inside another scroll view.
    fn outer_scrolls(&self, id: NodeId) -> Vec<NodeId> {
        let mut found = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let Some(node) = self.scene.node(n) else { continue };
            if node.kind == NodeKind::Scroll && n != id {
                found.push(n);
            } else {
                stack.extend(&node.children);
            }
        }
        found
    }

    /// The scene, laid out, as a draw list, with images' pixels attached.
    pub fn draw_list(&mut self) -> crate::scene::DrawList {
        self.mark_active();
        // New windows' title backings fit their titles, measured now that whether
        // each is active is known, so measuring (which works out styles) doesn't
        // make the title's first look a transition.
        self.fit_title_bars();
        for window in self.apps.unmeasured_titles() {
            self.measure_title(window);
        }
        self.relayout();
        let started = Instant::now();
        let styles_before = self.scene.style_work().time;
        let mut list = self.scene.draw_list();
        self.draw_snow_caps(&mut list);
        if !self.burst.is_empty() {
            let mut quads = Vec::new();
            self.burst.quads(&mut quads);
            list.layers.push(crate::scene::Layer {
                key: BURST_KEY,
                quads,
                texts: Vec::new(),
                images: Vec::new(),
                paths: Vec::new(),
                effect: None,
                transform: None,
                canvas: None,
                scroll: None,
                links: None,
                zooming: 0,
            });
        }
        if self.background.rate().is_some() {
            list.particles = self.background.particles(self.background_clock.seconds());
            let shows = Self::desktop_shows(&list);
            // Slivers (a translucent bar, a maximized window's corners) don't count:
            // they'd keep it going for next to nothing.
            let screen = list.layers.first().and_then(|l| l.quads.first()).map_or(0.0, |q| q.rect.area());
            self.desktop_covered = shows.iter().map(Rect::area).sum::<f32>() < COVERED * screen;
            self.background_pixels = f64::from(screen * self.pixel_scale * self.pixel_scale);
            list.backdrop_damage = Some(shows);
        } else {
            self.desktop_covered = false;
        }
        let styles = self.scene.style_work().time.saturating_sub(styles_before);
        self.draw_work.add(started.elapsed().saturating_sub(styles), self.scene.drawn());
        let (now, cursor) = (Instant::now(), self.seat.cursor());
        let mut live = false;
        for item in list.layers.iter_mut().flat_map(|l| l.images.iter_mut()) {
            fill_pixels(&self.images, &mut self.tinted, item);
            if let Some(spec) = item.shader.as_mut() {
                live |= self.fill_shader(std::sync::Arc::make_mut(spec), item.rect, cursor, now);
            }
            // Those in a group with effects, copied only if there are any.
            if let Some(group) = item.group.as_mut()
                && group.any_image(&|i| i.group.is_none())
            {
                std::sync::Arc::make_mut(group).each_image(&mut |i| {
                    fill_pixels(&self.images, &mut self.tinted, i);
                    if let Some(spec) = i.shader.as_mut() {
                        live |= self.fill_shader(std::sync::Arc::make_mut(spec), i.rect, cursor, now);
                    }
                });
            }
        }
        self.shader_live = live;
        // The picture a scroll view has for its plane holds images of its own, some
        // past what the frame shows.
        for part in list.layers.iter_mut().filter_map(|l| l.scroll.as_mut()) {
            if part.picture.iter().any(|l| !l.images.is_empty()) {
                for item in std::sync::Arc::make_mut(&mut part.picture).iter_mut().flat_map(|l| &mut l.images)
                {
                    fill_pixels(&self.images, &mut self.tinted, item);
                }
            }
        }
        // Magnifiers show what's below them, now that it has its pictures.
        crate::lens::fill(&mut list, self.pixel_scale);
        self.shader_clicks.retain(|_, (_, at)| now.duration_since(*at) < SHADER_CLICK);
        self.inspect_chosen();
        if self.inspector.active() {
            self.inspector.note_frame(&list, Instant::now());
            // Layout may have moved things under a pointer that stayed put.
            self.inspect_hover();
            let outline =
                self.top_window().and_then(|f| self.apps.window_of(f)).and_then(|w| self.apps.content_of(w));
            let layout = &mut self.layout;
            let layer = self.inspector.layer(
                &self.scene,
                &self.apps,
                outline,
                self.seat.bounds(),
                &mut |text, font| layout.text_width(text, font),
            );
            list.layers.push(layer);
        }
        list.layers.extend(self.recorded_edge_layer());
        list.layers.extend(self.choosing_layer());
        list.layers.extend(self.pointer_layer());
        self.shots.append(&mut self.next_shots);
        list
    }

    /// Put each window's snow cap in `list`, a layer of its own just before the
    /// window's first: over what's below, under the window, which hides the lumps'
    /// lower halves (see [`crate::snowcap::quads`]); and kept apart so snow landing
    /// doesn't change the window's layer (its buffer, its cached draw list). It
    /// moves and fades with the window's effect.
    fn draw_snow_caps(&mut self, list: &mut crate::scene::DrawList) {
        // Gone (closed, and its ghost faded): forgotten. Resized: fitted now, so snow
        // spills as the edge passes, not at the next snowfall step.
        let scene = &self.scene;
        self.snow_caps.retain(|f, _| scene.node(*f).is_some() || scene.has_ghost(*f));
        let resized: Vec<(NodeId, Rect)> = self
            .snow_caps
            .iter()
            .filter_map(|(&f, (_, at))| {
                Some((f, self.scene.local_rect(f)?)).filter(|(_, r)| (r.w - at.w).abs() > 0.01)
            })
            .collect();
        for (frame, r) in resized {
            self.fit_snow_cap(frame, r);
        }
        self.cap_quads.retain(|f, _| self.snow_caps.contains_key(f));
        if self.snow_caps.is_empty() {
            return;
        }
        for (&frame, (cap, at)) in &self.snow_caps {
            if cap.is_bare() {
                continue;
            }
            // A ghost is where the window last was.
            let rect = self.scene.local_rect(frame).unwrap_or(*at);
            let Some(first) = list.layers.iter().position(|l| l.key.0 == frame) else { continue };
            let drawn =
                self.cap_quads.entry(frame).or_insert_with(|| (Vec::new(), Rect::INFINITE, Vec::new()));
            if drawn.0 != cap.heights() || drawn.1 != rect {
                drawn.2.clear();
                crate::snowcap::quads(cap, rect, &mut drawn.2);
                (drawn.0, drawn.1) = (cap.heights().to_vec(), rect);
            }
            let layer = crate::scene::Layer {
                key: (frame, CAP_PART),
                quads: drawn.2.clone(),
                texts: Vec::new(),
                images: Vec::new(),
                paths: Vec::new(),
                effect: list.layers[first].effect,
                transform: None,
                canvas: None,
                scroll: None,
                links: None,
                zooming: 0,
            };
            list.layers.insert(first, layer);
        }
    }

    /// How layout came by its trees since this was last called, for the log.
    pub fn take_layout_paths(&mut self) -> crate::layout::Paths {
        self.layout.take_paths()
    }

    /// The styling and layout done since [`Desktop::take_phases`] last took them:
    /// read before and after a call, the difference is the call's own.
    pub fn call_parts(&self) -> crate::stats::CallParts {
        let layout = self.layout.work();
        crate::stats::CallParts {
            styles: self.scene.style_work().time,
            layout: layout.time,
            nodes: layout.nodes,
        }
    }

    /// The CPU work of getting frames ready since this was last called: computing
    /// styles, laying out and building draw lists (for draw lists, `nodes` counts
    /// the items drawn again, not those kept from the frame before).
    pub fn take_phases(&mut self) -> crate::stats::Phases {
        crate::stats::Phases {
            styles: self.scene.take_style_work(),
            layout: self.layout.take_work(),
            html: self.layout.take_html_work(),
            draw_list: std::mem::take(&mut self.draw_work),
        }
    }

    /// Turn parts of the inspector's overlay on or off, and redraw.
    pub fn set_inspector(&mut self, p: protocol::scene::InspectOverlayParams) {
        self.inspector.set(p);
        self.inspect_hover();
        self.scene.mark_dirty();
    }

    /// Point the hover box at the node under the pointer.
    fn inspect_hover(&mut self) {
        if !self.inspector.state.hover {
            return;
        }
        let (x, y) = self.seat.cursor();
        let target = crate::inspect::hover_target(&self.scene, x, y, self.seat.bounds());
        if target != self.inspector.target {
            self.inspector.target = target;
            self.scene.mark_dirty();
        }
    }

    // --- Input -------------------------------------------------------------------

    fn reply(&mut self, token: u64, result: Result<Value, BusError>) {
        let Some(pending) = self.pending.remove(&token) else {
            if let Err(e) = result {
                log::warn!("a compositor request failed: {}: {}", e.code, e.message);
            }
            return;
        };
        match (pending, result) {
            (Pending::Suspend, result) => {
                self.suspended(result, crate::lid::closed(std::path::Path::new("/")), Instant::now());
            }
            (Pending::NextAlarm, result) => match result {
                // Too late, once it's asleep or someone has come back.
                Ok(answer) if self.alarm_asked => self.idle.set_alarm(&answer),
                Ok(_) => {}
                Err(e) => log::warn!("desktop: sleeping without the next alarm: {}", e.message),
            },
            (Pending::Idle(question), result) => self.idle_answered(question, result.ok(), Instant::now()),
            (Pending::Battery, result) => {
                let status = result
                    .ok()
                    .and_then(|v| serde_json::from_value::<protocol::sysmon::BatteryStatus>(v).ok());
                self.battery_read(status.and_then(|s| s.battery).as_ref(), Instant::now());
            }
            (Pending::Bind(node), Ok(doc)) => {
                if self.scene.node(node).is_none() {
                    return;
                }
                let text = self.bound_text_in(node, &doc);
                self.set(node, json!({"_value": text.clone()}));
                if let Some(e) = self.edits.get_mut(&node) {
                    e.set_text(&text);
                }
                if self.focus == Some(node) {
                    self.show_caret(node);
                }
                // From now on, follow the document: another window, a restore or
                // any other writer changes the shown text too.
                if let (Some(id), Some(doc_type)) =
                    (doc.get("id").and_then(Value::as_str), doc.get("type").and_then(Value::as_str))
                    && !self.follows.contains_key(&node)
                {
                    let mut params = json!({"type": doc_type, "where": {"$id": id}});
                    self.act_for(node, &mut params);
                    self.follows.insert(node, Follow::default());
                    self.outbox.push(Out::Follow { node, params });
                }
            }
            (Pending::Undo { node, group }, result) => match result {
                Ok(v) => {
                    if let (Some(h), Some(set)) = (self.histories.get_mut(&node), v["change_set"].as_i64()) {
                        h.record(group, set);
                    }
                }
                Err(e) => {
                    log::warn!("couldn't undo a bound field's edit: {}: {}", e.code, e.message);
                    if let Some(h) = self.histories.get_mut(&node) {
                        h.forget(group);
                    }
                }
            },
            (Pending::Splice { node, group }, result) => {
                match &result {
                    Ok(v) => {
                        let set = v["change_set"].as_i64();
                        if let (Some(f), Some(set)) = (self.follows.get_mut(&node), set) {
                            f.own = f.own.max(set);
                        }
                        if let (Some(h), Some(set)) = (self.histories.get_mut(&node), set) {
                            h.record(group, set);
                        }
                    }
                    Err(e) => {
                        log::warn!("couldn't save a bound field's edit: {}: {}", e.code, e.message);
                        if let Some(h) = self.histories.get_mut(&node) {
                            h.forget(group);
                        }
                    }
                }
                let failed = result.is_err();
                let Some(f) = self.follows.get_mut(&node) else {
                    if failed {
                        self.resync(node);
                    }
                    return;
                };
                f.in_flight = f.in_flight.saturating_sub(1);
                // A refused edit leaves the field showing text the document
                // doesn't have. Read the document again once the edits sent
                // after it (made on that text) are answered too.
                f.stale |= failed;
                if f.stale {
                    if f.in_flight == 0 {
                        self.resync(node);
                    }
                    return;
                }
                if f.held.as_ref().is_some_and(|(_, as_of)| f.current(*as_of))
                    && let Some((text, _)) = f.held.take()
                {
                    self.take_bound_text(node, &text);
                }
            }
            (Pending::Resync(node), result) => {
                if let Some(f) = self.follows.get_mut(&node) {
                    // What was held is older than the field's own edits: what
                    // get says now is newer.
                    f.stale = false;
                    f.held = None;
                }
                match result {
                    // Shown like any other writer's change: the caret stays on
                    // its character, and the app hears the field's real text.
                    Ok(doc) => {
                        let text = self.bound_text_in(node, &doc);
                        self.take_bound_text(node, &text);
                    }
                    // Left as it is; the next edit that fails tries again.
                    Err(e) => {
                        log::warn!("couldn't read a bound field's document again: {}: {}", e.code, e.message)
                    }
                }
            }
            (Pending::Launcher { at }, Ok(found)) => {
                let docs = found.get("docs").and_then(Value::as_array).cloned().unwrap_or_default();
                let rect = match at {
                    Some((x, y)) => Rect { x, y, w: 200.0, h: 0.0 },
                    None => {
                        let at = shell::launcher_rect(&self.scene);
                        Rect { x: at.x, y: at.y + at.h + 4.0, w: 200.0, h: 0.0 }
                    }
                };
                let (labels, values, subs) = launcher_items(&docs, self.record_item(), self.restarts);
                if self.pie_menu && self.open_pie(&labels, &values, &subs, rect, at) {
                    return;
                }
                self.open_menu_with(labels, values, subs, 0, rect, MenuFor::Launcher { at });
            }
            (Pending::About { window, app }, result) => {
                let doc = result.ok().and_then(|found| found.get("docs")?.as_array()?.first().cloned());
                let data = doc.as_ref().and_then(|d| d.get("data"));
                let field = |k: &str| data.and_then(|d| d.get(k)).and_then(Value::as_str).map(str::to_owned);
                let name = field("name").or_else(|| self.window_title(window)).unwrap_or_else(|| app.clone());
                self.ask(Ask::About { name, app: Some(app), version: field("version") });
            }
            (Pending::Listener { app }, result) => self.listener_named(&app, result),
            (Pending::OldClips, Ok(found)) => self.old_clips(&found),
            (Pending::Kept, result) => self.kept_shot(result),
            (Pending::Filmed { cut_short }, result) => self.kept_film(cut_short, result),
            (Pending::Speech, result) => self.spoken(token, result),
            (Pending::Vault { id }, result) => self.vault_status(id, result),
            (Pending::Passphrase { id }, result) => self.passphrase_answered(id, result),
            (Pending::Printers { id }, result) => {
                self.print_answered(id, |d| d.take_printers(read_print(result)));
            }
            (Pending::Printer { id, printer }, result) => {
                self.print_answered(id, |d| d.take_details(&printer, read_print(result)));
            }
            (_, Err(e)) => log::warn!("a compositor request failed: {}: {}", e.code, e.message),
        }
    }
}

/// `print`'s answer, or why there's none, in words.
fn read_print<T: serde::de::DeserializeOwned>(result: Result<Value, BusError>) -> Result<T, String> {
    let value = result.map_err(|e| match e.code.as_str() {
        code::NO_SUCH_SERVICE | code::SERVICE_GONE => "printing isn't running".to_owned(),
        _ => e.message,
    })?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// The Apps menu's items from the installed apps' documents (but the
/// assistant's): a submenu for each category apps name (`category`, such as
/// Games), and a Widgets submenu of the desktop widgets apps offer (their
/// manifests' `widgets`), in name order, then the apps with none, by name, then
/// Screenshot, what `record` says (where the screen can be), Sleep, Restart (where it `restarts`) and Shut Down. Each submenu lists its apps (or widgets) by name. The
/// built-in widgets' app has no window to show, so it's there only by its widgets.
fn launcher_items(
    docs: &[Value],
    record: Option<&str>,
    restarts: bool,
) -> (Vec<String>, Vec<String>, Vec<Items>) {
    let mut top: Items = Vec::new();
    let mut groups: std::collections::BTreeMap<String, Items> = Default::default();
    for d in docs {
        let Some(data) = d.get("data") else { continue };
        let (Some(name), Some(id)) =
            (data.get("name").and_then(Value::as_str), data.get("id").and_then(Value::as_str))
        else {
            continue;
        };
        for w in data.get("widgets").and_then(Value::as_array).into_iter().flatten() {
            if let (Some(kind), Some(label)) =
                (w.get("id").and_then(Value::as_str), w.get("name").and_then(Value::as_str))
            {
                groups
                    .entry(WIDGETS_MENU.to_owned())
                    .or_default()
                    .push((label.to_owned(), widget_item(id, kind)));
            }
        }
        // The assistant has the launch key, not a place in the menu.
        if id == protocol::scene::ASSISTANT_APP || id == protocol::scene::WIDGETS_APP {
            continue;
        }
        let app = (name.to_owned(), id.to_owned());
        match data.get("category").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty()) {
            Some(c) => groups.entry(c.to_owned()).or_default().push(app),
            None => top.push(app),
        }
    }
    top.sort();
    let (mut labels, mut values, mut subs) = (Vec::new(), Vec::new(), Vec::new());
    for (category, mut apps) in groups {
        apps.sort();
        values.push(format!("{CATEGORY_ITEM}{category}"));
        labels.push(category);
        subs.push(apps);
    }
    for (name, id) in top {
        labels.push(name);
        values.push(id);
        subs.push(Vec::new());
    }
    // Last, after the apps: take a screenshot, record the screen, put the display to sleep, start again, or shut down.
    let restart = restarts.then_some(("Restart", RESTART_ITEM));
    for (label, value) in [("Screenshot", SCREENSHOT_ITEM)]
        .into_iter()
        .chain(record.map(|label| (label, RECORD_ITEM)))
        .chain([("Sleep", SLEEP_ITEM)])
        .chain(restart)
        .chain([("Shut Down", SHUT_DOWN_ITEM)])
    {
        labels.push(label.into());
        values.push(value.into());
        subs.push(Vec::new());
    }
    (labels, values, subs)
}

/// The value of the Apps menu item that places widget `kind` of app `app`.
fn widget_item(app: &str, kind: &str) -> String {
    format!("{WIDGET_ITEM}{app}/{kind}")
}

/// The app and widget a [`widget_item`] value names.
fn widget_of_item(value: &str) -> Option<(&str, &str)> {
    value.strip_prefix(WIDGET_ITEM)?.split_once('/')
}

fn part(reply: Reply) -> Out {
    Out::Part { id: reply.request, data: serde_json::to_value(reply.event).expect("events serialize") }
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, String> {
    serde_json::from_value(params).map_err(|e| format!("bad params: {e}"))
}

fn bad_request(message: String) -> BusError {
    BusError { code: code::BAD_REQUEST.into(), message }
}

fn props(v: Value) -> Props {
    v.as_object().expect("props are objects").clone()
}

fn create(id: NodeId, kind: NodeKind, p: Value) -> SceneOp {
    SceneOp::Create { id, kind, props: props(p) }
}

fn insert(parent: NodeId, child: NodeId) -> SceneOp {
    SceneOp::Insert { parent, child, index: usize::MAX }
}

#[cfg(test)]
mod tests;
