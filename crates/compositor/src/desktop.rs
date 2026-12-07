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

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use glyphon::FontSystem;
use protocol::bus::code;
use protocol::perm::{AppGrants, GrantsResult, capability};
use protocol::scene::{InspectMemory, InspectWindow, PromptParams, method};
use protocol::{BusError, Clipboard, Commit, NodeId, NodeKind, OpenWindowParams, Props, SceneOp, Sender};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::apps::{Apps, Asked, Reply};
use crate::background::{self, Background};
use crate::cursor::Shape;
use crate::demo::{DESKTOP, DESKTOP_PHOTO, TOP_BAR};
use crate::draw::FIELD_PAD;
use crate::input::{Effect, Input, Key, Mods, Seat, Shortcut};
use crate::layout::{DIVIDER, Layout};
use crate::media;
use crate::node_drag::{self, Moving, NodeDrag};
use crate::prompt;
use crate::reorder::{self, Reorder};
use crate::scene::{ROOT, Rect, Scene, num};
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
    /// The `display.window_shadows` setting changed.
    WindowShadows {
        on: bool,
    },
    /// The `input.reverse_scroll` setting changed.
    ReverseScroll {
        on: bool,
    },
    /// The `appearance.candy_cane_title_bars` setting changed.
    CandyCaneTitleBars {
        on: bool,
    },
    /// The `display.sleep_after_minutes` setting changed: how long without input
    /// before the display sleeps by itself, `None` for never (see [`crate::sleep::after_from`]).
    SleepAfter {
        after: Option<Duration>,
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
#[derive(Debug, Clone)]
enum Ask {
    /// permd's `prompt` request `id`: may an app have what it asked for?
    Perm { id: u64, params: PromptParams },
    /// May the computer that connected to screen sharing from `address` watch?
    /// `id` is the backend's for the connection.
    Viewer { id: u64, address: String },
    /// The Apps menu's Shut Down: shut the system down?
    ShutDown,
}

impl Ask {
    /// The `prompt` request this answers, if it's permd's.
    fn perm_id(&self) -> Option<u64> {
        match self {
            Ask::Perm { id, .. } => Some(*id),
            Ask::Viewer { .. } | Ask::ShutDown => None,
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
    /// Read blob `hash` (an image) from `db`, as app `app` if given; it comes
    /// back as [`Call::Blob`].
    FetchBlob { hash: String, app: Option<String> },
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
}

impl Cached {
    /// A surface's frame, as it came.
    fn frame(
        image: Option<std::sync::Arc<crate::image::Image>>,
        shared: Option<std::sync::Arc<surface::SharedBuffer>>,
        (w, h): (u32, u32),
        used: u64,
    ) -> Cached {
        Cached { image, shared, used, natural: (w, h), can_grow: false }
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
    /// Selecting text with the pointer.
    Text(NodeId),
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
    /// Dragging the divider at table `list`'s column `col`'s right edge, from
    /// `from` (the pointer's x then), with the columns as they were then.
    Column {
        list: NodeId,
        col: usize,
        from: f32,
        start: Vec<table::Column>,
    },
    /// A sortable column's title held: letting go on it sorts by it.
    Header {
        list: NodeId,
        col: usize,
    },
}

/// Nodes a drag left where they were dropped, until their app answers the drop
/// (its next commit to `window`) or `until`: then they go to the places it gives
/// them, sliding there from where they were let go.
struct Settling {
    window: u64,
    nodes: Vec<NodeId>,
    until: Instant,
}

/// How long dropped nodes wait for their app's answer before sliding back: an
/// app that refuses a drop changes nothing, so sends no answer.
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
}

/// An open popup menu.
struct Menu {
    labels: Vec<String>,
    values: Vec<String>,
    highlight: usize,
    rect: Rect,
    purpose: MenuFor,
}

#[derive(Clone, Copy)]
enum MenuFor {
    Select(NodeId),
    Menu(NodeId),
    /// A node's context menu (`context_menu`), opened by a secondary click.
    Context(NodeId),
    Launcher,
}

/// The Apps menu's "Sleep" item's value. App ids are reverse domain names, so
/// none can be this.
const SLEEP_ITEM: &str = ":sleep";
/// The Apps menu's "Shut Down" item's value.
const SHUT_DOWN_ITEM: &str = ":shutdown";

/// Whether `s` looks like a blob's name: 64 lowercase hex digits (SHA-256).
fn is_blob_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Scene ids the desktop itself uses for overlays, above every other range. Each
/// overlay has its own 10,000, and [`prompt::PROMPT`] has `+ 20_000`: a shared id
/// would make one overlay's nodes replace another's, and share its styling.
const MENU: NodeId = 1 << 40;
const SWITCHER: NodeId = (1 << 40) + 10_000;
/// The line showing where a dragged row would drop, and the outline on the row.
const DROP: NodeId = (1 << 40) + 30_000;
const ROW: f32 = 28.0;
/// How long the window switcher stays up after Alt+Tab.
const SWITCHER_SHOWS: Duration = Duration::from_millis(1200);
/// During a resize, the app is told its new size at most this often, so a layout
/// that depends on the size follows the drag rather than jumping at the end,
/// without its script redoing it for every pointer move.
pub const LIVE_RESIZE: Duration = Duration::from_millis(100);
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
/// How far in from a scroll view's right edge its scrollbar takes the pointer.
const THUMB_ZONE: f32 = 12.0;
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
    drag: Option<Drag>,
    settling: Option<Settling>,
    /// The control the pointer is over, which shows its `:hover` style.
    hovered: Option<NodeId>,
    /// The app window whose title bar the pointer is over, and the one being
    /// dragged by it.
    hovered_title: Option<u64>,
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
    /// Its animation time, for the animated kinds.
    background_clock: background::Clock,
    /// It changed and isn't on the desktop's nodes yet (the desktop may not exist).
    background_pending: bool,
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
    menu: Option<Menu>,
    switcher_until: Option<Instant>,
    pending: HashMap<u64, Pending>,
    next_token: u64,
    /// What audiod last said it's playing, for the media control and keys.
    audio: Option<Box<protocol::audio::AudioStatus>>,
    /// The volume Mute took away, for the next Mute to give back.
    muted_from: Option<f64>,
    outbox: Vec<Out>,
    /// Decoded images by blob hash; `None` while one is loading or if it failed.
    images: HashMap<String, Cached>,
    /// When shader nodes' clock (`seconds()`) started.
    shader_epoch: Instant,
    /// The last press of the pointer: where (logical px) and when.
    last_press: Option<((f32, f32), Instant)>,
    /// Each shader node's last click on it, for its effect's `lab.click`.
    shader_clicks: HashMap<NodeId, ((f32, f32), Instant)>,
    /// Whether a shader node on screen wants drawing every frame.
    shader_live: bool,
    /// Which apps were allowed which blobs (`None` is a system window). An image
    /// node shows its blob only once its app was.
    blob_ok: std::collections::HashSet<(Option<String>, String)>,
    /// Blob fetches in flight, by who they're for.
    fetching: std::collections::HashSet<(Option<String>, String)>,
    /// Blobs being decoded off this thread, until each is shown.
    decodes: crate::decode::Decodes,
    /// Blobs that arrived, their size set on their image nodes, to be decoded
    /// next frame for the size layout then gives those nodes.
    arrived: Vec<(String, Option<String>, Vec<u8>)>,
    /// Most bytes and images of new pixels shown (so uploaded) a frame.
    upload_budget: (usize, usize),
    uses: u64,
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
    shown_prompt: Option<prompt::Shown>,
    allow_focused: bool,
    /// Terminal nodes' screens and sessions.
    terms: HashMap<NodeId, terminal::View>,
    /// Surface nodes' sessions and buffers.
    surfaces: HashMap<NodeId, surface::View>,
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
    /// Whether `inspect_input` may feed input in: off unless the backend was
    /// started with `--inject`.
    injected_input: bool,
    /// New windows' frames held back until their app's first commit, each with
    /// when it fades in without one.
    revealing: HashMap<NodeId, Instant>,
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
        Desktop {
            scene,
            wm: WindowManager::default(),
            seat: Seat::new(w, h),
            apps,
            layout: Layout::new(fonts),
            draw_work: crate::stats::Work::default(),
            clipboard: Clipboard::default(),
            workspace: 1,
            focus: None,
            edits: HashMap::new(),
            follows: HashMap::new(),
            histories: HashMap::new(),
            selects_told: HashMap::new(),
            drag: None,
            settling: None,
            hovered: None,
            hovered_title: None,
            pressed_title: None,
            active_window: None,
            thumb: None,
            last_click: None,
            cursor: Shape::Arrow,
            touch: false,
            kill_ring: String::new(),
            window_styles: HashMap::new(),
            style_edits: HashMap::new(),
            coasting: Vec::new(),
            last_tick: None,
            background: Background::Theme,
            background_clock: background::Clock::default(),
            background_pending: false,
            background_stepped: false,
            snow_caps: HashMap::new(),
            snowfall: Snowfall::default(),
            cap_quads: HashMap::new(),
            shaking: None,
            burst: crate::snowburst::Burst::default(),
            background_meter: crate::stats::BackgroundMeter::default(),
            desktop_covered: false,
            background_drag_pause: true,
            animation_budget: None,
            background_pixels: 0.0,
            menu: None,
            switcher_until: None,
            pending: HashMap::new(),
            next_token: 1,
            audio: None,
            muted_from: None,
            outbox: Vec::new(),
            images: HashMap::new(),
            shader_epoch: Instant::now(),
            last_press: None,
            shader_clicks: HashMap::new(),
            shader_live: false,
            blob_ok: Default::default(),
            fetching: Default::default(),
            decodes: Default::default(),
            arrived: Vec::new(),
            upload_budget: (crate::decode::UPLOAD_BYTES, crate::decode::MAX_UPLOADS),
            uses: 0,
            grants: HashMap::new(),
            grants_version: -1,
            prompts: Default::default(),
            sharing: Sharing::new(crate::sharing::DEFAULT_PORT),
            sleep: Sleep::default(),
            reverse_scroll: false,
            shown_prompt: None,
            allow_focused: false,
            terms: HashMap::new(),
            surfaces: HashMap::new(),
            buffer_bytes: HashMap::new(),
            surface_press: None,
            pixel_scale: 1.0,
            dmabuf: false,
            replaced: Vec::new(),
            inspector: Default::default(),
            picking: None,
            swallow_release: false,
            buffered: false,
            buffered_opaque: false,
            buffered_direct_resize: false,
            injected_input: false,
            revealing: HashMap::new(),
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
        crate::render::Buffering { opaque: self.buffered_opaque, direct: resizing.into_iter().collect() }
    }

    /// The screen is `w` by `h` (at startup, or after a resize): keep the pointer,
    /// maximized windows and the shell in step.
    pub fn set_screen(&mut self, w: f32, h: f32) {
        self.seat.set_bounds(w, h);
        self.apps.set_work_area(0.0, BAR_HEIGHT, w, h - BAR_HEIGHT);
        shell::install(&mut self.scene, w, self.workspace);
        shell::set_clock(&mut self.scene, &shell::clock_text(SystemTime::now()));
        // install puts the media control back as it started: hidden.
        shell::set_media(&mut self.scene, media::shown(self.audio.as_deref()).as_ref());
        self.show_prompt();
    }

    /// What [`Desktop::tick`] has for the bus (a resizing app's new size). Input
    /// and calls return theirs directly.
    pub fn take_outs(&mut self) -> Vec<Out> {
        self.drain()
    }

    fn drain(&mut self) -> Vec<Out> {
        if self.sharing.take_changed() {
            shell::set_sharing(&mut self.scene, self.sharing.indicator());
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
        if !self.scene.needs_layout() {
            return;
        }
        // A list placed by its own props is in no layout tree, but changing it
        // (its `count`, `_scroll_row`) needs what follows all the same.
        let marks = self.scene.layout_marks();
        let lists: Vec<NodeId> = if marks.all {
            self.scene.ids().collect()
        } else {
            marks.deep.iter().chain(&marks.shallow).copied().collect()
        };
        let lists: Vec<NodeId> =
            lists.into_iter().filter(|&id| self.kind(id) == Some(NodeKind::Vlist)).collect();
        self.layout.run(&mut self.scene);
        self.size_terminals();
        self.size_surfaces();
        self.size_images();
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
                    let content = self.scene.scroll_content(id).map_or(0.0, |c| c.1);
                    if self.prop(id, "_content").and_then(Value::as_f64) != Some(content as f64) {
                        self.set(id, json!({"_content": content}));
                        self.scroll_by(id, 0.0);
                    }
                }
                NodeKind::Split => {
                    let vertical = self.prop(id, "vertical").and_then(Value::as_bool) == Some(true);
                    let first = self.scene.node(id).and_then(|n| n.children.first().copied());
                    if let Some(r) = first.and_then(|c| self.scene.layout_rect(c)) {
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
    /// window's stays as it is. Returns the event telling the app its new size,
    /// if it changed.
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
            match self.apps.resize(&mut self.scene, window, w, h + extra as u32) {
                Some(r) => reply = Some(r),
                None => break,
            }
        }
        self.send(reply);
        self.drain()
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
                effect: None,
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
            if let Some(c) = self.images.get(&item.blob) {
                (item.pixels, item.shared) = (c.image.clone(), c.shared.clone());
            }
            if let Some(spec) = item.shader.as_mut() {
                live |= self.fill_shader(std::sync::Arc::make_mut(spec), item.rect, cursor, now);
            }
        }
        self.shader_live = live;
        self.shader_clicks.retain(|_, (_, at)| now.duration_since(*at) < SHADER_CLICK);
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
                effect: list.layers[first].effect,
            };
            list.layers.insert(first, layer);
        }
    }

    /// The CPU work of getting frames ready since this was last called: computing
    /// styles, laying out and building draw lists (for draw lists, `nodes` counts
    /// the items drawn again, not those kept from the frame before).
    pub fn take_phases(&mut self) -> crate::stats::Phases {
        crate::stats::Phases {
            styles: self.scene.take_style_work(),
            layout: self.layout.take_work(),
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

    /// Apply one input. Returns what the backend should act on, and what to send.
    pub fn input(&mut self, input: Input) -> (Effect, Vec<Out>) {
        self.relayout();
        // Media keys go to audiod whatever else is going on, a prompt included:
        // they answer nothing and touch no window.
        if let Input::Media(key) = input {
            self.media_key(key);
            return (Effect::default(), self.drain());
        }
        // Asleep, the input that wakes the display goes nowhere else (see crate::sleep).
        match self.sleep.judge(&input, Instant::now()) {
            sleep::Verdict::Handle => {}
            verdict => {
                if verdict == sleep::Verdict::Wake {
                    log::info!("desktop: awake");
                    self.scene.mark_dirty();
                    // The release of a press that woke it lands nowhere either.
                    if matches!(input, Input::Button { pressed: true }) {
                        self.swallow_release = true;
                    }
                }
                // The seat still follows the modifier keys, so none seems held after.
                if let Input::Modifiers(_) = input {
                    self.seat.handle(input, &mut self.scene, &mut self.wm);
                }
                return (Effect::default(), self.drain());
            }
        }
        // The seat follows the modifier keys whatever's showing.
        if let Input::Modifiers(_) = input {
            return (self.seat.handle(input, &mut self.scene, &mut self.wm), self.drain());
        }
        if !self.prompts.is_empty() {
            return (self.prompt_input(input), self.drain());
        }
        let effect = match input {
            Input::Key { key, mods } => self.key(key, mods),
            Input::Scroll { dx, dy } => {
                let (dx, dy) = if self.reverse_scroll { (-dx, -dy) } else { (dx, dy) };
                if !self.surface_wheel(dx, dy) {
                    self.wheel(dx, dy);
                }
                Effect::default()
            }
            Input::Button { pressed: true } => self.press(),
            Input::Button { pressed: false } => self.release(),
            Input::Secondary { pressed: true } => self.secondary_press(),
            // Held, moved and let go over an item of the menu it opened: that's the choice.
            Input::Secondary { pressed: false } if matches!(self.drag, Some(Drag::Menu { .. })) => {
                self.release()
            }
            Input::Secondary { pressed: false } => Effect::default(),
            Input::Motion { .. } | Input::MotionTo { .. } => {
                let effect = self.seat.handle(input, &mut self.scene, &mut self.wm);
                self.watch_shaking(Instant::now());
                self.motion();
                self.hover();
                self.inspect_hover();
                self.surface_motion();
                effect
            }
            Input::Shortcut(_) | Input::Modifiers(_) => {
                self.seat.handle(input, &mut self.scene, &mut self.wm)
            }
            Input::Media(_) => Effect::default(), // handled above
        };
        (effect, self.drain())
    }

    /// Fill in shader node `spec`'s pictures (those its app may see), its clock
    /// with `animate: true`, and, for an effect that reads `lab`, the pointer
    /// over `rect` and the last click on it. Whether it wants drawing every frame.
    /// Blob `hash`'s decoded pixels, if `app` may see them.
    fn pixels_for(&self, app: Option<&str>, hash: &str) -> Option<std::sync::Arc<crate::image::Image>> {
        let ok = self.blob_ok.contains(&(app.map(str::to_owned), hash.to_owned()));
        self.images.get(hash).filter(|_| ok).and_then(|c| c.image.clone())
    }

    fn fill_shader(
        &mut self,
        spec: &mut crate::shader::ShaderSpec,
        rect: Rect,
        cursor: (f32, f32),
        now: Instant,
    ) -> bool {
        let app = self.apps.app_of(spec.node).map(str::to_owned);
        spec.source_px = self.pixels_for(app.as_deref(), &spec.source);
        spec.backdrop_px = spec.backdrop.as_deref().and_then(|b| self.pixels_for(app.as_deref(), b));
        let animate =
            self.prop(spec.node, "animate") == Some(&Value::Bool(true)) && !self.scene.reduce_motion();
        if animate {
            spec.seconds = now.duration_since(self.shader_epoch).as_secs_f32() % 3600.0;
        }
        if !spec.code.contains("lab.") || rect.w <= 0.0 || rect.h <= 0.0 {
            return animate;
        }
        if let Some((at, when)) = self.last_press
            && rect.contains(at.0, at.1)
            && self.shader_clicks.get(&spec.node).is_none_or(|c| c.1 < when)
        {
            self.shader_clicks.insert(spec.node, (at, when));
        }
        let uv = |(x, y): (f32, f32)| [(x - rect.x) / rect.w, (y - rect.y) / rect.h];
        let [mx, my] = uv(cursor);
        let since = self.shader_clicks.get(&spec.node).map(|(at, when)| (uv(*at), now.duration_since(*when)));
        let secs = since.map_or(SHADER_CLICK.as_secs_f32(), |(_, d)| d.as_secs_f32());
        let [cx, cy] = since.map_or([0.5, 0.5], |(c, _)| c);
        spec.mouse = [mx, my, 0.0, secs];
        spec.click = [cx, cy, 0.0, 0.0];
        animate || rect.contains(cursor.0, cursor.1) || since.is_some()
    }

    fn press(&mut self) -> Effect {
        let (x, y) = self.seat.cursor();
        self.last_press = Some(((x, y), Instant::now()));
        // Nodes still waiting where they were dropped go to their places first.
        self.settle();
        // Picking for the inspector: a click on an app's node picks it, and the
        // app never hears it. Anywhere else (a title bar, the desktop) works as
        // usual, so windows can still be moved out of the way.
        if self.picking.is_some()
            && let Some(picked) = self.pick_at(x, y)
        {
            self.end_pick(Some(picked), true);
            self.swallow_release = true;
            return Effect::default();
        }
        if self.menu.is_some() {
            self.menu_press(x, y);
            return Effect::default();
        }
        if let Some(action) = shell::press(&self.scene, x, y) {
            match action {
                shell::Action::Launcher => {
                    self.list_apps(None);
                }
                shell::Action::Workspace(n) => self.switch_workspace(n),
                shell::Action::StopSharing => self.stop_sharing(None),
                shell::Action::Restore(frame) => self.restore(frame),
                shell::Action::Media(media::Action::Open) => self.open_music(),
                shell::Action::Media(action) => {
                    if let Some((method, params)) = media::request_for(action) {
                        self.request(None, protocol::audio::SERVICE, method, params);
                    }
                }
            }
            return Effect::default();
        }
        // An app window's edges and corners resize it, just outside it included.
        if let Some((frame, edges)) = self.edge_at(x, y)
            && let Some(win) = self.apps.window_of(frame)
            && let Some(size) = self.apps.size_of(win)
            && let Some(r) = self.scene.local_rect(frame)
        {
            self.scene.raise(frame);
            self.restack();
            self.drag = Some(Drag::Resize {
                window: win,
                frame,
                edges,
                from: (x, y),
                size,
                pos: (r.x, r.y),
                last: None,
                told: None,
            });
            return Effect::default();
        }
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            self.set_focus(None);
            return Effect::default();
        };
        self.scene.raise(window);
        self.restack();
        let dialog = self.dialog_in(window);
        // With a dialog open, only its own nodes and the frame's buttons take presses.
        let allowed: Option<HashSet<NodeId>> = dialog.map(|d| {
            let mut ids: HashSet<NodeId> = self.scene.paint_order(d).into_iter().map(|(id, ..)| id).collect();
            if let Some(win) = self.apps.window_of(window) {
                ids.extend(self.apps.frame_buttons(win));
            }
            ids
        });
        let allow = |id: NodeId| allowed.as_ref().is_none_or(|ids| ids.contains(&id));
        let root = dialog.unwrap_or(window);
        // A table's header: a divider resizes its column; a sortable column's
        // title sorts by it, once let go.
        if let Some((list, hit)) = self.header_at(root, x, y) {
            let columns = table::columns(&self.scene.node(list).expect("found").props);
            match hit {
                table::Hit::Divider(col) => {
                    self.drag = Some(Drag::Column { list, col, from: x, start: columns });
                }
                table::Hit::Title(col) if columns.get(col).is_some_and(|c| c.sortable) => {
                    self.set(list, json!({"_header_pressed": col}));
                    self.drag = Some(Drag::Header { list, col });
                }
                table::Hit::Title(_) => {}
            }
            return Effect::default();
        }
        if self.apps.press_where(&mut self.scene, window, x, y, allow) {
            if let Some(n) = self.apps_pressed_node(window, x, y)
                && self.apps.owns(n)
            {
                self.set_focus(Some(n));
            }
            // A button in a reorderable list's row clicks if let go where it is,
            // and drags the row if moved first; so does a node that can be dragged.
            self.drag = self
                .reorder_at(root, x, y)
                .map(|(list, row, reorder)| Drag::Reorder(Reorder::new(list, row, (x, y), reorder)))
                .or_else(|| {
                    let n = self.apps_pressed_node(window, x, y)?;
                    node_drag::key(self.prop(n, "drag")).map(|_| Drag::Nodes(NodeDrag::new(n, (x, y))))
                });
            return Effect::default();
        }
        let widget = self.widget_at(root, x, y);
        // A row of a selectable list (anywhere but a control in it): the press
        // selects it, or a second quick one activates it. A reorderable list's
        // row can then be dragged, and a drag-out list's selection. A press
        // inside a selection of several rows that can be dragged leaves it be
        // until the button comes up, so the drag takes all of it.
        if matches!(widget, None | Some((_, NodeKind::Scroll | NodeKind::Vlist, _)))
            && let Some((list, row)) = self.selectable_at(root, x, y)
        {
            self.set_focus(Some(list));
            let draggable = if self.touch { None } else { self.reorder_at(root, x, y) };
            let deferred = draggable.is_some() && row.is_some_and(|r| self.keeps_selection(list, r));
            if !deferred {
                self.press_row(list, row);
            }
            if self.touch {
                self.drag = Some(Drag::Scroll { node: list, last: y, velocity: 0.0 });
            } else if let Some((l, r, reorder)) = draggable {
                self.drag = Some(Drag::Reorder(Reorder { deferred, ..Reorder::new(l, r, (x, y), reorder) }));
            }
            return Effect::default();
        }
        // Anywhere else in a reorderable list's row that isn't a control holds the
        // row, to drag it (a finger scrolls the list instead).
        if matches!(widget, None | Some((_, NodeKind::Scroll | NodeKind::Vlist, _)))
            && !self.touch
            && let Some((list, row, reorder)) = self.reorder_at(root, x, y)
        {
            self.set_focus(None);
            self.drag = Some(Drag::Reorder(Reorder::new(list, row, (x, y), reorder)));
            return Effect::default();
        }
        if let Some((node, kind, rect)) = widget {
            match kind {
                NodeKind::Checkbox | NodeKind::Toggle => {
                    self.set_focus(Some(node));
                    self.toggle(node);
                }
                NodeKind::Slider => {
                    self.set_focus(Some(node));
                    self.drag = Some(Drag::Slider(node));
                    self.slide_to(node, rect, x);
                }
                NodeKind::Select => {
                    self.set_focus(Some(node));
                    self.open_select(node, rect);
                    self.drag = Some(Drag::Menu { from: (x, y) });
                }
                NodeKind::Menu => {
                    self.set_focus(Some(node));
                    self.open_actions(node, rect);
                    self.drag = Some(Drag::Menu { from: (x, y) });
                }
                NodeKind::Terminal => self.set_focus(Some(node)),
                NodeKind::Surface => {
                    self.set_focus(Some(node));
                    self.surface_press = Some(node);
                    self.surface_button(node, true);
                }
                NodeKind::TextField | NodeKind::TextArea => {
                    // Where the click is, before focusing: focusing a field puts
                    // its caret at the end and scrolls there, which in a long text
                    // would move what was clicked on.
                    let at = self.index_at(node, rect, x, y);
                    let mut e = Edit::new(&self.text_value(node));
                    e.move_caret(Move::To(at), false);
                    self.edits.insert(node, e);
                    self.set_focus(Some(node));
                    self.edit(node, |e| {
                        e.move_caret(Move::To(at), false);
                        None
                    });
                    self.drag = Some(Drag::Text(node));
                }
                NodeKind::Split => self.drag = Some(Drag::Split(node)),
                NodeKind::Vlist
                    if table::x_thumb(rect, &self.scene.node(node).expect("exists").props)
                        .is_some_and(|t| y >= t.y + t.h + 2.0 - THUMB_ZONE) =>
                {
                    // A table's sideways thumb: drag it, or jump there from the track.
                    let t =
                        table::x_thumb(rect, &self.scene.node(node).expect("exists").props).expect("checked");
                    let grab = if (t.x..t.x + t.w).contains(&x) { x - t.x } else { t.w / 2.0 };
                    self.set(node, json!({"_thumb_x": "active"}));
                    self.drag = Some(Drag::ThumbX { node, grab });
                    self.motion();
                }
                NodeKind::Scroll | NodeKind::Vlist => {
                    self.coasting.retain(|(n, _)| *n != node);
                    // A list the keyboard scrolls takes the keys once clicked.
                    if self.scroll_keys(node) {
                        self.set_focus(Some(node));
                    }
                    let p = &self.scene.node(node).expect("exists").props;
                    if x >= rect.x + rect.w - THUMB_ZONE
                        && let Some(t) = crate::draw::scroll_thumb(rect, p)
                    {
                        // On the thumb, drag it; on the track beside it, jump there first.
                        let grab = if (t.y..t.y + t.h).contains(&y) { y - t.y } else { t.h / 2.0 };
                        self.set(node, json!({"_thumb": "active"}));
                        self.thumb = Some(node);
                        self.drag = Some(Drag::Thumb { node, grab });
                        self.motion();
                    } else if self.touch {
                        // A finger drags content; a mouse selects and drags things instead.
                        self.drag = Some(Drag::Scroll { node, last: y, velocity: 0.0 });
                    }
                }
                _ => {}
            }
            return Effect::default();
        }
        if dialog.is_some() && y > self.scene.local_rect(window).map_or(0.0, |r| r.y + wm::TITLE_BAR_HEIGHT) {
            // Clicks outside an open dialog's panel do nothing.
            return Effect::default();
        }
        self.set_focus(None);
        // Pressing an app window's title bar starts dragging it: it shows pressed.
        if let Some(win) = self.title_at(window, x, y) {
            self.set_title(win, "pressed", json!(true));
            self.pressed_title = Some(win);
        }
        self.seat.handle(Input::Button { pressed: true }, &mut self.scene, &mut self.wm)
    }

    /// The node `Apps` just marked pressed (for focus), found the same way it did.
    fn apps_pressed_node(&self, window: NodeId, x: f32, y: f32) -> Option<NodeId> {
        self.scene.hit(window, x, y, |id| {
            self.scene.node(id).and_then(|n| n.props.get("pressed")).and_then(Value::as_bool) == Some(true)
        })
    }

    fn release(&mut self) -> Effect {
        if std::mem::take(&mut self.swallow_release) {
            return Effect::default();
        }
        if let Some(node) = self.surface_press.take() {
            self.surface_button(node, false);
            return Effect::default();
        }
        let (x, y) = self.seat.cursor();
        if let Some(win) = self.pressed_title.take() {
            self.set_title(win, "pressed", Value::Null);
        }
        if matches!(self.drag, Some(Drag::Nodes(_)))
            && let Some(Drag::Nodes(d)) = self.drag.take()
            && d.active()
        {
            self.drop_nodes(d, x, y);
            return Effect::default();
        }
        if let Some(Drag::Reorder(r)) = self.drag {
            self.drag = None;
            if r.active {
                self.drop_row(r);
                return Effect::default();
            }
            // Never moved: a click, on the row's button if it was on one, or
            // inside a selection the press left as it was: now just that row.
            if r.deferred {
                self.press_row(r.list, Some(r.from));
            }
        }
        if self.apps.pressing() {
            let reply = self.apps.release(&mut self.scene, x, y);
            self.send(reply);
            if let Some(frame) = self.apps.take_minimize().and_then(|w| self.apps.frame_of(w)) {
                self.minimize(frame);
            }
            return Effect::default();
        }
        match self.drag.take() {
            Some(Drag::Scroll { node, velocity, .. }) => {
                if velocity.abs() > 60.0 {
                    self.coasting.push((node, velocity));
                }
                Effect::default()
            }
            Some(Drag::Resize { last, .. }) => {
                // The app hears the final size once, at the end of the drag.
                self.send(last);
                self.hover();
                Effect::default()
            }
            Some(Drag::Thumb { node, .. }) => {
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_thumb": Value::Null}));
                }
                self.thumb = None;
                self.hover();
                Effect::default()
            }
            Some(Drag::ThumbX { node, .. }) => {
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_thumb_x": Value::Null}));
                }
                self.hover();
                Effect::default()
            }
            Some(Drag::Column { list, .. }) => {
                // The app hears the new widths once, at the end of the drag.
                if let Some(w) = self.prop(list, "_widths").cloned().filter(Value::is_object) {
                    self.event(list, "columns", w);
                }
                self.hover();
                Effect::default()
            }
            Some(Drag::Header { list, col }) => {
                if self.scene.node(list).is_some() {
                    self.set(list, json!({"_header_pressed": Value::Null}));
                    let rect = self.scene.screen_rects().get(&list).map(|r| r.0);
                    let p = &self.scene.node(list).expect("checked").props;
                    let over = rect.and_then(|r| table::header_hit(p, r, x, y));
                    if over == Some(table::Hit::Title(col))
                        && let Some(c) = table::columns(p).get(col)
                    {
                        let key = c.key.clone();
                        self.event(list, "sort", json!(key));
                    }
                }
                Effect::default()
            }
            Some(Drag::Menu { from }) => {
                // Held, dragged and let go over an item: that's the choice. A plain
                // click leaves the list open for another click to choose.
                let moved = (x - from.0).abs().max((y - from.1).abs()) > DRAG_TO_CHOOSE;
                if moved && self.menu.as_ref().is_some_and(|m| m.rect.contains(x, y)) {
                    self.menu_press(x, y);
                }
                Effect::default()
            }
            Some(_) => Effect::default(),
            None => self.seat.handle(Input::Button { pressed: false }, &mut self.scene, &mut self.wm),
        }
    }

    /// Mark the control under the pointer as hovered (`_hover`), and the last one
    /// not. While something is dragged, the hover stays where it was.
    fn hover(&mut self) {
        if self.drag.as_ref().is_some_and(|d| !matches!(d, Drag::Menu { .. })) {
            return;
        }
        let (x, y) = self.seat.cursor();
        // With a menu or a select's list open, the item under the pointer is the
        // highlighted one (the highlight glides there).
        if let Some(m) = &mut self.menu {
            let i = ((y - m.rect.y - 4.0) / ROW).floor();
            if m.rect.contains(x, y) && i >= 0.0 && (i as usize) < m.values.len() && i as usize != m.highlight
            {
                m.highlight = i as usize;
                self.set(MENU + 2, json!({"y": 4.0 + i * ROW}));
            }
            return;
        }
        let over = self.over(x, y);
        self.cursor = match over {
            Over::Edge(e) => e.cursor(),
            Over::Divider(_, true) => Shape::ResizeNs,
            Over::Divider(_, false) | Over::Column(_) => Shape::ResizeEw,
            _ => Shape::Arrow,
        };
        // A control or a divider: `_hover`.
        let node = match over {
            Over::Control(n) | Over::Divider(n, _) => Some(n),
            _ => None,
        };
        if node != self.hovered {
            if let Some(old) = self.hovered.take()
                && self.scene.node(old).is_some()
            {
                self.set(old, json!({"_hover": Value::Null}));
            }
            if let Some(new) = node {
                self.set(new, json!({"_hover": true}));
            }
            self.hovered = node;
        }
        // A title bar.
        let title = match over {
            Over::Title(w) => Some(w),
            _ => None,
        };
        if title != self.hovered_title {
            if let Some(old) = self.hovered_title.take() {
                self.set_title(old, "_hover", Value::Null);
            }
            if let Some(new) = title {
                self.set_title(new, "_hover", json!(true));
            }
            self.hovered_title = title;
        }
        // A scroll view's thumb.
        let thumb = match over {
            Over::Thumb(n) => Some(n),
            _ => None,
        };
        if thumb != self.thumb {
            if let Some(old) = self.thumb.take()
                && self.scene.node(old).is_some()
            {
                self.set(old, json!({"_thumb": Value::Null}));
            }
            if let Some(new) = thumb {
                self.set(new, json!({"_thumb": "hover"}));
            }
            self.thumb = thumb;
        }
    }

    /// The pointer image to show now.
    /// What the pointer is holding with a button down, if anything: a window by its
    /// title bar (`"move"`) or edge (`"resize"`), a slider, a divider, a scroll
    /// view's content or thumb, text being selected, and so on. Whatever it holds
    /// follows the pointer only as frames are drawn, so the KMS backend moves the
    /// cursor with the frames meanwhile ([`crate::follow`]), and logs each drag.
    pub fn holding(&self) -> Option<&'static str> {
        if self.wm.is_dragging() {
            return Some("move");
        }
        Some(match self.drag.as_ref()? {
            Drag::Slider(_) => "slider",
            Drag::Text(_) => "select",
            Drag::Split(_) => "split",
            Drag::Scroll { .. } => "scroll",
            Drag::Resize { .. } => "resize",
            Drag::Thumb { .. } | Drag::ThumbX { .. } => "scrollbar",
            Drag::Menu { .. } => "menu",
            Drag::Reorder(_) => "reorder",
            Drag::Nodes(_) => "drag",
            Drag::Column { .. } => "column",
            Drag::Header { .. } => "header",
        })
    }

    pub fn cursor_shape(&self) -> Shape {
        match &self.drag {
            Some(Drag::Resize { edges, .. }) => edges.cursor(),
            Some(Drag::Column { .. }) => Shape::ResizeEw,
            Some(Drag::Split(n)) => {
                if self.prop(*n, "vertical").and_then(Value::as_bool) == Some(true) {
                    Shape::ResizeNs
                } else {
                    Shape::ResizeEw
                }
            }
            _ => self.cursor,
        }
    }

    /// What's under the pointer at (`x`, `y`), for hover states and the cursor.
    fn over(&mut self, x: f32, y: f32) -> Over {
        let control = |s: &Self, id: NodeId| {
            matches!(
                s.kind(id),
                Some(
                    NodeKind::Button
                        | NodeKind::Checkbox
                        | NodeKind::Toggle
                        | NodeKind::Select
                        | NodeKind::Menu
                        | NodeKind::Slider
                )
            )
        };
        if let Some((_, edges)) = self.edge_at(x, y) {
            return Over::Edge(edges);
        }
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            let bar = self.scene.screen_rects().get(&TOP_BAR).map(|r| r.0);
            if bar.is_some_and(|r| r.contains(x, y))
                && let Some(n) = self.scene.hit(TOP_BAR, x, y, |id| control(self, id))
            {
                return Over::Control(n);
            }
            return Over::Nothing;
        };
        let root = self.dialog_in(window).unwrap_or(window);
        if let Some(n) = self.scene.hit(window, x, y, |id| control(self, id)) {
            return Over::Control(n);
        }
        for (id, rect, clip) in self.scene.paint_order(root).into_iter().rev() {
            if !rect.intersect(&clip).contains(x, y) {
                continue;
            }
            let p = &self.scene.node(id).expect("in the scene").props;
            match self.kind(id) {
                Some(NodeKind::Split) => {
                    let at = num(p, "_divider", -1.0);
                    let vertical = p.get("vertical").and_then(Value::as_bool) == Some(true);
                    let (pos, start) = if vertical { (y, rect.y) } else { (x, rect.x) };
                    if at >= 0.0 && pos >= start + at - 2.0 && pos <= start + at + DIVIDER + 2.0 {
                        return Over::Divider(id, vertical);
                    }
                }
                Some(NodeKind::Vlist)
                    if matches!(table::header_hit(p, rect, x, y), Some(table::Hit::Divider(_))) =>
                {
                    return Over::Column(id);
                }
                Some(NodeKind::Scroll | NodeKind::Vlist) if x >= rect.x + rect.w - THUMB_ZONE => {
                    if let Some(t) = crate::draw::scroll_thumb(rect, p)
                        && (t.y..t.y + t.h).contains(&y)
                    {
                        return Over::Thumb(id);
                    }
                }
                _ => {}
            }
        }
        match self.title_at(window, x, y) {
            Some(w) => Over::Title(w),
            None => Over::Nothing,
        }
    }

    /// The app window whose edge or corner the pointer at (`x`, `y`) would resize,
    /// and which edges: the topmost window whose resize zone holds the point. A
    /// window above it there covers it; a maximized window doesn't resize.
    fn edge_at(&self, x: f32, y: f32) -> Option<(NodeId, Edges)> {
        for &frame in self.scene.top_level().iter().rev() {
            if !wm::is_window(&self.scene, frame) {
                continue;
            }
            let Some(r) = self.scene.local_rect(frame) else { continue };
            if !r.expand(EDGE_OUT).contains(x, y) {
                continue;
            }
            let win = self.apps.window_of(frame)?;
            if self.apps.is_maximized(win) {
                return None;
            }
            // Distances inside the frame from each edge (negative: outside it).
            let (l, rt, t, b) = (x - r.x, r.x + r.w - x, y - r.y, r.y + r.h - y);
            let side = |d: f32| d < EDGE_IN;
            let corner = |d: f32| d < CORNER;
            let e = Edges {
                left: side(l) || (corner(l) && (side(t) || side(b))),
                right: side(rt) || (corner(rt) && (side(t) || side(b))),
                top: side(t) || (corner(t) && (side(l) || side(rt))),
                bottom: side(b) || (corner(b) && (side(l) || side(rt))),
            };
            return (e.left || e.right || e.top || e.bottom).then_some((frame, e));
        }
        None
    }

    /// The app window whose title bar is at (`x`, `y`) in frame `frame`.
    fn title_at(&self, frame: NodeId, x: f32, y: f32) -> Option<u64> {
        let win = self.apps.window_of(frame)?;
        let r = self.scene.local_rect(frame)?;
        (r.contains(x, y) && y < r.y + wm::TITLE_BAR_HEIGHT).then_some(win)
    }

    /// Set prop `key` on app window `window`'s title bar parts.
    /// Draw every window's title bar as a candy cane, or not, and new ones too.
    fn set_candy_cane(&mut self, on: bool) {
        if self.apps.candy_cane == on {
            return;
        }
        self.apps.candy_cane = on;
        let class = crate::apps::titlebar_class(on);
        let windows: Vec<u64> = self.apps.windows().collect();
        for w in windows {
            let Some([bar, fill, _]) = self.apps.title_parts(w) else { continue };
            for part in [bar, fill] {
                if self.scene.node(part).is_some() {
                    self.set(part, json!({ "class": class }));
                }
            }
            if let Some(back) = self.apps.title_back(w).filter(|&b| self.scene.node(b).is_some()) {
                self.set(back, json!({ "hidden": !on }));
            }
        }
    }

    /// Fit the backing behind window `window`'s title (shown with candy-cane title
    /// bars) to the title's text, measured in the font it's drawn in.
    fn measure_title(&mut self, window: u64) {
        let Some([_, _, title]) = self.apps.title_parts(window) else { return };
        let text = self.prop(title, "text").and_then(Value::as_str).unwrap_or_default().to_owned();
        let font = self.font_of(title);
        let width = if text.is_empty() { 0.0 } else { self.layout.text_width(&text, &font) };
        self.apps.set_title_width(&mut self.scene, window, width);
    }

    fn set_title(&mut self, window: u64, key: &str, value: Value) {
        let Some(parts) = self.apps.title_parts(window) else { return };
        for part in parts {
            if self.scene.node(part).is_some() {
                self.set(part, json!({ key: value.clone() }));
            }
        }
    }

    /// Answer `screenshot`: render the screen offscreen, cropped to an app's
    /// window if asked, and write it as a PNG to `fd`. Apps may not.
    fn screenshot(
        &mut self,
        from: Option<&Sender>,
        params: Value,
        fd: Option<std::os::fd::OwnedFd>,
    ) -> Result<Value, BusError> {
        let refuse = |code: &str, message: &str| BusError { code: code.into(), message: message.into() };
        if matches!(from, Some(Sender::App { .. })) {
            return Err(refuse(code::PERMISSION_DENIED, "apps can't take screenshots"));
        }
        let p: protocol::scene::ScreenshotParams = serde_json::from_value(params)
            .map_err(|e| refuse(code::BAD_REQUEST, &format!("bad params: {e}")))?;
        let fd = fd.ok_or_else(|| refuse(code::BAD_REQUEST, "send a file descriptor to write the PNG to"))?;
        let crop = self.screenshot_rect(p.app.as_deref())?;
        let (w, h) = self.seat.bounds();
        let list = self.draw_list();
        let image = crate::headless::render(&list, w as u32, h as u32, self.pixel_scale)
            .map_err(|e| refuse("unavailable", &format!("rendering failed: {e}")))?;
        let image = match crop {
            Some(r) => {
                let s = self.pixel_scale;
                image.crop(Rect { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s })
            }
            None => image,
        };
        image
            .write_png(std::fs::File::from(fd))
            .map_err(|e| refuse("unavailable", &format!("writing the PNG failed: {e}")))?;
        Ok(json!(protocol::scene::ScreenshotResult { width: image.width, height: image.height }))
    }

    /// What `screenshot` crops to, in logical pixels: none for the whole screen,
    /// or app `app`'s frontmost window with 16 pixels around it, kept on screen.
    fn screenshot_rect(&mut self, app: Option<&str>) -> Result<Option<Rect>, BusError> {
        let Some(app) = app else { return Ok(None) };
        let not_found = || BusError { code: "not_found".into(), message: format!("{app} has no window") };
        let frame = self.apps.frame_of_app(app).ok_or_else(not_found)?;
        let (r, _) = *self.scene.screen_rects().get(&frame).ok_or_else(not_found)?;
        let (sw, sh) = self.seat.bounds();
        let (x0, y0) = ((r.x - 16.0).max(0.0), (r.y - 16.0).max(0.0));
        let (x1, y1) = ((r.x + r.w + 16.0).min(sw), (r.y + r.h + 16.0).min(sh));
        Ok(Some(Rect { x: x0, y: y0, w: (x1 - x0).max(1.0), h: (y1 - y0).max(1.0) }))
    }

    /// Show which app window is active (the frontmost): its title bar is `:focus`.
    fn mark_active(&mut self) {
        let active = self.top_window().and_then(|f| self.apps.window_of(f));
        if active == self.active_window {
            return;
        }
        if let Some(old) = self.active_window.take() {
            self.set_title(old, "_active", Value::Null);
        }
        if let Some(new) = active {
            self.set_title(new, "_active", json!(true));
        }
        self.active_window = active;
    }

    fn motion(&mut self) {
        let (x, y) = self.seat.cursor();
        let Some(drag) = self.drag.take() else { return };
        let rects = |s: &Self, n: NodeId| s.scene.screen_rects().get(&n).map(|r| r.0);
        self.drag = Some(match drag {
            Drag::Slider(n) => {
                if let Some(r) = rects(self, n) {
                    self.slide_to(n, r, x);
                }
                Drag::Slider(n)
            }
            Drag::Text(n) => {
                if let Some(r) = rects(self, n) {
                    let at = self.index_at(n, r, x, y);
                    self.edit(n, |e| {
                        e.move_caret(Move::To(at), true);
                        None
                    });
                }
                Drag::Text(n)
            }
            Drag::Split(n) => {
                if let Some(r) = rects(self, n) {
                    let vertical = self.prop(n, "vertical").and_then(Value::as_bool) == Some(true);
                    let ratio = if vertical { (y - r.y) / r.h } else { (x - r.x) / r.w };
                    let ratio = (ratio * 1000.0).round() / 1000.0;
                    let ratio = ratio.clamp(0.1, 0.9);
                    self.set(n, json!({"ratio": ratio}));
                    self.event(n, "change", json!(ratio));
                }
                Drag::Split(n)
            }
            Drag::Scroll { node, last, .. } => {
                let dy = last - y;
                self.scroll_by(node, dy);
                Drag::Scroll { node, last: y, velocity: dy * 60.0 }
            }
            Drag::Resize { window, frame, edges, from, size, pos, last, told } => {
                let (dx, dy) = (x - from.0, y - from.1);
                let grow = |near: bool, far: bool, d: f32| {
                    if far {
                        d
                    } else if near {
                        -d
                    } else {
                        0.0
                    }
                };
                let w = (size.0 as f32 + grow(edges.left, edges.right, dx)).max(0.0) as u32;
                let h = (size.1 as f32 + grow(edges.top, edges.bottom, dy)).max(0.0) as u32;
                let mut last = self.apps.resize(&mut self.scene, window, w, h).or(last);
                let mut told = told;
                let now = Instant::now();
                if last.is_some() && told.is_none_or(|t| now.saturating_duration_since(t) >= LIVE_RESIZE) {
                    self.send(last.take());
                    told = Some(now);
                }
                // The left and top edges move the window by what it actually grew,
                // so its other edges stay put even at the smallest size.
                if (edges.left || edges.top)
                    && let Some((aw, ah)) = self.apps.size_of(window)
                {
                    let nx = if edges.left { pos.0 + size.0 as f32 - aw as f32 } else { pos.0 };
                    let ny = if edges.top { pos.1 + size.1 as f32 - ah as f32 } else { pos.1 };
                    self.set(frame, json!({"x": nx, "y": ny}));
                }
                Drag::Resize { window, frame, edges, from, size, pos, last, told }
            }
            Drag::Thumb { node, grab } => {
                if let Some(r) = rects(self, node) {
                    let p = &self.scene.node(node).expect("exists").props;
                    let (view, content) = crate::draw::scroll_geometry(r, p);
                    if let Some(t) = crate::draw::scroll_thumb(r, p)
                        && view.h > t.h
                    {
                        let at = ((y - grab - view.y) / (view.h - t.h)).clamp(0.0, 1.0) * (content - view.h);
                        let now = num(p, "_scroll", 0.0);
                        self.scroll_by(node, at - now);
                    }
                }
                Drag::Thumb { node, grab }
            }
            Drag::Menu { from } => {
                self.drag = Some(Drag::Menu { from });
                self.hover();
                return;
            }
            Drag::ThumbX { node, grab } => {
                if let Some(r) = rects(self, node) {
                    let p = &self.scene.node(node).expect("has a rect").props;
                    let (view, extent) = (table::body(r, p), table::scroll_x_extent(p, r.w));
                    if let Some(t) = table::x_thumb(r, p)
                        && view.w > t.w
                    {
                        let to = ((x - grab - view.x) / (view.w - t.w)).clamp(0.0, 1.0) * extent;
                        let now = table::scroll_x(p, r);
                        self.scroll_x_by(node, to - now);
                    }
                }
                Drag::ThumbX { node, grab }
            }
            Drag::Column { list, col, from, start } => {
                if self.scene.node(list).is_some() {
                    let widths = table::resized(&start, col, x - from);
                    self.set(list, json!({"_widths": widths}));
                }
                Drag::Column { list, col, from, start }
            }
            Drag::Header { list, col } => {
                // Shown pressed only while the pointer's still on its title.
                if let Some(r) = rects(self, list) {
                    let p = &self.scene.node(list).expect("has a rect").props;
                    let on = table::header_hit(p, r, x, y) == Some(table::Hit::Title(col));
                    let shown = if on { json!(col) } else { Value::Null };
                    if self.prop(list, "_header_pressed") != Some(&shown) {
                        self.set(list, json!({"_header_pressed": shown}));
                    }
                }
                Drag::Header { list, col }
            }
            Drag::Reorder(mut r) => {
                if !r.active && r.starts_at(x, y) {
                    // A drag, not a click: the button pressed lets go unclicked,
                    // and loses the focus it took (its row will show another song).
                    // A list keeps its own focus.
                    r.active = true;
                    self.apps.cancel_press(&mut self.scene);
                    if self.focus != Some(r.list) {
                        self.set_focus(None);
                    }
                }
                if r.active { Drag::Reorder(self.track_reorder(r)) } else { Drag::Reorder(r) }
            }
            Drag::Nodes(mut d) => {
                if !d.active() && d.starts_at(x, y) {
                    // A drag, not a click: the node lets go unclicked.
                    self.apps.cancel_press(&mut self.scene);
                    self.settle();
                    d.moving = self.lift(d.node);
                }
                for m in &d.moving {
                    let (nx, ny) = d.place(m, x, y);
                    self.scene.override_props(m.node, props(json!({"x": nx, "y": ny})));
                }
                Drag::Nodes(d)
            }
        });
    }

    /// Pick up node `node` and the nodes that go with it (see `node_drag`): raise
    /// them above their siblings, and stop their transitions, so they follow the
    /// pointer exactly. Their own places and stacking are kept for the drop.
    fn lift(&mut self, node: NodeId) -> Vec<Moving> {
        let Some((group, rank)) = node_drag::key(self.prop(node, "drag")) else { return Vec::new() };
        let group = group.to_owned();
        let Some(window) = self.top_window() else { return Vec::new() };
        let order = self.scene.paint_order(window);
        let nodes = order
            .iter()
            .filter(|(id, ..)| self.apps.owns(*id))
            .map(|(id, ..)| (*id, self.scene.node(*id).and_then(|n| n.props.get("drag"))));
        let ids = node_drag::group_of(nodes, &group, rank);
        let mut moving = Vec::new();
        for id in ids {
            let Some(parent) = self.scene.parent(id) else { continue };
            let Some(index) = self.scene.node(parent).and_then(|p| p.children.iter().position(|&c| c == id))
            else {
                continue;
            };
            let p = &self.scene.node(id).expect("has a parent").props;
            moving.push(Moving { node: id, x: num(p, "x", 0.0), y: num(p, "y", 0.0), parent, index });
        }
        for m in &moving {
            self.scene.override_props(m.node, props(json!({"transition": {}})));
            self.scene.apply(SceneOp::Insert { parent: m.parent, child: m.node, index: usize::MAX });
        }
        moving
    }

    /// Put dragged nodes back among their siblings where they were.
    fn restack_lifted(&mut self, moving: &[Moving]) {
        let mut by_index: Vec<&Moving> = moving.iter().collect();
        by_index.sort_by_key(|m| m.index);
        for m in by_index {
            if self.scene.node(m.node).is_some() && self.scene.parent(m.node) == Some(m.parent) {
                self.scene.apply(SceneOp::Insert { parent: m.parent, child: m.node, index: m.index });
            }
        }
    }

    /// Let go of dragged nodes at (`x`, `y`): the pressed node's app hears where
    /// they were dropped, and they wait there for its answer (see [`Settling`]).
    fn drop_nodes(&mut self, d: NodeDrag, x: f32, y: f32) {
        let dragged: HashSet<NodeId> = d.moving.iter().map(|m| m.node).collect();
        let target = self.drop_target_under(x, y, &dragged);
        self.restack_lifted(&d.moving);
        let Some((window, _)) = self.apps.app_node(d.node) else {
            return self.put_down(dragged.into_iter().collect());
        };
        let reply = self.apps.event(d.node, "drag_drop", Some(json!({"target": target})));
        self.send(reply);
        let nodes = d.moving.iter().map(|m| m.node).collect();
        self.settling = Some(Settling { window, nodes, until: Instant::now() + SETTLE });
        self.hover();
    }

    /// Escape, or a dragged node went away: the nodes slide back where they were.
    fn cancel_node_drag(&mut self) {
        if matches!(self.drag, Some(Drag::Nodes(_)))
            && let Some(Drag::Nodes(d)) = self.drag.take()
        {
            self.restack_lifted(&d.moving);
            self.put_down(d.moving.iter().map(|m| m.node).collect());
        }
    }

    /// The `drop_target` named by the topmost of the top window's nodes under
    /// (`x`, `y`) that has one (or is inside one), leaving out `dragged` nodes.
    fn drop_target_under(&self, x: f32, y: f32, dragged: &HashSet<NodeId>) -> Option<String> {
        let window = self.top_window()?;
        let root = self.dialog_in(window).unwrap_or(window);
        let within_dragged = |mut n: NodeId| loop {
            if dragged.contains(&n) {
                return true;
            }
            match self.scene.parent(n) {
                Some(p) if n != root => n = p,
                _ => return false,
            }
        };
        self.scene.paint_order(root).into_iter().rev().find_map(|(id, rect, clip)| {
            if !self.apps.owns(id) || !rect.intersect(&clip).contains(x, y) || within_dragged(id) {
                return None;
            }
            let mut n = id;
            loop {
                if let Some(t) = self.prop(n, "drop_target").and_then(Value::as_str) {
                    return Some(t.to_owned());
                }
                match self.scene.parent(n) {
                    Some(p) if n != root => n = p,
                    _ => return None,
                }
            }
        })
    }

    /// Dropped nodes go to their own places again: the ones their app gave them
    /// since, or the ones they had. Their transitions come back first, so they
    /// slide there from where they are.
    fn put_down(&mut self, nodes: Vec<NodeId>) {
        for n in nodes {
            self.scene.reset_overrides(n, &["transition".to_owned()]);
            self.scene.reset_overrides(n, &["x".to_owned(), "y".to_owned()]);
        }
    }

    /// Dropped nodes waiting for their app's answer stop waiting.
    fn settle(&mut self) {
        if let Some(s) = self.settling.take() {
            self.put_down(s.nodes);
        }
    }

    /// Scroll whatever scrolls under the pointer, in the topmost window there.
    fn wheel(&mut self, dx: f32, dy: f32) {
        // Shift turns a mouse wheel sideways; a trackpad scrolls sideways itself.
        let (dx, dy) = if self.seat.mods().shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
        let (x, y) = self.seat.cursor();
        let Some(window) = self.wm.window_at(&self.scene, x, y) else { return };
        let root = self.dialog_in(window).unwrap_or(window);
        for (id, rect, clip) in self.scene.paint_order(root).into_iter().rev() {
            if !rect.intersect(&clip).contains(x, y) {
                continue;
            }
            if dx.abs() > dy.abs() && self.scroll_x_extent(id) > 0.0 {
                self.scroll_x_by(id, dx);
                return;
            }
            if dy != 0.0
                && matches!(self.kind(id), Some(NodeKind::Scroll | NodeKind::Vlist | NodeKind::TextArea))
                && self.scroll_extent(id) > 0.0
            {
                self.scroll_by(id, dy);
                return;
            }
        }
    }

    /// How far table `id` can scroll sideways (its columns past its width).
    fn scroll_x_extent(&self, id: NodeId) -> f32 {
        if self.kind(id) != Some(NodeKind::Vlist) {
            return 0.0;
        }
        let Some(view) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return 0.0 };
        table::scroll_x_extent(&self.scene.node(id).expect("has a rect").props, view.w)
    }

    /// Scroll table `id` `dx` pixels sideways, within what it can (0 just
    /// brings it back within that, after it got wider).
    fn scroll_x_by(&mut self, id: NodeId, dx: f32) {
        let extent = self.scroll_x_extent(id);
        let now = self.prop(id, "_scroll_x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let to = (now + dx).clamp(0.0, extent);
        if to != now {
            self.set(id, json!({"_scroll_x": to}));
        }
    }

    /// How far node `id` can scroll.
    fn scroll_extent(&mut self, id: NodeId) -> f32 {
        let Some(view) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return 0.0 };
        // A table scrolls below its header.
        let view = table::body(view, &self.scene.node(id).expect("has a rect").props);
        let content = match self.kind(id) {
            Some(NodeKind::Scroll) => num(&self.scene.node(id).expect("exists").props, "_content", 0.0),
            Some(NodeKind::Vlist) => {
                let p = &self.scene.node(id).expect("exists").props;
                num(p, "count", 0.0) * num(p, "row_height", 28.0)
            }
            Some(NodeKind::TextArea) => {
                let p = &self.scene.node(id).expect("exists").props;
                let text =
                    p.get("_value").or(p.get("value")).and_then(Value::as_str).unwrap_or_default().to_owned();
                let font = self.font_of(id);
                // Exact through a view past what shows, which covers a scroll step;
                // estimated below that, so a long text isn't all laid out to scroll.
                let through = num(p, "_scroll", 0.0) + 2.0 * view.h;
                self.layout.text_height(id, &text, &font, Some((view.w - 2.0 * FIELD_PAD).max(1.0)), through)
                    + 12.0
            }
            _ => 0.0,
        };
        (content - view.h).max(0.0)
    }

    fn scroll_by(&mut self, id: NodeId, dy: f32) {
        let extent = self.scroll_extent(id);
        let now = self.prop(id, "_scroll").and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let to = (now + dy).clamp(0.0, extent);
        if to != now {
            self.set(id, json!({"_scroll": to}));
        }
        if self.kind(id) == Some(NodeKind::Vlist) {
            self.vlist_range(id);
        }
    }

    /// Tell a virtual list's app which rows are visible, when that changes.
    fn vlist_range(&mut self, id: NodeId) {
        let Some(view) = self.scene.layout_rect(id).or_else(|| self.scene.local_rect(id)) else { return };
        let p = &self.scene.node(id).expect("exists").props;
        let view = table::body(view, p);
        let (count, row) = (num(p, "count", 0.0) as i64, num(p, "row_height", 28.0).max(1.0));
        let scrolled = num(p, "_scroll", 0.0);
        if count == 0 || view.h <= 0.0 {
            return;
        }
        let first = ((scrolled / row).floor() as i64).clamp(0, count - 1);
        let last = (((scrolled + view.h) / row).ceil() as i64 - 1).clamp(first, count - 1);
        let range = json!([first, last]);
        if p.get("_range") != Some(&range) {
            self.set(id, json!({"_range": range.clone()}));
            self.event(id, "range", range);
        }
    }

    // --- Reordering a list's rows ------------------------------------------------------

    /// The virtual list under (`x`, `y`) in `root` whose rows can be dragged, the
    /// row there, and whether it's reorderable (rather than only drag-out). Not
    /// its scrollbar: that still scrolls.
    fn reorder_at(&mut self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, usize, bool)> {
        let (list, rect) = self.list_at(root, x, y)?;
        let flag = |k: &str| self.prop(list, k).and_then(Value::as_bool) == Some(true);
        let reorder = flag("reorder");
        if !(reorder || flag("drag_out"))
            || (self.scroll_extent(list) > 0.0 && x >= rect.x + rect.w - THUMB_ZONE)
        {
            return None;
        }
        Some((list, self.row_under(list, rect, y)?, reorder))
    }

    /// The row of list `list`, at `rect` on screen, at height `y`, if any.
    fn row_under(&self, list: NodeId, rect: Rect, y: f32) -> Option<usize> {
        let p = &self.scene.node(list)?.props;
        let body = table::body(rect, p);
        if y < body.y {
            return None;
        }
        let (count, row) = (num(p, "count", 0.0).max(0.0) as usize, num(p, "row_height", 28.0));
        reorder::row_at(y - body.y + num(p, "_scroll", 0.0), row, count)
    }

    /// Whether a plain press on row `row` of list `list` should leave its
    /// selection alone for now: the row is in a selection of several.
    fn keeps_selection(&self, list: NodeId, row: usize) -> bool {
        let mods = self.seat.mods();
        let Some((s, ..)) = self.list_selection(list) else { return false };
        let several = s.ranges.iter().map(|&(a, b)| b - a + 1).sum::<usize>() > 1;
        !mods.shift && !mods.primary() && several && selection::contains(&s.ranges, row)
    }

    /// Another list in the same window as `source` that takes drops on the row
    /// under (`x`, `y`), and that row.
    fn drop_target_at(&mut self, source: NodeId, x: f32, y: f32) -> Option<(NodeId, usize)> {
        let window = self.wm.window_at(&self.scene, x, y)?;
        if !self.is_within(source, window) {
            return None;
        }
        let root = self.dialog_in(window).unwrap_or(window);
        let (list, rect) = self.list_at(root, x, y)?;
        let row = self.row_under(list, rect, y).filter(|_| list != source)?;
        let takes = match self.prop(list, "drop_rows")? {
            Value::Bool(b) => *b,
            Value::Array(rows) => rows.iter().any(|v| v.as_u64() == Some(row as u64)),
            _ => false,
        };
        takes.then_some((list, row))
    }

    /// Outline row `row` of list `list` as where a drag would drop.
    fn show_drop_target(&mut self, list: NodeId, row: usize) {
        let Some(&(rect, clip)) = self.scene.screen_rects().get(&list) else { return };
        let p = &self.scene.node(list).expect("has a rect").props;
        let body = table::body(rect, p);
        let (h, scrolled) = (num(p, "row_height", 28.0).max(1.0), num(p, "_scroll", 0.0));
        let view = body.intersect(&clip);
        let (ox, oy) = (view.x - body.x, view.y - body.y);
        self.scene.apply_all([
            SceneOp::Destroy { id: DROP },
            create(DROP, NodeKind::Group, json!({"x": view.x, "y": view.y, "w": view.w, "h": view.h, "clip": true})),
            create(
                DROP + 1,
                NodeKind::Rect,
                json!({"x": 1.0 - ox, "y": row as f32 * h - scrolled - oy, "w": body.w - 2.0, "h": h,
                       "color": "transparent", "border_color": "$accent", "border_width": 2, "radius": theme::radius::S}),
            ),
            insert(DROP, DROP + 1),
            insert(ROOT, DROP),
        ]);
    }

    /// Follow the pointer with a dragged row: the gap it's nearest, how fast the
    /// list should scroll, and the drop line and outline that show them.
    fn track_reorder(&mut self, mut r: Reorder) -> Reorder {
        let (x, y) = self.seat.cursor();
        // Over another list that takes the rows: that's where they'd go.
        r.target = self.drop_target_at(r.list, x, y);
        if let Some((list, row)) = r.target {
            r.speed = 0.0;
            self.show_drop_target(list, row);
            return r;
        }
        if !r.reorder {
            r.speed = 0.0;
            self.scene.apply(SceneOp::Destroy { id: DROP });
            return r;
        }
        let Some(&(rect, clip)) = self.scene.screen_rects().get(&r.list) else { return r };
        let p = &self.scene.node(r.list).expect("has a rect").props;
        let rect = table::body(rect, p);
        let (count, row, scrolled) = (
            num(p, "count", 0.0).max(0.0) as usize,
            num(p, "row_height", 28.0).max(1.0),
            num(p, "_scroll", 0.0),
        );
        let view = rect.intersect(&clip);
        // The nearest gap that shows: at an edge, the nearest can be just out of view.
        let top = scrolled + view.y - rect.y;
        let (lo, hi) =
            ((top / row).ceil() as usize, (((top + view.h) / row).floor().max(0.0) as usize).min(count));
        r.gap = reorder::gap_at(y - rect.y + scrolled, row, count);
        if lo <= hi {
            r.gap = r.gap.clamp(lo, hi);
        }
        // Only scroll a list that can, and not past its ends.
        let extent = self.scroll_extent(r.list);
        let speed = reorder::edge_speed(y, view.y, view.h);
        r.speed =
            if (speed < 0.0 && scrolled > 0.0) || (speed > 0.0 && scrolled < extent) { speed } else { 0.0 };
        // In the list's coordinates, clipped to what shows of it.
        let (ox, oy) = (view.x - rect.x, view.y - rect.y);
        let mut ops = vec![
            SceneOp::Destroy { id: DROP },
            create(
                DROP,
                NodeKind::Group,
                json!({"x": view.x, "y": view.y, "w": view.w, "h": view.h, "clip": true}),
            ),
            create(
                DROP + 1,
                NodeKind::Rect,
                json!({"x": 1.0 - ox, "y": r.from as f32 * row - scrolled - oy, "w": rect.w - 2.0, "h": row,
                       "color": "transparent", "border_color": "$accent", "border_width": 1, "radius": theme::radius::S}),
            ),
            insert(DROP, DROP + 1),
        ];
        if r.result().is_some() {
            let line_y = (r.gap as f32 * row - scrolled - oy - 1.0).clamp(0.0, (view.h - 2.0).max(0.0));
            ops.push(create(
                DROP + 2,
                NodeKind::Rect,
                json!({"x": 8.0 - ox, "y": line_y, "w": (rect.w - 16.0).max(0.0), "h": 2, "color": "$accent", "radius": 1}),
            ));
            ops.push(insert(DROP, DROP + 2));
        }
        ops.push(insert(ROOT, DROP));
        self.scene.apply_all(ops);
        r
    }

    /// Let go of a dragged row: the app hears where it went, if it moved, or
    /// the list it was dropped on hears which row, and from which list.
    fn drop_row(&mut self, r: Reorder) {
        self.scene.apply(SceneOp::Destroy { id: DROP });
        if let Some((list, row)) = r.target
            && let Some((_, source)) = self.apps.app_node(r.list)
        {
            self.event(list, "drop", json!({"row": row, "source": source}));
        } else if let Some((from, to)) = r.result() {
            self.event(r.list, "reorder", json!([from, to]));
        }
        self.hover();
    }

    /// Stop dragging a row, leaving it where it was: Escape, or its list went away.
    fn cancel_reorder(&mut self) {
        if matches!(self.drag, Some(Drag::Reorder(_))) {
            self.drag = None;
            self.apps.cancel_press(&mut self.scene);
            self.scene.apply(SceneOp::Destroy { id: DROP });
            self.hover();
        }
    }

    // --- Selecting a list's rows, and tables ---------------------------------------

    /// Whether list `id` lets its rows be selected, and how many.
    fn selectable(&self, id: NodeId) -> Option<selection::Mode> {
        if self.kind(id) != Some(NodeKind::Vlist) {
            return None;
        }
        selection::Mode::of(self.prop(id, "selectable"))
    }

    /// List `list`'s selection now, its row count, and how many may be selected.
    fn list_selection(&self, list: NodeId) -> Option<(Selection, usize, selection::Mode)> {
        let mode = self.selectable(list)?;
        let p = &self.scene.node(list)?.props;
        let row = |k: &str| p.get(k).and_then(Value::as_u64).map(|n| n as usize);
        let s = Selection {
            ranges: selection::ranges_from(p.get("_selected").or(p.get("selected"))),
            anchor: row("_anchor_row"),
            cursor: row("_cursor_row"),
        };
        Some((s, num(p, "count", 0.0).max(0.0) as usize, mode))
    }

    /// Show `s` as list `list`'s selection, telling its app if the rows changed
    /// (or, with `always`, even if they didn't).
    fn set_selection(&mut self, list: NodeId, s: Selection, always: bool) {
        let Some((old, ..)) = self.list_selection(list) else { return };
        let rows = selection::ranges_json(&s.ranges);
        self.set(list, json!({"_selected": rows.clone(), "_anchor_row": s.anchor, "_cursor_row": s.cursor}));
        if always || old.ranges != s.ranges {
            self.apps.reported(list, rows.clone());
            self.event(list, "selection", rows);
        }
    }

    /// A press on row `row` of selectable list `list` (`None`: below its rows),
    /// with the modifiers held now.
    fn press_row(&mut self, list: NodeId, row: Option<usize>) {
        let now = Instant::now();
        let mods = self.seat.mods();
        let plain = !mods.shift && !mods.primary();
        if let (Some(r), Some((l, last, at))) = (row, self.last_click)
            && plain
            && l == list
            && last == r
            && now.duration_since(at) < DOUBLE_CLICK
        {
            self.last_click = None;
            self.event(list, "activate", json!(r));
            return;
        }
        self.last_click = row.filter(|_| plain).map(|r| (list, r, now));
        let Some((s, count, mode)) = self.list_selection(list) else { return };
        let click = selection::Click { extend: mods.shift, toggle: mods.primary() };
        // A list that picks one thing (a sidebar) reports every click on a row,
        // the one chosen already too: clicking it again goes back to its page.
        let always = mode == selection::Mode::Single && row.is_some_and(|r| r < count);
        self.set_selection(list, s.click(row, count, mode, click), always);
    }

    /// A key for focused list `list`: arrows, Page Up and Down, Home and End
    /// move through it (with Shift, selecting as they go), Command-A selects
    /// every row, and Enter activates the row the keyboard is on. In a `tree`
    /// list, Left and Right ask the app to close or open that row.
    fn list_key(&mut self, list: NodeId, key: Key, mods: Mods) {
        use selection::Nav;
        if self.scroll_keys(list) {
            return self.scroll_key(list, key);
        }
        let Some((s, count, mode)) = self.list_selection(list) else { return };
        let nav = match key {
            // In a tree, Right opens the row the keyboard is on and Left closes
            // it: the app knows the tree, so it hears `[row, open]` and decides
            // (opening it, or going to its first child or to its parent).
            Key::Left | Key::Right if self.prop(list, "tree") == Some(&Value::Bool(true)) => {
                if let Some(c) = s.cursor.filter(|&c| c < count) {
                    self.event(list, "expand", json!([c, key == Key::Right]));
                }
                return;
            }
            // Left and Right scroll a table whose columns don't fit.
            Key::Left | Key::Right => {
                self.scroll_x_by(list, if key == Key::Right { 48.0 } else { -48.0 });
                return;
            }
            Key::Up => Nav::Up,
            Key::Down => Nav::Down,
            Key::PageUp => Nav::PageUp,
            Key::PageDown => Nav::PageDown,
            Key::Home => Nav::Home,
            Key::End => Nav::End,
            Key::Enter => {
                if let Some(c) = s.cursor.filter(|&c| c < count) {
                    self.event(list, "activate", json!(c));
                }
                return;
            }
            Key::Char('a' | 'A') if mods.primary() && mode == selection::Mode::Multiple => {
                self.set_selection(list, s.all(count), false);
                return;
            }
            _ => return,
        };
        let Some(view) = self.scene.screen_rects().get(&list).map(|r| r.0) else { return };
        let p = &self.scene.node(list).expect("has a rect").props;
        let row = num(p, "row_height", 28.0).max(1.0);
        let page = (table::body(view, p).h / row).floor().max(1.0) as usize;
        if let Some(next) = s.key(nav, count, page, mode, mods.shift) {
            let cursor = next.cursor;
            self.set_selection(list, next, false);
            if let Some(c) = cursor {
                self.scroll_to_row(list, c);
            }
        }
    }

    /// A key for focused list `list`, which has no selection: arrows scroll a
    /// little, Page Up and Down (and Space, Shift-Space) a view's height, Home
    /// and End to either end.
    fn scroll_key(&mut self, list: NodeId, key: Key) {
        let Some(view) = self.scene.screen_rects().get(&list).map(|r| r.0) else { return };
        let page = table::body(view, &self.scene.node(list).expect("has a rect").props).h.max(1.0);
        let extent = self.scroll_extent(list);
        let dy = match key {
            Key::Up => -SCROLL_STEP,
            Key::Down => SCROLL_STEP,
            Key::PageUp => -page,
            Key::PageDown | Key::Char(' ') => page,
            Key::Home => -extent,
            Key::End => extent,
            _ => return,
        };
        self.scroll_by(list, dy);
    }

    /// Scroll list `list` just enough to show row `row` whole.
    fn scroll_to_row(&mut self, list: NodeId, row: usize) {
        let Some(view) = self.scene.screen_rects().get(&list).map(|r| r.0) else { return };
        let p = &self.scene.node(list).expect("has a rect").props;
        let h = num(p, "row_height", 28.0).max(1.0);
        let (view, scrolled) = (table::body(view, p), num(p, "_scroll", 0.0));
        let (top, bottom) = (row as f32 * h, (row + 1) as f32 * h);
        if top < scrolled {
            self.scroll_by(list, top - scrolled);
        } else if bottom > scrolled + view.h {
            self.scroll_by(list, bottom - view.h - scrolled);
        }
    }

    /// The topmost list under (`x`, `y`) in `root`, with where it is.
    fn list_at(&self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, Rect)> {
        self.scene
            .paint_order(root)
            .into_iter()
            .rev()
            .find(|&(id, rect, clip)| {
                self.kind(id) == Some(NodeKind::Vlist) && rect.intersect(&clip).contains(x, y)
            })
            .map(|(id, rect, _)| (id, rect))
    }

    /// The selectable list under (`x`, `y`) in `root`, and the row there
    /// (`None` below its rows). Not its header or scrollbar.
    fn selectable_at(&mut self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, Option<usize>)> {
        let (list, rect) = self.list_at(root, x, y)?;
        self.selectable(list)?;
        if self.scroll_extent(list) > 0.0 && x >= rect.x + rect.w - THUMB_ZONE {
            return None;
        }
        let p = &self.scene.node(list).expect("found").props;
        let body = table::body(rect, p);
        // Not the header, nor the sideways scrollbar along the bottom.
        if y < body.y || table::x_thumb(rect, p).is_some_and(|t| y >= t.y + t.h + 2.0 - THUMB_ZONE) {
            return None;
        }
        let (count, h) = (num(p, "count", 0.0).max(0.0) as usize, num(p, "row_height", 28.0).max(1.0));
        let at = ((y - body.y + num(p, "_scroll", 0.0)) / h).floor();
        Some((list, (at >= 0.0 && (at as usize) < count).then_some(at as usize)))
    }

    /// The table whose header is under (`x`, `y`) in `root`, and what's there.
    fn header_at(&self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, table::Hit)> {
        let (list, rect) = self.list_at(root, x, y)?;
        table::header_hit(&self.scene.node(list)?.props, rect, x, y).map(|hit| (list, hit))
    }

    /// The interactive widget under (`x`, `y`) in `root`, topmost first.
    fn widget_at(&mut self, root: NodeId, x: f32, y: f32) -> Option<(NodeId, NodeKind, Rect)> {
        for (id, rect, clip) in self.scene.paint_order(root).into_iter().rev() {
            if !rect.intersect(&clip).contains(x, y) {
                continue;
            }
            let Some(kind) = self.kind(id) else { continue };
            match kind {
                NodeKind::Checkbox
                | NodeKind::Toggle
                | NodeKind::Slider
                | NodeKind::Select
                | NodeKind::Menu
                | NodeKind::TextField
                | NodeKind::TextArea
                | NodeKind::Terminal => return Some((id, kind, rect)),
                // A surface that takes no input lets it through to what's under
                // it: a PDF page, so the list of pages scrolls.
                NodeKind::Surface if !self.inert(id) => return Some((id, kind, rect)),
                NodeKind::Split => {
                    let p = &self.scene.node(id).expect("exists").props;
                    let at = num(p, "_divider", -1.0);
                    let vertical = p.get("vertical").and_then(Value::as_bool) == Some(true);
                    let (pos, start) = if vertical { (y, rect.y) } else { (x, rect.x) };
                    if at >= 0.0 && pos >= start + at - 2.0 && pos <= start + at + DIVIDER + 2.0 {
                        return Some((id, kind, rect));
                    }
                }
                NodeKind::Scroll | NodeKind::Vlist
                    if self.scroll_extent(id) > 0.0 || self.scroll_x_extent(id) > 0.0 =>
                {
                    return Some((id, kind, rect));
                }
                _ => {}
            }
        }
        None
    }

    /// If app window `window` shows a dialog and the focus isn't in it, focus the
    /// dialog's first focusable widget: a dialog takes the window's input.
    fn focus_dialog(&mut self, window: u64) {
        let Some(frame) = self.apps.frame_of(window) else { return };
        let Some(d) = self.dialog_in(frame) else { return };
        let inside = |s: &Self, n: NodeId| s.scene.paint_order(d).iter().any(|(id, ..)| *id == n);
        if self.focus.is_some_and(|f| inside(self, f)) {
            return;
        }
        if let Some(&first) = self.focusable(d).first() {
            self.set_focus(Some(first));
        }
    }

    /// The open dialog in window `window`, if any.
    fn dialog_in(&self, window: NodeId) -> Option<NodeId> {
        self.scene
            .paint_order(window)
            .into_iter()
            .map(|(id, ..)| id)
            .filter(|&id| self.kind(id) == Some(NodeKind::Dialog))
            .last()
    }

    /// Keep the top bar and overlays above every window.
    fn restack(&mut self) {
        for id in [TOP_BAR, MENU, SWITCHER, DROP, prompt::PROMPT] {
            if self.scene.node(id).is_some() {
                self.scene.raise(id);
            }
        }
    }

    // --- Widgets -----------------------------------------------------------------

    fn toggle(&mut self, node: NodeId) {
        let on = self.prop(node, "checked").and_then(Value::as_bool) != Some(true);
        self.set(node, json!({"checked": on}));
        self.event(node, "change", json!(on));
    }

    /// The slider being dragged and its value, before an app's commit.
    fn held_slider(&self) -> Option<(NodeId, Value)> {
        match self.drag {
            Some(Drag::Slider(n)) => Some((n, self.prop(n, "value")?.clone())),
            _ => None,
        }
    }

    /// While a slider is dragged the hand wins: put back the value an app's commit
    /// changed. Apps answer each change a moment late (setting the value they last
    /// heard), so their values would drag the knob back behind the pointer. Once
    /// the drag ends, the app's values apply again.
    fn keep_slider(&mut self, held: Option<(NodeId, Value)>) {
        if let Some((n, v)) = held
            && self.scene.node(n).is_some()
            && self.prop(n, "value") != Some(&v)
        {
            self.set(n, json!({"value": v}));
        }
    }

    fn slide_to(&mut self, node: NodeId, rect: Rect, x: f32) {
        let p = &self.scene.node(node).expect("exists").props;
        let (min, max, step) = (num(p, "min", 0.0), num(p, "max", 100.0), num(p, "step", 1.0));
        let t = ((x - rect.x - 8.0) / (rect.w - 16.0).max(1.0)).clamp(0.0, 1.0);
        self.set_slider(node, min + t * (max - min), min, max, step);
    }

    fn set_slider(&mut self, node: NodeId, value: f32, min: f32, max: f32, step: f32) {
        let mut v = value.clamp(min, max);
        if step > 0.0 {
            v = min + ((v - min) / step).round() * step;
        }
        let v = (v.clamp(min, max) * 1000.0).round() / 1000.0;
        if self.prop(node, "value").and_then(Value::as_f64) != Some(v as f64) {
            self.set(node, json!({"value": v}));
            self.event(node, "change", json!(v));
        }
    }

    fn set_focus(&mut self, node: Option<NodeId>) {
        if node == self.focus {
            return;
        }
        if let Some(old) = self.focus.take()
            && self.scene.node(old).is_some()
        {
            self.set(old, json!({"_focus": false, "_sel": Value::Null}));
            self.surface_input(old, protocol::surface::SurfaceInput::Focus { on: false });
        }
        self.focus = node;
        if let Some(n) = node {
            self.set(n, json!({"_focus": true}));
            self.surface_input(n, protocol::surface::SurfaceInput::Focus { on: true });
            if matches!(self.kind(n), Some(NodeKind::TextField | NodeKind::TextArea)) {
                self.edit(n, |_| None);
            }
        }
    }

    /// Widgets in `root` that take keyboard focus, in order.
    fn focusable(&self, root: NodeId) -> Vec<NodeId> {
        self.scene
            .paint_order(root)
            .into_iter()
            .map(|(id, ..)| id)
            .filter(|&id| {
                self.apps.owns(id)
                    && (self.selectable(id).is_some()
                        || self.scroll_keys(id)
                        || (self.apps.listens_for_key(id)
                            && self.prop(id, "focusable") == Some(&Value::Bool(true)))
                        || (self.kind(id) == Some(NodeKind::Surface) && !self.inert(id))
                        || matches!(
                            self.kind(id),
                            Some(
                                NodeKind::Button
                                    | NodeKind::Checkbox
                                    | NodeKind::Toggle
                                    | NodeKind::Slider
                                    | NodeKind::Select
                                    | NodeKind::Menu
                                    | NodeKind::TextField
                                    | NodeKind::TextArea
                                    | NodeKind::Terminal
                            )
                        ))
            })
            .collect()
    }

    /// Whether `id` is a surface that takes no input (`input: false`).
    fn inert(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Surface) && self.prop(id, "input") == Some(&Value::Bool(false))
    }

    /// Whether `id` is a list without a selection that the keyboard scrolls
    /// (`scroll_keys: true`), as a document's pages are.
    fn scroll_keys(&self, id: NodeId) -> bool {
        self.kind(id) == Some(NodeKind::Vlist)
            && self.selectable(id).is_none()
            && self.prop(id, "scroll_keys") == Some(&Value::Bool(true))
    }

    /// The topmost visible window.
    fn top_window(&self) -> Option<NodeId> {
        self.scene.top_level().iter().rev().copied().find(|&id| wm::is_window(&self.scene, id))
    }

    fn move_focus(&mut self, back: bool) {
        let Some(window) = self.top_window() else { return };
        let root = self.dialog_in(window).unwrap_or(window);
        let order = self.focusable(root);
        if order.is_empty() {
            return;
        }
        let at = self.focus.and_then(|f| order.iter().position(|&n| n == f));
        let next = match (at, back) {
            (None, false) => 0,
            (None, true) => order.len() - 1,
            (Some(i), false) => (i + 1) % order.len(),
            (Some(i), true) => (i + order.len() - 1) % order.len(),
        };
        self.set_focus(Some(order[next]));
    }

    // --- Text --------------------------------------------------------------------

    fn text_value(&self, node: NodeId) -> String {
        let p = &self.scene.node(node).expect("exists").props;
        p.get("_value").or(p.get("value")).and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// Change text widget `node` with `f`. A change updates the shown text, tells
    /// the app (`change`), goes to the bound document if there is one, and moves
    /// the caret and selection on screen.
    fn edit(&mut self, node: NodeId, f: impl FnOnce(&mut Edit) -> Option<Splice>) {
        // Start from the shown text, or catch up with it if the app replaced it.
        let shown = self.text_value(node);
        match self.edits.get_mut(&node) {
            Some(e) if e.text() != shown => e.set_text(&shown),
            Some(_) => {}
            None => {
                self.edits.insert(node, Edit::new(&shown));
            }
        }
        let e = self.edits.get_mut(&node).expect("inserted");
        let splice = f(e);
        let text = e.text().to_owned();
        if let Some(s) = splice {
            let kind = Kind::of(&s);
            self.set(node, json!({"_value": text.clone()}));
            self.apps.reported(node, json!(text));
            self.event(node, "change", json!(text));
            if let Some(Value::Object(bind)) = self.prop(node, "bind").cloned()
                && let (Some(doc), Some(path)) =
                    (bind.get("doc").and_then(Value::as_str), bind.get("path").and_then(Value::as_str))
                // Out of step with the document, offsets taken from this text
                // would be wrong: the edit isn't sent, and the document's text,
                // when it comes, replaces it.
                && !self.follows.get(&node).is_some_and(|f| f.stale)
            {
                let mut params =
                    json!({"id": doc, "path": path, "at": s.at, "delete": s.delete, "insert": s.insert});
                self.act_for(node, &mut params);
                let group = self.histories.entry(node).or_default().edit(kind, Instant::now());
                self.request(Some(Pending::Splice { node, group }), "db", "splice", params);
                if let Some(f) = self.follows.get_mut(&node) {
                    f.in_flight += 1;
                }
            }
        }
        self.show_caret(node);
    }

    /// Undo (or redo) bound text field `node`'s newest group of edits, through
    /// db: each change set is undone with a new one, which redo undoes in turn.
    fn undo_text(&mut self, node: NodeId, redo: bool) {
        let Some(h) = self.histories.get_mut(&node) else { return };
        let Some((sets, group)) = (if redo { h.redo() } else { h.undo() }) else { return };
        for set in sets {
            let mut params = json!({"change_set": set});
            self.act_for(node, &mut params);
            self.request(Some(Pending::Undo { node, group }), "db", "undo", params);
        }
    }

    /// Do what an app asked of its widget `node`: select text in it, focus it,
    /// or add its own change sets to the widget's undo history.
    /// Focus moves only within the frontmost window, so an app behind can't take
    /// the keyboard.
    fn do_asked(&mut self, node: NodeId, asked: Asked) {
        let keyed_list = asked == Asked::Focus && (self.scroll_keys(node) || self.selectable(node).is_some());
        if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea)) && !keyed_list {
            return;
        }
        match asked {
            Asked::Select(anchor, caret) => self.edit(node, |e| {
                e.select_range(anchor, caret);
                None
            }),
            Asked::Undoable(sets) => self.histories.entry(node).or_default().add(sets),
            Asked::Focus => {
                let mut at = Some(node);
                while let Some(n) = at {
                    if Some(n) == self.top_window() {
                        return self.set_focus(Some(node));
                    }
                    at = self.scene.parent(n);
                }
            }
        }
    }

    /// Put text widget `node`'s caret and selection on screen, scrolling to keep
    /// the caret in view.
    fn show_caret(&mut self, node: NodeId) {
        let Some(e) = self.edits.get(&node).cloned() else { return };
        let told = (e.anchor(), e.caret());
        if self.apps.listens_for_select(node) && self.selects_told.get(&node) != Some(&told) {
            self.selects_told.insert(node, told);
            self.event(node, "select", json!([told.0, told.1]));
        }
        let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else { return };
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let font = self.font_of(node);
        let inner_w = (rect.w - 2.0 * FIELD_PAD).max(1.0);
        let width = multiline.then_some(inner_w);
        let shown = self.shown_text(node, e.text());
        let (cx, cy, ch) = self.layout.caret_at(node, &shown, &font, width, e.caret());
        let sel: Vec<Value> = e
            .selection()
            .map(|(a, b)| self.layout.selection_rects(node, &shown, &font, width, a, b))
            .unwrap_or_default()
            .into_iter()
            .map(|r| json!([r.x, r.y, r.w, r.h]))
            .collect();
        let mut changes = json!({"_caret": [cx, cy, ch], "_sel": sel});
        if multiline {
            let inner_h = (rect.h - 8.0).max(1.0);
            let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll", 0.0);
            let to = if cy < scrolled {
                cy
            } else if cy + ch > scrolled + inner_h {
                cy + ch - inner_h
            } else {
                scrolled
            };
            changes["_scroll"] = json!(to.max(0.0));
        } else {
            let scrolled = num(&self.scene.node(node).expect("exists").props, "_scroll_x", 0.0);
            let to = if cx < scrolled {
                cx
            } else if cx > scrolled + inner_w {
                cx - inner_w
            } else {
                scrolled
            };
            // Never further than the text needs: text that fits scrolls back to its start.
            let end = shown.chars().count();
            let (end_x, _, _) = self.layout.caret_at(node, &shown, &font, None, end);
            changes["_scroll_x"] = json!(to.min(end_x - inner_w).max(0.0));
        }
        self.set(node, changes);
    }

    /// The font node `node`'s text is drawn in, from its style and props.
    fn font_of(&self, node: NodeId) -> crate::style::Font {
        let props = self.scene.node(node).map(|n| &n.props);
        crate::draw::text_font(&self.scene.style(node), props.unwrap_or(&Props::new()))
    }

    /// A text widget's text as it's drawn and measured: one bullet per character
    /// in a `secret` field, so carets and clicks line up with what's shown.
    fn shown_text(&self, node: NodeId, text: &str) -> String {
        if self.prop(node, "secret").and_then(Value::as_bool) == Some(true) {
            "•".repeat(text.chars().count())
        } else {
            text.to_owned()
        }
    }

    /// The character under (`x`, `y`) in text widget `node`, which is at `rect`.
    fn index_at(&mut self, node: NodeId, rect: Rect, x: f32, y: f32) -> usize {
        let text = self.shown_text(node, &self.text_value(node));
        let font = self.font_of(node);
        let p = &self.scene.node(node).expect("exists").props;
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let inner_x = rect.x + FIELD_PAD;
        if multiline {
            let top = rect.y + 4.0 + 2.0 - num(p, "_scroll", 0.0);
            let width = (rect.w - 2.0 * FIELD_PAD).max(1.0);
            self.layout.index_at(node, &text, &font, Some(width), x - inner_x, y - top)
        } else {
            let scrolled = num(p, "_scroll_x", 0.0);
            self.layout.index_at(node, &text, &font, None, x - inner_x + scrolled, 1.0)
        }
    }

    fn text_key(&mut self, node: NodeId, key: Key, mods: Mods) {
        let multiline = self.kind(node) == Some(NodeKind::TextArea);
        let extend = mods.shift;
        // Words: Option (Alt) as on a Mac, or Ctrl as on a PC.
        let word = mods.alt || (mods.ctrl && !mods.logo);
        // Emacs keys, as macOS text fields take them: Ctrl and a letter, without
        // Command. Ctrl-C, Ctrl-X and Ctrl-V stay copy, cut and paste.
        if mods.ctrl
            && !mods.logo
            && !mods.alt
            && let Key::Char(c) = key
        {
            let moved = |m: Move| {
                move |e: &mut Edit| {
                    e.move_caret(m, extend);
                    None
                }
            };
            match c.to_ascii_lowercase() {
                'a' => return self.edit(node, moved(Move::LineStart)),
                'e' => return self.edit(node, moved(Move::LineEnd)),
                'f' => return self.edit(node, moved(Move::Right)),
                'b' => return self.edit(node, moved(Move::Left)),
                'n' => return self.text_key(node, Key::Down, Mods { shift: extend, ..Mods::default() }),
                'p' => return self.text_key(node, Key::Up, Mods { shift: extend, ..Mods::default() }),
                'd' => return self.edit(node, Edit::delete),
                'h' => return self.edit(node, Edit::backspace),
                'k' => {
                    let mut killed = None;
                    self.edit(node, |e| {
                        let (text, splice) = e.kill_line()?;
                        killed = Some(text);
                        Some(splice)
                    });
                    if let Some(text) = killed {
                        self.kill_ring = text;
                    }
                    return;
                }
                'y' => {
                    let text = self.kill_ring.clone();
                    if !text.is_empty() {
                        self.edit(node, |e| Some(e.insert(&text)));
                    }
                    return;
                }
                't' => return self.edit(node, Edit::transpose),
                _ => {}
            }
        }
        match key {
            // Command (Super on a PC keyboard) for the clipboard and select-all;
            // Ctrl works for the clipboard too.
            Key::Char(c)
                if mods.logo || (mods.ctrl && matches!(c.to_ascii_lowercase(), 'c' | 'x' | 'v' | 'z')) =>
            {
                match c.to_ascii_lowercase() {
                    // Command-Z undoes, Command-Shift-Z redoes (bound fields: db
                    // keeps their changes).
                    'z' => self.undo_text(node, mods.shift),
                    'a' => self.edit(node, |e| {
                        e.select_all();
                        None
                    }),
                    // A secret field's text never goes on the clipboard.
                    'c' | 'x' if self.prop(node, "secret").and_then(Value::as_bool) == Some(true) => {}
                    'c' => {
                        let text = self.edits.get(&node).map(Edit::selected_text).unwrap_or_default();
                        if !text.is_empty() {
                            self.clipboard = Clipboard { text, doc: None };
                        }
                    }
                    'x' => {
                        let mut cut = None;
                        self.edit(node, |e| {
                            let (text, splice) = e.cut()?;
                            cut = Some(text);
                            Some(splice)
                        });
                        if let Some(text) = cut {
                            self.clipboard = Clipboard { text, doc: None };
                        }
                    }
                    'v' => {
                        let mut text = self.clipboard.text.clone();
                        if !multiline {
                            text = text.replace(['\n', '\r'], " ");
                        }
                        if !text.is_empty() {
                            self.edit(node, |e| Some(e.insert(&text)));
                        }
                    }
                    _ => {}
                }
            }
            // Ctrl with another letter types nothing (Option-letter types accents).
            Key::Char(_) if mods.ctrl => {}
            Key::Char(c) => self.edit(node, |e| Some(e.insert(&c.to_string()))),
            Key::Enter if multiline => self.edit(node, |e| Some(e.insert("\n"))),
            Key::Enter => {
                let text = self.text_value(node);
                self.event(node, "submit", json!(text));
            }
            // Command-Backspace deletes to the line's start; Option (or Ctrl) a word.
            Key::Backspace if mods.logo => self.edit(node, |e| e.delete_to(Move::LineStart)),
            Key::Backspace if word => self.edit(node, |e| e.delete_to(Move::WordLeft)),
            Key::Backspace => self.edit(node, Edit::backspace),
            Key::Delete if mods.logo => self.edit(node, |e| e.delete_to(Move::LineEnd)),
            Key::Delete if word => self.edit(node, |e| e.delete_to(Move::WordRight)),
            Key::Delete => self.edit(node, Edit::delete),
            // Command-Left and -Right: the line's ends.
            Key::Left => self.edit(node, |e| {
                let m = if mods.logo {
                    Move::LineStart
                } else if word {
                    Move::WordLeft
                } else {
                    Move::Left
                };
                e.move_caret(m, extend);
                None
            }),
            Key::Right => self.edit(node, |e| {
                let m = if mods.logo {
                    Move::LineEnd
                } else if word {
                    Move::WordRight
                } else {
                    Move::Right
                };
                e.move_caret(m, extend);
                None
            }),
            // Home and End: the line's ends; with Ctrl or Command, the whole text's.
            Key::Home => self.edit(node, |e| {
                e.move_caret(if mods.primary() { Move::Home } else { Move::LineStart }, extend);
                None
            }),
            Key::End => self.edit(node, |e| {
                e.move_caret(if mods.primary() { Move::End } else { Move::LineEnd }, extend);
                None
            }),
            // Option-Up and -Down: by paragraph.
            Key::Up if mods.alt => self.edit(node, |e| {
                e.move_caret(Move::ParagraphUp, extend);
                None
            }),
            Key::Down if mods.alt => self.edit(node, |e| {
                e.move_caret(Move::ParagraphDown, extend);
                None
            }),
            // Command-Up and -Down: the start and end of the text.
            Key::Up if mods.logo => self.edit(node, |e| {
                e.move_caret(Move::Home, extend);
                None
            }),
            Key::Down if mods.logo => self.edit(node, |e| {
                e.move_caret(Move::End, extend);
                None
            }),
            Key::Up | Key::Down | Key::PageUp | Key::PageDown if multiline => {
                let Some(e) = self.edits.get(&node).cloned() else { return };
                // Wrapped as drawn: a text area outside a layout container has
                // only its own rect.
                let Some(rect) = self.scene.layout_rect(node).or_else(|| self.scene.local_rect(node)) else {
                    return;
                };
                let font = self.font_of(node);
                let width = Some((rect.w - 2.0 * FIELD_PAD).max(1.0));
                let (cx, cy, ch) = self.layout.caret_at(node, e.text(), &font, width, e.caret());
                // Page Up and Down go a view's height, less a row to keep in sight.
                let page = ((rect.h - 8.0) - ch).max(ch);
                let ty = match key {
                    Key::Up => cy - ch / 2.0,
                    Key::Down => cy + ch * 1.5,
                    Key::PageUp => (cy - page).max(0.0) + ch / 2.0,
                    _ => cy + page + ch / 2.0,
                };
                let at = self.layout.index_at(node, e.text(), &font, width, cx, ty);
                self.edit(node, |e| {
                    e.move_caret(Move::To(at), extend);
                    None
                });
            }
            _ => {}
        }
    }

    // --- Keys --------------------------------------------------------------------

    fn key(&mut self, key: Key, mods: Mods) -> Effect {
        // Escape stops picking for the inspector, and nothing else hears it.
        if key == Key::Escape && self.picking.is_some() {
            self.end_pick(None, true);
            return Effect::default();
        }
        // Escape drops a dragged row back where it was, and nothing else hears it.
        if key == Key::Escape && matches!(self.drag, Some(Drag::Reorder(_))) {
            self.cancel_reorder();
            return Effect::default();
        }
        // So do dragged nodes: they slide back.
        if key == Key::Escape && matches!(&self.drag, Some(Drag::Nodes(d)) if d.active()) {
            self.cancel_node_drag();
            return Effect::default();
        }
        // Shortcuts the compositor keeps for itself.
        if key == Key::Tab && (mods.alt || mods.logo) {
            let effect =
                self.seat.handle(Input::Shortcut(Shortcut::NextWindow), &mut self.scene, &mut self.wm);
            if let Some(raised) = effect.raised.filter(|&r| self.wm.is_minimized(r)) {
                self.restore(raised);
            }
            self.restack();
            self.show_switcher(effect.raised);
            return effect;
        }
        if mods.ctrl && mods.alt {
            // The inspector's overlay. A Mac's Option turns the letter into another
            // character (ø, π), so those count too.
            let toggle = |on: bool| Some(!on);
            let s = self.inspector.state;
            let p = match key {
                Key::Char('i' | 'I' | 'ˆ') => Some(protocol::scene::InspectOverlayParams {
                    hover: toggle(s.hover),
                    ..Default::default()
                }),
                Key::Char('o' | 'O' | 'ø' | 'Ø') => Some(protocol::scene::InspectOverlayParams {
                    outlines: toggle(s.outlines),
                    ..Default::default()
                }),
                Key::Char('p' | 'P' | 'π' | '∏') => Some(protocol::scene::InspectOverlayParams {
                    flash: toggle(s.flash),
                    ..Default::default()
                }),
                _ => None,
            };
            if let Some(p) = p {
                self.set_inspector(p);
                return Effect::default();
            }
            match key {
                Key::Left => {
                    self.switch_workspace(if self.workspace > 1 { self.workspace - 1 } else { WORKSPACES })
                }
                Key::Right => self.switch_workspace(self.workspace % WORKSPACES + 1),
                Key::Up => self.maximize_top(),
                Key::Down => self.minimize_top(),
                Key::Char(c) => {
                    // Shift changes what the digit types ("!" on many layouts), so
                    // also accept the shifted symbols of a US layout.
                    let n = match c {
                        '1'..='9' => c as u32 - '0' as u32,
                        '!' => 1,
                        '@' => 2,
                        '#' => 3,
                        '$' => 4,
                        _ => 0,
                    };
                    if (1..=WORKSPACES).contains(&n) {
                        if mods.shift { self.move_top_window(n) } else { self.switch_workspace(n) }
                    }
                }
                _ => {}
            }
            return Effect::default();
        }
        // Command-Up maximizes, except in a text area, which takes it as the
        // start of its text (Ctrl-Alt-Up maximizes from anywhere).
        let in_text_area = self.focus.is_some_and(|f| self.kind(f) == Some(NodeKind::TextArea));
        if mods.logo && key == Key::Up && !in_text_area {
            self.maximize_top();
            return Effect::default();
        }
        // Command-M minimizes, as on a Mac (Ctrl-Alt-Down too).
        if mods.logo && !mods.ctrl && matches!(key, Key::Char('m' | 'M')) {
            self.minimize_top();
            return Effect::default();
        }
        if self.menu.is_some() {
            self.menu_key(key);
            return Effect::default();
        }
        // A focused terminal gets every other key, Tab and Escape included.
        if let Some(node) = self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Terminal)) {
            self.terminal_key(node, key, mods);
            return Effect::default();
        }
        // So does a focused surface, but Command shortcuts stay the system's.
        if !mods.logo
            && let Some(node) = self.focus.filter(|&n| self.kind(n) == Some(NodeKind::Surface))
        {
            self.surface_key(node, key, mods);
            return Effect::default();
        }
        if key == Key::Escape
            && let Some(window) = self.top_window()
            && let Some(d) = self.dialog_in(window)
        {
            let reply = self.apps.event(d, "cancel", None);
            self.send(reply);
            return Effect::default();
        }
        if key == Key::Tab {
            self.move_focus(mods.shift);
            return Effect::default();
        }
        let Some(node) = self.focus.filter(|&n| self.scene.node(n).is_some()) else {
            self.key_to_listener(None, key, mods);
            return Effect::default();
        };
        let activate = matches!(key, Key::Enter | Key::Char(' '));
        // What the focused widget does with the key; one that doesn't use it goes
        // on to a key listener (see `key_to_listener`).
        let used = match self.kind(node) {
            Some(NodeKind::Vlist) => {
                self.list_key(node, key, mods);
                true
            }
            Some(NodeKind::TextField | NodeKind::TextArea) => {
                self.text_key(node, key, mods);
                true
            }
            Some(NodeKind::Button) if activate => {
                let reply = self.apps.click(node);
                self.send(reply);
                true
            }
            Some(NodeKind::Checkbox | NodeKind::Toggle) if activate => {
                self.toggle(node);
                true
            }
            Some(NodeKind::Slider) => {
                let p = &self.scene.node(node).expect("exists").props;
                let (min, max, step) =
                    (num(p, "min", 0.0), num(p, "max", 100.0), num(p, "step", 1.0).max(0.001));
                let v = p.get("value").and_then(Value::as_f64).unwrap_or(min as f64) as f32;
                let to = match key {
                    Key::Left | Key::Down => Some(v - step),
                    Key::Right | Key::Up => Some(v + step),
                    Key::PageDown => Some(v - step * 10.0),
                    Key::PageUp => Some(v + step * 10.0),
                    Key::Home => Some(min),
                    Key::End => Some(max),
                    // Any other key goes on to a listener (a player's Space).
                    _ => None,
                };
                if let Some(to) = to {
                    self.set_slider(node, to, min, max, step);
                }
                to.is_some()
            }
            Some(NodeKind::Menu) if matches!(key, Key::Enter | Key::Char(' ')) => {
                if let Some(r) = self.scene.screen_rects().get(&node).map(|r| r.0) {
                    self.open_actions(node, r);
                }
                true
            }
            Some(NodeKind::Select) => match key {
                Key::Enter | Key::Char(' ') => {
                    if let Some(r) = self.scene.screen_rects().get(&node).map(|r| r.0) {
                        self.open_select(node, r);
                    }
                    true
                }
                Key::Up | Key::Down => {
                    let options = self.options(node);
                    let current = self.prop(node, "value").and_then(Value::as_str).map(str::to_owned);
                    let at = current.and_then(|c| options.iter().position(|o| *o == c)).unwrap_or(0);
                    let next = if key == Key::Up {
                        at.saturating_sub(1)
                    } else {
                        (at + 1).min(options.len().saturating_sub(1))
                    };
                    if let Some(v) = options.get(next).cloned() {
                        self.choose_option(node, v);
                    }
                    true
                }
                _ => false,
            },
            _ => false,
        };
        if !used {
            self.key_to_listener(Some(node), key, mods);
        }
        Effect::default()
    }

    /// Send a key nothing else used to the app listening for keys (`onKey`): the
    /// nearest of `from` and its ancestors that listens, or with nothing focused,
    /// the first listener in the top window. An open dialog keeps the keys to
    /// itself. The event's value is `{key, mods}`, `key` named as the web's
    /// `KeyboardEvent.key` ("ArrowLeft", "Enter", "z").
    fn key_to_listener(&mut self, from: Option<NodeId>, key: Key, mods: Mods) {
        let Some(window) = self.top_window() else { return };
        let root = self.dialog_in(window).unwrap_or(window);
        let listens = |d: &Desktop, n: NodeId| d.apps.owns(n) && d.apps.listens_for_key(n);
        let target = match from {
            Some(mut n) => loop {
                if listens(self, n) {
                    break Some(n);
                }
                if n == root {
                    break None;
                }
                match self.scene.parent(n) {
                    Some(p) => n = p,
                    None => break None,
                }
            },
            None => self.scene.paint_order(root).into_iter().map(|(id, ..)| id).find(|&id| listens(self, id)),
        };
        let Some(target) = target else { return };
        // Only a listener in the top window (or its dialog) hears it.
        let mut n = Some(target);
        while let Some(at) = n.filter(|&at| at != root) {
            n = self.scene.parent(at);
        }
        if n != Some(root) {
            return;
        }
        let m = crate::surface::mods(mods);
        let value = json!({
            "key": crate::surface::key_name(key),
            "mods": {"shift": m.shift, "ctrl": m.ctrl, "alt": m.alt, "logo": m.logo},
        });
        let reply = self.apps.event(target, "key", Some(value));
        self.send(reply);
    }

    // --- Menus -------------------------------------------------------------------

    fn options(&self, node: NodeId) -> Vec<String> {
        self.prop(node, "options")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    fn choose_option(&mut self, node: NodeId, value: String) {
        if self.prop(node, "value").and_then(Value::as_str) != Some(value.as_str()) {
            self.set(node, json!({"value": value.clone()}));
            self.event(node, "change", json!(value));
        }
    }

    fn open_select(&mut self, node: NodeId, rect: Rect) {
        let options = self.options(node);
        let current = self.prop(node, "value").and_then(Value::as_str).map(str::to_owned);
        let highlight = current.and_then(|c| options.iter().position(|o| *o == c)).unwrap_or(0);
        let at = Rect { x: rect.x, y: rect.y + rect.h + 2.0, w: rect.w.max(140.0), h: 0.0 };
        self.open_menu(options.clone(), options, highlight, at, MenuFor::Select(node));
    }

    /// A secondary click: the context menu of the node under the pointer that has
    /// one (`context_menu`, the innermost if several do), opened at the pointer.
    /// On a row of a selectable list that isn't selected, it selects that row
    /// first, so the menu acts on what was clicked; on a selected row it keeps
    /// the selection, so the menu acts on all of it.
    fn secondary_press(&mut self) -> Effect {
        let (x, y) = self.seat.cursor();
        self.close_menu();
        let Some(window) = self.wm.window_at(&self.scene, x, y) else {
            // On the desktop (below the top bar): the Apps menu, at the pointer.
            if y >= shell::BAR_HEIGHT {
                self.list_apps(Some((x, y)));
            }
            return Effect::default();
        };
        self.scene.raise(window);
        self.restack();
        let root = self.dialog_in(window).unwrap_or(window);
        let Some(node) = self.scene.hit(root, x, y, |id| !self.context_items(id).is_empty()) else {
            return Effect::default();
        };
        if let Some((list, Some(row))) = self.selectable_at(root, x, y)
            && self.is_within(list, node)
            && let Some((s, count, mode)) = self.list_selection(list)
            && !selection::contains(&s.ranges, row)
        {
            self.set_focus(Some(list));
            self.set_selection(list, s.click(Some(row), count, mode, selection::Click::default()), false);
        }
        let items = self.context_items(node);
        self.open_menu(items.clone(), items, 0, Rect { x, y, w: 0.0, h: 0.0 }, MenuFor::Context(node));
        self.drag = Some(Drag::Menu { from: (x, y) });
        Effect::default()
    }

    /// Node `id`'s context menu items.
    fn context_items(&self, id: NodeId) -> Vec<String> {
        self.prop(id, "context_menu")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
            .unwrap_or_default()
    }

    /// Whether `id` is `ancestor` or inside it.
    fn is_within(&self, mut id: NodeId, ancestor: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.scene.parent(id) {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Open a menu widget's list of actions under it.
    fn open_actions(&mut self, node: NodeId, rect: Rect) {
        let options = self.options(node);
        let at = Rect { x: rect.x, y: rect.y + rect.h + 2.0, w: rect.w.max(140.0), h: 0.0 };
        self.open_menu(options.clone(), options, 0, at, MenuFor::Menu(node));
    }

    fn open_menu(
        &mut self,
        labels: Vec<String>,
        values: Vec<String>,
        highlight: usize,
        at: Rect,
        purpose: MenuFor,
    ) {
        self.close_menu();
        if labels.is_empty() {
            return;
        }
        // As wide as its longest option, and moved left if that would leave the screen.
        let font = crate::draw::text_font(
            &self.scene.style(ROOT),
            &Props::from_iter([("size".to_owned(), json!(MENU_TEXT))]),
        );
        let longest = labels.iter().map(|l| self.layout.text_width(l, &font)).fold(0.0, f32::max);
        let w = at.w.max(longest + 2.0 * MENU_PAD);
        let (screen_w, screen_h) = self.seat.bounds();
        let x = if at.x + w > screen_w { (screen_w - w).max(0.0) } else { at.x };
        let h = labels.len() as f32 * ROW + 8.0;
        let y = if at.y + h > screen_h { (screen_h - h).max(0.0) } else { at.y };
        let rect = Rect { x, y, w, h };
        self.menu = Some(Menu { labels, values, highlight, rect, purpose });
        self.draw_menu();
        self.fade_in(MENU);
    }

    fn draw_menu(&mut self) {
        let Some(m) = &self.menu else { return };
        let (rect, highlight) = (m.rect, m.highlight);
        let labels = m.labels.clone();
        self.scene.apply(SceneOp::Destroy { id: MENU });
        let mut ops = vec![
            // `_menu`: it casts a shadow (`Scene::cast_shadow`); apps can't set `_` props.
            create(
                MENU,
                NodeKind::Group,
                json!({"x": rect.x, "y": rect.y, "w": rect.w, "h": rect.h, "_menu": true}),
            ),
            create(
                MENU + 1,
                NodeKind::Rect,
                json!({"w": rect.w, "h": rect.h, "color": "$surface", "radius": theme::radius::M, "border_color": "$border", "border_width": 1}),
            ),
            create(
                MENU + 2,
                NodeKind::Rect,
                json!({"x": 4, "y": 4.0 + highlight as f32 * ROW, "w": rect.w - 8.0, "h": ROW, "color": "$selection", "radius": theme::radius::S,
                       "transition": {"y": 80}}),
            ),
            insert(MENU, MENU + 1),
            insert(MENU, MENU + 2),
            insert(ROOT, MENU),
        ];
        for (i, label) in labels.iter().enumerate() {
            let id = MENU + 10 + i as NodeId;
            ops.push(create(id, NodeKind::Text, json!({"x": MENU_PAD, "y": 4.0 + i as f32 * ROW + 5.0, "w": rect.w - 2.0 * MENU_PAD, "h": 18, "text": label, "size": MENU_TEXT, "color": "$text"})));
            ops.push(insert(MENU, id));
        }
        self.scene.apply_all(ops);
    }

    fn close_menu(&mut self) {
        if self.menu.take().is_some() {
            self.scene.apply(SceneOp::Destroy { id: MENU });
        }
    }

    fn menu_press(&mut self, x: f32, y: f32) {
        let Some(m) = &self.menu else { return };
        if !m.rect.contains(x, y) {
            self.close_menu();
            return;
        }
        let i = ((y - m.rect.y - 4.0) / ROW).floor().max(0.0) as usize;
        if i < m.values.len() {
            self.menu.as_mut().expect("open").highlight = i;
            self.choose_menu();
        }
    }

    fn menu_key(&mut self, key: Key) {
        let Some(m) = &mut self.menu else { return };
        match key {
            Key::Up => m.highlight = m.highlight.saturating_sub(1),
            Key::Down => m.highlight = (m.highlight + 1).min(m.values.len() - 1),
            Key::Enter | Key::Char(' ') => return self.choose_menu(),
            Key::Escape => return self.close_menu(),
            _ => return,
        }
        self.draw_menu();
    }

    fn choose_menu(&mut self) {
        let Some(m) = self.menu.take() else { return };
        self.scene.apply(SceneOp::Destroy { id: MENU });
        let Some(value) = m.values.get(m.highlight).cloned() else { return };
        match m.purpose {
            MenuFor::Select(node) => self.choose_option(node, value),
            MenuFor::Menu(node) => self.event(node, "choose", json!(value)),
            MenuFor::Context(node) => self.event(node, "context", json!(value)),
            MenuFor::Launcher if value == SLEEP_ITEM => self.sleep(),
            MenuFor::Launcher if value == SHUT_DOWN_ITEM => self.ask(Ask::ShutDown),
            MenuFor::Launcher => self.request(None, "session", "launch", json!({"app": value})),
        }
    }

    /// Ask db for the installed apps, to show the Apps menu under the Apps button
    /// (`at` none) or at a point.
    fn list_apps(&mut self, at: Option<(f32, f32)>) {
        self.request(Some(Pending::Launcher { at }), "db", "query", json!({"type": "App", "limit": 100}));
    }

    // --- Workspaces and windows ----------------------------------------------------

    /// Show workspace `n`: its windows appear and the others' hide.
    pub fn switch_workspace(&mut self, n: u32) {
        let from = self.workspace;
        self.workspace = n.clamp(1, WORKSPACES);
        self.apps.workspace = self.workspace;
        self.wm.workspace = self.workspace;
        let frames: Vec<NodeId> = self
            .scene
            .top_level()
            .iter()
            .copied()
            .filter(|&id| self.prop(id, "window").and_then(Value::as_bool) == Some(true))
            .collect();
        for id in frames {
            let ws = self.prop(id, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
            // Minimized windows stay hidden on every workspace.
            let hidden = ws != self.workspace || self.wm.is_minimized(id);
            if self.prop(id, "hidden").and_then(Value::as_bool).unwrap_or(false) != hidden {
                self.set(id, json!({"hidden": hidden}));
                // The windows that appear slide in from the side being moved to.
                if !hidden && from != self.workspace {
                    let x = self.prop(id, "x").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                    let dx = if self.workspace > from { SLIDE } else { -SLIDE };
                    self.scene.animate_from(
                        id,
                        "x",
                        crate::anim::Val::Num(x + dx),
                        MOVE,
                        crate::anim::Ease::Out,
                    );
                }
            }
        }
        if self.focus.is_some_and(|f| self.top_window().is_none_or(|w| !self.scene.is_within(f, w))) {
            self.set_focus(None);
        }
        shell::set_workspace(&mut self.scene, self.workspace);
        self.show_minimized();
        log::info!("wm: workspace {}", self.workspace);
    }

    // --- Window animations -------------------------------------------------------------

    /// Show new window `frame`, held back until now, fading and growing in.
    fn reveal(&mut self, frame: NodeId) {
        self.revealing.remove(&frame);
        if self.scene.reveal(frame) {
            let a = crate::winanim::open(self.scene.reduce_motion());
            self.scene.animate_window(frame, a);
        }
    }

    /// Minimize window `frame`: it leaves the screen, input and the focus order at
    /// once, its ghost shrinks into its new entry in the top bar, and its app hears
    /// it's hidden.
    fn minimize(&mut self, frame: NodeId) {
        if self.scene.is_held(frame) {
            self.reveal(frame);
        }
        let ghost = self.scene.ghost(frame);
        if !self.wm.minimize(&mut self.scene, frame) {
            self.scene.drop_ghost(frame);
            return;
        }
        log::info!("wm: minimized window {frame}");
        self.spill_snow_cap(frame);
        self.show_minimized();
        if ghost {
            let entry = shell::minimized_rect(&self.scene, frame);
            let a = crate::winanim::minimize(self.scene.reduce_motion(), entry);
            self.scene.animate_window(frame, a);
        }
        if self.focus.is_some_and(|f| self.scene.is_within(f, frame)) {
            self.set_focus(None);
        }
        if self.pressed_title.is_some_and(|w| self.apps.frame_of(w) == Some(frame)) {
            self.pressed_title = None;
        }
        self.mark_active();
        if let Some(w) = self.apps.window_of(frame) {
            let reply = self.apps.visibility(w, false);
            self.send(reply);
        }
    }

    /// Minimize the topmost window.
    fn minimize_top(&mut self) {
        if let Some(frame) = self.top_window() {
            self.minimize(frame);
        }
    }

    /// Restore minimized window `frame` (switching to its workspace), growing it
    /// back out of its entry in the top bar.
    fn restore(&mut self, frame: NodeId) {
        if !self.wm.is_minimized(frame) {
            return;
        }
        let entry = shell::minimized_rect(&self.scene, frame);
        let ws = self.prop(frame, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
        if ws != self.workspace {
            self.switch_workspace(ws);
        }
        self.wm.restore(&mut self.scene, frame);
        log::info!("wm: restored window {frame}");
        self.scene.drop_ghost(frame);
        self.restack();
        self.show_minimized();
        let a = crate::winanim::restore(self.scene.reduce_motion(), entry);
        self.scene.animate_window(frame, a);
        self.mark_active();
        if let Some(w) = self.apps.window_of(frame) {
            let reply = self.apps.visibility(w, true);
            self.send(reply);
        }
    }

    /// Bring the top bar's entries up to date with the windows minimized on this
    /// workspace.
    fn show_minimized(&mut self) {
        let entries: Vec<(NodeId, String)> = self
            .wm
            .minimized()
            .iter()
            .copied()
            .filter(|&f| self.wm.restorable(&self.scene, f))
            .map(|f| (f, self.prop(f, "title").and_then(Value::as_str).unwrap_or("Window").to_owned()))
            .collect();
        shell::set_minimized(&mut self.scene, self.seat.bounds().0, &entries);
    }

    /// A media key: ask audiod for what it means.
    fn media_key(&mut self, key: crate::input::MediaKey) {
        match media::request_for_key(key, self.audio.as_deref(), &mut self.muted_from) {
            Some((method, params)) => {
                log::info!("media: {key:?} key: {method}");
                self.request(None, protocol::audio::SERVICE, method, params);
            }
            None => log::info!("media: {key:?} key, but audiod hasn't said what's playing"),
        }
    }

    /// Show the Music app: its window if it has one (on its workspace, raised),
    /// or else start it. (session's `launch` would restart a running app.)
    fn open_music(&mut self) {
        let Some(frame) = self.apps.frame_of_app(media::MUSIC_APP) else {
            self.request(None, "session", "launch", json!({"app": media::MUSIC_APP}));
            return;
        };
        let ws = self.prop(frame, "workspace").and_then(Value::as_u64).unwrap_or(1) as u32;
        if ws != self.workspace {
            self.switch_workspace(ws);
        }
        self.scene.raise(frame);
        self.restack();
    }

    /// Send the topmost window to workspace `n`.
    fn move_top_window(&mut self, n: u32) {
        let Some(window) = self.top_window() else { return };
        self.set(window, json!({"workspace": n}));
        self.switch_workspace(self.workspace);
    }

    fn maximize_top(&mut self) {
        if let Some(window) = self.top_window().and_then(|f| self.apps.window_of(f)) {
            let reply = self.apps.toggle_maximize(&mut self.scene, window);
            self.send(reply);
        }
    }

    /// Show the window switcher for a moment, with `raised` highlighted.
    fn show_switcher(&mut self, raised: Option<NodeId>) {
        let showing = self.switcher_until.is_some();
        let windows: Vec<(NodeId, String)> = self
            .scene
            .top_level()
            .iter()
            .rev()
            .copied()
            .filter(|&id| wm::is_window(&self.scene, id) || self.wm.restorable(&self.scene, id))
            .map(|id| {
                let title = self.prop(id, "title").and_then(Value::as_str).unwrap_or("Window");
                let title =
                    if self.wm.is_minimized(id) { format!("{title} (minimized)") } else { title.to_owned() };
                (id, title)
            })
            .take(8)
            .collect();
        self.scene.apply(SceneOp::Destroy { id: SWITCHER });
        if windows.is_empty() {
            return;
        }
        let (sw, sh) = self.seat.bounds();
        let (w, h) = (320.0, windows.len() as f32 * ROW + 16.0);
        let mut ops = vec![
            create(
                SWITCHER,
                NodeKind::Group,
                json!({"x": (sw - w) / 2.0, "y": (sh - h) / 3.0, "w": w, "h": h}),
            ),
            create(
                SWITCHER + 1,
                NodeKind::Rect,
                json!({"w": w, "h": h, "color": "$surface", "radius": theme::radius::L, "border_color": "$border", "border_width": 1}),
            ),
            insert(SWITCHER, SWITCHER + 1),
            insert(ROOT, SWITCHER),
        ];
        for (i, (id, title)) in windows.iter().enumerate() {
            let y = 8.0 + i as f32 * ROW;
            if Some(*id) == raised {
                ops.push(create(SWITCHER + 2, NodeKind::Rect, json!({"x": 8, "y": y, "w": w - 16.0, "h": ROW, "color": "$selection", "radius": theme::radius::S})));
                ops.push(insert(SWITCHER, SWITCHER + 2));
            }
            let t = SWITCHER + 10 + i as NodeId;
            ops.push(create(t, NodeKind::Text, json!({"x": 18, "y": y + 5.0, "w": w - 36.0, "h": 18, "text": title, "size": 14, "color": "$text"})));
            ops.push(insert(SWITCHER, t));
        }
        self.scene.apply_all(ops);
        self.switcher_until = Some(Instant::now() + SWITCHER_SHOWS);
        if !showing {
            self.fade_in(SWITCHER);
        }
    }

    // --- Time ----------------------------------------------------------------------

    /// Move animations along to `now`: transitions, coasting scroll views, the
    /// switcher's timeout, the clock. Returns whether something is still animating.
    /// The KMS backend passes when the frame will reach the screen (the next vblank).
    pub fn tick(&mut self, now: Instant) -> bool {
        self.take_decoded();
        // A size the resizing app hasn't heard yet, held back by LIVE_RESIZE: the
        // pointer may have stopped, so send it now it's due ([`Desktop::take_outs`]).
        if let Some(Drag::Resize { last, told, .. }) = &mut self.drag
            && last.is_some()
            && told.is_none_or(|t| now.saturating_duration_since(t) >= LIVE_RESIZE)
        {
            *told = Some(now);
            let reply = last.take();
            self.send(reply);
        }
        let moving = self.scene.tick(now);
        let dt = self.last_tick.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f32()).min(0.1);
        self.last_tick = Some(now);
        let mut still = Vec::new();
        for (node, v) in std::mem::take(&mut self.coasting) {
            if self.scene.node(node).is_none() {
                continue;
            }
            let before = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0);
            self.scroll_by(node, v * dt);
            let after = self.prop(node, "_scroll").and_then(Value::as_f64).unwrap_or(0.0);
            // Friction; and stop at either end.
            let v = v * (-4.0 * dt).exp();
            if v.abs() > 20.0 && (dt == 0.0 || before != after) {
                still.push((node, v));
            }
        }
        self.coasting = still;
        // Holding a dragged row near a list's edge scrolls the list.
        let mut reordering = false;
        if let Some(Drag::Reorder(r)) = self.drag
            && r.active
            && r.speed != 0.0
        {
            self.scroll_by(r.list, r.speed * dt);
            let r = self.track_reorder(r);
            self.drag = Some(Drag::Reorder(r));
            reordering = r.speed != 0.0;
        }
        if self.settling.as_ref().is_some_and(|s| now >= s.until) {
            self.settle();
        }
        if self.switcher_until.is_some_and(|t| now >= t) {
            self.switcher_until = None;
            self.scene.apply(SceneOp::Destroy { id: SWITCHER });
        }
        // Apps that are slow to send their first frame: their window's frame and
        // title fade in without it.
        let due: Vec<NodeId> = self.revealing.iter().filter(|(_, t)| now >= **t).map(|(f, _)| *f).collect();
        for frame in due {
            self.reveal(frame);
        }
        if self.scene.node(TOP_BAR).is_some() {
            shell::set_clock(&mut self.scene, &shell::clock_text(SystemTime::now()));
        }
        if self.inspector.tick(now) {
            self.scene.mark_dirty();
        }
        self.tick_background(now);
        if self.shader_live {
            self.scene.mark_dirty();
        }
        if !self.burst.is_empty() {
            self.burst.step(dt);
            self.scene.mark_dirty();
        }
        let melting = self.snow_caps_melting();
        if melting {
            self.melt_snow_caps(dt);
        }
        if self.idle_sleep_at().is_some_and(|t| now >= t) {
            log::info!("desktop: no input for a while");
            self.sleep();
        }
        moving || !self.coasting.is_empty() || reordering || !self.burst.is_empty() || melting
    }

    /// Edits to style sheets arrived: apply each, as a browser would, leaving out
    /// only what has a mistake.
    fn take_style_sheets(&mut self, sheets: Vec<(String, String)>) {
        let parse = |target: &str, css: &str| -> Option<std::sync::Arc<crate::style::Sheet>> {
            if css.trim().is_empty() {
                return None;
            }
            let parsed = crate::style::Sheet::parse(css);
            // Expected mid-edit (each keystroke arrives); `osctl style set` and
            // `check_style` say where each is.
            for e in &parsed.errors {
                log::debug!("style: edits to {target}: left out {e}");
            }
            Some(std::sync::Arc::new(parsed.sheet))
        };
        let system = sheets.iter().find(|(t, _)| t == "system");
        self.scene.set_system_edits(system.and_then(|(t, css)| parse(t, css)));
        let mut apps = HashMap::new();
        for (target, css) in &sheets {
            let Some(app) = target.strip_prefix("app:") else { continue };
            if let Some(sheet) = parse(target, css) {
                apps.insert(app.to_owned(), sheet);
            }
        }
        self.style_edits = apps;
        self.window_styles.retain(|content, _| self.scene.node(*content).is_some());
        let windows: Vec<NodeId> = self.window_styles.keys().copied().collect();
        for content in windows {
            self.restyle_window(content);
        }
    }

    /// Give window content area `content` its app's sheet: the one it opened with,
    /// then any edits.
    fn restyle_window(&mut self, content: NodeId) {
        let Some((app, own)) = self.window_styles.get(&content) else { return };
        let edits = app.as_ref().and_then(|a| self.style_edits.get(a));
        let sheet = match (own, edits) {
            (Some(own), Some(e)) => Some(std::sync::Arc::new(own.then(e))),
            (Some(own), None) => Some(own.clone()),
            (None, Some(e)) => Some(e.clone()),
            (None, None) => None,
        };
        self.scene.set_app_style(content, sheet);
    }

    /// Fade node `root` and everything in it in: each colour prop from transparent
    /// to its colour. For the compositor's own menus and switcher, which are plain
    /// rects and text (a whole window can't fade until windows are textures).
    fn fade_in(&mut self, root: NodeId) {
        let ids: Vec<NodeId> = self.scene.paint_order(root).into_iter().map(|(id, ..)| id).collect();
        for id in ids {
            for prop in ["color", "text_color", "border_color"] {
                let Some(text) = self.prop(id, prop).and_then(Value::as_str).map(str::to_owned) else {
                    continue;
                };
                if let Some(c) = self.scene.style(id).resolve(&text) {
                    let clear = crate::scene::Rgba([c.0[0], c.0[1], c.0[2], 0]);
                    self.scene.animate_from(
                        id,
                        prop,
                        crate::anim::Val::Color(clear),
                        crate::anim::STATE_FADE,
                        crate::anim::Ease::Out,
                    );
                }
            }
        }
    }

    /// When [`Desktop::tick`] next has something to do.
    pub fn next_wake(&self, now: Instant) -> Instant {
        let reordering = matches!(self.drag, Some(Drag::Reorder(r)) if r.active && r.speed != 0.0);
        // Images being decoded are looked for each frame until they're all shown.
        if !self.coasting.is_empty()
            || self.scene.animating()
            || reordering
            || self.decoding_images()
            || !self.burst.is_empty()
            || self.snow_caps_melting()
            || self.shader_live
        {
            return now + Duration::from_millis(16);
        }
        let secs = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let minute = now + Duration::from_secs(60 - secs % 60);
        let wake = self.switcher_until.map_or(minute, |t| t.min(minute));
        let wake = self.settling.as_ref().map_or(wake, |s| s.until.min(wake));
        let wake = self.revealing.values().fold(wake, |w, t| w.min(*t));
        let wake = match &self.drag {
            Some(Drag::Resize { last: Some(_), told: Some(t), .. }) => wake.min(*t + LIVE_RESIZE),
            _ => wake,
        };
        let wake = match self.background_rate() {
            Some(_) if self.background_running() => {
                wake.min(self.background_clock.next_wake().unwrap_or(now))
            }
            _ => wake,
        };
        let wake = self.idle_sleep_at().map_or(wake, |t| t.min(wake));
        self.inspector.next_wake().map_or(wake, |t| t.min(wake))
    }

    // --- The desktop background ------------------------------------------------------

    /// Show `bg` on the desktop from now on.
    fn set_background(&mut self, bg: Background) {
        if bg == self.background {
            return;
        }
        log::info!("desktop: background {bg:?}");
        // Snow turned to settle or not falls on as it was. Caps that no longer
        // settle melt away (see Desktop::melt_snow_caps).
        let same_snow = self.background.same_but_settling(&bg);
        self.background = bg;
        if same_snow {
            return;
        }
        self.background_clock.reset();
        self.snowfall.reset();
        self.background_pending = true;
        self.apply_background();
    }

    /// Put the background on the desktop's nodes: its rect's props and, for a
    /// photo, an image node over the rect (made, changed or taken away). Waits, still
    /// pending, while there's no desktop rect yet.
    fn apply_background(&mut self) {
        let Some(desktop) = self.scene.node(DESKTOP) else { return };
        let (w, h) = (num(&desktop.props, "w", 0.0), num(&desktop.props, "h", 0.0));
        self.background_pending = false;
        let props = self.background.desktop_props(self.background_clock.seconds());
        self.set(DESKTOP, props);
        let photo = self.background.photo().map(|(blob, fit)| (blob.to_owned(), fit));
        // A new node for each photo, so it's fetched (as the compositor) and decoded
        // for the screen like any new image.
        if self.scene.node(DESKTOP_PHOTO).is_some() {
            self.scene.apply(SceneOp::Destroy { id: DESKTOP_PHOTO });
        }
        if let Some((blob, fit)) = photo {
            let props = json!({"x": 0, "y": 0, "w": w, "h": h, "blob": blob, "fit": fit.name()});
            let props = props.as_object().cloned().unwrap_or_default();
            self.scene.apply(SceneOp::Create { id: DESKTOP_PHOTO, kind: NodeKind::Image, props });
            // Just over the desktop's rect, under everything else.
            let index = self.scene.top_level().iter().position(|&c| c == DESKTOP).map_or(0, |i| i + 1);
            self.scene.apply(SceneOp::Insert { parent: ROOT, child: DESKTOP_PHOTO, index });
            self.load_bound(&[DESKTOP_PHOTO]);
        }
    }

    /// Whether an animated background moves now. It pauses while the screen
    /// sleeps, while windows hide the whole desktop, while a window is moved or
    /// resized (so the drag has the GPU), and with reduce motion on.
    fn background_running(&self) -> bool {
        self.background_paused().is_none()
    }

    /// Why an animated background isn't moving now, if it isn't.
    fn background_paused(&self) -> Option<&'static str> {
        if self.asleep() {
            Some("the screen is asleep")
        } else if self.scene.reduce_motion() {
            Some("reduce motion is on")
        } else if self.desktop_covered {
            Some("windows cover the desktop")
        } else if self.background_drag_pause
            && (self.wm.is_dragging() || matches!(self.drag, Some(Drag::Resize { .. })))
        {
            Some("a window is being moved or resized")
        } else {
            None
        }
    }

    /// A frame was drawn at `at` and took `cost`. If the background moved on
    /// since the last one, it was drawn for the background, and counts towards
    /// what the Inspector shows it costs.
    pub fn drew_frame(&mut self, at: Instant, cost: Duration) {
        if std::mem::take(&mut self.background_stepped) {
            self.background_meter.record(at, cost);
        }
    }

    /// What the background is and what animating it cost over the last second.
    fn background_report(&mut self, now: Instant) -> protocol::scene::InspectBackgroundResult {
        let rate = self.background_rate();
        let (frames, frame_ms, share) = self.background_meter.last_second(now);
        protocol::scene::InspectBackgroundResult {
            kind: self.background.kind().into(),
            rate: rate.map(|r| 1.0 / r.as_secs_f64()),
            paused: rate.and(self.background_paused()).map(Into::into),
            frames,
            frame_ms,
            share,
            settled: self.settled_snow(),
        }
    }

    /// The snow on windows' tops, if there's any.
    fn settled_snow(&self) -> Option<protocol::scene::SettledSnow> {
        let capped: Vec<&Cap> = self.snow_caps.values().map(|(c, _)| c).filter(|c| !c.is_bare()).collect();
        (!capped.is_empty()).then(|| protocol::scene::SettledSnow {
            windows: capped.len() as u32,
            area: capped.iter().map(|c| f64::from(c.area())).sum(),
            deepest: capped.iter().flat_map(|c| c.heights()).fold(0.0, |a, h| a.max(f64::from(*h))),
        })
    }

    /// Whether an animated background pauses while a window is moved or resized:
    /// on unless turned off to measure what that saves.
    pub fn set_background_drag_pause(&mut self, on: bool) {
        self.background_drag_pause = on;
    }

    /// Give animated backgrounds a budget of pixels a second to redraw in, on a
    /// slow GPU (see [`background::budget_for`]); `None` takes it away.
    pub fn set_animation_budget(&mut self, pixels_per_second: Option<f64>) {
        self.animation_budget = pixels_per_second;
    }

    /// How often the background changes: as often as its kind does, unless that
    /// would redraw more than the budget allows. `None` for one that doesn't.
    pub fn background_rate(&self) -> Option<Duration> {
        let rate = self.background.rate()?;
        Some(background::within_budget(rate, self.background_pixels, self.animation_budget))
    }

    /// Move an animated background on, when it's due; and keep a photo the
    /// desktop's size.
    fn tick_background(&mut self, now: Instant) {
        if self.background_pending {
            self.apply_background();
        }
        if self.background.photo().is_some()
            && let (Some(d), Some(p)) = (self.scene.node(DESKTOP), self.scene.node(DESKTOP_PHOTO))
        {
            let size = |props: &Props| (num(props, "w", 0.0), num(props, "h", 0.0));
            let (w, h) = size(&d.props);
            if size(&p.props) != (w, h) {
                self.set(DESKTOP_PHOTO, json!({"w": w, "h": h}));
            }
        }
        let Some(rate) = self.background_rate() else { return };
        let running = self.background_running();
        if self.background_clock.tick(now, running, rate) {
            self.background_stepped = true;
            if self.background.particles(0.0).is_some() {
                // The time is in the draw list (see Desktop::draw_list).
                self.scene.mark_dirty();
                self.settle_snow();
            } else {
                let props = self.background.desktop_props(self.background_clock.seconds());
                self.set(DESKTOP, props);
            }
        }
    }

    /// After the pointer moved: watch the window being moved, if one is, for
    /// shakes.
    fn watch_shaking(&mut self, now: Instant) {
        match self.wm.dragged().and_then(|f| Some((f, self.scene.local_rect(f)?))) {
            Some((frame, rect)) => self.shake_window(frame, now, rect.x, rect.y),
            None => self.shaking = None,
        }
    }

    /// Window `frame`, being moved, is at (`x`, `y`) at `now`. A shake knocks
    /// some of its snow off: flying off with the window's jolt, or, with reduce
    /// motion on, just gone.
    fn shake_window(&mut self, frame: NodeId, now: Instant, x: f32, y: f32) {
        if self.shaking.as_ref().is_none_or(|(f, ..)| *f != frame) {
            self.shaking = Some((frame, crate::shake::Shake::default(), now));
        }
        let Some((_, shake, since)) = &mut self.shaking else { return };
        let Some(jolt) = shake.moved(now.saturating_duration_since(*since).as_secs_f64(), x, y) else {
            return;
        };
        let Some((cap, _)) = self.snow_caps.get_mut(&frame) else { return };
        if cap.is_bare() {
            return;
        }
        let mut shed = Vec::new();
        cap.shed(jolt.share, jolt.lean, &mut shed);
        if !self.scene.reduce_motion() {
            self.burst.knock(&shed, [x, y], jolt.velocity);
        }
        self.scene.mark_dirty();
    }

    /// Land the snow that fell since the last step on windows' tops: fit each
    /// window's cap to it (made, moved with it, resized, or dropped with the
    /// window), then add the flakes that crossed its edge.
    fn settle_snow(&mut self) {
        if !self.background.settles() {
            return;
        }
        let Some(snow) = self.background.particles(self.background_clock.seconds()) else { return };
        let Some(screen) = self.scene.local_rect(DESKTOP) else { return };
        let scale = self.pixel_scale;
        let size = ((screen.w * scale).round() as u32, (screen.h * scale).round() as u32);
        let edges = self.snow_edges();
        self.fit_snow_caps();
        let mut landed = Vec::new();
        self.snowfall.step(snow, scale, size, &edges, &mut landed);
        // What rolls off a full cap just goes: as particles, a full cap in heavy
        // snow would ask for frames all the time.
        let mut shed = Vec::new();
        for Landing { edge, x, area } in landed {
            if let Some((cap, _)) = self.snow_caps.get_mut(&edges[edge].key) {
                cap.land(x, area, &mut shed);
            }
        }
    }

    /// Fit the caps to the windows: a bare one for a new window, the snow kept
    /// where it is on the screen when one is resized (and carried along when it's
    /// moved), none for one that's gone.
    fn fit_snow_caps(&mut self) {
        let windows: Vec<(NodeId, Rect)> = self
            .scene
            .top_level()
            .iter()
            .filter(|&&f| wm::is_window(&self.scene, f))
            .filter_map(|&f| Some((f, self.scene.local_rect(f)?)))
            .collect();
        self.snow_caps.retain(|f, _| windows.iter().any(|(w, _)| w == f));
        for (frame, r) in windows {
            self.snow_caps.entry(frame).or_insert_with(|| (Cap::new(r.w), r));
            self.fit_snow_cap(frame, r);
        }
    }

    /// Fit window `frame`'s cap to its rect `r`: carried along when it's moved,
    /// and when it's resized, the snow kept where it is on the screen. What's no
    /// longer over the window spills off as particles (with reduce motion on, it
    /// just goes).
    fn fit_snow_cap(&mut self, frame: NodeId, r: Rect) {
        let Some((cap, at)) = self.snow_caps.get_mut(&frame) else { return };
        let mut shed = Vec::new();
        if (at.w - r.w).abs() > 0.01 {
            // Dragging the left edge moves it and keeps the right one where it
            // was; any other resize keeps the left one.
            let right_kept = (at.x + at.w - (r.x + r.w)).abs() < 0.5;
            cap.resize(if right_kept { r.x - at.x } else { 0.0 }, r.w, &mut shed);
        }
        *at = r;
        if !shed.is_empty() && !self.scene.reduce_motion() {
            self.burst.knock(&shed, [r.x, r.y], [0.0, 0.0]);
            self.scene.mark_dirty();
        }
    }

    /// Window `frame` is closing or being minimized: its snow bursts off it all
    /// at once. With reduce motion on, it fades with the window instead (its
    /// layer has the window's effect) and is forgotten once the window's gone.
    fn spill_snow_cap(&mut self, frame: NodeId) {
        if self.scene.reduce_motion() {
            return;
        }
        let Some((mut cap, at)) = self.snow_caps.remove(&frame) else { return };
        let r = self.scene.local_rect(frame).unwrap_or(at);
        let mut shed = Vec::new();
        cap.shed(1.0, 0.0, &mut shed);
        self.burst.knock(&shed, [r.x, r.y], [0.0, 0.0]);
        self.scene.mark_dirty();
    }

    /// Whether caps are melting away: snow no longer settles (it stopped, or the
    /// setting was turned off).
    fn snow_caps_melting(&self) -> bool {
        !self.snow_caps.is_empty() && !self.background.settles()
    }

    /// Melt the caps `dt` seconds more, forgetting those all gone.
    fn melt_snow_caps(&mut self, dt: f32) {
        for (cap, _) in self.snow_caps.values_mut() {
            cap.melt(dt);
        }
        self.snow_caps.retain(|_, (cap, _)| !cap.is_bare());
        self.scene.mark_dirty();
    }

    /// Give every window as much snow as its top holds, whatever the background
    /// (for benchmarks: what drawing caps costs).
    pub fn fill_snow_caps(&mut self) {
        for &frame in self.scene.top_level() {
            if wm::is_window(&self.scene, frame)
                && let Some(r) = self.scene.local_rect(frame)
            {
                self.snow_caps.insert(frame, (Cap::full(r.w), r));
            }
        }
    }

    /// How many clumps of knocked-off snow, and sparkles, are flying.
    pub fn flying_snow(&self) -> usize {
        self.burst.len()
    }

    /// Knock `share` of every window's snow off at once, flying up and right: for
    /// drag-bench, to picture and price a burst.
    pub fn knock_snow_off(&mut self, share: f32) {
        let mut shed = Vec::new();
        for (&frame, (cap, _)) in &mut self.snow_caps {
            let Some(r) = self.scene.local_rect(frame) else { continue };
            shed.clear();
            cap.shed(share, 0.0, &mut shed);
            self.burst.knock(&shed, [r.x, r.y], [700.0, -150.0]);
        }
        self.scene.mark_dirty();
    }

    /// The windows' top edges where snow can land: open where no other window,
    /// and nothing else over the window (the top bar), holds the line just above
    /// the edge (see [`crate::snowfall`]). None for a maximized window, whose top
    /// is under the bar.
    fn snow_edges(&self) -> Vec<Edge<NodeId>> {
        let top = self.scene.top_level();
        let shown = |id: NodeId| {
            self.scene.node(id).is_some_and(|n| n.props.get("hidden").and_then(Value::as_bool) != Some(true))
        };
        let mut edges = Vec::new();
        for (k, &frame) in top.iter().enumerate() {
            if !wm::is_window(&self.scene, frame)
                || self.apps.window_of(frame).is_some_and(|w| self.apps.is_maximized(w))
            {
                continue;
            }
            let Some(r) = self.scene.local_rect(frame) else { continue };
            let line = r.y - 0.5;
            if line <= 0.0 {
                continue;
            }
            let over = top
                .iter()
                .enumerate()
                .filter(|&(j, &o)| o != frame && (wm::is_window(&self.scene, o) || (j > k && shown(o))))
                .filter_map(|(_, &o)| self.scene.local_rect(o))
                .filter(|o| o.y <= line && line < o.y + o.h)
                .map(|o| [o.x, o.x + o.w]);
            edges.push(Edge::new(frame, r.x, r.y, r.w, over));
        }
        edges
    }

    /// Where the desktop shows in `list`: the desktop's layer (the first) less the
    /// opaque parts of what's over it. Only big quads are looked at (window bodies,
    /// bars, panes): small ones hide little and there are many.
    fn desktop_shows(list: &crate::scene::DrawList) -> Vec<Rect> {
        use crate::occlusion::{Cover, Px};
        const BIG: f32 = 48.0 * 48.0;
        let Some(screen) = list.layers.first().and_then(|l| l.quads.first()).map(|q| q.rect) else {
            return Vec::new();
        };
        let extent = Px::xywh([screen.x, screen.y, screen.w, screen.h]);
        let mut cover = Cover::default();
        for layer in list.layers.iter().skip(1).filter(|l| l.effect.is_none()) {
            for q in layer.quads.iter().filter(|q| q.rect.area() >= BIG) {
                cover.add(q, 1.0, &extent);
            }
        }
        cover
            .visible(extent)
            .into_iter()
            .map(|p| {
                let [x, y, w, h] = p.to_xywh();
                Rect { x, y, w, h }
            })
            .collect()
    }

    // --- The bus ---------------------------------------------------------------------

    /// Handle one request, cancel, or answer from the bus.
    pub fn call(&mut self, call: Call) -> Vec<Out> {
        self.relayout();
        match call {
            Call::Cancel { id } if self.prompts.iter().any(|a| a.perm_id() == Some(id)) => {
                // permd gave up waiting (it timed out).
                self.withdraw_prompt(|a| a.perm_id() == Some(id));
            }
            Call::Cancel { id } if self.sharing.cancel(id) => {}
            Call::Grants(table) => self.take_grants(table),
            Call::Screenshot { id, from, params, fd } => {
                let result = self.screenshot(from.as_ref(), params, fd);
                self.outbox.push(Out::Respond { id, result });
            }
            Call::Theme { dark } => {
                log::info!("desktop: {} theme", if dark { "dark" } else { "light" });
                self.scene.set_dark(dark);
            }
            Call::StyleSheets { sheets } => self.take_style_sheets(sheets),
            Call::ReduceMotion { on } => {
                log::info!("desktop: reduce motion {}", if on { "on" } else { "off" });
                self.scene.set_reduce_motion(on);
            }
            Call::BufferedWindows { on } => {
                log::info!("desktop: buffered windows {}", if on { "on" } else { "off" });
                self.set_buffered_windows(on);
            }
            Call::BufferedOpaque { on } => {
                log::info!(
                    "desktop: opaque parts copied {}",
                    if on { "without blending" } else { "blended" }
                );
                self.set_buffered_opaque(on);
            }
            Call::BufferedDirectResize { on } => {
                log::info!(
                    "desktop: a window being resized is drawn {}",
                    if on { "directly" } else { "buffered" }
                );
                self.set_buffered_direct_resize(on);
            }
            Call::Background { value } => self.set_background(Background::parse(value.as_ref())),
            Call::WindowShadows { on } => {
                log::info!("desktop: window shadows {}", if on { "on" } else { "off" });
                self.scene.set_shadows(on);
            }
            Call::ReverseScroll { on } => {
                log::info!("desktop: the scroll wheel {}", if on { "reversed" } else { "as it comes" });
                self.reverse_scroll = on;
            }
            Call::SleepAfter { after } => {
                match after {
                    Some(a) => log::info!("desktop: sleeps after {} minutes without input", a.as_secs() / 60),
                    None => log::info!("desktop: never sleeps by itself"),
                }
                self.sleep.set_after(after, Instant::now());
            }
            Call::CandyCaneTitleBars { on } => {
                log::info!("desktop: candy-cane title bars {}", if on { "on" } else { "off" });
                self.set_candy_cane(on);
            }
            Call::Screen { node, frame } => self.screen_frame(node, frame),
            Call::ScreenEnd { node } => {
                if self.terms.remove(&node).is_some() && self.scene.node(node).is_some() {
                    self.set(node, json!({"_cursor": Value::Null}));
                }
            }
            Call::SurfacePart { node, part, fds } => self.surface_part(node, part, fds),
            Call::SurfaceEnd { node } => {
                if let Some(view) = self.surfaces.remove(&node) {
                    log::info!("surface: {} session {} ended", view.service, view.session);
                    if let Some(key) = view.key {
                        self.images.remove(&key);
                    }
                    if self.scene.node(node).is_some() {
                        self.set(node, json!({"_frame": Value::Null}));
                    }
                }
            }
            Call::Cancel { id } if self.picking.is_some_and(|p| p.id == id) => self.end_pick(None, false),
            Call::Cancel { id } => {
                // A window shown leaves a ghost that fades and shrinks away, its
                // app gone or not (it crashed, or was killed).
                let frame = self.apps.frame_of_request(id);
                let ghost = frame.is_some_and(|f| wm::is_window(&self.scene, f) && self.scene.ghost(f));
                if self.apps.close_request(&mut self.scene, id) {
                    log::info!("apps: closed a window (request {id} ended)");
                    if let Some(f) = frame {
                        self.revealing.remove(&f);
                        self.spill_snow_cap(f);
                        if ghost {
                            let a = crate::winanim::close(self.scene.reduce_motion());
                            self.scene.animate_window(f, a);
                        }
                    }
                    self.forget_gone();
                    self.mark_active();
                }
            }
            Call::Doc { node, event } => self.doc_changed(node, event),
            Call::Audio(status) => {
                self.audio = status;
                shell::set_media(&mut self.scene, media::shown(self.audio.as_deref()).as_ref());
            }
            Call::Reply { token, result } => self.reply(token, result),
            Call::Blob { hash, app, result } => self.blob_loaded(hash, app, result),
            Call::Request { id, from, method, params, stream } => {
                self.request_in(id, from, &method, params, stream)
            }
        }
        // Lay out what the call changed, so what depends on layout (a virtual
        // list's visible rows) is sent now, not after some later call or input.
        self.relayout();
        self.drain()
    }

    /// Drop state for nodes that no longer exist.
    fn forget_gone(&mut self) {
        let gone: Vec<NodeId> =
            self.terms.keys().copied().filter(|n| self.scene.node(*n).is_none()).collect();
        for node in gone {
            self.terms.remove(&node);
            self.outbox.push(Out::Detach { node });
        }
        let gone: Vec<NodeId> =
            self.surfaces.keys().copied().filter(|n| self.scene.node(*n).is_none()).collect();
        for node in gone {
            if let Some(key) = self.surfaces.remove(&node).and_then(|v| v.key) {
                self.images.remove(&key);
            }
            if self.surface_press == Some(node) {
                self.surface_press = None;
            }
            self.outbox.push(Out::Detach { node });
        }
        let gone: Vec<NodeId> =
            self.follows.keys().copied().filter(|n| self.scene.node(*n).is_none()).collect();
        for node in gone {
            self.follows.remove(&node);
            self.outbox.push(Out::Detach { node });
        }
        if self.wm.forget_gone(&self.scene) {
            self.show_minimized();
        }
        let scene = &self.scene;
        self.revealing.retain(|n, _| scene.node(*n).is_some());
        self.edits.retain(|n, _| scene.node(*n).is_some());
        self.histories.retain(|n, _| scene.node(*n).is_some());
        self.selects_told.retain(|n, _| scene.node(*n).is_some());
        self.layout.forget(|n| scene.node(n).is_none());
        if self.focus.is_some_and(|f| scene.node(f).is_none()) {
            self.focus = None;
        }
        self.coasting.retain(|(n, _)| scene.node(*n).is_some());
        if let Some(Drag::Slider(n) | Drag::Text(n) | Drag::Split(n) | Drag::Scroll { node: n, .. }) =
            &self.drag
            && scene.node(*n).is_none()
        {
            self.drag = None;
        }
        if let Some(Drag::Reorder(r)) = self.drag
            && self.scene.node(r.list).is_none()
        {
            self.cancel_reorder();
        }
        if let Some(Drag::Nodes(d)) = &self.drag
            && self.scene.node(d.node).is_none()
        {
            self.cancel_node_drag();
        }
        let scene = &self.scene;
        if let Some(s) = &mut self.settling {
            s.nodes.retain(|n| scene.node(*n).is_some());
        }
    }

    fn request_in(&mut self, id: u64, from: Option<Sender>, method: &str, params: Value, stream: bool) {
        let fail = |message: String| Out::Respond { id, result: Err(bad_request(message)) };
        // The broker stamps every request; a window belongs to whoever opened it.
        let Some(from) = from else { return self.outbox.push(fail("requests need a sender".into())) };
        match method {
            method::OPEN_WINDOW if !stream => {
                self.outbox.push(fail("open_window must be sent as a streamed request".into()))
            }
            method::OPEN_WINDOW => match parse::<OpenWindowParams>(params) {
                Ok(p) => {
                    // The app's own style sheet, if it sent one. A mistake leaves out
                    // only what it's in, as in a browser; the mistakes go back with
                    // the opened window, so the app's author sees where each is.
                    let parsed = p.style.as_deref().map(crate::style::Sheet::parse);
                    let style_errors: Vec<protocol::scene::StyleError> =
                        parsed.iter().flat_map(|p| &p.errors).map(Into::into).collect();
                    let sheet = parsed.map(|p| std::sync::Arc::new(p.sheet));
                    // The broker's word on which app this is; an app can't claim to be
                    // another. Only a connection with no app identity (a tool, or an
                    // app run by hand on a Mac) is taken at its word, for styling.
                    let app_id = match &from {
                        Sender::App { app, .. } => Some(app.clone()),
                        _ => p.app.clone(),
                    };
                    let screen = self.seat.bounds();
                    let who = format!("{from:?}");
                    let mut reply = self.apps.open(&mut self.scene, from, id, &p, screen);
                    for e in &style_errors {
                        log::warn!(
                            "style: {who}'s sheet for {:?}: left out line {}, column {}: {}",
                            p.title,
                            e.line,
                            e.col,
                            e.message
                        );
                    }
                    if let protocol::WindowEvent::Opened { style_errors: errors, .. } = &mut reply.event {
                        *errors = style_errors;
                    }
                    // One line per window, with where it opened: tools/smoke-checks.ts
                    // counts them and drags one by its title bar.
                    let placed = match &reply.event {
                        protocol::WindowEvent::Opened { window, .. } => self.apps.frame_of(*window),
                        _ => None,
                    }
                    .and_then(|f| Some((f, self.scene.local_rect(f)?)));
                    match placed {
                        Some((f, r)) => log::info!(
                            "apps: opened a window for {who}: {:?} as window {f} at ({}, {}), {}x{}",
                            p.title,
                            r.x,
                            r.y,
                            r.w,
                            r.h
                        ),
                        None => log::info!("apps: opened a window for {who}: {:?}", p.title),
                    }
                    // A new window isn't shown until its app's first frame is in
                    // (or it's waited long enough), then fades and grows in.
                    if let protocol::WindowEvent::Opened { window, .. } = &reply.event
                        && let Some(frame) = self.apps.frame_of(*window)
                    {
                        self.scene.hold(frame);
                        let since = self.last_tick.map_or_else(Instant::now, |t| t.max(Instant::now()));
                        self.revealing.insert(frame, since + REVEAL_WAIT);
                    }
                    if let protocol::WindowEvent::Opened { window, .. } = &reply.event
                        && let Some(content) = self.apps.content_of(*window)
                    {
                        self.window_styles.insert(content, (app_id, sheet));
                        self.restyle_window(content);
                    }
                    self.restack();
                    self.send(Some(reply));
                }
                Err(e) => self.outbox.push(fail(e)),
            },
            method::COMMIT => {
                let window = params.get("window").and_then(Value::as_u64);
                let held = self.held_slider();
                let result =
                    parse::<Commit>(params).and_then(|c| self.apps.commit(&mut self.scene, &from, c));
                match result {
                    Ok(created) => {
                        self.keep_slider(held);
                        // The app's answer to a drop: the nodes go where it put them.
                        if window.is_some() && self.settling.as_ref().map(|s| s.window) == window {
                            self.settle();
                        }
                        self.forget_gone();
                        self.load_bound(&created);
                        for (node, asked) in self.apps.take_asked() {
                            self.do_asked(node, asked);
                        }
                        if let Some(w) = window {
                            self.focus_dialog(w);
                            if let Some(frame) = self.apps.frame_of(w) {
                                self.reveal(frame);
                            }
                        }
                        self.catch_up_focus();
                        self.outbox.push(Out::Respond { id, result: Ok(Value::Null) });
                    }
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::GET_CLIPBOARD => {
                if let Sender::App { app, .. } = &from
                    && !self.grants.get(app).is_some_and(|g| g.has(capability::CLIPBOARD))
                {
                    let message = format!("{app} may not read the clipboard");
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                let value = serde_json::to_value(&self.clipboard).expect("serializes");
                self.outbox.push(Out::Respond { id, result: Ok(value) });
            }
            method::CHECK_STYLE => {
                let result = parse::<protocol::scene::CheckStyleParams>(params).map(|p| {
                    let errors: Vec<protocol::scene::StyleError> =
                        crate::style::Sheet::parse(&p.css).errors.iter().map(Into::into).collect();
                    json!(protocol::scene::CheckStyleResult { error: errors.first().cloned(), errors })
                });
                self.outbox.push(Out::Respond {
                    id,
                    result: result.map_err(|e| BusError { code: code::BAD_REQUEST.into(), message: e }),
                });
            }
            method::SYSTEM_STYLE => {
                let css = json!(protocol::scene::SystemStyleResult { css: crate::style::SYSTEM.into() });
                self.outbox.push(Out::Respond { id, result: Ok(css) });
            }
            method::SCREEN => {
                let (w, h) = self.seat.bounds();
                let info = protocol::scene::ScreenInfo {
                    width: w as u32,
                    height: h as u32,
                    workspaces: WORKSPACES,
                    workspace: self.workspace,
                };
                self.outbox
                    .push(Out::Respond { id, result: Ok(serde_json::to_value(info).expect("serializes")) });
            }
            method::PROMPT => {
                if from != Sender::Service(protocol::perm::SERVICE.into()) {
                    let message = "only perm may prompt".to_owned();
                    let e = BusError { code: protocol::bus::code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                match parse::<PromptParams>(params) {
                    Ok(p) => self.ask(Ask::Perm { id, params: p }),
                    Err(e) => self.outbox.push(fail(e)),
                }
            }
            method::INSPECT_WINDOWS
            | method::INSPECT_TREE
            | method::INSPECT_AT
            | method::INSPECT_OVERLAY
            | method::INSPECT_SET
            | method::INSPECT_RESET
            | method::INSPECT_BACKGROUND => {
                let result = self.inspect(&from, method, params);
                self.outbox.push(Out::Respond { id, result });
            }
            method::INSPECT_INPUT => {
                let result = self.inspect_input(&from, params);
                self.outbox.push(Out::Respond { id, result });
            }
            method::INSPECT_PICK => match self.may_inspect(&from) {
                Err(e) => self.outbox.push(Out::Respond { id, result: Err(e) }),
                Ok(()) if !stream => self.outbox.push(fail("inspect_pick is a streamed request".into())),
                Ok(()) => self.start_pick(id),
            },
            method::SHARE_START | method::SHARE_STOP | method::SHARE_WATCH => {
                if let Err(e) = self.may_share(&from) {
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                match method {
                    method::SHARE_START => self.sharing.start(id, &mut self.outbox),
                    method::SHARE_STOP => self.stop_sharing(Some(id)),
                    _ if !stream => self.outbox.push(fail("share_watch is a streamed request".into())),
                    _ => self.sharing.watch(id, &mut self.outbox),
                }
            }
            method::SLEEP | method::WAKE => {
                // Apps may not: one could keep the screen dark.
                if let Sender::App { app, .. } = &from {
                    let message = format!("{app} may not put the display to sleep or wake it");
                    let e = BusError { code: code::PERMISSION_DENIED.into(), message };
                    return self.outbox.push(Out::Respond { id, result: Err(e) });
                }
                if method == method::SLEEP {
                    self.sleep();
                } else {
                    self.wake();
                }
                self.outbox.push(Out::Respond { id, result: Ok(Value::Null) });
            }
            method::SET_CLIPBOARD => match parse::<Clipboard>(params) {
                Ok(c) => {
                    self.clipboard = c;
                    self.outbox.push(Out::Respond { id, result: Ok(Value::Null) });
                }
                Err(e) => self.outbox.push(fail(e)),
            },
            other => self.outbox.push(fail(format!("the compositor has no method {other:?}"))),
        }
    }

    /// Answer one of the inspector's methods. Apps may not: a window's props hold
    /// what's in it, and an app could read every other app's windows.
    fn inspect(&mut self, from: &Sender, method: &str, params: Value) -> Result<Value, BusError> {
        use crate::inspect;
        use protocol::scene::*;
        self.may_inspect(from)?;
        let not_found = |message: String| BusError { code: "not_found".into(), message };
        // Lay out anything changed since the last frame, so where nodes are drawn
        // and what their text needs agree.
        self.layout.run(&mut self.scene);
        let active = self.top_window();
        let value = match method {
            method::INSPECT_BACKGROUND => json!(self.background_report(Instant::now())),
            method::INSPECT_WINDOWS => {
                let mut windows = inspect::windows(&self.scene, &self.apps, active);
                for w in &mut windows {
                    w.memory = self.window_memory(w.window);
                }
                json!(InspectWindowsResult { windows })
            }
            method::INSPECT_TREE => {
                let p = parse::<InspectTreeParams>(params).map_err(bad_request)?;
                let window = self.pick_window(p.window, p.app.as_deref(), active)?;
                let info = self
                    .window_info(window, active)
                    .ok_or_else(|| not_found(format!("window {window} isn't on screen")))?;
                let (root, omitted) = inspect::tree(&self.scene, &self.apps, &mut self.layout, window)
                    .ok_or_else(|| not_found(format!("window {window} has no content")))?;
                let follows_height = (self.apps.content_of(window))
                    .and_then(|content| self.layout.follows_height(&self.scene, content, 100.0));
                json!(InspectTreeResult { window: info, root, omitted, follows_height })
            }
            method::INSPECT_AT => {
                let p = parse::<InspectAtParams>(params).map_err(bad_request)?;
                let path = inspect::node_at(&self.scene, p.x, p.y)
                    .map(|n| inspect::path_to(&self.scene, n))
                    .unwrap_or_default();
                let window = path
                    .first()
                    .and_then(|&top| self.apps.window_of(top))
                    .and_then(|w| self.window_info(w, active));
                let path = inspect::describe_all(&self.scene, &self.apps, &mut self.layout, &path);
                json!(InspectAtResult { window, path })
            }
            method::INSPECT_SET => {
                let p = parse::<InspectSetParams>(params).map_err(bad_request)?;
                let window = self.pick_window(p.window, p.app.as_deref(), active)?;
                let id = (self.apps.scene_node(window, p.node))
                    .ok_or_else(|| not_found(format!("window {window} has no node {}", p.node)))?;
                let kind = self.scene.node(id).map_or(NodeKind::Group, |n| n.kind);
                inspect::check_edit(kind, &p.props).map_err(bad_request)?;
                self.scene.override_props(id, p.props);
                self.layout.run(&mut self.scene);
                let node = inspect::describe_all(&self.scene, &self.apps, &mut self.layout, &[id]).pop();
                json!(node)
            }
            method::INSPECT_RESET => {
                let p = parse::<InspectResetParams>(params).map_err(bad_request)?;
                let window = self.pick_window(p.window, p.app.as_deref(), active)?;
                let nodes = match p.node {
                    Some(own) => vec![
                        (self.apps.scene_node(window, own))
                            .ok_or_else(|| not_found(format!("window {window} has no node {own}")))?,
                    ],
                    None => {
                        let content = self.apps.content_of(window);
                        let in_window = |id: NodeId| {
                            Some(id) == content || self.apps.app_node(id).is_some_and(|(w, _)| w == window)
                        };
                        self.scene.overridden_nodes().into_iter().filter(|&id| in_window(id)).collect()
                    }
                };
                let reset =
                    nodes.into_iter().map(|id| self.scene.reset_overrides(id, &p.props)).sum::<usize>();
                json!(InspectResetResult { reset: reset as u64 })
            }
            _ => {
                let p = parse::<InspectOverlayParams>(params).map_err(bad_request)?;
                self.set_inspector(p);
                json!(self.inspector.state)
            }
        };
        Ok(value)
    }

    /// Whether `from` may use the inspector's methods: tools and services may, and
    /// apps granted `inspect` (the Inspector). Other apps may not: a window's
    /// props hold what's in it, and an app could read every other app's windows.
    /// `inspect_input`: the events, handled as if a person had made them, while
    /// the three gates hold: this compositor allows it, the sender is no app, and
    /// no prompt waits for the person (checked before every event, as one may
    /// open part way through).
    fn inspect_input(&mut self, from: &Sender, params: Value) -> Result<Value, BusError> {
        use protocol::scene::{InspectInputParams, InspectInputResult, MAX_INPUT_EVENTS};
        let refuse = |code: &str, message: String| BusError { code: code.into(), message };
        if !self.injected_input {
            return Err(refuse(
                code::PERMISSION_DENIED,
                "this compositor doesn't take injected input (start it with --inject)".into(),
            ));
        }
        if let Sender::App { app, .. } = from {
            return Err(refuse(code::PERMISSION_DENIED, format!("{app} may not inject input")));
        }
        let p: InspectInputParams = serde_json::from_value(params)
            .map_err(|e| refuse(code::BAD_REQUEST, format!("bad params: {e}")))?;
        if p.events.len() > MAX_INPUT_EVENTS {
            return Err(refuse(code::BAD_REQUEST, format!("at most {MAX_INPUT_EVENTS} events a request")));
        }
        let inputs = crate::injected::inputs(&p.events).map_err(|e| refuse(code::BAD_REQUEST, e))?;
        // What the inputs send is held here and put back after, so it goes out
        // ahead of this answer, as the backends' own input would.
        let mut sent = std::mem::take(&mut self.outbox);
        for (n, input) in inputs.into_iter().enumerate() {
            if !self.prompts.is_empty() {
                self.outbox.splice(0..0, sent);
                let message =
                    format!("a prompt is waiting for the person; {n} inputs were handled before it");
                return Err(refuse(code::PERMISSION_DENIED, message));
            }
            let (_, outs) = self.input(input);
            sent.extend(outs);
        }
        self.outbox.splice(0..0, sent);
        Ok(serde_json::to_value(InspectInputResult { applied: p.events.len() as u32 }).unwrap())
    }

    fn may_inspect(&self, from: &Sender) -> Result<(), BusError> {
        match from {
            Sender::App { app, .. } if !self.grants.get(app).is_some_and(|g| g.has(capability::INSPECT)) => {
                let message = format!("{app} may not inspect windows");
                Err(BusError { code: code::PERMISSION_DENIED.into(), message })
            }
            _ => Ok(()),
        }
    }

    /// Whether `from` may turn screen sharing on and off and see who watches: tools
    /// and services may, and apps granted `share` (Settings).
    fn may_share(&self, from: &Sender) -> Result<(), BusError> {
        match from {
            Sender::App { app, .. } if !self.grants.get(app).is_some_and(|g| g.has(capability::SHARE)) => {
                let message = format!("{app} may not share the screen");
                Err(BusError { code: code::PERMISSION_DENIED.into(), message })
            }
            _ => Ok(()),
        }
    }

    /// Turn sharing off: `share_stop` request `id`, or the top bar with none. A
    /// viewer still being asked about goes with it.
    fn stop_sharing(&mut self, id: Option<u64>) {
        self.sharing.stop(id, &mut self.outbox);
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { .. }));
    }

    // --- Sleep ---------------------------------------------------------------------

    /// Whether the display sleeps: the backends draw nothing and turn it off.
    pub fn asleep(&self) -> bool {
        self.sleep.is_asleep()
    }

    /// Put the display to sleep, from the Apps menu or the bus. The next key,
    /// press or pointer motion (after [`sleep::GRACE`]) wakes it.
    pub fn sleep(&mut self) {
        self.close_menu();
        if self.sleep.sleep(Instant::now()) {
            log::info!("desktop: asleep");
            // So the hosted backend draws its black frame.
            self.scene.mark_dirty();
        }
    }

    /// When the display goes to sleep by itself if nothing is touched before: never
    /// while it's shared, so a viewer watching isn't left with a dark screen.
    fn idle_sleep_at(&self) -> Option<Instant> {
        if self.sharing.wanted() {
            return None;
        }
        self.sleep.idle_until()
    }

    /// Wake the display without input (the bus's `wake`).
    pub fn wake(&mut self) {
        if self.sleep.wake(Instant::now()) {
            log::info!("desktop: awake");
            self.scene.mark_dirty();
        }
    }

    // --- Screen sharing, for the backend ------------------------------------------

    /// The backend can share the screen, with viewers on `port`.
    pub fn share_available(&mut self, port: u16) {
        self.sharing.set_available(port);
    }

    /// Whether the user wants sharing on; the backend starts or stops it to match.
    pub fn share_wanted(&self) -> bool {
        self.sharing.wanted()
    }

    /// The port viewers connect to.
    pub fn share_port(&self) -> u16 {
        self.sharing.port()
    }

    /// The backend tried to start sharing.
    pub fn share_started(&mut self, result: Result<(), String>) {
        self.sharing.started(result, &mut self.outbox);
    }

    /// Sharing stopped on its own, for `error`.
    pub fn share_stopped(&mut self, error: String) {
        self.sharing.stopped(error, &mut self.outbox);
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { .. }));
    }

    /// Viewer `id` connected from `address`. Returns whether it waits for the user
    /// (who is asked now); if not, the backend drops it.
    pub fn share_viewer_joined(&mut self, id: u64, address: &str) -> bool {
        if !self.sharing.viewer_joined(id, address, Instant::now(), &mut self.outbox) {
            return false;
        }
        // A newer viewer replaces one still waiting to be asked about.
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { .. }));
        self.ask(Ask::Viewer { id, address: address.to_owned() });
        true
    }

    /// Viewer `id` disconnected (or was dropped).
    pub fn share_viewer_left(&mut self, id: u64) {
        self.sharing.viewer_left(id, &mut self.outbox);
        self.withdraw_prompt(|a| matches!(a, Ask::Viewer { id: v, .. } if *v == id));
    }

    /// The user's answers about viewers since the last call: viewer id, and whether
    /// it may watch.
    pub fn take_share_verdicts(&mut self) -> Vec<(u64, bool)> {
        self.sharing.take_verdicts()
    }

    /// Start `inspect_pick` request `id`: box what's under the pointer until the
    /// user clicks a node. An earlier pick still open ends, unanswered.
    fn start_pick(&mut self, id: u64) {
        let hover_was = match self.picking.take() {
            Some(old) => {
                self.outbox.push(Out::Respond { id: old.id, result: Ok(Value::Null) });
                old.hover_was
            }
            None => self.inspector.state.hover,
        };
        self.picking = Some(Picking { id, hover_was });
        self.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(true), ..Default::default() });
    }

    /// End the pick, sending what was picked, if anything, and putting the hover
    /// box back as it was. `answer` is false when the request was cancelled.
    fn end_pick(&mut self, picked: Option<protocol::scene::InspectPicked>, answer: bool) {
        let Some(p) = self.picking.take() else { return };
        if let Some(picked) = picked {
            self.outbox.push(Out::Part { id: p.id, data: json!(picked) });
        }
        if answer {
            self.outbox.push(Out::Respond { id: p.id, result: Ok(Value::Null) });
        }
        self.set_inspector(protocol::scene::InspectOverlayParams {
            hover: Some(p.hover_was),
            ..Default::default()
        });
    }

    /// The app node at (`x`, `y`) for a pick: the innermost node there that's an
    /// app's own (or a window's content area), as its window and the app's id.
    fn pick_at(&self, x: f32, y: f32) -> Option<protocol::scene::InspectPicked> {
        let node = crate::inspect::node_at(&self.scene, x, y)?;
        crate::inspect::path_to(&self.scene, node).into_iter().rev().find_map(|id| {
            if let Some((window, node)) = self.apps.app_node(id) {
                return Some(protocol::scene::InspectPicked { window, node });
            }
            let window = crate::inspect::window_of(&self.scene, &self.apps, id)?;
            (self.apps.content_of(window) == Some(id))
                .then_some(protocol::scene::InspectPicked { window, node: protocol::scene::CONTENT })
        })
    }

    /// The window an inspector method names: window `window`, or app `app`'s
    /// newest, or with neither, the frontmost (`active` is its frame).
    fn pick_window(
        &self,
        window: Option<u64>,
        app: Option<&str>,
        active: Option<NodeId>,
    ) -> Result<u64, BusError> {
        match (window, app) {
            (Some(w), _) => self.apps.frame_of(w).map(|_| w),
            (None, Some(app)) => {
                self.apps.windows().filter(|&w| self.apps.window_owner(w).as_deref() == Some(app)).max()
            }
            (None, None) => active.and_then(|f| self.apps.window_of(f)),
        }
        .ok_or_else(|| BusError { code: "not_found".into(), message: "no such window".into() })
    }

    /// If the app just replaced the focused text widget's text, move the caret
    /// to fit it.
    fn catch_up_focus(&mut self) {
        let Some(node) = self.focus else { return };
        if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea)) {
            return;
        }
        let shown = self.text_value(node);
        if self.edits.get(&node).is_some_and(|e| e.text() != shown) {
            self.edit(node, |_| None);
        }
    }

    /// Fetch the documents behind any newly created bound text fields, and the
    /// blobs behind new images.
    fn load_bound(&mut self, created: &[NodeId]) {
        for &node in created {
            if self.kind(node) == Some(NodeKind::Image)
                && let Some(hash) = self.prop(node, "blob").and_then(Value::as_str).map(str::to_owned)
            {
                // (Decoded again bigger if this node needs it: see size_images.)
                if let Some((w, h)) = self.want_blob(node, hash) {
                    self.set(node, json!({"_iw": w, "_ih": h, "_px": true}));
                }
                continue;
            }
            if self.kind(node) == Some(NodeKind::Shader) {
                for key in ["blob", "backdrop"] {
                    if let Some(hash) = self.prop(node, key).and_then(Value::as_str).map(str::to_owned) {
                        self.want_blob(node, hash);
                    }
                }
                continue;
            }
            if self.kind(node) == Some(NodeKind::Terminal) {
                self.attach_terminal(node);
                continue;
            }
            if self.kind(node) == Some(NodeKind::Surface) {
                self.new_surface(node);
                continue;
            }
            if !matches!(self.kind(node), Some(NodeKind::TextField | NodeKind::TextArea)) {
                continue;
            }
            let Some(doc) = self.prop(node, "bind").and_then(|b| b.get("doc")).and_then(Value::as_str) else {
                continue;
            };
            let mut params = json!({"id": doc});
            self.act_for(node, &mut params);
            self.request(Some(Pending::Bind(node)), "db", "get", params);
        }
    }

    /// Blob `hash`, for node `node`: its natural size if it's decoded and the
    /// node's app may see it; otherwise fetched as the app (unless it already is).
    fn want_blob(&mut self, node: NodeId, hash: String) -> Option<(u32, u32)> {
        // Only well-formed hashes go to dbd (and into log lines).
        if !is_blob_hash(&hash) {
            log::warn!(
                "a node names {:?}, which isn't a blob hash",
                hash.chars().take(16).collect::<String>()
            );
            return None;
        }
        let who = self.apps.app_of(node).map(str::to_owned);
        let key = (who.clone(), hash.clone());
        self.uses += 1;
        let cached = self.images.get_mut(&hash).and_then(|c| {
            c.used = self.uses;
            c.image.is_some().then_some(c.natural)
        });
        match cached {
            Some(size) if self.blob_ok.contains(&key) => return Some(size),
            // Not yet checked for this app, or not loaded yet: fetch as the app.
            _ if self.fetching.insert(key) => self.outbox.push(Out::FetchBlob { hash, app: who }),
            _ => {}
        }
        None
    }

    /// Whether node `id` shows blob `hash`: an image's `blob`, or a shader's
    /// `blob` or `backdrop`.
    fn shows_blob(&self, id: NodeId, hash: &str) -> bool {
        self.blobs_of(id).any(|b| b == hash)
    }

    /// The blobs node `id` shows (see [`Desktop::shows_blob`]).
    fn blobs_of(&self, id: NodeId) -> impl Iterator<Item = &str> {
        let keys: &[&str] = match self.kind(id) {
            Some(NodeKind::Image) => &["blob"],
            Some(NodeKind::Shader) => &["blob", "backdrop"],
            _ => &[],
        };
        keys.iter().filter_map(move |k| self.prop(id, k).and_then(Value::as_str))
    }

    // --- Surfaces ----------------------------------------------------------------

    /// Note new surface node `node`'s session; it's attached once it has a size.
    fn new_surface(&mut self, node: NodeId) {
        let text = |s: &Self, k: &str| s.prop(node, k).and_then(Value::as_str).map(str::to_owned);
        let (Some(service), Some(session)) = (text(self, "service"), text(self, "id")) else {
            log::warn!("surface: a surface node needs `service` and `id`");
            return;
        };
        // Only system services claim names, and each checks the session is the
        // app's; still, keep names to what a service could be called.
        if service.is_empty()
            || service.len() > 64
            || !service.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        {
            log::warn!("surface: {service:?} isn't a service name");
            return;
        }
        let owner = self.apps.owner_of(node);
        self.surfaces.insert(node, surface::View::new(service, session, owner));
    }

    /// Attach each surface once laid out, and tell its service when its size in
    /// screen pixels changes.
    fn size_surfaces(&mut self) {
        let nodes: Vec<NodeId> = self.surfaces.keys().copied().collect();
        let rects = self.scene.screen_rects();
        for node in nodes {
            let Some(&(rect, _)) = rects.get(&node) else { continue };
            // Nothing to draw into yet (a window still opening, a collapsed pane).
            if rect.w < 1.0 || rect.h < 1.0 {
                continue;
            }
            let size = surface::pixels(rect.w, rect.h, self.pixel_scale);
            let view = self.surfaces.get_mut(&node).expect("listed");
            if view.asked == Some(size) {
                continue;
            }
            let first = view.asked.is_none();
            view.asked = Some(size);
            let mut params =
                view.params(json!({"width": size.0, "height": size.1, "scale": self.pixel_scale}));
            if self.dmabuf {
                params["dmabuf"] = json!(true);
            }
            let service = view.service.clone();
            if first {
                self.outbox.push(Out::AttachSurface { node, service, params });
            } else {
                self.request(None, &service, protocol::surface::method::RESIZE, params);
            }
        }
    }

    /// A part of surface node `node`'s attachment: new buffers, or a frame to show.
    fn surface_part(&mut self, node: NodeId, part: Value, fds: Vec<std::os::fd::OwnedFd>) {
        let Some(view) = self.surfaces.get_mut(&node) else { return };
        match view.take(part, fds) {
            Ok(surface::Got::Buffers) => {}
            Ok(surface::Got::Frame { image, buffer, seq }) => {
                let (w, h) = (image.width, image.height);
                let key = format!("surface:{node}:{seq}");
                let old = view.key.replace(key.clone());
                let params = view.params(json!({"buffer": buffer, "seq": seq}));
                let service = view.service.clone();
                // Copied out: the service may draw into it again.
                self.request(None, &service, protocol::surface::method::RELEASE, params);
                if let Some(old) = old {
                    self.images.remove(&old);
                }
                self.uses += 1;
                self.images.insert(key.clone(), Cached::frame(Some(image), None, (w, h), self.uses));
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_frame": key, "_iw": w, "_ih": h}));
                }
            }
            Ok(surface::Got::Shared { shared, buffer, seq }) => {
                let (w, h) = (shared.width, shared.height);
                let key = format!("surface:{node}:{seq}");
                let old = view.key.replace(key.clone());
                // Shown in place: the one shown before goes back once this frame
                // has been drawn and the GPU is done with it.
                if let Some((b, s)) = view.shown.replace((buffer, seq)) {
                    self.replaced.push((node, b, s));
                }
                if let Some(old) = old {
                    self.images.remove(&old);
                }
                self.uses += 1;
                self.images.insert(key.clone(), Cached::frame(None, Some(shared), (w, h), self.uses));
                if self.scene.node(node).is_some() {
                    self.set(node, json!({"_frame": key, "_iw": w, "_ih": h}));
                }
            }
            Err(e) => log::warn!("surface: {} sent {e}", view.service),
        }
    }

    /// Send `event` to surface node `node`'s service, if it is a surface.
    fn surface_input(&mut self, node: NodeId, event: protocol::surface::SurfaceInput) {
        let Some(view) = self.surfaces.get(&node) else { return };
        let Ok(event) = serde_json::to_value(event) else { return };
        let params = view.params(json!({"event": event}));
        let service = view.service.clone();
        self.request(None, &service, protocol::surface::method::INPUT, params);
    }

    /// Where the pointer is on surface node `node`, in its pixels.
    fn surface_point(&self, node: NodeId) -> Option<(f32, f32)> {
        let rect = self.scene.screen_rects().get(&node)?.0;
        let (x, y) = self.seat.cursor();
        Some(((x - rect.x) * self.pixel_scale, (y - rect.y) * self.pixel_scale))
    }

    /// The surface under the pointer, in the topmost window there.
    fn surface_under(&mut self) -> Option<NodeId> {
        let (x, y) = self.seat.cursor();
        let window = self.wm.window_at(&self.scene, x, y)?;
        let root = self.dialog_in(window).unwrap_or(window);
        match self.widget_at(root, x, y) {
            Some((id, NodeKind::Surface, _)) if self.surfaces.contains_key(&id) => Some(id),
            _ => None,
        }
    }

    fn surface_button(&mut self, node: NodeId, pressed: bool) {
        let Some((x, y)) = self.surface_point(node) else { return };
        let button = protocol::surface::Button::Left;
        self.surface_input(node, protocol::surface::SurfaceInput::Button { x, y, button, pressed });
    }

    /// The pointer moved: tell the surface it's over (or the one being pressed).
    fn surface_motion(&mut self) {
        let Some(node) = self.surface_press.or_else(|| self.surface_under()) else { return };
        let Some((x, y)) = self.surface_point(node) else { return };
        self.surface_input(node, protocol::surface::SurfaceInput::Move { x, y });
    }

    /// Scroll the surface under the pointer, if there is one there.
    fn surface_wheel(&mut self, dx: f32, dy: f32) -> bool {
        let Some(node) = self.surface_under() else { return false };
        let Some((x, y)) = self.surface_point(node) else { return false };
        // Our positive dy moves content up (toward the top of a page); the web's
        // positive deltaY goes down the page.
        let (dx, dy) = (-dx * self.pixel_scale, -dy * self.pixel_scale);
        self.surface_input(node, protocol::surface::SurfaceInput::Wheel { x, y, dx, dy });
        true
    }

    /// A key typed into focused surface node `node`: down, then up (the
    /// backends report presses only).
    fn surface_key(&mut self, node: NodeId, key: Key, mods: Mods) {
        let (key, mods) = (surface::key_name(key), surface::mods(mods));
        for pressed in [true, false] {
            let event = protocol::surface::SurfaceInput::Key { key: key.clone(), pressed, mods };
            self.surface_input(node, event);
        }
    }

    // --- Terminals ---------------------------------------------------------------

    /// Attach new terminal node `node` to the pty session it names, as its app
    /// (or as the tool's connection an app in development runs on).
    fn attach_terminal(&mut self, node: NodeId) {
        let Some(session) = self.prop(node, "pty").and_then(Value::as_str).map(str::to_owned) else { return };
        let font = self.font_of(node);
        let cell = self.layout.cell(&font);
        self.set(node, json!({"_cell": [cell.0, cell.1]}));
        let view = terminal::View::new(session, self.apps.owner_of(node));
        let params = view.params(json!({}));
        self.terms.insert(node, view);
        self.outbox.push(Out::Attach { node, params });
    }

    fn screen_frame(&mut self, node: NodeId, frame: Value) {
        let Ok(frame) = serde_json::from_value::<protocol::pty::ScreenFrame>(frame) else { return };
        let Some(view) = self.terms.get_mut(&node) else { return };
        view.apply(frame);
        let props = view.props();
        if self.scene.node(node).is_some() {
            self.set(node, props);
        }
    }

    /// Tell each terminal's session how many cells now fit, if that changed.
    fn size_terminals(&mut self) {
        let nodes: Vec<NodeId> = self.terms.keys().copied().collect();
        let rects = self.scene.screen_rects();
        for node in nodes {
            let Some(&(rect, _)) = rects.get(&node) else { continue };
            let cell = self.prop(node, "_cell").and_then(Value::as_array).map(|c| {
                let n = |i: usize| c.get(i).and_then(Value::as_f64).unwrap_or(8.0) as f32;
                (n(0), n(1))
            });
            let fits = terminal::fit(rect.w, rect.h, cell.unwrap_or((8.0, 18.0)));
            let view = self.terms.get_mut(&node).expect("listed");
            if view.asked != Some(fits) {
                view.asked = Some(fits);
                let params = view.params(json!({"cols": fits.0, "rows": fits.1}));
                self.request(None, "pty", "resize", params);
            }
        }
    }

    /// Key `key` typed into terminal node `node`: bytes for its shell, or a paste
    /// (Command+V, or Ctrl+Shift+V, since Ctrl+V is the shell's).
    fn terminal_key(&mut self, node: NodeId, key: Key, mods: Mods) {
        let Some(view) = self.terms.get(&node) else { return };
        let paste = key == Key::Char('v') || key == Key::Char('V');
        let data = if paste && (mods.logo || (mods.ctrl && mods.shift)) {
            view.paste(&self.clipboard.text)
        } else if mods.logo {
            return; // Command shortcuts aren't the shell's
        } else {
            match terminal::key_bytes(key, mods, view.app_cursor) {
                Some(d) => d,
                None => return,
            }
        };
        if data.is_empty() {
            return;
        }
        let params = view.params(json!({"data": data}));
        self.request(None, "pty", "write", params);
    }

    /// A part of the live query following bound field `node`'s document.
    fn doc_changed(&mut self, node: NodeId, event: Value) {
        use protocol::db::{Doc, WatchEvent};
        let (doc, as_of): (Option<Doc>, _) = match serde_json::from_value::<WatchEvent>(event) {
            Ok(WatchEvent::Initial { docs, as_of, .. }) => (docs.into_iter().next(), as_of),
            Ok(WatchEvent::Diff { added, changed, as_of, .. }) => {
                (added.into_iter().chain(changed).next(), as_of)
            }
            // Deleted: leave the text as it was, to type into or copy from.
            Err(_) => (None, None),
        };
        let Some(doc) = doc else { return };
        let Some(path) = self.prop(node, "bind").and_then(|b| b.get("path")).and_then(Value::as_str) else {
            return;
        };
        let mut at = None::<&Value>;
        for (i, key) in path.split('.').enumerate() {
            at = if i == 0 { doc.data.get(key) } else { at.and_then(|v| v.get(key)) };
        }
        let text = at.and_then(Value::as_str).unwrap_or_default().to_owned();
        let Some(f) = self.follows.get_mut(&node) else { return };
        if f.current(as_of) {
            f.held = None;
            self.take_bound_text(node, &text);
        } else if f.held.as_ref().is_none_or(|(_, held)| as_of >= *held) {
            // Held until the edits are answered and a part as new as them comes.
            // One older than the field's own edits is replaced by the part their
            // writes bring, which is newer.
            f.held = Some((text, as_of));
        }
    }

    /// Show `text`, which bound field `node`'s document now holds, if it isn't
    /// what's shown already (an echo of the field's own edits is), keeping the
    /// caret and selection where they were, and tell the app.
    fn take_bound_text(&mut self, node: NodeId, text: &str) {
        if self.scene.node(node).is_none() || self.text_value(node) == text {
            return;
        }
        self.set(node, json!({"_value": text}));
        if let Some(e) = self.edits.get_mut(&node) {
            e.follow(text);
        }
        self.apps.reported(node, json!(text));
        self.event(node, "change", json!(text));
        if self.focus == Some(node) {
            self.show_caret(node);
        }
    }

    /// Read bound field `node`'s document again, to show what it really holds.
    fn resync(&mut self, node: NodeId) {
        let Some(doc) = self.prop(node, "bind").and_then(|b| b.get("doc")).and_then(Value::as_str) else {
            return;
        };
        let mut params = json!({"id": doc});
        self.act_for(node, &mut params);
        self.request(Some(Pending::Resync(node)), "db", "get", params);
    }

    /// The text at bound field `node`'s path in `doc`, a document as `db get`
    /// answers it.
    fn bound_text_in(&self, node: NodeId, doc: &Value) -> String {
        let path =
            self.prop(node, "bind").and_then(|b| b.get("path")).and_then(Value::as_str).unwrap_or_default();
        let mut at = doc.get("data");
        for key in path.split('.') {
            at = at.and_then(|v| v.get(key));
        }
        at.and_then(Value::as_str).unwrap_or_default().to_owned()
    }

    /// If an app owns `node`, ask `db` to treat the request as that app's: the
    /// compositor reads and writes documents for an app only as the app may.
    fn act_for(&self, node: NodeId, params: &mut Value) {
        if let (Some(app), Some(p)) = (self.apps.app_of(node), params.as_object_mut()) {
            p.insert("as".into(), json!(app));
        }
    }

    /// A new grant table: keep it if it's newer, and forget which blobs the apps
    /// whose grants changed were allowed (their images check again).
    fn take_grants(&mut self, table: GrantsResult) {
        if table.version < self.grants_version {
            return;
        }
        self.grants_version = table.version;
        let new = protocol::perm::by_app(&table.grants);
        let old = std::mem::replace(&mut self.grants, new);
        let changed = |app: &String| old.get(app) != self.grants.get(app);
        self.blob_ok.retain(|(app, _)| !app.as_ref().is_some_and(changed));
        // Images of those apps go blank until checked again.
        let recheck: Vec<NodeId> = self
            .scene
            .ids()
            .filter(|&id| {
                matches!(self.kind(id), Some(NodeKind::Image | NodeKind::Shader))
                    && self.apps.app_of(id).is_some_and(|a| old.get(a) != self.grants.get(a))
            })
            .collect();
        for &id in &recheck {
            self.set(id, json!({"_iw": 0, "_ih": 0, "_px": Value::Null}));
        }
        self.load_bound(&recheck);
    }

    // --- Permission prompts ------------------------------------------------------

    /// Show the first waiting prompt, or take the layer down if none is.
    fn show_prompt(&mut self) {
        self.scene.apply(SceneOp::Destroy { id: prompt::PROMPT });
        self.shown_prompt = None;
        let Some(ask) = self.prompts.front() else { return };
        let text = match ask {
            Ask::Perm { params, .. } => prompt::Text::app(params),
            Ask::Viewer { address, .. } => prompt::Text::viewer(address),
            // session turns the power off on a device (Linux), not on a Mac.
            Ask::ShutDown => prompt::Text::shut_down(cfg!(target_os = "linux")),
        };
        let (w, h) = self.seat.bounds();
        let (ops, shown) = prompt::ops(&text, w, h, self.allow_focused);
        self.close_menu();
        self.drag = None;
        self.wm.pointer_up();
        self.scene.apply_all(ops);
        self.shown_prompt = Some(shown);
        self.restack();
    }

    /// Answer the shown prompt and move on to the next.
    fn answer_prompt(&mut self, choice: prompt::Choice) {
        let Some(ask) = self.prompts.pop_front() else { return };
        let allow = choice == prompt::Choice::Allow;
        match ask {
            Ask::Perm { id, params } => {
                log::info!(
                    "prompt: the user {} {}",
                    if allow { "allowed" } else { "turned down" },
                    params.app
                );
                self.outbox.push(Out::Respond { id, result: Ok(json!({"allow": allow})) });
            }
            Ask::Viewer { id, .. } => self.sharing.answer(id, allow, Instant::now(), &mut self.outbox),
            Ask::ShutDown if allow => {
                log::info!("desktop: shutting down, from the Apps menu");
                self.request(
                    None,
                    protocol::session::SERVICE,
                    protocol::session::method::SHUTDOWN,
                    Value::Null,
                );
            }
            Ask::ShutDown => {}
        }
        self.allow_focused = false;
        self.show_prompt();
    }

    /// Queue a prompt, showing it if nothing else is up.
    fn ask(&mut self, ask: Ask) {
        self.prompts.push_back(ask);
        if self.prompts.len() == 1 {
            self.show_prompt();
        }
    }

    /// Take back the prompts `which` picks, unanswered; if one was showing, show
    /// the next.
    fn withdraw_prompt(&mut self, which: impl Fn(&Ask) -> bool) {
        let first = self.prompts.front().is_some_and(&which);
        self.prompts.retain(|a| !which(a));
        if first {
            self.allow_focused = false;
            self.show_prompt();
        }
    }

    /// Input while a prompt is up: it goes to the prompt alone.
    fn prompt_input(&mut self, input: Input) -> Effect {
        match input {
            // The pointer moves (no window drag is going on), but nothing under the
            // prompt hears it.
            Input::Motion { .. } | Input::MotionTo { .. } => {
                self.seat.handle(input, &mut self.scene, &mut self.wm)
            }
            Input::Button { pressed: true } => {
                let (x, y) = self.seat.cursor();
                if let Some(choice) = self.shown_prompt.and_then(|s| s.hit(x, y)) {
                    self.answer_prompt(choice);
                }
                Effect::default()
            }
            Input::Key { key, .. } => {
                match key {
                    Key::Escape => self.answer_prompt(prompt::Choice::Deny),
                    Key::Tab | Key::Left | Key::Right => {
                        self.allow_focused = !self.allow_focused;
                        self.show_prompt();
                    }
                    Key::Enter | Key::Char(' ') => {
                        let choice =
                            if self.allow_focused { prompt::Choice::Allow } else { prompt::Choice::Deny };
                        self.answer_prompt(choice);
                    }
                    _ => {}
                }
                Effect::default()
            }
            Input::Button { pressed: false }
            | Input::Secondary { .. }
            | Input::Scroll { .. }
            | Input::Shortcut(_)
            | Input::Modifiers(_) // handled before the prompt
            | Input::Media(_) => Effect::default(),
        }
    }

    /// Blob `hash` arrived for `app`: show the pixels if they're cached already
    /// (and big enough), or else read its size from its header, so its image
    /// nodes lay out at it with their placeholders, and decode it next frame
    /// ([`Desktop::take_decoded`]) at the size they're laid out at.
    fn blob_loaded(&mut self, hash: String, app: Option<String>, result: Result<Vec<u8>, String>) {
        self.fetching.remove(&(app.clone(), hash.clone()));
        // A failed fetch (db refused this app) never falls back to pixels cached
        // for someone else; a good one reuses them rather than decoding again.
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(e) => {
                log::warn!("image {}: {e}", hash.get(..12).unwrap_or(&hash));
                return;
            }
        };
        let need = self.image_need(&hash);
        if let Some(c) = self.images.get(&hash)
            && let Some(image) = c.image.clone()
        {
            let covers = c.covers(need);
            let (natural, can_grow) = (c.natural, c.can_grow);
            let ready = crate::decode::Ready {
                hash: hash.clone(),
                image,
                natural,
                can_grow,
                apps: vec![app.clone()],
            };
            self.show_images(vec![ready]);
            if covers {
                return;
            }
        } else {
            let (w, h) = match crate::image::natural_size(&bytes) {
                Ok(size) => size,
                Err(e) => {
                    log::warn!("image {}: {e}", hash.get(..12).unwrap_or(&hash));
                    return;
                }
            };
            for id in self.image_nodes(&hash, std::slice::from_ref(&app)) {
                self.set(id, json!({"_iw": w, "_ih": h}));
            }
        }
        self.arrived.push((hash, app, bytes));
    }

    /// The image nodes showing blob `hash` for any of `apps`.
    fn image_nodes(&self, hash: &str, apps: &[Option<String>]) -> Vec<NodeId> {
        self.scene
            .ids()
            .filter(|&id| {
                self.kind(id) == Some(NodeKind::Image)
                    && self.prop(id, "blob").and_then(Value::as_str) == Some(hash)
                    && apps.iter().any(|a| a.as_deref() == self.apps.app_of(id))
            })
            .collect()
    }

    /// The pixels blob `hash` needs to look sharp in every image node showing it,
    /// as laid out, in screen pixels; `None` if none is laid out yet.
    fn image_need(&self, hash: &str) -> Option<(u32, u32)> {
        self.scene
            .ids()
            .filter(|&id| self.shows_blob(id, hash))
            .filter_map(|id| {
                let r = self.scene.layout_rect(id).filter(|r| r.w >= 1.0 && r.h >= 1.0)?;
                if self.kind(id) == Some(NodeKind::Shader) {
                    // Stretched over the node.
                    let s = self.pixel_scale;
                    return Some(((r.w * s).ceil() as u32, (r.h * s).ceil() as u32));
                }
                let p = &self.scene.node(id)?.props;
                let natural = (crate::scene::num(p, "_iw", 0.0), crate::scene::num(p, "_ih", 0.0));
                let s = self.pixel_scale;
                Some(crate::draw::shown_size(r.w * s, r.h * s, natural, crate::draw::Fit::of(p)))
            })
            .reduce(|a, b| (a.0.max(b.0), a.1.max(b.1)))
    }

    /// Image nodes laid out bigger than their pixels look sharp at, where the
    /// blob could decode bigger (a JPEG decoded scaled down): fetch it again,
    /// to decode at the new size. The smaller pixels show meanwhile. A blob is
    /// only ever decoded again bigger, never smaller, so one shown at two sizes
    /// keeps the bigger.
    fn size_images(&mut self) {
        let grow: Vec<(String, Option<String>)> = self
            .images
            .iter()
            .filter(|(_, c)| c.can_grow && c.image.is_some())
            .map(|(hash, _)| hash.clone())
            .filter(|hash| !self.decodes.has(hash) && !self.arrived.iter().any(|a| a.0 == *hash))
            .filter(|hash| !self.images[hash].covers(self.image_need(hash)))
            .filter_map(|hash| {
                // As the app of a node showing it, which may read it.
                let node = self.scene.ids().find(|&id| {
                    self.shows_blob(id, &hash)
                        && self.blob_ok.contains(&(self.apps.app_of(id).map(str::to_owned), hash.clone()))
                })?;
                Some((hash, self.apps.app_of(node).map(str::to_owned)))
            })
            .collect();
        for (hash, app) in grow {
            if self.fetching.insert((app.clone(), hash.clone())) {
                self.outbox.push(Out::FetchBlob { hash, app });
            }
        }
    }

    /// Start decoding the blobs that arrived, each for the size its image nodes
    /// are laid out at now (unless none shows it any more).
    fn start_arrived(&mut self) {
        if self.arrived.is_empty() {
            return;
        }
        let shown = self.image_blobs();
        for (hash, app, bytes) in std::mem::take(&mut self.arrived) {
            if shown.contains(&hash) {
                let need = self.image_need(&hash);
                self.decodes.start(&hash, app, bytes, need);
            }
        }
    }

    /// Show what the decoding workers have finished, as much as one frame should
    /// upload ([`Desktop::set_upload_budget`]); cancel the decodes of blobs no
    /// image node shows any more.
    fn take_decoded(&mut self) {
        if !self.decoding_images() {
            return;
        }
        self.start_arrived();
        self.decodes.poll();
        let shown = self.image_blobs();
        self.decodes.retain(|hash| shown.contains(hash));
        let ready = self.decodes.take(self.upload_budget.0, self.upload_budget.1);
        self.show_images(ready);
    }

    /// Decode images on `n` worker threads rather than the default for this
    /// machine's cores. Only before the first image is decoded (the workers start
    /// then); returns whether it took.
    pub fn set_decode_threads(&mut self, n: usize) -> bool {
        self.decodes.set_threads(n)
    }

    /// Show at most `bytes` of newly decoded pixels a frame (always at least one
    /// image), and at most `count` images: what the renderer uploads in a frame.
    pub fn set_upload_budget(&mut self, bytes: usize, count: usize) {
        self.upload_budget = (bytes, count.max(1));
    }

    /// Bytes of decoded pixels the image cache holds (surfaces' frames, kept in
    /// dma-bufs, aren't counted).
    pub fn decoded_image_bytes(&self) -> usize {
        self.images.values().filter_map(|c| c.image.as_ref()).map(|i| i.rgba.len()).sum()
    }

    /// Whether images are still being decoded or waiting to be shown.
    pub fn decoding_images(&self) -> bool {
        self.decodes.busy() || !self.arrived.is_empty()
    }

    /// Wait up to `timeout` for every image being decoded, and show them all at
    /// once, for tools and tests that want a settled screen. Returns whether
    /// they all finished.
    pub fn finish_decoding(&mut self, timeout: Duration) -> bool {
        self.relayout();
        self.start_arrived();
        let done = self.decodes.wait(timeout);
        let shown = self.image_blobs();
        self.decodes.retain(|hash| shown.contains(hash));
        let ready = self.decodes.take_all();
        self.show_images(ready);
        done
    }

    /// The blobs image nodes name.
    fn image_blobs(&self) -> std::collections::HashSet<String> {
        self.scene.ids().flat_map(|id| self.blobs_of(id).map(str::to_owned).collect::<Vec<_>>()).collect()
    }

    /// Cache decoded images, and show them in every image node showing each, of
    /// the apps it was fetched for.
    fn show_images(&mut self, ready: Vec<crate::decode::Ready>) {
        if ready.is_empty() {
            return;
        }
        let mut by_hash = HashMap::new();
        for r in ready {
            self.uses += 1;
            for app in &r.apps {
                self.blob_ok.insert((app.clone(), r.hash.clone()));
            }
            by_hash.insert(r.hash.clone(), (r.natural, r.apps));
            let cached = Cached {
                image: Some(r.image),
                shared: None,
                used: self.uses,
                natural: r.natural,
                can_grow: r.can_grow,
            };
            // Decoded again bigger: drawn again with the new pixels, though no
            // node changed.
            if self.images.insert(r.hash, cached).is_some() {
                self.scene.mark_dirty();
            }
        }
        let nodes: Vec<(NodeId, (u32, u32))> = self
            .scene
            .ids()
            .filter(|&id| self.kind(id) == Some(NodeKind::Image))
            .filter_map(|id| {
                let (size, apps) = by_hash.get(self.prop(id, "blob").and_then(Value::as_str)?)?;
                let app = self.apps.app_of(id);
                apps.iter().any(|a| a.as_deref() == app).then_some((id, *size))
            })
            .collect();
        for (id, (w, h)) in nodes {
            self.set(id, json!({"_iw": w, "_ih": h, "_px": true}));
        }
        // Shader nodes take their pictures as they're drawn.
        if self.scene.ids().any(|id| self.kind(id) == Some(NodeKind::Shader)) {
            self.scene.mark_dirty();
        }
        self.evict_images();
    }

    /// Drop the least recently wanted images no node shows, while those take
    /// more than [`IMAGE_CACHE_BYTES`].
    fn evict_images(&mut self) {
        let shown: std::collections::HashSet<String> = self
            .image_blobs()
            .into_iter()
            // Surfaces' frames, shown though no image node names them.
            .chain(self.surfaces.values().filter_map(|v| v.key.clone()))
            .collect();
        let size = |c: &Cached| c.image.as_ref().map_or(0, |i| i.rgba.len());
        let mut idle: Vec<(u64, String, usize)> = self
            .images
            .iter()
            .filter(|(h, _)| !shown.contains(*h))
            .map(|(h, c)| (c.used, h.clone(), size(c)))
            .collect();
        let mut total: usize = idle.iter().map(|i| i.2).sum();
        idle.sort();
        for (_, hash, bytes) in idle {
            if total <= IMAGE_CACHE_BYTES {
                break;
            }
            self.images.remove(&hash);
            self.blob_ok.retain(|(_, h)| *h != hash);
            total -= bytes;
        }
    }

    fn reply(&mut self, token: u64, result: Result<Value, BusError>) {
        let Some(pending) = self.pending.remove(&token) else {
            if let Err(e) = result {
                log::warn!("a compositor request failed: {}: {}", e.code, e.message);
            }
            return;
        };
        match (pending, result) {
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
                let mut apps: Vec<(String, String)> = docs
                    .iter()
                    .filter_map(|d| {
                        let data = d.get("data")?;
                        Some((data.get("name")?.as_str()?.to_owned(), data.get("id")?.as_str()?.to_owned()))
                    })
                    .collect();
                apps.sort();
                let rect = match at {
                    Some((x, y)) => Rect { x, y, w: 200.0, h: 0.0 },
                    None => {
                        let at = shell::launcher_rect(&self.scene);
                        Rect { x: at.x, y: at.y + at.h + 4.0, w: 200.0, h: 0.0 }
                    }
                };
                let (mut labels, mut values): (Vec<String>, Vec<String>) = apps.into_iter().unzip();
                // Last, after the apps: put the display to sleep, or shut down.
                labels.extend(["Sleep".into(), "Shut Down".into()]);
                values.extend([SLEEP_ITEM.into(), SHUT_DOWN_ITEM.into()]);
                self.open_menu(labels, values, 0, rect, MenuFor::Launcher);
            }
            (_, Err(e)) => log::warn!("a compositor request failed: {}: {}", e.code, e.message),
        }
    }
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
mod tests {
    use super::*;
    use crate::demo;
    use protocol::WindowEvent;

    fn app() -> Option<Sender> {
        Some(Sender::App { app: "org.example.test".into(), conn: 3 })
    }

    /// A desktop with the shell and no demo windows, measuring with the bundled font.
    fn desk() -> Desktop {
        let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
        d.scene.apply_all(demo::build(1280.0, 800.0, 0));
        d.set_screen(1280.0, 800.0);
        d
    }

    fn request(id: u64, method: &str, params: Value, stream: bool) -> Call {
        Call::Request { id, from: app(), method: method.into(), params, stream }
    }

    /// Open a window for request `request` and commit `ops` to it. Returns its id.
    fn open(d: &mut Desktop, request_id: u64, ops: Value) -> u64 {
        let out = d.call(request(
            request_id,
            "open_window",
            json!({"title": "Test", "width": 400, "height": 300}),
            true,
        ));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!()
        };
        let out = d.call(request(request_id + 1000, "commit", json!({"window": window, "ops": ops}), false));
        // Answered; events from laying out what it made (a list's rows) may follow.
        assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
        // Already open, as most tests want: window_animations tests the animation.
        let frame = d.apps.frame_of(window).unwrap();
        d.scene.end_window_animation(frame);
        window
    }

    /// The app's id for scene node `global` (tests name nodes by app id).
    fn global(d: &Desktop, window: u64, app_id: NodeId) -> NodeId {
        let frame = d.apps.frame_of(window).unwrap();
        d.scene
            .paint_order(frame)
            .into_iter()
            .map(|(id, ..)| id)
            .find(|&id| {
                d.apps
                    .event(id, "x", None)
                    .is_some_and(|r| matches!(r.event, WindowEvent::Event { node, .. } if node == app_id))
            })
            .unwrap_or_else(|| panic!("no node {app_id}"))
    }

    fn center(d: &mut Desktop, node: NodeId) -> (f32, f32) {
        d.relayout();
        let (r, _) = d.scene.screen_rects()[&node];
        (r.x + r.w / 2.0, r.y + r.h / 2.0)
    }

    fn click(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
        let mut out = d.input(Input::MotionTo { x, y }).1;
        out.extend(d.input(Input::Button { pressed: true }).1);
        out.extend(d.input(Input::Button { pressed: false }).1);
        out
    }

    fn key(d: &mut Desktop, key: Key) -> Vec<Out> {
        d.input(Input::Key { key, mods: Mods::default() }).1
    }

    fn typed(d: &mut Desktop, s: &str) -> Vec<Out> {
        s.chars().flat_map(|c| key(d, Key::Char(c))).collect()
    }

    /// The (node, event, value) of every window event in `out`.
    fn events(out: &[Out]) -> Vec<(NodeId, String, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Part { data, .. } => match serde_json::from_value(data.clone()).ok()? {
                    WindowEvent::Event { node, event, value } => {
                        Some((node, event, value.unwrap_or(Value::Null)))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }

    fn prop(d: &Desktop, node: NodeId, key: &str) -> Value {
        d.scene.node(node).unwrap().props.get(key).cloned().unwrap_or(Value::Null)
    }

    fn widgets() -> Value {
        json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12, "gap": 10}},
            {"op": "create", "id": 3, "type": "checkbox", "props": {"label": "Wi-Fi"}},
            {"op": "create", "id": 4, "type": "toggle", "props": {"label": "Dark", "checked": true}},
            {"op": "create", "id": 5, "type": "slider", "props": {"min": 0, "max": 10, "step": 1, "value": 2, "w": 200}},
            {"op": "create", "id": 6, "type": "select", "props": {"options": ["A", "B", "C"], "value": "A"}},
            {"op": "create", "id": 7, "type": "text_field", "props": {"placeholder": "Name"}},
            {"op": "create", "id": 8, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "insert", "parent": 2, "child": 5, "index": 2},
            {"op": "insert", "parent": 2, "child": 6, "index": 3},
            {"op": "insert", "parent": 2, "child": 7, "index": 4},
            {"op": "insert", "parent": 2, "child": 8, "index": 5},
            {"op": "listen", "id": 8, "events": ["click"]}
        ])
    }

    #[test]
    fn phases_count_the_work_of_getting_frames_ready() {
        let mut d = desk();
        open(&mut d, 7, widgets());
        d.draw_list();
        let p = d.take_phases();
        assert!(p.styles.runs >= 1 && p.styles.nodes > 0, "{p:?}");
        assert!(p.layout.runs >= 1 && p.layout.nodes >= 7, "the window's stack and widgets: {p:?}");
        assert_eq!(p.draw_list.runs, 1);
        assert!(p.draw_list.nodes > 0, "items drawn");
        // Nothing changed: the frame is drawn from the styles and layout it had.
        d.draw_list();
        let p = d.take_phases();
        assert_eq!((p.styles.runs, p.layout.runs, p.draw_list.runs), (0, 0, 1), "{p:?}");
        // Taking them starts again.
        assert_eq!(d.take_phases(), crate::stats::Phases::default());
    }

    fn commit(d: &mut Desktop, request_id: u64, window: u64, ops: Value) {
        let out = d.call(request(request_id, "commit", json!({"window": window, "ops": ops}), false));
        assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
    }

    /// Each node's rectangle and clip on screen, and each scroll view's content size.
    type Placed = (HashMap<NodeId, (Rect, Rect)>, Vec<(NodeId, (f32, f32))>);

    /// Where everything is on screen, and how far each scroll view scrolls.
    fn placed(d: &Desktop) -> Placed {
        let mut content: Vec<_> =
            d.scene.ids().filter_map(|id| Some((id, d.scene.scroll_content(id)?))).collect();
        content.sort_by_key(|(id, _)| *id);
        (d.scene.screen_rects(), content)
    }

    /// Lay out what changed, then everything from scratch, and check nothing moved:
    /// laying out only the trees a change touches gives what laying out all would.
    fn same_as_from_scratch(d: &mut Desktop, after: &str) {
        d.relayout();
        let (rects, content) = placed(d);
        d.scene.relayout_all();
        d.relayout();
        let (fresh, fresh_content) = placed(d);
        let mut moved: Vec<_> = fresh
            .iter()
            .filter(|(id, r)| rects.get(id) != Some(r))
            .map(|(id, r)| (*id, d.kind(*id), rects.get(id).copied(), Some(*r)))
            .collect();
        let gone = rects.iter().filter(|(id, _)| !fresh.contains_key(id));
        moved.extend(gone.map(|(&id, &r)| (id, d.kind(id), Some(r), None)));
        assert!(moved.is_empty(), "after {after}, laid out from scratch, these moved (was, now): {moved:#?}");
        assert_eq!(content, fresh_content, "scroll extents, after {after}");
    }

    /// Let windows finish sliding into place.
    fn settle(d: &mut Desktop) {
        d.tick(Instant::now() + Duration::from_secs(5));
    }

    #[test]
    fn resizing_a_window_lays_out_that_window_alone() {
        let mut d = desk();
        let a = open(&mut d, 7, widgets());
        let b = open(&mut d, 8, widgets());
        settle(&mut d);
        d.draw_list();
        d.take_phases();
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        let b_before: Vec<_> = d.scene.paint_order(fb);
        d.apps.resize(&mut d.scene, a, 520, 380);
        d.draw_list();
        let laid = d.scene.last_laid().to_vec();
        assert!(!laid.is_empty());
        assert!(laid.iter().all(|&id| d.scene.is_within(id, fa)), "only window a's nodes: {laid:?}");
        assert_eq!(d.take_phases().layout.nodes, laid.len());
        assert_eq!(d.scene.paint_order(fb), b_before, "window b is where it was");
        same_as_from_scratch(&mut d, "a resize");
        // A visual change, such as moving a window, lays out nothing.
        d.take_phases();
        d.scene.apply(SceneOp::Set { id: fb, props: json!({"x": 300}).as_object().unwrap().clone() });
        d.draw_list();
        assert_eq!(d.take_phases().layout.runs, 0);
    }

    #[test]
    fn incremental_layout_matches_laying_out_from_scratch() {
        let mut d = desk();
        let a = open(&mut d, 7, widgets());
        let b = open(&mut d, 8, widgets());
        settle(&mut d);
        same_as_from_scratch(&mut d, "opening two windows");
        commit(
            &mut d,
            20,
            a,
            json!([{"op": "set", "id": 8, "props": {"label": "A much longer label than before"}}]),
        );
        same_as_from_scratch(&mut d, "a label grows");
        // The window's stack, a layout root, hidden and shown again.
        commit(&mut d, 21, a, json!([{"op": "set", "id": 2, "props": {"hidden": true}}]));
        same_as_from_scratch(&mut d, "hiding a root");
        commit(&mut d, 22, a, json!([{"op": "set", "id": 2, "props": {"hidden": false}}]));
        same_as_from_scratch(&mut d, "showing it again");
        // Out of its stack, onto the content area, where its own props place it.
        commit(
            &mut d,
            23,
            a,
            json!([
                {"op": "remove", "parent": 2, "child": 8},
                {"op": "set", "id": 8, "props": {"x": 10, "y": 10}},
                {"op": "insert", "parent": 1, "child": 8, "index": 1}
            ]),
        );
        same_as_from_scratch(&mut d, "moving a button out of its stack");
        commit(&mut d, 24, a, json!([{"op": "destroy", "id": 4}]));
        same_as_from_scratch(&mut d, "destroying a toggle");
        // A list with rows, whose width follows the window's.
        commit(
            &mut d,
            25,
            b,
            json!([
                {"op": "create", "id": 20, "type": "vlist", "props": {"count": 3, "row_height": 24}},
                {"op": "insert", "parent": 2, "child": 20, "index": 0},
                {"op": "create", "id": 21, "type": "hstack", "props": {"index": 0}},
                {"op": "create", "id": 22, "type": "label", "props": {"text": "row", "w": "fill"}},
                {"op": "insert", "parent": 21, "child": 22, "index": 0},
                {"op": "insert", "parent": 20, "child": 21, "index": 0}
            ]),
        );
        same_as_from_scratch(&mut d, "adding a list");
        d.apps.resize(&mut d.scene, b, 600, 420);
        same_as_from_scratch(&mut d, "widening the list's window");
        commit(&mut d, 26, b, json!([{"op": "set", "id": 2, "props": {"padding": 40}}]));
        same_as_from_scratch(&mut d, "padding the list's stack");
        // A list beside a label in a row: the label growing narrows the list, though
        // nothing over the list changed, and its rows must follow.
        commit(
            &mut d,
            27,
            b,
            json!([
                {"op": "create", "id": 30, "type": "hstack", "props": {"w": "fill"}},
                {"op": "create", "id": 31, "type": "label", "props": {"text": "short"}},
                {"op": "create", "id": 32, "type": "vlist", "props": {"count": 1, "row_height": 24, "grow": 1, "h": 60}},
                {"op": "create", "id": 33, "type": "hstack", "props": {"index": 0}},
                {"op": "create", "id": 34, "type": "label", "props": {"text": "row", "w": "fill"}},
                {"op": "insert", "parent": 2, "child": 30, "index": 0},
                {"op": "insert", "parent": 30, "child": 31, "index": 0},
                {"op": "insert", "parent": 30, "child": 32, "index": 1},
                {"op": "insert", "parent": 33, "child": 34, "index": 0},
                {"op": "insert", "parent": 32, "child": 33, "index": 0}
            ]),
        );
        same_as_from_scratch(&mut d, "adding a list beside a label");
        commit(
            &mut d,
            28,
            b,
            json!([{"op": "set", "id": 31, "props": {"text": "a label much, much longer than it was"}}]),
        );
        same_as_from_scratch(&mut d, "the label beside a list growing");
        d.scene.set_dark(!d.scene.dark());
        same_as_from_scratch(&mut d, "a theme switch");
    }

    /// `kept`'s rectangles and clips put where `fresh`'s are when they're within a
    /// thousandth of a pixel: a kept layer is drawn at (0, 0) and moved, which can
    /// round its fractions differently from drawing it in place.
    fn snapped(kept: &crate::scene::Layer, fresh: &crate::scene::Layer) -> crate::scene::Layer {
        let snap = |k: &mut Rect, f: &Rect| {
            let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
            if close(k.x, f.x) && close(k.y, f.y) && close(k.w, f.w) && close(k.h, f.h) {
                *k = *f;
            }
        };
        let mut out = kept.clone();
        for (k, f) in out.quads.iter_mut().zip(&fresh.quads) {
            snap(&mut k.rect, &f.rect);
            snap(&mut k.clip, &f.clip);
        }
        for (k, f) in out.texts.iter_mut().zip(&fresh.texts) {
            snap(&mut k.rect, &f.rect);
            snap(&mut k.clip, &f.clip);
        }
        for (k, f) in out.images.iter_mut().zip(&fresh.images) {
            snap(&mut k.rect, &f.rect);
            snap(&mut k.clip, &f.clip);
        }
        out
    }

    /// Make the draw list, keeping the layers nothing changed in, then draw it all
    /// from scratch, each layer in place, and check they're the same. Returns how many items the first
    /// drew again.
    fn drawn_as_from_scratch(d: &mut Desktop, after: &str) -> usize {
        d.take_phases();
        let kept = d.draw_list();
        let drawn = d.take_phases().draw_list.nodes;
        let fresh = d.scene.draw_list_from_scratch();
        let keys = |l: &crate::scene::DrawList| l.layers.iter().map(|l| l.key).collect::<Vec<_>>();
        assert_eq!(keys(&kept), keys(&fresh), "after {after}, the layers");
        for (k, f) in kept.layers.iter().zip(&fresh.layers) {
            assert_eq!(&snapped(k, f), f, "after {after}, drawn from scratch, layer {:?} differs", f.key);
        }
        drawn
    }

    #[test]
    fn kept_layers_match_drawing_from_scratch() {
        let mut d = desk();
        let mut clock = Instant::now();
        let mut tick = |d: &mut Desktop, ms: u64| {
            clock += Duration::from_millis(ms);
            d.tick(clock);
        };
        let a = open(&mut d, 7, widgets());
        let b = open(&mut d, 8, widgets());
        // Windows slide into place (`open` ends their fading and growing in; that's
        // started again below): halfway, then there.
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "windows sliding in");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "opening two windows");
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        // A window fading and growing in, as a new one does from its first frame.
        d.scene.animate_window(fa, crate::winanim::open(false));
        tick(&mut d, 16);
        drawn_as_from_scratch(&mut d, "a window starting to open");
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "the window growing in");
        assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the window open");
        let set = |d: &mut Desktop, id: NodeId, props: Value| {
            d.scene.apply(SceneOp::Set { id, props: props.as_object().unwrap().clone() });
        };
        set(&mut d, fa, json!({"x": 100.3, "y": 77.7}));
        assert_eq!(drawn_as_from_scratch(&mut d, "moving a window"), 0, "a move draws nothing again");
        commit(
            &mut d,
            20,
            a,
            json!([{"op": "set", "id": 8, "props": {"label": "A much longer label than before"}}]),
        );
        drawn_as_from_scratch(&mut d, "a label grows");
        commit(&mut d, 21, a, json!([{"op": "set", "id": 2, "props": {"hidden": true}}]));
        drawn_as_from_scratch(&mut d, "hiding a stack");
        commit(&mut d, 22, a, json!([{"op": "set", "id": 2, "props": {"hidden": false}}]));
        drawn_as_from_scratch(&mut d, "showing it again");
        commit(
            &mut d,
            23,
            a,
            json!([
                {"op": "remove", "parent": 2, "child": 8},
                {"op": "set", "id": 8, "props": {"x": 10, "y": 10}},
                {"op": "insert", "parent": 1, "child": 8, "index": 1}
            ]),
        );
        drawn_as_from_scratch(&mut d, "moving a button out of its stack");
        commit(&mut d, 24, a, json!([{"op": "destroy", "id": 4}]));
        drawn_as_from_scratch(&mut d, "destroying a toggle");
        // A hover fades the button's colours: partway, then done.
        let button = global(&d, b, 8);
        set(&mut d, button, json!({"_hover": true}));
        drawn_as_from_scratch(&mut d, "hovering a button");
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "the hover fading in");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the hover faded in");
        // A colour fading in that nothing set: the desktop started it.
        commit(
            &mut d,
            26,
            b,
            json!([
                {"op": "create", "id": 50, "type": "rect", "props": {"w": 40, "h": 20, "color": "#336699"}},
                {"op": "insert", "parent": 1, "child": 50, "index": 0}
            ]),
        );
        drawn_as_from_scratch(&mut d, "a rect");
        let rect = global(&d, b, 50);
        let clear = crate::anim::Val::Color(crate::scene::Rgba([0x33, 0x66, 0x99, 0]));
        d.scene.animate_from(rect, "color", clear, crate::anim::STATE_FADE, crate::anim::Ease::Out);
        drawn_as_from_scratch(&mut d, "a fade starting");
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "the fade going on");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the fade done");
        // A root child that draws something itself, coloured and placed.
        d.scene.apply_all([
            SceneOp::Create {
                id: 9000,
                kind: NodeKind::Rect,
                props: props(json!({"x": 5, "y": 600, "w": 50, "h": 50, "color": "#ff0000"})),
            },
            SceneOp::Insert { parent: crate::scene::ROOT, child: 9000, index: usize::MAX },
        ]);
        drawn_as_from_scratch(&mut d, "a rect on the root");
        set(&mut d, 9000, json!({"x": 9, "color": "#00ff00"}));
        drawn_as_from_scratch(&mut d, "recolouring and moving it");
        set(&mut d, 9000, json!({"y": 610.5}));
        assert_eq!(drawn_as_from_scratch(&mut d, "moving it"), 0);
        // Raising and resizing.
        d.scene.raise(fa);
        drawn_as_from_scratch(&mut d, "raising a window");
        d.apps.resize(&mut d.scene, b, 600, 420);
        drawn_as_from_scratch(&mut d, "resizing a window");
        // A dialog starts a layer of its own; moving its window moves both.
        commit(
            &mut d,
            25,
            a,
            json!([
                {"op": "create", "id": 40, "type": "dialog", "props": {"w": 200}},
                {"op": "create", "id": 41, "type": "label", "props": {"text": "Sure?"}},
                {"op": "insert", "parent": 40, "child": 41, "index": 0},
                {"op": "insert", "parent": 1, "child": 40, "index": 9}
            ]),
        );
        drawn_as_from_scratch(&mut d, "a dialog");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the title bars' fades ending");
        set(&mut d, fa, json!({"x": 240, "y": 31.5}));
        assert_eq!(drawn_as_from_scratch(&mut d, "moving the dialog's window"), 0);
        // A node moved from one window to the other.
        let (stack_a, checkbox_b) = (global(&d, a, 2), global(&d, b, 3));
        d.scene.apply(SceneOp::Insert { parent: stack_a, child: checkbox_b, index: 0 });
        drawn_as_from_scratch(&mut d, "moving a checkbox between windows");
        // Taken out of its window and kept aside.
        commit(&mut d, 27, b, json!([{"op": "remove", "parent": 2, "child": 5}]));
        drawn_as_from_scratch(&mut d, "taking a slider out");
        // A system sheet edit restyles everything at once, with no fade.
        let edits = crate::style::Sheet::parse("button { color: #ff00ff }").strict().unwrap();
        d.scene.set_system_edits(Some(std::sync::Arc::new(edits)));
        drawn_as_from_scratch(&mut d, "editing the system sheet");
        // The theme fading over: partway, then done; then shadows off.
        d.scene.set_dark(!d.scene.dark());
        tick(&mut d, 100);
        drawn_as_from_scratch(&mut d, "the theme fading over");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "a theme switch");
        d.scene.set_shadows(false);
        drawn_as_from_scratch(&mut d, "shadows off");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the fades ending");
        set(&mut d, fb, json!({"x": 20, "y": 40}));
        assert_eq!(drawn_as_from_scratch(&mut d, "moving the other window"), 0);
        // Minimizing: the window's ghost shrinks into the top bar; restoring grows
        // it back out. Each halfway, then done.
        d.minimize(fb);
        drawn_as_from_scratch(&mut d, "minimizing a window");
        tick(&mut d, 16);
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "the window shrinking away");
        assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the window minimized");
        d.restore(fb);
        drawn_as_from_scratch(&mut d, "restoring it");
        tick(&mut d, 16);
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "the window growing back");
        assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the window restored");
        // Closing: its ghost fades and shrinks away.
        d.call(Call::Cancel { id: 7 });
        drawn_as_from_scratch(&mut d, "closing a window");
        tick(&mut d, 16);
        tick(&mut d, 60);
        drawn_as_from_scratch(&mut d, "the window fading away");
        assert!(d.draw_list().layers.iter().any(|l| l.effect.is_some()), "an effect on screen");
        tick(&mut d, 5000);
        drawn_as_from_scratch(&mut d, "the window gone");
        assert!(d.apps.frame_of(a).is_none(), "closed");
        d.scene.apply(SceneOp::Destroy { id: fb });
        drawn_as_from_scratch(&mut d, "a window destroyed");
    }

    /// Compute every style from scratch, and check each is what computing only what
    /// changed gave.
    fn styles_as_from_scratch(d: &mut Desktop, after: &str) {
        let incremental = d.scene.styles();
        d.scene.restyle_all();
        let fresh = d.scene.styles();
        let mut wrong: Vec<(NodeId, Option<NodeKind>)> = fresh
            .iter()
            .filter(|(id, s)| !incremental.get(id).is_some_and(|i| i.same(s)))
            .map(|(id, _)| (*id, d.kind(*id)))
            .collect();
        wrong.extend(incremental.keys().filter(|id| !fresh.contains_key(id)).map(|&id| (id, d.kind(id))));
        assert!(wrong.is_empty(), "after {after}, styled from scratch, these differ: {wrong:?}");
    }

    #[test]
    fn incremental_styles_match_styling_from_scratch() {
        let mut d = desk();
        let css = "vstack.warn { color: #ff0000; font-size: 18px } \
                   button:hover { color: #00ff00 } \
                   checkbox:checked { accent-color: #0000ff }";
        let out = d.call(request(7, "open_window", json!({"title": "Styled", "style": css}), true));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let WindowEvent::Opened { window: w, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!()
        };
        commit(&mut d, 8, w, widgets());
        let plain = open(&mut d, 9, widgets());
        styles_as_from_scratch(&mut d, "opening two windows");
        // A class on a stack: what's in it inherits the colour and size.
        commit(&mut d, 20, w, json!([{"op": "set", "id": 2, "props": {"class": "warn"}}]));
        styles_as_from_scratch(&mut d, "a class on the stack");
        commit(&mut d, 21, w, json!([{"op": "set", "id": 3, "props": {"checked": true}}]));
        styles_as_from_scratch(&mut d, "checking a checkbox");
        let set = |d: &mut Desktop, id: NodeId, props: Value| {
            d.scene.apply(SceneOp::Set { id, props: props.as_object().unwrap().clone() });
        };
        let button = global(&d, w, 8);
        set(&mut d, button, json!({"_hover": true}));
        styles_as_from_scratch(&mut d, "hovering a button");
        set(&mut d, button, json!({"_hover": null}));
        styles_as_from_scratch(&mut d, "the pointer leaving it");
        // Out of the stack: no longer inherits from it.
        commit(
            &mut d,
            22,
            w,
            json!([
                {"op": "remove", "parent": 2, "child": 3},
                {"op": "insert", "parent": 1, "child": 3, "index": 1}
            ]),
        );
        styles_as_from_scratch(&mut d, "moving a checkbox out of the stack");
        // Taken out and kept aside: it has no style while it's in no tree.
        commit(&mut d, 23, w, json!([{"op": "remove", "parent": 2, "child": 4}]));
        styles_as_from_scratch(&mut d, "taking a toggle out");
        commit(&mut d, 24, w, json!([{"op": "insert", "parent": 2, "child": 4, "index": 0}]));
        styles_as_from_scratch(&mut d, "putting it back");
        commit(&mut d, 25, w, json!([{"op": "set", "id": 2, "props": {"class": ""}}]));
        styles_as_from_scratch(&mut d, "the class taken off");
        commit(&mut d, 26, plain, json!([{"op": "destroy", "id": 2}]));
        styles_as_from_scratch(&mut d, "destroying a stack");
        d.scene.set_dark(!d.scene.dark());
        styles_as_from_scratch(&mut d, "a theme switch");
    }

    #[test]
    fn moving_a_window_styles_nothing_and_a_hover_styles_little() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        settle(&mut d);
        d.draw_list();
        let total = d.take_phases().styles.nodes;
        let frame = d.apps.frame_of(w).unwrap();
        d.scene.apply(SceneOp::Set {
            id: frame,
            props: json!({"x": 200, "y": 120}).as_object().unwrap().clone(),
        });
        d.draw_list();
        assert_eq!(d.take_phases().styles.runs, 0, "a move changes no style");
        let button = global(&d, w, 8);
        let at = center(&mut d, button);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        d.draw_list();
        let p = d.take_phases();
        assert!(p.styles.runs >= 1, "the button is hovered: {p:?}");
        assert!(p.styles.nodes <= 4, "the button, not all {total}: {p:?}");
    }

    #[test]
    fn checkboxes_toggles_sliders_and_selects_change_and_tell_the_app() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let (cb, tg, sl, se) = (global(&d, w, 3), global(&d, w, 4), global(&d, w, 5), global(&d, w, 6));

        let at = center(&mut d, cb);
        assert_eq!(events(&click(&mut d, at)), [(3, "change".into(), json!(true))]);
        assert_eq!(prop(&d, cb, "checked"), true);
        let at = center(&mut d, tg);
        assert_eq!(events(&click(&mut d, at)), [(4, "change".into(), json!(false))]);

        // A press three quarters along the slider's track.
        d.relayout();
        let (r, _) = d.scene.screen_rects()[&sl];
        let x = r.x + 8.0 + (r.w - 16.0) * 0.75;
        let out = click(&mut d, (x, r.y + r.h / 2.0));
        assert_eq!(events(&out).last().unwrap().2, json!(8.0), "0..10 in steps of 1, rounded");
        assert_eq!(events(&key(&mut d, Key::Right)), [(5, "change".into(), json!(9.0))]);
        key(&mut d, Key::Right);
        assert!(events(&key(&mut d, Key::Right)).is_empty(), "already at the maximum");

        // The select opens a menu; choosing from it changes the value.
        let at = center(&mut d, se);
        click(&mut d, at);
        assert!(d.scene.node(MENU).is_some());
        let list = d.draw_list();
        let c = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node > MENU && t.text == "C").unwrap();
        let out = click(&mut d, (c.rect.x + 4.0, c.rect.y + 4.0));
        assert_eq!(events(&out), [(6, "change".into(), json!("C"))]);
        assert!(d.scene.node(MENU).is_none(), "closed");
        // And from the keyboard: focus is on the select now.
        assert_eq!(events(&key(&mut d, Key::Up)), [(6, "change".into(), json!("B"))]);
    }

    #[test]
    fn a_dragged_slider_follows_the_pointer_not_the_apps_late_answers() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let sl = global(&d, w, 5);
        d.relayout();
        let (r, _) = d.scene.screen_rects()[&sl];
        let along = |t: f32| (r.x + 8.0 + (r.w - 16.0) * t, r.y + r.h / 2.0);
        let set_value = |d: &mut Desktop, v: f64| {
            let ops = json!([{"op": "set", "id": 5, "props": {"value": v}}]);
            d.call(request(50, "commit", json!({"window": w, "ops": ops}), false));
        };

        // Press at 2 and drag to 8: the app is still answering the press (2).
        press_at(&mut d, along(0.2));
        let out = move_to(&mut d, along(0.8));
        assert_eq!(events(&out).last().unwrap().2, json!(8.0));
        set_value(&mut d, 2.0);
        assert_eq!(prop(&d, sl, "value"), json!(8.0), "the knob stays under the pointer");

        // Let go: the app's values apply again.
        d.input(Input::Button { pressed: false });
        set_value(&mut d, 5.0);
        assert_eq!(prop(&d, sl, "value"), json!(5.0), "after the drag the app sets it");
    }

    #[test]
    fn menus_offer_actions_and_report_the_one_chosen() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
                {"op": "create", "id": 3, "type": "menu", "props": {"label": "File", "options": ["New", "Open", "Close"]}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0}
            ]),
        );
        let m = global(&d, w, 3);
        let at = center(&mut d, m);
        assert!(events(&click(&mut d, at)).is_empty(), "opening says nothing yet");
        let list = d.draw_list();
        let item =
            list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node > MENU && t.text == "Open").unwrap();
        let out = click(&mut d, (item.rect.x + 4.0, item.rect.y + 4.0));
        assert_eq!(events(&out), [(3, "choose".into(), json!("Open"))]);
        assert!(d.scene.node(MENU).is_none(), "closed");
        assert_eq!(prop(&d, m, "label"), "File", "a menu keeps its label");
        assert!(prop(&d, m, "value").is_null(), "and has no value");
        // From the keyboard: Enter opens it, Down moves, Enter chooses.
        key(&mut d, Key::Enter);
        assert!(d.scene.node(MENU).is_some());
        key(&mut d, Key::Down);
        key(&mut d, Key::Down);
        assert_eq!(events(&key(&mut d, Key::Enter)), [(3, "choose".into(), json!("Close"))]);
    }

    #[test]
    fn menus_are_as_wide_as_their_longest_option() {
        let mut d = desk();
        let long = "Remove from this playlist, which has a long name";
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
                {"op": "create", "id": 3, "type": "menu", "props": {"label": "⋯", "w": 40, "options": ["Play", long]}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0}
            ]),
        );
        let m = global(&d, w, 3);
        let at = center(&mut d, m);
        click(&mut d, at);
        let menu = d.menu.as_ref().expect("open").rect;
        let list = d.draw_list();
        let text =
            list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node > MENU && t.text == long).unwrap();
        let font = crate::draw::text_font(
            &d.scene.style(ROOT),
            &Props::from_iter([("size".to_owned(), json!(MENU_TEXT))]),
        );
        let needed = d.layout.text_width(long, &font);
        assert!(menu.w > 140.0 && text.rect.w >= needed, "{} wide for {needed}", text.rect.w);
        assert!(menu.x >= 0.0 && menu.x + menu.w <= d.seat.bounds().0, "on screen");
    }

    /// A long text area placed by its props (outside a layout container): a click
    /// puts the caret where it lands without scrolling, and Up and Down move by
    /// rows wrapped as they're drawn.
    #[test]
    fn long_text_areas_keep_the_click_and_move_by_drawn_rows() {
        let mut d = desk();
        let para = "the quick brown fox jumps over the lazy dog, again and again and again";
        let text = vec![para; 60].join("\n");
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "text_area", "props": {"x": 10, "y": 10, "w": 300, "h": 200, "value": text}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0}
            ]),
        );
        let area = global(&d, w, 2);
        let at = center(&mut d, area);
        click(&mut d, at);
        let caret = |d: &Desktop| {
            let c = prop(d, area, "_caret");
            (c[0].as_f64().unwrap() as f32, c[1].as_f64().unwrap() as f32, c[2].as_f64().unwrap() as f32)
        };
        let (_, y, row) = caret(&d);
        assert_eq!(
            prop(&d, area, "_scroll").as_f64().unwrap_or(0.0),
            0.0,
            "the click didn't scroll to the end"
        );
        assert!((y - (200.0 / 2.0 - 6.0)).abs() <= row, "the caret is on the row clicked: {y}");
        // From the start, Down goes one drawn row down; Up comes back.
        d.input(Input::Key { key: Key::Home, mods: Mods { ctrl: true, ..Mods::default() } });
        assert_eq!(caret(&d).1, 0.0);
        key(&mut d, Key::Down);
        let (x, y, _) = caret(&d);
        assert!((y - row).abs() < 1.0, "one row down: {y} (rows are {row})");
        assert!(x < 60.0, "near the row's start: {x}");
        key(&mut d, Key::Up);
        assert_eq!(caret(&d).1, 0.0);
        // Page Down goes most of a view down.
        key(&mut d, Key::PageDown);
        let (_, y, _) = caret(&d);
        assert!(y >= 200.0 - 8.0 - 2.0 * row && y <= 200.0, "about a view down: {y} (rows are {row})");
        // Option-Down: the paragraph's end; Option-Up: its start, then the one before's.
        let alt = Mods { alt: true, ..Mods::default() };
        let at = |d: &Desktop| d.edits[&area].caret();
        let chars: Vec<char> = d.edits[&area].text().chars().collect();
        d.input(Input::Key { key: Key::Down, mods: alt });
        assert_eq!(chars[at(&d)], '\n', "at a paragraph's end");
        d.input(Input::Key { key: Key::Up, mods: alt });
        let start = at(&d);
        assert!(start > 0 && chars[start - 1] == '\n', "at its start");
        d.input(Input::Key { key: Key::Up, mods: alt });
        assert_eq!(at(&d), start - para.chars().count() - 1, "the paragraph before");
    }

    #[test]
    fn text_fields_edit_locally_and_report_changes_and_submit() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let field = global(&d, w, 7);
        let at = center(&mut d, field);
        click(&mut d, at);
        assert_eq!(prop(&d, field, "_focus"), true);
        let out = typed(&mut d, "hello");
        assert_eq!(events(&out).last().unwrap(), &(7, "change".into(), json!("hello")));
        key(&mut d, Key::Backspace);
        assert_eq!(prop(&d, field, "_value"), "hell");
        assert!(prop(&d, field, "_caret").as_array().unwrap()[0].as_f64().unwrap() > 0.0);
        // Select all, copy, then paste twice at the end.
        let primary = Mods { logo: true, ..Mods::default() };
        d.input(Input::Key { key: Key::Char('a'), mods: primary });
        assert_eq!(prop(&d, field, "_sel").as_array().unwrap().len(), 1, "one highlighted run");
        d.input(Input::Key { key: Key::Char('c'), mods: primary });
        assert_eq!(d.clipboard.text, "hell");
        key(&mut d, Key::Right);
        d.input(Input::Key { key: Key::Char('v'), mods: primary });
        assert_eq!(prop(&d, field, "_value"), "hellhell");
        assert_eq!(events(&key(&mut d, Key::Enter)), [(7, "submit".into(), json!("hellhell"))]);
        // Clicking elsewhere takes focus away.
        click(&mut d, (1200.0, 700.0));
        assert_eq!(prop(&d, field, "_focus"), false);
    }

    #[test]
    fn a_dialogs_first_field_shows_its_text_from_the_start() {
        // A hidden dialog's field already holds text. Shown, the dialog focuses the
        // field before it has been laid out; once it has, its text isn't scrolled
        // out of sight (it was: scrolled by its whole width, to keep the caret at
        // the end in view of a field with no width yet).
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "dialog", "props": {"w": 300, "hidden": true}},
            {"op": "create", "id": 3, "type": "hstack", "props": {}},
            {"op": "create", "id": 7, "type": "text_field", "props": {"value": "Rosa <rosa@example.com>", "grow": 1}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 7, "index": 0}
        ]);
        let w = open(&mut d, 7, ops);
        let show = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"hidden": false}}]});
        d.call(request(9, "commit", show, false));
        let field = global(&d, w, 7);
        assert_eq!(prop(&d, field, "_focus"), true, "the dialog focused its field");
        d.draw_list();
        assert_eq!(prop(&d, field, "_scroll_x"), json!(0.0));

        // Longer text than fits scrolls to show the caret at its end, and back to
        // the start when it fits again.
        let long = "x".repeat(200);
        let set = |d: &mut Desktop, v: &str| {
            d.call(request(
                10,
                "commit",
                json!({"window": w, "ops": [{"op": "set", "id": 7, "props": {"value": v}}]}),
                false,
            ));
            d.draw_list();
        };
        set(&mut d, &long);
        d.input(Input::Key { key: Key::End, mods: Mods::default() });
        assert!(prop(&d, field, "_scroll_x").as_f64().unwrap() > 100.0);
        set(&mut d, "short");
        d.input(Input::Key { key: Key::End, mods: Mods::default() });
        assert_eq!(prop(&d, field, "_scroll_x"), json!(0.0));
    }

    #[test]
    fn an_app_can_replace_what_was_typed() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let field = global(&d, w, 7);
        let at = center(&mut d, field);
        click(&mut d, at);
        typed(&mut d, "draft");
        let clear = json!({"window": w, "ops": [{"op": "set", "id": 7, "props": {"value": ""}}]});
        d.call(request(9, "commit", clear, false));
        assert_eq!(prop(&d, field, "_value"), "");
        assert_eq!(prop(&d, field, "_caret")[0], 0.0, "the caret moved back to the start");
        let out = typed(&mut d, "x");
        assert_eq!(events(&out), [(7, "change".into(), json!("x"))], "editing starts from the app's value");
    }

    #[test]
    fn late_echoes_of_typed_text_dont_undo_typing() {
        // An app that sets the field's value from each change event, as the
        // gallery does. Its answers arrive after the typing.
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let field = global(&d, w, 7);
        let at = center(&mut d, field);
        click(&mut d, at);
        typed(&mut d, "Grace");
        let set = |d: &mut Desktop, v: &str| {
            let ops = json!({"window": w, "ops": [{"op": "set", "id": 7, "props": {"value": v}}]});
            d.call(request(9, "commit", ops, false));
        };
        set(&mut d, "G");
        assert_eq!(prop(&d, field, "_value"), "Grace", "an old echo leaves the typing alone");
        typed(&mut d, "!");
        for v in ["Gr", "Gra", "Grac", "Grace"] {
            set(&mut d, v);
        }
        assert_eq!(prop(&d, field, "_value"), "Grace!");
        assert_eq!(
            events(&typed(&mut d, "?")),
            [(7, "change".into(), json!("Grace!?"))],
            "the caret stayed at the end"
        );
        // A value the field never reported is the app's own, and replaces the text.
        set(&mut d, "Ada");
        assert_eq!(prop(&d, field, "_value"), "Ada");
        // So is clearing it, even after an echo.
        typed(&mut d, "x");
        set(&mut d, "Adax");
        set(&mut d, "");
        assert_eq!(prop(&d, field, "_value"), "");
    }

    #[test]
    fn tab_moves_focus_and_the_keyboard_works_widgets() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let order: Vec<NodeId> = [3, 4, 5, 6, 7, 8].iter().map(|&n| global(&d, w, n)).collect();
        let mut seen = Vec::new();
        for _ in 0..7 {
            key(&mut d, Key::Tab);
            seen.push(d.focus.unwrap());
        }
        assert_eq!(&seen[..6], &order[..], "in order");
        assert_eq!(seen[6], order[0], "and around again");
        assert_eq!(events(&key(&mut d, Key::Char(' '))), [(3, "change".into(), json!(true))]);
        d.input(Input::Key { key: Key::Tab, mods: Mods { shift: true, ..Mods::default() } });
        assert_eq!(d.focus, Some(order[5]), "Shift+Tab goes back");
        assert_eq!(events(&key(&mut d, Key::Enter)), [(8, "click".into(), Value::Null)]);
        assert_eq!(prop(&d, order[5], "_focus"), true);
    }

    #[test]
    fn the_caret_follows_styled_text_as_it_is_typed() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"syntax": "markdown", "w": 380, "h": 200}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let w = open(&mut d, 7, ops);
        let area = global(&d, w, 2);
        let at = center(&mut d, area);
        click(&mut d, at);
        let text = "## Big\na `pier`.";
        for c in text.chars() {
            if c == '\n' {
                key(&mut d, Key::Enter);
            } else {
                key(&mut d, Key::Char(c));
            }
        }
        d.relayout();
        let caret = prop(&d, area, "_caret");
        assert!(caret.is_array(), "the caret shows: {caret:?}, value {:?}", prop(&d, area, "_value"));
        // Where a fresh, styled layout of the same text puts the end.
        let mut fresh = Layout::new(crate::fonts::ui_only());
        let mut scene = Scene::new();
        for o in [
            json!({"op": "create", "id": 5, "type": "text_area", "props": {"syntax": "markdown", "value": text}}),
            json!({"op": "insert", "parent": 0, "child": 5, "index": 0}),
        ] {
            scene.apply(serde_json::from_value(o).unwrap());
        }
        fresh.run(&mut scene);
        let width =
            d.scene.layout_rect(area).or_else(|| d.scene.local_rect(area)).unwrap().w - 2.0 * FIELD_PAD;
        let want = fresh.caret_at(5, text, &d.font_of(area), Some(width), text.chars().count());
        assert_eq!(caret[0].as_f64().unwrap() as f32, want.0, "{caret:?} vs {want:?}");
    }

    #[test]
    fn a_window_grows_to_show_all_of_its_scroll_view_and_the_app_hears_the_size() {
        let mut d = desk();
        let mut ops = vec![
            json!({"op": "create", "id": 2, "type": "vstack", "props": {"padding": 8, "gap": 8}}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
            json!({"op": "create", "id": 3, "type": "label", "props": {"text": "Above"}}),
            json!({"op": "insert", "parent": 2, "child": 3, "index": 0}),
            json!({"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}}),
            json!({"op": "insert", "parent": 2, "child": 4, "index": 1}),
            // A scroll view with a set height inside: growing can't show its rows.
            json!({"op": "create", "id": 5, "type": "scroll", "props": {"height": 40}}),
            json!({"op": "insert", "parent": 4, "child": 5, "index": 0}),
        ];
        for i in 0..40u64 {
            let parent = if i < 5 { 5 } else { 4 };
            ops.push(
                json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
            );
            ops.push(json!({"op": "insert", "parent": parent, "child": 10 + i, "index": i + 1}));
        }
        let w = open(&mut d, 7, Value::Array(ops));
        let outer = global(&d, w, 4);
        d.relayout();
        let content = d.scene.scroll_content(outer).unwrap().1;
        assert!(content > d.scene.layout_rect(outer).unwrap().h, "it scrolls to start with");

        let out = d.fit_window_to_content(w);
        let (_, h) = d.apps.size_of(w).unwrap();
        assert!(h > 300, "taller: {h}");
        assert!(d.scene.layout_rect(outer).unwrap().h >= content, "the whole scroll view shows");
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let event: WindowEvent = serde_json::from_value(data.clone()).unwrap();
        assert_eq!(event, WindowEvent::Resized { width: 400, height: h });
        assert!(d.fit_window_to_content(w).is_empty(), "already fits: no change, no event");
    }

    #[test]
    fn scroll_views_scroll_with_the_wheel_and_coast_after_a_drag() {
        let mut d = desk();
        // Dragging content scrolls it on a touchscreen only.
        d.touch = true;
        let mut ops = vec![
            json!({"op": "create", "id": 2, "type": "scroll", "props": {"padding": 4}}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        ];
        for i in 0..40u64 {
            ops.push(
                json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
            );
            ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
        }
        let w = open(&mut d, 7, Value::Array(ops));
        let scroll = d.scene.parent(global(&d, w, 10)).unwrap();
        d.relayout();
        let content = prop(&d, scroll, "_content").as_f64().unwrap();
        assert!(content > 300.0, "40 rows: {content}");
        let at = center(&mut d, scroll);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
        assert_eq!(prop(&d, scroll, "_scroll"), 100.0);
        d.input(Input::Scroll { dx: 0.0, dy: -500.0 });
        assert_eq!(prop(&d, scroll, "_scroll"), 0.0, "clamped at the top");

        // Drag up quickly and let go: it keeps moving, slowing, then stops.
        d.input(Input::Button { pressed: true });
        for step in 1..=4 {
            d.input(Input::MotionTo { x: at.0, y: at.1 - 10.0 * step as f32 });
        }
        d.input(Input::Button { pressed: false });
        let after_drag = prop(&d, scroll, "_scroll").as_f64().unwrap();
        assert_eq!(after_drag, 40.0);
        let t0 = Instant::now();
        d.tick(t0);
        let mut t = t0;
        let mut moving = true;
        for _ in 0..200 {
            t += Duration::from_millis(16);
            moving = d.tick(t);
            if !moving {
                break;
            }
        }
        assert!(!moving, "it comes to rest");
        assert!(prop(&d, scroll, "_scroll").as_f64().unwrap() > after_drag + 20.0, "it coasted on");
    }

    #[test]
    fn virtual_lists_report_their_visible_rows() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 2, "type": "vlist", "props": {"count": 100, "row_height": 20, "h": 100}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]);
        let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        // The commit's own answer carries the rows to make.
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let first = events(&out);
        assert_eq!(first, [(2, "range".into(), json!([0, 4]))]);
        let vlist = global(&d, window, 2);
        let at = center(&mut d, vlist);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        let out = d.input(Input::Scroll { dx: 0.0, dy: 210.0 }).1;
        assert_eq!(events(&out), [(2, "range".into(), json!([10, 15]))]);
    }

    #[test]
    fn the_reverse_scroll_setting_turns_the_wheel_around() {
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        let r = list_rect(&mut d, list);
        d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
        let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
        d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
        assert_eq!(scrolled(&d), 100.0);
        d.call(Call::ReverseScroll { on: true });
        d.input(Input::Scroll { dx: 0.0, dy: 60.0 });
        assert_eq!(scrolled(&d), 40.0, "the same way down now scrolls up");
        d.call(Call::ReverseScroll { on: false });
        d.input(Input::Scroll { dx: 0.0, dy: 60.0 });
        assert_eq!(scrolled(&d), 100.0);
    }

    #[test]
    fn a_list_of_pages_scrolls_to_a_row_asked_for_by_keys_and_over_its_pages() {
        // A document's pages: a list the keyboard scrolls, with no selection,
        // whose rows show surfaces that take no input of their own.
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 2, "type": "vlist",
             "props": {"count": 10, "row_height": 200, "h": 300, "scroll_keys": true}},
            {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0}},
            {"op": "create", "id": 5, "type": "surface",
             "props": {"service": "web", "id": "doc/1", "w": 150, "h": 190, "input": false}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 0},
            {"op": "insert", "parent": 4, "child": 5, "index": 0}
        ]);
        let out = d.call(request(7, "open_window", json!({"title": "Reader"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let (list, page) = (global(&d, window, 2), global(&d, window, 5));
        let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
        let inputs = |out: &[Out]| {
            out.iter()
                .filter(|o| matches!(o, Out::Request { to, method, .. } if to == "web" && method == "input"))
                .count()
        };
        let commit = |d: &mut Desktop, id: u64, props: Value| {
            let ops = json!([{"op": "set", "id": 2, "props": props}]);
            d.call(request(id, "commit", json!({"window": window, "ops": ops}), false))
        };

        // Asked for row 3: it's at the top, and the app hears which rows show.
        let out = commit(&mut d, 9, json!({"scroll_to_row": 3}));
        d.relayout();
        assert_eq!(scrolled(&d), 600.0);
        assert_eq!(events(&out), [(2, "range".into(), json!([3, 4]))]);
        assert_eq!(prop(&d, list, "scroll_to_row"), Value::Null, "not kept as a prop");
        // Asked again for the same row, after scrolling away: it goes back.
        commit(&mut d, 10, json!({"scroll_to_row": 0}));
        d.relayout();
        assert_eq!(scrolled(&d), 0.0);
        commit(&mut d, 11, json!({"scroll_to_row": 3}));
        d.relayout();
        assert_eq!(scrolled(&d), 600.0);
        // Past the end, as far as it goes: 10 rows of 200 in a view of 300.
        commit(&mut d, 12, json!({"scroll_to_row": 50}));
        d.relayout();
        assert_eq!(scrolled(&d), 1700.0);
        commit(&mut d, 13, json!({"scroll_to_row": 0}));
        d.relayout();

        // The wheel over a page scrolls the list; the page hears nothing.
        let (r, _) = d.scene.screen_rects()[&page];
        d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 20.0 });
        let out = d.input(Input::Scroll { dx: 0.0, dy: 50.0 }).1;
        assert_eq!(scrolled(&d), 50.0);
        assert_eq!(inputs(&out), 0);
        // A click on a page gives the list the keys, not the page.
        let mut out = d.input(Input::Button { pressed: true }).1;
        out.extend(d.input(Input::Button { pressed: false }).1);
        assert_eq!(inputs(&out), 0, "{out:?}");
        assert_eq!(d.focus, Some(list));
        let key = |d: &mut Desktop, key: Key| {
            d.input(Input::Key { key, mods: Mods::default() });
            prop(d, list, "_scroll").as_f64().unwrap_or(0.0)
        };
        assert_eq!(key(&mut d, Key::PageDown), 350.0, "a view's height");
        assert_eq!(key(&mut d, Key::Down), 390.0);
        assert_eq!(key(&mut d, Key::PageUp), 90.0);
        assert_eq!(key(&mut d, Key::End), 1700.0);
        assert_eq!(key(&mut d, Key::Char(' ')), 1700.0, "no further");
        assert_eq!(key(&mut d, Key::Home), 0.0);
        assert_eq!(key(&mut d, Key::Up), 0.0);
        // Tab reaches the list, never the page.
        let order = d.focusable(d.top_window().unwrap());
        assert!(order.contains(&list) && !order.contains(&page), "{order:?}");
        // The app can give it the keys too.
        d.set_focus(None);
        commit(&mut d, 14, json!({"focus": true}));
        assert_eq!(d.focus, Some(list));
    }

    #[test]
    fn a_shader_draws_the_built_in_effect_it_names_over_its_picture() {
        let mut d = desk();
        let blob = "ab".repeat(32);
        let ops = json!([
            {"op": "create", "id": 2, "type": "shader", "props": {"effect": "invert", "blob": blob, "w": 100, "h": 80}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = d.call(request(7, "open_window", json!({"title": "Lab"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        // The source is fetched as the app.
        assert!(out.iter().any(|o| matches!(o, Out::FetchBlob { hash, .. } if *hash == blob)), "{out:?}");
        let shader = global(&d, window, 2);
        let drawn = |d: &mut Desktop| {
            let list = d.draw_list();
            list.layers.iter().flat_map(|l| &l.images).find(|i| i.node == shader).cloned()
        };
        // It's drawn as a shader item, by its own texture's name.
        let item = drawn(&mut d).expect("drawn");
        assert_eq!(item.blob, format!("shader:{shader}"));
        assert_eq!(item.shader.as_ref().map(|s| s.code), crate::shader::effect("invert"));
        // An effect it doesn't have draws nothing: apps can't send code.
        let set = json!([{"op": "set", "id": 2, "props": {"effect": "fn effect(uv: vec2f) -> vec4f { return vec4f(1.0); }"}}]);
        d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
        assert!(drawn(&mut d).is_none());
    }

    #[test]
    fn a_scrolled_list_that_gets_shorter_scrolls_back_to_show_its_rows() {
        // A search narrowing a long, scrolled list to a few rows: they're at the
        // top, so the list must scroll back up, not stay scrolled past its end.
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {}},
            {"op": "create", "id": 2, "type": "vlist", "props": {"count": 100, "row_height": 20, "h": 100}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]);
        let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let vlist = global(&d, window, 2);
        let at = center(&mut d, vlist);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        d.input(Input::Scroll { dx: 0.0, dy: 600.0 });
        assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(600.0));
        let set = json!([{"op": "set", "id": 2, "props": {"count": 2}}]);
        let out = d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
        assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(0.0), "back at the top");
        assert_eq!(events(&out), [(2, "range".into(), json!([0, 1]))], "the two rows to show");
        // Shorter but still longer than the view: as far down as it goes.
        let set = json!([{"op": "set", "id": 2, "props": {"count": 100}}]);
        d.call(request(10, "commit", json!({"window": window, "ops": set}), false));
        d.input(Input::Scroll { dx: 0.0, dy: 1500.0 });
        let set = json!([{"op": "set", "id": 2, "props": {"count": 20}}]);
        d.call(request(11, "commit", json!({"window": window, "ops": set}), false));
        assert_eq!(prop(&d, vlist, "_scroll").as_f64(), Some(300.0), "20 rows of 20, in a view of 100");
    }

    #[test]
    fn a_virtual_list_whose_count_comes_later_reports_rows_at_once() {
        // An app's list of what it hasn't loaded yet starts empty; the rows to
        // make must follow the count, with no input or other call needed.
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "vlist", "props": {"row_height": 20, "h": 100}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = d.call(request(7, "open_window", json!({"title": "List"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        assert!(
            events(&d.call(request(8, "commit", json!({"window": window, "ops": ops}), false))).is_empty()
        );
        let set = json!([{"op": "set", "id": 2, "props": {"count": 3}}]);
        let out = d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
        assert_eq!(events(&out), [(2, "range".into(), json!([0, 2]))]);
    }

    #[test]
    fn a_virtual_lists_rows_span_the_list() {
        // A list sized only by growing, and a row that is a stack: a spacer that
        // grows pushes the row's last label to the list's right edge.
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"grow": 1}},
                {"op": "create", "id": 3, "type": "vlist", "props": {"count": 1, "row_height": 30, "grow": 1}},
                {"op": "create", "id": 4, "type": "hstack", "props": {"index": 0}},
                {"op": "create", "id": 5, "type": "label", "props": {"text": "Title"}},
                {"op": "create", "id": 6, "type": "label", "props": {"text": "", "grow": 1}},
                {"op": "create", "id": 7, "type": "label", "props": {"text": "3:59"}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 3, "child": 4, "index": 0},
                {"op": "insert", "parent": 4, "child": 5, "index": 0},
                {"op": "insert", "parent": 4, "child": 6, "index": 1},
                {"op": "insert", "parent": 4, "child": 7, "index": 2}
            ]),
        );
        d.relayout();
        let rects = d.scene.screen_rects();
        let (list, row, time) =
            (rects[&global(&d, w, 3)].0, rects[&global(&d, w, 4)].0, rects[&global(&d, w, 7)].0);
        assert!(list.w > 300.0, "{list:?}");
        assert_eq!((row.w, row.h), (list.w, 30.0));
        assert!((time.x + time.w - (list.x + list.w)).abs() < 1.0, "time {time:?} in list {list:?}");
    }

    #[test]
    fn dialogs_block_the_rest_of_their_window_and_escape_cancels() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 12}},
                {"op": "create", "id": 3, "type": "button", "props": {"label": "Behind"}},
                {"op": "create", "id": 4, "type": "dialog", "props": {"w": 200}},
                {"op": "create", "id": 5, "type": "button", "props": {"label": "OK"}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 1, "child": 4, "index": 1},
                {"op": "insert", "parent": 4, "child": 5, "index": 0},
                {"op": "listen", "id": 3, "events": ["click"]},
                {"op": "listen", "id": 5, "events": ["click"]}
            ]),
        );
        let behind = global(&d, w, 3);
        let ok = global(&d, w, 5);
        let at = center(&mut d, behind);
        let got = events(&click(&mut d, at));
        assert!(got.is_empty(), "blocked by the dialog: {got:?} at {at:?}");
        let at = center(&mut d, ok);
        assert_eq!(events(&click(&mut d, at)), [(5, "click".into(), Value::Null)]);
        assert_eq!(events(&key(&mut d, Key::Escape)), [(4, "cancel".into(), Value::Null)]);
    }

    /// A dialog deep in the window's layout, as an app builds one beside its
    /// content: its selects and text fields still take presses.
    #[test]
    fn widgets_in_a_nested_dialog_take_presses() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"grow": 1}},
                {"op": "create", "id": 3, "type": "label", "props": {"text": "Content", "grow": 1}},
                {"op": "create", "id": 4, "type": "dialog", "props": {"w": 300}},
                {"op": "create", "id": 5, "type": "vstack", "props": {}},
                {"op": "create", "id": 6, "type": "hstack", "props": {}},
                {"op": "create", "id": 7, "type": "select", "props": {"options": ["A", "B"], "value": "A"}},
                {"op": "create", "id": 8, "type": "text_field", "props": {}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1},
                {"op": "insert", "parent": 4, "child": 5, "index": 0},
                {"op": "insert", "parent": 5, "child": 6, "index": 0},
                {"op": "insert", "parent": 6, "child": 7, "index": 0},
                {"op": "insert", "parent": 5, "child": 8, "index": 1}
            ]),
        );
        let field = global(&d, w, 8);
        let at = center(&mut d, field);
        click(&mut d, at);
        assert_eq!(d.focus, Some(field), "the text field takes the focus");
        let select = global(&d, w, 7);
        let at = center(&mut d, select);
        click(&mut d, at);
        assert!(d.menu.is_some(), "the select opens");
    }

    #[test]
    fn split_dividers_drag_and_windows_resize_maximize_and_change_workspace() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.5}},
                {"op": "create", "id": 3, "type": "vstack", "props": {}},
                {"op": "create", "id": 4, "type": "vstack", "props": {}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1}
            ]),
        );
        let split = global(&d, w, 2);
        d.relayout();
        let (r, _) = d.scene.screen_rects()[&split];
        let divider = r.x + prop(&d, split, "_divider").as_f64().unwrap() as f32 + DIVIDER / 2.0;
        d.input(Input::MotionTo { x: divider, y: r.y + 50.0 });
        d.input(Input::Button { pressed: true });
        let out = d.input(Input::MotionTo { x: r.x + r.w * 0.25, y: r.y + 50.0 }).1;
        d.input(Input::Button { pressed: false });
        assert_eq!(events(&out), [(2, "change".into(), json!(0.25))]);

        // Resize from the bottom-right corner: the app hears the new size as it
        // changes (at most every LIVE_RESIZE), and nothing more on letting go when
        // it already knows it.
        let frame = d.apps.frame_of(w).unwrap();
        let f = d.scene.local_rect(frame).unwrap();
        let grip = (f.x + f.w - 1.0, f.y + f.h - 1.0);
        d.input(Input::MotionTo { x: grip.0, y: grip.1 });
        d.input(Input::Button { pressed: true });
        let moving = d.input(Input::MotionTo { x: grip.0 + 100.0, y: grip.1 + 50.0 }).1;
        assert_eq!(moving.len(), 1);
        assert!(
            matches!(&moving[0], Out::Part { data, .. } if data["kind"] == "resized" && data["width"] == 500)
        );
        let done = d.input(Input::Button { pressed: false }).1;
        assert!(done.is_empty(), "{done:?}");

        // Ctrl+Alt+Up maximizes the top window.
        let out =
            d.input(Input::Key { key: Key::Up, mods: Mods { ctrl: true, alt: true, ..Mods::default() } }).1;
        assert!(matches!(&out[..], [Out::Part { data, .. }] if data["width"] == 1280));

        // Workspaces: moving the window to 2 hides it; switching shows it.
        let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
        d.input(Input::Key { key: Key::Char('@'), mods: Mods { shift: true, ..ctrl_alt } });
        assert_eq!(prop(&d, frame, "hidden"), true);
        d.input(Input::Key { key: Key::Right, mods: ctrl_alt });
        assert_eq!(d.workspace, 2);
        assert_eq!(prop(&d, frame, "hidden"), false);
        assert_eq!(d.apps.workspace, 2, "new windows open here");
    }

    /// A window with a reorderable list of 20 rows 20 high, 5 showing; rows 0 to 5
    /// are made, each a button (id 100 + row, listened to) and a label. Returns
    /// the window and the list's scene node.
    fn reorderable(d: &mut Desktop) -> (u64, NodeId) {
        // No window rising into place: the rows stay where they're measured.
        d.scene.set_reduce_motion(true);
        let mut ops = vec![
            json!({"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}}),
            json!({"op": "create", "id": 2, "type": "vlist", "props": {"count": 20, "row_height": 20, "h": 100, "reorder": true}}),
            json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
            json!({"op": "insert", "parent": 3, "child": 2, "index": 0}),
        ];
        for i in 0..6u64 {
            ops.extend([
                json!({"op": "create", "id": 10 + i, "type": "hstack", "props": {"index": i}}),
                json!({"op": "create", "id": 100 + i, "type": "button", "props": {"label": format!("Song {i}")}}),
                json!({"op": "create", "id": 200 + i, "type": "label", "props": {"text": "", "grow": 1}}),
                json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}),
                json!({"op": "insert", "parent": 10 + i, "child": 100 + i, "index": 0}),
                json!({"op": "insert", "parent": 10 + i, "child": 200 + i, "index": 1}),
                json!({"op": "listen", "id": 100 + i, "events": ["click"]}),
            ]);
        }
        let w = open(d, 7, Value::Array(ops));
        let list = global(d, w, 2);
        d.relayout();
        (w, list)
    }

    /// The list's rect on screen.
    fn list_rect(d: &mut Desktop, list: NodeId) -> Rect {
        d.relayout();
        d.scene.screen_rects()[&list].0
    }

    /// Where the drop line is, on screen, if it shows.
    fn drop_line(d: &mut Desktop) -> Option<Rect> {
        d.relayout();
        d.scene.screen_rects().get(&(DROP + 2)).map(|r| r.0)
    }

    fn press_at(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
        let mut out = d.input(Input::MotionTo { x, y }).1;
        out.extend(d.input(Input::Button { pressed: true }).1);
        out
    }

    fn move_to(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
        d.input(Input::MotionTo { x, y }).1
    }

    fn reorders(out: &[Out]) -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "reorder").map(|(_, _, v)| v).collect()
    }

    /// A selectable table of 50 songs (rows 0 to 5 made), 20 pixels a row, its
    /// rows a number, a title and a time.
    fn song_table(d: &mut Desktop) -> (u64, NodeId) {
        d.scene.set_reduce_motion(true);
        let columns = json!([
            {"key": "n", "title": "#", "width": 40, "align": "right"},
            {"key": "title", "title": "Title", "width": 120, "grow": 1, "sortable": true},
            {"key": "time", "title": "Time", "width": 60, "align": "right", "sortable": true},
        ]);
        let mut ops = vec![
            json!({"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10}}),
            json!({"op": "create", "id": 2, "type": "vlist", "props": {
                "count": 50, "row_height": 20, "h": 200, "selectable": "multiple", "columns": columns}}),
            json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
            json!({"op": "insert", "parent": 3, "child": 2, "index": 0}),
        ];
        for i in 0..6u64 {
            ops.extend([
                json!({"op": "create", "id": 10 + i, "type": "hstack", "props": {"index": i}}),
                json!({"op": "create", "id": 100 + i, "type": "label", "props": {"text": format!("{}", i + 1), "align": "right"}}),
                json!({"op": "create", "id": 200 + i, "type": "label", "props": {"text": format!("Song {i}"), "truncate": true}}),
                json!({"op": "create", "id": 300 + i, "type": "label", "props": {"text": "3:30", "align": "right"}}),
                json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}),
                json!({"op": "insert", "parent": 10 + i, "child": 100 + i, "index": 0}),
                json!({"op": "insert", "parent": 10 + i, "child": 200 + i, "index": 1}),
                json!({"op": "insert", "parent": 10 + i, "child": 300 + i, "index": 2}),
            ]);
        }
        let w = open(d, 7, Value::Array(ops));
        let list = global(d, w, 2);
        d.relayout();
        (w, list)
    }

    /// The middle of row `i` of a table at `r`, in its title column.
    fn row_at(r: Rect, i: usize) -> (f32, f32) {
        (r.x + 100.0, r.y + table::HEADER + 20.0 * i as f32 + 10.0)
    }

    fn selections(out: &[Out]) -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "selection").map(|(_, _, v)| v).collect()
    }

    fn activations(out: &[Out]) -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "activate").map(|(_, _, v)| v).collect()
    }

    fn with_mods(d: &mut Desktop, mods: Mods, at: (f32, f32)) -> Vec<Out> {
        d.input(Input::Modifiers(mods));
        let out = click(d, at);
        d.input(Input::Modifiers(Mods::default()));
        out
    }

    #[test]
    fn clicks_select_rows_shift_extends_command_toggles_and_a_double_click_activates() {
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        let r = list_rect(&mut d, list);
        assert_eq!(selections(&click(&mut d, row_at(r, 2))), [json!([[2, 2]])]);
        assert_eq!(prop(&d, list, "_focus"), json!(true), "the list takes the focus");
        let shift = Mods { shift: true, ..Mods::default() };
        assert_eq!(selections(&with_mods(&mut d, shift, row_at(r, 4))), [json!([[2, 4]])]);
        let cmd = Mods { logo: true, ..Mods::default() };
        assert_eq!(selections(&with_mods(&mut d, cmd, row_at(r, 0))), [json!([[0, 0], [2, 4]])]);
        assert_eq!(selections(&with_mods(&mut d, cmd, row_at(r, 3))), [json!([[0, 0], [2, 2], [4, 4]])]);
        // A second press on the same row soon after activates it, and leaves
        // the selection as the first press made it.
        assert_eq!(selections(&click(&mut d, row_at(r, 5))), [json!([[5, 5]])]);
        let out = click(&mut d, row_at(r, 5));
        assert_eq!((activations(&out), selections(&out)), (vec![json!(5)], vec![]));
        // Below the last row made, but within the 50: still a row.
        assert_eq!(selections(&click(&mut d, row_at(r, 7))), [json!([[7, 7]])]);
    }

    fn right_click(d: &mut Desktop, (x, y): (f32, f32)) -> Vec<Out> {
        let mut out = d.input(Input::MotionTo { x, y }).1;
        out.extend(d.input(Input::Secondary { pressed: true }).1);
        out.extend(d.input(Input::Secondary { pressed: false }).1);
        out
    }

    fn contexts(out: &[Out]) -> Vec<Value> {
        events(out).into_iter().filter(|(_, e, _)| e == "context").map(|(_, _, v)| v).collect()
    }

    #[test]
    fn a_right_click_opens_the_context_menu_at_the_pointer_and_reports_the_choice() {
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        d.set(list, json!({"context_menu": ["Play next", "Add to Up Next", "Remove"]}));
        let r = list_rect(&mut d, list);
        let at = row_at(r, 1);
        assert!(contexts(&right_click(&mut d, at)).is_empty(), "nothing chosen yet");
        let m = d.menu.as_ref().expect("the menu opens").rect;
        assert_eq!((m.x, m.y), at, "at the pointer");
        // Clicking an item chooses it, telling the list's app.
        let out = click(&mut d, (m.x + 20.0, m.y + 4.0 + 1.5 * ROW));
        assert_eq!(contexts(&out), [json!("Add to Up Next")]);
        assert!(d.menu.is_none());

        // Held, dragged to an item and let go: that chooses too.
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        d.input(Input::Secondary { pressed: true });
        let m = d.menu.as_ref().expect("open").rect;
        d.input(Input::MotionTo { x: m.x + 20.0, y: m.y + 4.0 + 2.5 * ROW });
        let out = d.input(Input::Secondary { pressed: false }).1;
        assert_eq!(contexts(&out), [json!("Remove")]);

        // Escape closes it, choosing nothing; and where there's no menu, none opens.
        right_click(&mut d, at);
        assert!(contexts(&key(&mut d, Key::Escape)).is_empty());
        assert!(d.menu.is_none());
        d.set(list, json!({"context_menu": []}));
        right_click(&mut d, at);
        assert!(d.menu.is_none(), "an empty menu doesn't open");
    }

    #[test]
    fn a_right_click_selects_an_unselected_row_but_keeps_a_selection_it_is_in() {
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        d.set(list, json!({"context_menu": ["Play next"]}));
        let r = list_rect(&mut d, list);
        assert_eq!(selections(&right_click(&mut d, row_at(r, 2))), [json!([[2, 2]])], "selects the row");
        assert!(d.menu.is_some(), "and opens the menu");
        d.close_menu();
        let shift = Mods { shift: true, ..Mods::default() };
        with_mods(&mut d, shift, row_at(r, 4));
        assert!(selections(&right_click(&mut d, row_at(r, 3))).is_empty(), "inside the selection: kept");
        assert_eq!(prop(&d, list, "_selected"), json!([[2, 4]]));
        d.close_menu();
        assert_eq!(
            selections(&right_click(&mut d, row_at(r, 0))),
            [json!([[0, 0]])],
            "outside it: just that row"
        );
    }

    /// A sidebar list (app id 4: five rows of 20, rows 1 and 2 taking drops)
    /// beside a list of songs (app id 2: 50 rows of 20, selectable, drag-out).
    fn sidebar_and_songs(d: &mut Desktop) -> (NodeId, NodeId) {
        d.scene.set_reduce_motion(true);
        let mut ops = vec![
            json!({"op": "create", "id": 3, "type": "hstack", "props": {"padding": 10, "gap": 10}}),
            json!({"op": "create", "id": 4, "type": "vlist", "props": {
                "count": 5, "row_height": 20, "w": 100, "h": 100, "selectable": "single", "drop_rows": [1, 2]}}),
            json!({"op": "create", "id": 2, "type": "vlist", "props": {
                "count": 50, "row_height": 20, "w": 240, "h": 200, "selectable": "multiple", "drag_out": true}}),
            json!({"op": "insert", "parent": 1, "child": 3, "index": 0}),
            json!({"op": "insert", "parent": 3, "child": 4, "index": 0}),
            json!({"op": "insert", "parent": 3, "child": 2, "index": 1}),
        ];
        for i in 0..5u64 {
            ops.push(json!({"op": "create", "id": 20 + i, "type": "label", "props": {"text": format!("List {i}"), "index": i}}));
            ops.push(json!({"op": "insert", "parent": 4, "child": 20 + i, "index": i}));
        }
        for i in 0..6u64 {
            ops.push(json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Song {i}"), "index": i}}));
            ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
        }
        let w = open(d, 7, Value::Array(ops));
        d.relayout();
        (global(d, w, 4), global(d, w, 2))
    }

    /// The middle of row `i` of a list with no header at `r`, 20 pixels a row.
    fn plain_row(r: Rect, i: usize) -> (f32, f32) {
        (r.x + 40.0, r.y + 20.0 * i as f32 + 10.0)
    }

    /// Hold the button at `from`, move to `to` in steps, and let go.
    fn drag(d: &mut Desktop, from: (f32, f32), to: (f32, f32)) -> Vec<Out> {
        let mut out = d.input(Input::MotionTo { x: from.0, y: from.1 }).1;
        out.extend(d.input(Input::Button { pressed: true }).1);
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            out.extend(
                d.input(Input::MotionTo { x: from.0 + (to.0 - from.0) * t, y: from.1 + (to.1 - from.1) * t })
                    .1,
            );
        }
        out.extend(d.input(Input::Button { pressed: false }).1);
        out
    }

    fn drops(out: &[Out]) -> Vec<(NodeId, Value)> {
        events(out).into_iter().filter(|(_, e, _)| e == "drop").map(|(n, _, v)| (n, v)).collect()
    }

    #[test]
    fn a_selection_drags_onto_another_lists_row_and_that_list_hears_the_drop() {
        let mut d = desk();
        let (side, songs) = sidebar_and_songs(&mut d);
        let (b, s) = (list_rect(&mut d, side), list_rect(&mut d, songs));
        click(&mut d, plain_row(s, 1));
        with_mods(&mut d, Mods { shift: true, ..Mods::default() }, plain_row(s, 3));

        // Pressing inside the selection keeps it, so all of it can be dragged.
        d.input(Input::MotionTo { x: plain_row(s, 2).0, y: plain_row(s, 2).1 });
        assert!(selections(&d.input(Input::Button { pressed: true }).1).is_empty());
        assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]));
        let target = plain_row(b, 1);
        for i in 1..=8 {
            let t = i as f32 / 8.0;
            let (x, y) = plain_row(s, 2);
            d.input(Input::MotionTo { x: x + (target.0 - x) * t, y: y + (target.1 - y) * t });
        }
        let outline = d.scene.screen_rects()[&(DROP + 1)].0;
        assert!(outline.contains(target.0, target.1), "the row it would drop on shows: {outline:?}");
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(drops(&out), [(4, json!({"row": 1, "source": 2}))]);
        assert!(reorders(&out).is_empty() && selections(&out).is_empty());
        assert!(d.scene.node(DROP).is_none(), "the outline goes");
        assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]), "the songs stay selected");
        assert_eq!(d.focus, Some(songs), "and their list keeps the focus");
    }

    #[test]
    fn rows_that_take_no_drops_and_escape_drop_nothing() {
        let mut d = desk();
        let (side, songs) = sidebar_and_songs(&mut d);
        let (b, s) = (list_rect(&mut d, side), list_rect(&mut d, songs));
        let out = drag(&mut d, plain_row(s, 0), plain_row(b, 0));
        assert!(drops(&out).is_empty(), "row 0 takes no drops");
        assert!(drops(&drag(&mut d, plain_row(s, 0), plain_row(s, 4))).is_empty(), "nor the list itself");

        d.input(Input::MotionTo { x: plain_row(s, 0).0, y: plain_row(s, 0).1 });
        d.input(Input::Button { pressed: true });
        d.input(Input::MotionTo { x: plain_row(b, 2).0, y: plain_row(b, 2).1 });
        assert!(d.scene.node(DROP).is_some());
        key(&mut d, Key::Escape);
        assert!(d.scene.node(DROP).is_none(), "Escape cancels");
        assert!(drops(&d.input(Input::Button { pressed: false }).1).is_empty());
    }

    #[test]
    fn a_click_inside_a_selection_of_a_drag_out_list_selects_just_that_row_on_letting_go() {
        let mut d = desk();
        let (_, songs) = sidebar_and_songs(&mut d);
        let s = list_rect(&mut d, songs);
        click(&mut d, plain_row(s, 1));
        with_mods(&mut d, Mods { shift: true, ..Mods::default() }, plain_row(s, 3));
        d.input(Input::MotionTo { x: plain_row(s, 2).0, y: plain_row(s, 2).1 });
        d.input(Input::Button { pressed: true });
        assert_eq!(prop(&d, songs, "_selected"), json!([[1, 3]]), "not yet");
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(selections(&out), [json!([[2, 2]])]);
    }

    #[test]
    fn a_menu_opened_near_the_bottom_of_the_screen_goes_up_to_stay_on_it() {
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        let items: Vec<String> = (0..6).map(|i| format!("Item {i}")).collect();
        d.set(list, json!({"context_menu": items}));
        let r = list_rect(&mut d, list);
        // Move the window down so its rows are near the bottom of the screen.
        let frame = d.apps.frame_of(d.apps.windows().next().unwrap()).unwrap();
        d.set(frame, json!({"y": 800.0 - r.h - 60.0}));
        let r = list_rect(&mut d, list);
        right_click(&mut d, row_at(r, 5));
        let m = d.menu.as_ref().expect("open").rect;
        assert!(m.y + m.h <= 800.0, "on screen: {m:?}");
    }

    #[test]
    fn keys_move_through_a_focused_list_and_keep_the_row_in_view() {
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        let r = list_rect(&mut d, list);
        click(&mut d, row_at(r, 1));
        assert_eq!(selections(&key(&mut d, Key::Down)), [json!([[2, 2]])]);
        let shift = Mods { shift: true, ..Mods::default() };
        key_with(&mut d, Key::Down, shift);
        let out = d.input(Input::Key { key: Key::Down, mods: shift }).1;
        assert_eq!(selections(&out), [json!([[2, 4]])]);
        let out = d.input(Input::Key { key: Key::Char('a'), mods: Mods { logo: true, ..Mods::default() } }).1;
        assert_eq!(selections(&out), [json!([[0, 49]])], "Command-A selects every row, made or not");
        assert_eq!(
            activations(&key(&mut d, Key::Enter)),
            [json!(4)],
            "Enter plays the row the keyboard is on"
        );
        // End goes to the last row, scrolling it into view: 50 rows of 20 in
        // 200 - 28 pixels of rows.
        assert_eq!(selections(&key(&mut d, Key::End)), [json!([[49, 49]])]);
        assert_eq!(prop(&d, list, "_scroll"), json!(1000.0 - (200.0 - table::HEADER)));
        key(&mut d, Key::Home);
        assert_eq!(prop(&d, list, "_scroll"), json!(0.0));
    }

    #[test]
    fn an_apps_late_echo_of_a_selection_leaves_it_but_a_new_one_replaces_it() {
        let mut d = desk();
        let (w, list) = song_table(&mut d);
        let r = list_rect(&mut d, list);
        click(&mut d, row_at(r, 1));
        key(&mut d, Key::Down);
        key(&mut d, Key::Down);
        let set = |d: &mut Desktop, v: Value| {
            let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": v}}]});
            d.call(request(9, "commit", ops, false));
        };
        set(&mut d, json!([[1, 1]]));
        assert_eq!(prop(&d, list, "_selected"), json!([[3, 3]]), "an old echo changes nothing");
        set(&mut d, json!([[2, 2]]));
        set(&mut d, json!([[3, 3]]));
        assert_eq!(prop(&d, list, "_selected"), json!([[3, 3]]));
        set(&mut d, json!([[10, 12]]));
        assert_eq!(prop(&d, list, "_selected"), json!([[10, 12]]), "the app's own selection");
    }

    #[test]
    fn a_selection_the_app_chooses_is_scrolled_into_view() {
        let mut d = desk();
        let (w, list) = song_table(&mut d);
        let set = |d: &mut Desktop, props: Value| {
            let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": props}]});
            d.call(request(9, "commit", ops, false));
            d.relayout();
        };
        let scrolled = |d: &Desktop| prop(d, list, "_scroll").as_f64().unwrap_or(0.0);
        let view = table::body(list_rect(&mut d, list), &d.scene.node(list).unwrap().props).h as f64;
        // Row 30 is far below: it's scrolled to, just enough to show it at the bottom.
        set(&mut d, json!({"selected": [[30, 30]]}));
        assert_eq!(scrolled(&d), 31.0 * 20.0 - view);
        assert_eq!(prop(&d, list, "_reveal_row"), Value::Null, "done once, not kept");
        // A row already showing doesn't move the list.
        let before = scrolled(&d);
        set(&mut d, json!({"selected": [[28, 28]]}));
        assert_eq!(scrolled(&d), before);
        // One above it: scrolled up, to show it at the top.
        set(&mut d, json!({"selected": [[2, 4]]}));
        assert_eq!(scrolled(&d), 40.0);
        // Scrolled to a row the app asks for, that one wins.
        set(&mut d, json!({"selected": [[45, 45]], "scroll_to_row": 10}));
        assert_eq!(scrolled(&d), 200.0);
        // No selection: nothing to show.
        set(&mut d, json!({"selected": []}));
        assert_eq!(scrolled(&d), 200.0);
    }

    #[test]
    fn a_selection_the_user_made_isnt_scrolled_back_to_by_the_apps_echo() {
        let mut d = desk();
        let (w, list) = song_table(&mut d);
        let r = list_rect(&mut d, list);
        click(&mut d, row_at(r, 1));
        // The user scrolls the selected row out of view, then the app repeats
        // the selection it heard: the list stays where the user put it.
        d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 60.0 });
        d.input(Input::Scroll { dx: 0.0, dy: 300.0 });
        d.relayout();
        let scrolled = prop(&d, list, "_scroll");
        assert!(scrolled.as_f64().unwrap_or(0.0) > 100.0, "{scrolled}");
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"selected": [[1, 1]]}}]});
        d.call(request(9, "commit", ops, false));
        d.relayout();
        assert_eq!(prop(&d, list, "_scroll"), scrolled);
    }

    #[test]
    fn a_tree_hears_left_and_right_and_its_apps_selection_moves_the_keyboard() {
        let mut d = desk();
        let (w, list) = song_table(&mut d);
        let set = |d: &mut Desktop, props: Value| {
            let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": props}]});
            d.call(request(9, "commit", ops, false));
        };
        set(&mut d, json!({"tree": true}));
        let r = list_rect(&mut d, list);
        click(&mut d, row_at(r, 3));
        let expands = |out: &[Out]| -> Vec<Value> {
            events(out).into_iter().filter(|(_, e, _)| e == "expand").map(|(_, _, v)| v).collect()
        };
        assert_eq!(expands(&key(&mut d, Key::Right)), vec![json!([3, true])]);
        assert_eq!(expands(&key(&mut d, Key::Left)), vec![json!([3, false])]);
        assert_eq!(prop(&d, list, "_scroll_x"), Value::Null, "a tree doesn't scroll sideways on them");
        // The app moves to the row's parent: the arrows go on from there.
        set(&mut d, json!({"selected": [[1, 1]]}));
        assert_eq!(prop(&d, list, "_cursor_row"), json!(1));
        assert_eq!(selections(&key(&mut d, Key::Down)), vec![json!([[2, 2]])]);
        assert_eq!(expands(&key(&mut d, Key::Right)), vec![json!([2, true])]);
    }

    #[test]
    fn a_table_narrower_than_its_columns_scrolls_sideways() {
        let mut d = desk();
        d.scene.set_reduce_motion(true);
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {"padding": 10, "align": "start"}},
            {"op": "create", "id": 2, "type": "vlist", "props": {
                "count": 3, "row_height": 20, "h": 120, "w": 150, "selectable": "single",
                "columns": [
                    {"key": "n", "title": "#", "width": 40},
                    {"key": "title", "title": "Title", "width": 120, "grow": 1},
                    {"key": "time", "title": "Time", "width": 60},
                ]}},
            {"op": "create", "id": 10, "type": "hstack", "props": {"index": 0}},
            {"op": "create", "id": 100, "type": "label", "props": {"text": "1"}},
            {"op": "create", "id": 200, "type": "label", "props": {"text": "Song", "truncate": true}},
            {"op": "create", "id": 300, "type": "label", "props": {"text": "3:30"}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 10, "index": 0},
            {"op": "insert", "parent": 10, "child": 100, "index": 0},
            {"op": "insert", "parent": 10, "child": 200, "index": 1},
            {"op": "insert", "parent": 10, "child": 300, "index": 2}
        ]);
        let w = open(&mut d, 7, ops);
        let list = global(&d, w, 2);
        let r = list_rect(&mut d, list);
        assert_eq!(r.w, 150.0);
        let time = |d: &mut Desktop| {
            d.relayout();
            d.scene.screen_rects()[&global(d, w, 300)].0.x - r.x
        };
        // The columns are 220 wide in all: the time column starts past the edge.
        assert_eq!(time(&mut d), 168.0);
        move_to(&mut d, (r.x + 50.0, r.y + 50.0));
        d.input(Input::Scroll { dx: 30.0, dy: 2.0 });
        assert_eq!(prop(&d, list, "_scroll_x"), json!(30.0), "a trackpad's sideways scroll");
        assert_eq!(time(&mut d), 138.0, "the rows move with it");
        d.input(Input::Modifiers(Mods { shift: true, ..Mods::default() }));
        d.input(Input::Scroll { dx: 0.0, dy: 100.0 });
        d.input(Input::Modifiers(Mods::default()));
        assert_eq!(
            prop(&d, list, "_scroll_x"),
            json!(70.0),
            "Shift turns the wheel sideways, as far as the columns go"
        );
        // The header moves too: its right end is now the Time column's.
        assert_eq!(
            table::header_hit(&d.scene.node(list).unwrap().props, r, r.x + 140.0, r.y + 5.0),
            Some(table::Hit::Title(2))
        );
        // Left and Right scroll a focused table.
        click(&mut d, (r.x + 50.0, r.y + table::HEADER + 10.0));
        key(&mut d, Key::Left);
        assert_eq!(prop(&d, list, "_scroll_x"), json!(22.0));
        // The thumb along the bottom drags; pressing the track jumps there.
        let bottom = r.y + r.h - 4.0;
        press_at(&mut d, (r.x + 145.0, bottom));
        assert_eq!(prop(&d, list, "_thumb_x"), json!("active"));
        assert_eq!(prop(&d, list, "_scroll_x"), json!(70.0));
        move_to(&mut d, (r.x - 50.0, bottom));
        d.input(Input::Button { pressed: false });
        assert_eq!((prop(&d, list, "_scroll_x"), prop(&d, list, "_thumb_x")), (json!(0.0), Value::Null));
        assert_eq!(prop(&d, list, "_selected"), json!([[0, 0]]), "presses on the scrollbar select nothing");
        // Narrower columns that fit bring it back.
        d.input(Input::Scroll { dx: 50.0, dy: 0.0 });
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": [{"key": "n", "title": "#", "width": 40}]}}]});
        d.call(request(9, "commit", ops, false));
        d.relayout();
        assert_eq!(prop(&d, list, "_scroll_x"), json!(0.0));
    }

    #[test]
    fn a_tables_cells_fill_its_columns_and_its_header_sorts_and_resizes_them() {
        let mut d = desk();
        let (w, list) = song_table(&mut d);
        let r = list_rect(&mut d, list);
        let cell = |d: &mut Desktop, app_id: NodeId| {
            d.relayout();
            d.scene.screen_rects()[&global(d, w, app_id)].0
        };
        // 40 + (grow) + 60 across the list, each cell inset 8 either side.
        let (n, title, time) = (cell(&mut d, 100), cell(&mut d, 200), cell(&mut d, 300));
        assert_eq!((n.x - r.x, n.w), (8.0, 24.0));
        assert_eq!((title.x - r.x, title.w), (48.0, r.w - 100.0 - 16.0));
        assert_eq!((time.x - r.x, time.w), (r.w - 60.0 + 8.0, 44.0));
        assert_eq!(cell(&mut d, 10).y, r.y + table::HEADER, "rows start below the header");

        // Clicking a sortable title asks the app to sort by it; others do nothing.
        let header = |x: f32| (r.x + x, r.y + table::HEADER / 2.0);
        let sorts = |out: &[Out]| {
            events(out).into_iter().filter(|(_, e, _)| e == "sort").map(|(_, _, v)| v).collect::<Vec<_>>()
        };
        assert_eq!(sorts(&click(&mut d, header(r.w - 30.0))), [json!("time")]);
        assert_eq!(sorts(&click(&mut d, header(20.0))), Vec::<Value>::new());
        // Pressed and dragged off the title before letting go: no sort.
        press_at(&mut d, header(100.0));
        assert_eq!(prop(&d, list, "_header_pressed"), json!(1));
        move_to(&mut d, (r.x + 100.0, r.y + 120.0));
        let out = d.input(Input::Button { pressed: false }).1;
        assert!(sorts(&out).is_empty());
        assert_eq!(prop(&d, list, "_header_pressed"), Value::Null);

        // Dragging the divider after # widens it, and the title column, which
        // takes what's left, gives way; the app hears once, at the end.
        press_at(&mut d, header(40.0));
        let out = move_to(&mut d, (r.x + 70.0, r.y + 10.0));
        assert!(events(&out).is_empty());
        assert_eq!((cell(&mut d, 100).w, cell(&mut d, 200).x - r.x), (54.0, 78.0));
        let out = d.input(Input::Button { pressed: false }).1;
        let widths: Vec<_> =
            events(&out).into_iter().filter(|(_, e, _)| e == "columns").map(|(_, _, v)| v).collect();
        assert_eq!(widths, [json!({"n": 70.0, "title": 120.0, "time": 60.0})]);
        // New columns from the app replace the widths dragged.
        let ops = json!({"window": w, "ops": [{"op": "set", "id": 2, "props": {"columns": [{"key": "n", "title": "#", "width": 50}]}}]});
        d.call(request(9, "commit", ops, false));
        assert_eq!(prop(&d, list, "_widths"), Value::Null);
        assert_eq!(cell(&mut d, 100).w, 34.0);
    }

    #[test]
    fn dragging_a_lists_row_moves_it_and_the_app_hears_once_on_drop() {
        let mut d = desk();
        let (_, list) = reorderable(&mut d);
        let r = list_rect(&mut d, list);
        // Hold row 1 by its blank part, away from its button.
        let x = r.x + r.w - 60.0;
        let out = press_at(&mut d, (x, r.y + 30.0));
        assert!(events(&out).is_empty(), "{out:?}");
        // A small wobble is still a click, not a drag.
        move_to(&mut d, (x, r.y + 32.0));
        assert!(d.scene.node(DROP).is_none());
        // Down past row 3's middle: the line shows below row 2, where the row will
        // go, and the app hears nothing while the drag goes on.
        let mut out = move_to(&mut d, (x, r.y + 50.0));
        out.extend(move_to(&mut d, (x, r.y + 62.0)));
        assert!(events(&out).is_empty(), "nothing to the app mid-drag: {out:?}");
        let line = drop_line(&mut d).expect("the drop line shows");
        assert!(
            (line.y + line.h / 2.0 - (r.y + 60.0)).abs() < 0.5,
            "between rows 2 and 3: {line:?} in {r:?}"
        );
        let outline = d.scene.screen_rects()[&(DROP + 1)].0;
        assert_eq!((outline.y, outline.h), (r.y + 20.0, 20.0), "the row being dragged is outlined");
        // Next to where it started, it wouldn't move: no line.
        move_to(&mut d, (x, r.y + 38.0));
        assert!(drop_line(&mut d).is_none());
        assert!(d.scene.node(DROP + 1).is_some(), "still dragging");
        // Up above row 0, and let go: one event, and the indicator goes.
        move_to(&mut d, (x, r.y + 4.0));
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(reorders(&out), [json!([1, 0])]);
        assert!(d.scene.node(DROP).is_none());
        // Dropped next to itself: nothing to tell.
        press_at(&mut d, (x, r.y + 50.0));
        move_to(&mut d, (x, r.y + 58.0));
        assert!(reorders(&d.input(Input::Button { pressed: false }).1).is_empty());
    }

    /// A table of draggable "cards": 5 and 6 in pile "a" (6 on 5, lower down),
    /// 7 in pile "b", each a drop target for its pile, sliding when moved.
    fn card_table(d: &mut Desktop) -> u64 {
        let slide = json!({"x": [180, "ease-out"], "y": [180, "ease-out"]});
        let card = |id: u64, pile: &str, rank: u32, x: u32, y: u32| {
            json!({"op": "create", "id": id, "type": "rect", "props": {
                "x": x, "y": y, "w": 50, "h": 70, "color": "#ffffff",
                "drag": {"group": pile, "rank": rank}, "drop_target": pile, "transition": slide}})
        };
        open(
            d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "group", "props": {"w": 300, "h": 250}},
                card(5, "a", 0, 10, 10),
                card(6, "a", 1, 10, 30),
                card(7, "b", 0, 100, 10),
                {"op": "create", "id": 8, "type": "rect", "props": {"x": 200, "y": 10, "w": 50, "h": 70, "drop_target": "c"}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 8, "index": 0},
                {"op": "insert", "parent": 2, "child": 5, "index": 1},
                {"op": "insert", "parent": 2, "child": 6, "index": 2},
                {"op": "insert", "parent": 2, "child": 7, "index": 3},
                {"op": "listen", "id": 5, "events": ["click"]},
                {"op": "listen", "id": 6, "events": ["click"]},
                {"op": "listen", "id": 7, "events": ["click"]}
            ]),
        )
    }

    /// Where on screen the top 10 pixels of card `id` are (the part card 6 doesn't cover).
    fn card_top(d: &mut Desktop, w: u64, id: NodeId) -> (f32, f32) {
        let node = global(d, w, id);
        d.relayout();
        let (r, _) = d.scene.screen_rects()[&node];
        (r.x + 25.0, r.y + 10.0)
    }

    fn xy(d: &Desktop, node: NodeId) -> (f64, f64) {
        (prop(d, node, "x").as_f64().unwrap(), prop(d, node, "y").as_f64().unwrap())
    }

    #[test]
    fn a_dragged_node_takes_the_ones_above_it_and_its_app_hears_where_it_was_dropped() {
        let mut d = desk();
        let w = card_table(&mut d);
        let [c5, c6, c7] = [5, 6, 7].map(|id| global(&d, w, id));
        let group = d.scene.parent(c5).unwrap();
        let at = card_top(&mut d, w, 5);
        press_at(&mut d, at);
        assert_eq!(prop(&d, c5, "pressed"), true);
        move_to(&mut d, (at.0 + 2.0, at.1 + 2.0));
        assert_eq!(xy(&d, c5), (10.0, 10.0), "two pixels is still a click");
        move_to(&mut d, (at.0 + 90.0, at.1 + 5.0));
        assert_eq!(prop(&d, c5, "pressed"), false, "the drag took the press");
        assert_eq!(xy(&d, c5), (100.0, 15.0), "it follows the pointer, not sliding");
        assert_eq!(xy(&d, c6), (100.0, 35.0), "and takes the card on it");
        assert_eq!(xy(&d, c7), (100.0, 10.0), "but not another pile's");
        assert!(!d.scene.animating());
        let children = &d.scene.node(group).unwrap().children;
        assert_eq!(&children[2..], [c5, c6], "drawn over the rest");
        // Let go over pile "b": its app hears that, once, and no click.
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(events(&out), [(5, "drag_drop".into(), json!({"target": "b"}))]);
        let children = &d.scene.node(group).unwrap().children;
        assert_eq!(&children[1..], [c5, c6, c7], "back in their places among the rest");
        assert_eq!(xy(&d, c5), (100.0, 15.0), "waiting where it was let go for the app's answer");
        // The app's answer: the cards go to pile "b", sliding from where they were let go.
        commit(
            &mut d,
            50,
            w,
            json!([{"op": "set", "id": 5, "props": {"x": 100, "y": 30}}, {"op": "set", "id": 6, "props": {"x": 100, "y": 50}}]),
        );
        assert_eq!(xy(&d, c5), (100.0, 30.0));
        assert_eq!(xy(&d, c6), (100.0, 50.0));
        assert!(d.scene.animating(), "sliding there");
        assert!(d.scene.overridden(c5).is_none(), "nothing of the drag is left on it");
    }

    #[test]
    fn dropped_nodes_the_app_doesnt_move_slide_back_and_a_set_during_the_drag_waits() {
        let mut d = desk();
        let w = card_table(&mut d);
        let c6 = global(&d, w, 6);
        let at = card_top(&mut d, w, 6);
        press_at(&mut d, at);
        move_to(&mut d, (at.0 + 200.0, at.1));
        assert_eq!(xy(&d, c6), (210.0, 30.0));
        // The app moves it mid-drag: that waits until the drag is over.
        commit(&mut d, 50, w, json!([{"op": "set", "id": 6, "props": {"y": 32}}]));
        assert_eq!(xy(&d, c6), (210.0, 30.0));
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(
            events(&out),
            [(6, "drag_drop".into(), json!({"target": "c"}))],
            "a target that isn't a card"
        );
        // No answer: after a while it slides back, to the place the app gave it.
        d.tick(Instant::now() + SETTLE + Duration::from_millis(10));
        assert_eq!(xy(&d, c6), (10.0, 32.0));
        assert!(d.scene.animating());
    }

    #[test]
    fn letting_go_over_nothing_names_no_target_and_escape_cancels_a_drag() {
        let mut d = desk();
        let w = card_table(&mut d);
        let c7 = global(&d, w, 7);
        let at = card_top(&mut d, w, 7);
        press_at(&mut d, at);
        move_to(&mut d, (at.0, at.1 + 150.0));
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(events(&out), [(7, "drag_drop".into(), json!({"target": null}))]);
        assert_eq!(xy(&d, c7), (100.0, 160.0), "waiting for the app");
        // No answer: it slides back.
        let now = Instant::now();
        d.tick(now + SETTLE + Duration::from_millis(10));
        d.tick(now + Duration::from_secs(2));
        assert_eq!(xy(&d, c7), (100.0, 10.0));
        let at = card_top(&mut d, w, 7);
        // Escape: it slides back, and letting go is neither a drop nor a click.
        press_at(&mut d, at);
        move_to(&mut d, (at.0 + 60.0, at.1 + 60.0));
        assert_ne!(xy(&d, c7), (100.0, 10.0));
        assert!(events(&key(&mut d, Key::Escape)).is_empty());
        assert_eq!(xy(&d, c7), (100.0, 10.0));
        assert!(d.scene.animating(), "sliding back");
        let out = d.input(Input::Button { pressed: false }).1;
        assert!(events(&out).is_empty(), "{out:?}");
        // A press that doesn't move is a click, as before.
        d.tick(Instant::now() + Duration::from_secs(2));
        let at = card_top(&mut d, w, 7);
        let out = click(&mut d, at);
        assert_eq!(events(&out), [(7, "click".into(), Value::Null)]);
    }

    #[test]
    fn a_rows_button_clicks_when_let_go_and_drags_the_row_when_moved() {
        let mut d = desk();
        let (w, list) = reorderable(&mut d);
        let r = list_rect(&mut d, list);
        let button = global(&d, w, 100);
        let at = center(&mut d, button);
        let out = click(&mut d, at);
        assert_eq!(events(&out), [(100, "click".into(), Value::Null)], "a click is a click");
        // Pressed, then dragged down to below row 3: the row moves; no click.
        press_at(&mut d, at);
        assert_eq!(prop(&d, button, "pressed"), true);
        move_to(&mut d, (at.0, r.y + 50.0));
        assert_eq!(prop(&d, button, "pressed"), false, "the drag took the press");
        assert_eq!(d.focus, None, "and the focus the press gave the button");
        move_to(&mut d, (at.0, r.y + 78.0));
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(events(&out), [(2, "reorder".into(), json!([0, 3]))]);
    }

    #[test]
    fn escape_cancels_dragging_a_row_and_other_lists_dont_drag() {
        let mut d = desk();
        let (w, list) = reorderable(&mut d);
        let r = list_rect(&mut d, list);
        let x = r.x + r.w - 60.0;
        press_at(&mut d, (x, r.y + 10.0));
        move_to(&mut d, (x, r.y + 62.0));
        assert!(drop_line(&mut d).is_some());
        assert!(events(&key(&mut d, Key::Escape)).is_empty());
        assert!(d.scene.node(DROP).is_none(), "the indicator goes");
        // Moving on and letting go does nothing more.
        let mut out = move_to(&mut d, (x, r.y + 90.0));
        out.extend(d.input(Input::Button { pressed: false }).1);
        assert!(reorders(&out).is_empty(), "{out:?}");
        assert!(d.scene.node(DROP).is_none());
        // A list that doesn't ask can't be reordered.
        let set = json!([{"op": "set", "id": 2, "props": {"reorder": false}}]);
        d.call(request(9, "commit", json!({"window": w, "ops": set}), false));
        press_at(&mut d, (x, r.y + 10.0));
        move_to(&mut d, (x, r.y + 62.0));
        assert!(d.scene.node(DROP).is_none());
        assert!(reorders(&d.input(Input::Button { pressed: false }).1).is_empty());
        // A list that goes away mid-drag takes the drag with it.
        let set = json!([{"op": "set", "id": 2, "props": {"reorder": true}}]);
        d.call(request(10, "commit", json!({"window": w, "ops": set}), false));
        press_at(&mut d, (x, r.y + 10.0));
        move_to(&mut d, (x, r.y + 62.0));
        assert!(drop_line(&mut d).is_some());
        let gone = json!([{"op": "destroy", "id": 3}]);
        d.call(request(11, "commit", json!({"window": w, "ops": gone}), false));
        assert!(d.scene.node(DROP).is_none());
        assert!(events(&d.input(Input::Button { pressed: false }).1).is_empty());
    }

    #[test]
    fn holding_a_dragged_row_near_the_lists_edge_scrolls_it() {
        let mut d = desk();
        let (_, list) = reorderable(&mut d);
        let r = list_rect(&mut d, list);
        let x = r.x + r.w - 60.0;
        press_at(&mut d, (x, r.y + 30.0));
        move_to(&mut d, (x, r.y + 50.0));
        let t0 = Instant::now();
        assert!(!d.tick(t0), "in the middle, nothing scrolls");
        assert_eq!(prop(&d, list, "_scroll"), Value::Null);
        // At the bottom edge, it scrolls on every frame, telling the app new rows.
        move_to(&mut d, (x, r.y + r.h - 1.0));
        assert!(d.next_wake(t0) <= t0 + Duration::from_millis(16), "frames come while it scrolls");
        let mut out = Vec::new();
        let mut t = t0;
        for _ in 0..10 {
            t += Duration::from_millis(16);
            assert!(d.tick(t));
            out.extend(d.drain());
        }
        let scrolled = prop(&d, list, "_scroll").as_f64().unwrap();
        assert!(scrolled > 50.0, "it scrolled: {scrolled}");
        assert!(events(&out).iter().any(|(_, e, _)| e == "range"), "the app makes the rows coming into view");
        assert!(reorders(&out).is_empty());
        // The line follows: it stays under the pointer as the rows go by.
        let line = drop_line(&mut d).expect("shows");
        assert!(line.y > r.y + r.h - 25.0 && line.y + line.h <= r.y + r.h, "in view: {line:?} in {r:?}");
        // Back in the middle, it stops.
        move_to(&mut d, (x, r.y + 50.0));
        t += Duration::from_millis(16);
        d.tick(t);
        let stopped = prop(&d, list, "_scroll").as_f64().unwrap();
        t += Duration::from_millis(16);
        d.tick(t);
        assert_eq!(prop(&d, list, "_scroll").as_f64().unwrap(), stopped);
        // Let go: the row goes to the gap nearest the pointer, scrolling counted.
        let gap = ((50.0 + stopped) / 20.0).round() as u64;
        let out = d.input(Input::Button { pressed: false }).1;
        assert_eq!(reorders(&out), [json!([1, gap - 1])]);
        // Up at the top edge, it scrolls back, and stops at the top.
        press_at(&mut d, (x, r.y + 50.0));
        move_to(&mut d, (x, r.y + 30.0));
        move_to(&mut d, (x, r.y - 40.0));
        for _ in 0..100 {
            t += Duration::from_millis(16);
            if !d.tick(t) {
                break;
            }
        }
        assert_eq!(prop(&d, list, "_scroll").as_f64().unwrap(), 0.0);
        assert!(!d.tick(t + Duration::from_millis(16)), "at the top it stops asking for frames");
        key(&mut d, Key::Escape);
    }

    #[test]
    fn the_switcher_shows_briefly_and_the_launcher_lists_and_launches_apps() {
        let mut d = desk();
        open(&mut d, 7, json!([]));
        open(&mut d, 20, json!([]));
        let effect = d.input(Input::Key { key: Key::Tab, mods: Mods { alt: true, ..Mods::default() } }).0;
        assert!(effect.raised.is_some());
        assert!(d.scene.node(SWITCHER).is_some());
        d.tick(Instant::now() + Duration::from_secs(2));
        assert!(d.scene.node(SWITCHER).is_none(), "gone after a moment");

        let out = click(&mut d, (20.0, 15.0));
        let [Out::Request { token, to, method, .. }] = &out[..] else { panic!("{out:?}") };
        assert_eq!((to.as_str(), method.as_str()), ("db", "query"));
        let docs = json!({"docs": [
            {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.idealos.notes", "name": "Notes"}},
            {"id": "b", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.idealos.counter", "name": "Counter"}}
        ]});
        d.call(Call::Reply { token: *token, result: Ok(docs) });
        assert!(d.scene.node(MENU).is_some());
        let out = key(&mut d, Key::Down);
        assert!(out.is_empty());
        let out = key(&mut d, Key::Enter);
        assert_eq!(
            out,
            [Out::Request {
                token: 0,
                to: "session".into(),
                method: "launch".into(),
                params: json!({"app": "org.idealos.notes"})
            }],
            "sorted by name: Counter, Notes"
        );
    }

    /// The kinds of window events in `out` (`hidden`, `shown`, ...).
    fn kinds(out: &[Out]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                Out::Part { data, .. } => data["kind"].as_str().map(str::to_owned),
                _ => None,
            })
            .collect()
    }

    fn layer_effect(d: &mut Desktop, frame: NodeId) -> Option<Option<crate::scene::Effect>> {
        // A hidden window still has a layer, with nothing in it.
        d.draw_list().layers.iter().find(|l| l.key == (frame, 0) && !l.quads.is_empty()).map(|l| l.effect)
    }

    #[test]
    fn a_new_window_waits_for_its_first_frame_then_fades_and_grows_in() {
        let mut d = desk();
        let t0 = Instant::now();
        d.tick(t0);
        let opened = |d: &mut Desktop, id: u64| -> (u64, NodeId) {
            let params = json!({"title": "Slow", "width": 300, "height": 200});
            let out = d.call(request(id, "open_window", params, true));
            let window = out
                .iter()
                .find_map(|o| match o {
                    Out::Part { data, .. } => data["window"].as_u64(),
                    _ => None,
                })
                .unwrap();
            (window, d.apps.frame_of(window).unwrap())
        };
        let (window, frame) = opened(&mut d, 7);
        assert_eq!(layer_effect(&mut d, frame), None, "not drawn before its app's first frame");
        assert!(d.next_wake(t0) <= t0 + REVEAL_WAIT + Duration::from_millis(50), "it won't wait forever");
        let ops = json!([{"op": "create", "id": 2, "type": "label", "props": {"text": "hello"}},
                         {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
        d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        d.tick(t0 + Duration::from_millis(16));
        let e = layer_effect(&mut d, frame).expect("drawn").expect("animating");
        assert_eq!(e.opacity, 0.0, "from transparent");
        assert!(e.to.w < e.from.w, "and smaller");
        d.tick(t0 + Duration::from_millis(116));
        let e = layer_effect(&mut d, frame).unwrap().unwrap();
        assert!(e.opacity > 0.5 && e.to.w > e.from.w * 0.95, "{e:?}");
        // Clicks during it go by where the window really is.
        let r = d.scene.local_rect(frame).unwrap();
        assert_eq!(d.wm.window_at(&d.scene, r.x + 2.0, r.y + 2.0), Some(frame));
        d.tick(t0 + Duration::from_millis(216));
        assert_eq!(layer_effect(&mut d, frame), Some(None), "open");

        // An app that sends nothing: its frame and title fade in after a moment.
        let (_, slow) = opened(&mut d, 20);
        let t1 = t0 + Duration::from_millis(300);
        d.tick(t1);
        assert_eq!(layer_effect(&mut d, slow), None);
        d.tick(t1 + REVEAL_WAIT + Duration::from_millis(100));
        d.tick(t1 + REVEAL_WAIT + Duration::from_millis(116));
        assert!(layer_effect(&mut d, slow).expect("shown").is_some(), "fading in");
    }

    #[test]
    fn a_closed_windows_ghost_fades_out_and_the_window_below_is_active_at_once() {
        let mut d = desk();
        let a = open(&mut d, 7, json!([]));
        let b = open(&mut d, 20, json!([]));
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        let t0 = Instant::now();
        d.tick(t0);
        // Its app goes (closed, crashed or killed: the request ends either way).
        d.call(Call::Cancel { id: 20 });
        assert!(d.scene.node(fb).is_none());
        assert_eq!(d.active_window, Some(a), "the window below, at once");
        assert_eq!(d.top_window(), Some(fa));
        d.tick(t0 + Duration::from_millis(16));
        d.tick(t0 + Duration::from_millis(91));
        let e = layer_effect(&mut d, fb).expect("its ghost").expect("animating");
        assert!(e.opacity < 1.0 && e.to.w < e.from.w, "fading and shrinking: {e:?}");
        let (x, y) = (e.from.x + e.from.w / 2.0, e.from.y + e.from.h / 2.0);
        assert_ne!(d.wm.window_at(&d.scene, x, y), Some(fb), "the ghost takes no input");
        d.tick(t0 + Duration::from_millis(200));
        assert_eq!(layer_effect(&mut d, fb), None, "gone");
    }

    #[test]
    fn windows_minimize_from_the_title_bar_and_keys_and_restore_from_the_bar_and_switcher() {
        let mut d = desk();
        let a = open(&mut d, 7, json!([]));
        let field = json!([{"op": "create", "id": 2, "type": "text_field", "props": {"value": "x"}},
                           {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
        let b = open(&mut d, 20, field);
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        let t0 = Instant::now();
        d.tick(t0);
        let text = global(&d, b, 2);
        d.set_focus(Some(text));

        // The title bar's minimize button.
        let min = d.apps.frame_buttons(b)[2];
        let at = center(&mut d, min);
        let out = click(&mut d, at);
        assert!(kinds(&out).contains(&"hidden".to_owned()), "the app hears it's hidden: {out:?}");
        assert!(d.wm.is_minimized(fb) && !wm::is_window(&d.scene, fb));
        assert_eq!(d.focus, None, "the keyboard leaves it");
        assert_eq!((d.active_window, d.top_window()), (Some(a), Some(fa)));
        let entry = shell::minimized_rect(&d.scene, fb).expect("an entry in the top bar");
        d.tick(t0 + Duration::from_millis(16));
        d.tick(t0 + Duration::from_millis(141));
        let e = layer_effect(&mut d, fb).expect("its ghost").expect("animating");
        assert!(e.to.y < e.from.y && e.to.w < e.from.w, "shrinking toward the bar: {e:?}");
        // Minimized windows stay hidden across workspaces.
        d.switch_workspace(2);
        d.switch_workspace(1);
        assert!(!wm::is_window(&d.scene, fb));

        // Its entry restores it, raised and active, growing out of the entry.
        let out = click(&mut d, (entry.x + 10.0, entry.y + 10.0));
        assert!(kinds(&out).contains(&"shown".to_owned()), "{out:?}");
        assert!(!d.wm.is_minimized(fb) && wm::is_window(&d.scene, fb));
        assert_eq!(shell::minimized_rect(&d.scene, fb), None);
        assert_eq!((d.active_window, d.top_window()), (Some(b), Some(fb)));
        d.tick(t0 + Duration::from_millis(300));
        let e = layer_effect(&mut d, fb).expect("drawn").expect("growing back");
        assert!(e.to.w < e.from.w);
        d.tick(t0 + Duration::from_millis(600));

        // Command-M, then the switcher (Alt-Tab) visits it and restores it.
        d.input(Input::Key { key: Key::Char('m'), mods: Mods { logo: true, ..Mods::default() } });
        assert!(d.wm.is_minimized(fb));
        let tab = Input::Key { key: Key::Tab, mods: Mods { alt: true, ..Mods::default() } };
        d.input(tab);
        assert!(d.wm.is_minimized(fb), "the bottom window first");
        d.input(tab);
        assert!(!d.wm.is_minimized(fb) && d.top_window() == Some(fb), "then the minimized one");
        // Ctrl-Alt-Down minimizes too.
        d.input(Input::Key { key: Key::Down, mods: Mods { ctrl: true, alt: true, ..Mods::default() } });
        assert!(d.wm.is_minimized(fb));
        // Closed while minimized, its entry goes, with no ghost.
        d.call(Call::Cancel { id: 20 });
        assert_eq!(shell::minimized_rect(&d.scene, fb), None);
        assert!(!d.wm.is_minimized(fb));
    }

    #[test]
    fn with_reduce_motion_windows_open_close_and_minimize_by_fading_in_place() {
        let mut d = desk();
        d.call(Call::ReduceMotion { on: true });
        let a = open(&mut d, 7, json!([]));
        let fa = d.apps.frame_of(a).unwrap();
        let t0 = Instant::now();
        d.tick(t0);
        d.minimize(fa);
        d.tick(t0 + Duration::from_millis(16));
        d.tick(t0 + Duration::from_millis(80));
        let e = layer_effect(&mut d, fa).expect("its ghost").expect("fading");
        assert_eq!(e.to, e.from, "no movement");
        assert!(e.opacity < 1.0);
        d.tick(t0 + Duration::from_millis(170));
        assert_eq!(layer_effect(&mut d, fa), None, "faded out within 150 ms");
        d.restore(fa);
        d.tick(t0 + Duration::from_millis(186));
        d.tick(t0 + Duration::from_millis(250));
        let e = layer_effect(&mut d, fa).unwrap().expect("fading in");
        assert_eq!(e.to, e.from);
        d.tick(t0 + Duration::from_millis(400));
        d.call(Call::Cancel { id: 7 });
        d.tick(t0 + Duration::from_millis(416));
        d.tick(t0 + Duration::from_millis(480));
        let e = layer_effect(&mut d, fa).expect("its ghost").expect("fading");
        assert_eq!(e.to, e.from);
    }

    #[test]
    fn bound_text_fields_load_their_document_and_send_splices() {
        let mut d = desk();
        let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        let ops = json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body.text"}, "w": 300, "h": 120}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let token = out
            .iter()
            .find_map(|o| match o {
                Out::Request { token, method, params, .. } if method == "get" && params["id"] == "d1" => {
                    assert_eq!(params["as"], "org.example.test", "read as the app");
                    Some(*token)
                }
                _ => None,
            })
            .expect("asks for the document");
        d.call(Call::Reply { token, result: Ok(json!({"id": "d1", "data": {"body": {"text": "héllo"}}})) });
        let area = global(&d, window, 2);
        assert_eq!(prop(&d, area, "_value"), "héllo");
        let at = center(&mut d, area);
        click(&mut d, at);
        key(&mut d, Key::End);
        let out = typed(&mut d, "!");
        let splice =
            out.iter().find(|o| matches!(o, Out::Request { method, .. } if method == "splice")).unwrap();
        let Out::Request { to, params, .. } = splice else { unreachable!() };
        assert_eq!(
            (to.as_str(), params),
            (
                "db",
                &json!({"id": "d1", "path": "body.text", "at": 5, "delete": 0, "insert": "!", "as": "org.example.test"})
            ),
            "positions in characters, written as the app"
        );
        let out = key(&mut d, Key::Enter);
        assert!(
            out.iter().any(|o| matches!(o, Out::Request { params, .. } if params["insert"] == "\n")),
            "a newline"
        );
    }

    /// A refused splice doesn't leave the field out of step with its document.
    /// Once the edits sent after it are answered (refused too: their offsets
    /// came from text db never got), the field reads the document again and
    /// shows it, so the next keystroke's splice lands where db expects.
    #[test]
    fn a_refused_splice_brings_the_field_back_to_its_document() {
        let mut d = desk();
        let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
            out.iter()
                .filter_map(|o| match o {
                    Out::Request { token, method, params, .. } if method == m => {
                        Some((*token, params.clone()))
                    }
                    _ => None,
                })
                .collect()
        };
        let busy = || Err(BusError { code: "busy".into(), message: "database is locked".into() });
        let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let get = requests(&out, "get")[0].0;
        let doc = |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": text}});
        d.call(Call::Reply { token: get, result: Ok(doc("hello")) });
        let area = global(&d, window, 2);
        d.call(Call::Doc {
            node: area,
            event: json!({"kind": "initial", "as_of": 4, "docs": [doc("hello")]}),
        });
        let at = center(&mut d, area);
        click(&mut d, at);
        key(&mut d, Key::End);

        // "!" is refused (busy), and "?", sent before that answer, after it.
        let bang = requests(&typed(&mut d, "!"), "splice")[0].0;
        let what = requests(&typed(&mut d, "?"), "splice")[0].clone();
        assert_eq!(what.1["at"], 6);
        let out = d.call(Call::Reply { token: bang, result: busy() });
        assert!(requests(&out, "get").is_empty(), "not read again while \"?\" is in flight");
        // Typing meanwhile sends nothing: its offsets would be wrong too.
        assert!(requests(&typed(&mut d, "x"), "splice").is_empty());
        let past_end =
            BusError { code: "bad_request".into(), message: "characters 6..6 are past the end".into() };
        let out = d.call(Call::Reply { token: what.0, result: Err(past_end) });
        let reread = requests(&out, "get");
        assert_eq!(reread.len(), 1, "read again once nothing is in flight: {out:?}");
        assert_eq!(reread[0].1, json!({"id": "d1", "as": "org.example.test"}));

        // db's text shows, the caret where the lost text was, and the app hears.
        let out = d.call(Call::Reply { token: reread[0].0, result: Ok(doc("hello")) });
        assert_eq!(prop(&d, area, "_value"), "hello");
        assert_eq!(d.edits[&area].caret(), 5);
        assert!(
            out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["event"] == "change" && data["value"] == "hello")),
            "the app hears the field's real text: {out:?}"
        );

        // The next keystroke's splice fits the document.
        let next = requests(&typed(&mut d, "!"), "splice");
        assert_eq!(next.len(), 1);
        assert_eq!((next[0].1["at"].clone(), next[0].1["delete"].clone()), (json!(5), json!(0)));
        d.call(Call::Reply { token: next[0].0, result: Ok(json!({"change_set": 5})) });
        d.call(Call::Doc { node: area, event: json!({"kind": "diff", "as_of": 5, "added": [], "changed": [doc("hello!")], "removed": []}) });
        assert_eq!(prop(&d, area, "_value"), "hello!", "and it follows the document as before");
    }

    /// A bound field follows its document: another writer's change shows, with
    /// the caret kept on its character; the field's own echoes, and anything that
    /// arrives while its edits are in flight, wait until db has answered them.
    #[test]
    fn bound_text_fields_follow_their_document() {
        let mut d = desk();
        let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body.text"}, "w": 300, "h": 120}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let get = out.iter().find_map(|o| match o {
            Out::Request { token, method, .. } if method == "get" => Some(*token),
            _ => None,
        });
        let doc = |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": {"text": text}}});
        let diff = |text: &str| json!({"kind": "diff", "added": [], "changed": [doc(text)], "removed": []});
        let out = d.call(Call::Reply { token: get.unwrap(), result: Ok(doc("héllo")) });
        let area = global(&d, window, 2);
        assert_eq!(
            out.iter().filter(|o| matches!(o, Out::Follow { .. })).collect::<Vec<_>>(),
            [&Out::Follow {
                node: area,
                params: json!({"type": "Note", "where": {"$id": "d1"}, "as": "org.example.test"})
            }],
            "a live query for the one document, as the app"
        );
        // The first part is what get said: nothing to do.
        let out =
            d.call(Call::Doc { node: area, event: json!({"kind": "initial", "docs": [doc("héllo")]}) });
        assert!(!out.iter().any(|o| matches!(o, Out::Part { .. })), "{out:?}");

        // Another writer adds text before the caret: it shows, the caret moves along.
        let at = center(&mut d, area);
        click(&mut d, at);
        key(&mut d, Key::End);
        let out = d.call(Call::Doc { node: area, event: diff("well, héllo") });
        assert_eq!(prop(&d, area, "_value"), "well, héllo");
        assert_eq!(d.edits[&area].caret(), 11);
        assert!(
            out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["event"] == "change" && data["value"] == "well, héllo")),
            "the app hears of it: {out:?}"
        );

        // Typing sends a splice. Parts that arrive before db answers it (an
        // older text, then the echo with a third writer's change folded in)
        // leave the shown text alone until the answer comes.
        let out = typed(&mut d, "!");
        let splice = out.iter().find_map(|o| match o {
            Out::Request { token, method, .. } if method == "splice" => Some(*token),
            _ => None,
        });
        d.call(Call::Doc { node: area, event: diff("well, héllo") });
        assert_eq!(prop(&d, area, "_value"), "well, héllo!", "an older text doesn't undo typing");
        d.call(Call::Doc { node: area, event: diff("Oh well, héllo!") });
        assert_eq!(prop(&d, area, "_value"), "well, héllo!", "held while the edit is in flight");
        d.call(Call::Reply { token: splice.unwrap(), result: Ok(json!({})) });
        assert_eq!(prop(&d, area, "_value"), "Oh well, héllo!", "then the newest text shows");
        assert_eq!(d.edits[&area].caret(), 15);
        // The field's own echo is no change at all.
        let out = d.call(Call::Doc { node: area, event: diff("Oh well, héllo!") });
        assert!(!out.iter().any(|o| matches!(o, Out::Part { .. })), "{out:?}");

        // When the field goes, so does its live query.
        let ops = json!([{"op": "destroy", "id": 2}]);
        let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
        assert!(out.contains(&Out::Detach { node: area }), "{out:?}");
    }

    /// Fast typing keeps its order. db answers a splice at once and sends the
    /// document's new text a moment later, separately, so text made before a
    /// splice can arrive after its answer. Shown, it would take the newest
    /// characters back, and the next one would land before them.
    #[test]
    fn text_older_than_a_fields_own_edits_doesnt_undo_them() {
        let mut d = desk();
        let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
            out.iter()
                .filter_map(|o| match o {
                    Out::Request { token, method, params, .. } if method == m => {
                        Some((*token, params.clone()))
                    }
                    _ => None,
                })
                .collect()
        };
        let out = d.call(request(7, "open_window", json!({"title": "Notes"}), true));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let get = requests(&out, "get")[0].0;
        let doc = |text: &str| json!({"id": "d1", "type": "Note", "created": 1, "updated": 2, "data": {"body": text}});
        let diff = |text: &str, as_of: i64| json!({"kind": "diff", "as_of": as_of, "added": [], "changed": [doc(text)], "removed": []});
        d.call(Call::Reply { token: get, result: Ok(doc("")) });
        let area = global(&d, window, 2);
        d.call(Call::Doc { node: area, event: json!({"kind": "initial", "as_of": 4, "docs": [doc("")]}) });
        let at = center(&mut d, area);
        click(&mut d, at);

        // "a" is answered as change set 5; "b" is sent before its text comes.
        let a = requests(&typed(&mut d, "a"), "splice")[0].0;
        d.call(Call::Reply { token: a, result: Ok(json!({"change_set": 5})) });
        let b = requests(&typed(&mut d, "b"), "splice")[0].0;
        // The part with "a" alone comes while "b" is in flight, and is held...
        d.call(Call::Doc { node: area, event: diff("a", 5) });
        assert_eq!(prop(&d, area, "_value"), "ab");
        // ...and it's older than "b", so "b"'s answer doesn't show it.
        d.call(Call::Reply { token: b, result: Ok(json!({"change_set": 6})) });
        assert_eq!(prop(&d, area, "_value"), "ab", "held text from before b doesn't take b back");
        // Nor does a part from before "b" that comes after its answer.
        d.call(Call::Doc { node: area, event: diff("a", 5) });
        assert_eq!(prop(&d, area, "_value"), "ab", "late text from before b doesn't take b back");

        // So the next character goes after "b".
        let c = requests(&typed(&mut d, "c"), "splice");
        assert_eq!((c[0].1["at"].clone(), c[0].1["insert"].clone()), (json!(2), json!("c")));
        d.call(Call::Reply { token: c[0].0, result: Ok(json!({"change_set": 7})) });

        // Text as new as the field's edits shows, another writer's change and all.
        d.call(Call::Doc { node: area, event: diff("abc", 7) });
        assert_eq!(prop(&d, area, "_value"), "abc");
        d.call(Call::Doc { node: area, event: diff("abc, said Ada", 8) });
        assert_eq!(prop(&d, area, "_value"), "abc, said Ada");
    }

    /// A window with a table (a group that listens for keys) holding a card (an
    /// image that listens for clicks), and a toolbar with a button and a field.
    fn key_window(d: &mut Desktop, focusable: bool) -> u64 {
        open(
            d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"gap": 8}},
                {"op": "create", "id": 3, "type": "hstack", "props": {"gap": 8}},
                {"op": "create", "id": 4, "type": "button", "props": {"label": "Go"}},
                {"op": "create", "id": 5, "type": "text_field", "props": {"w": 100}},
                {"op": "create", "id": 6, "type": "group", "props": {"w": 300, "h": 200, "focusable": focusable}},
                {"op": "create", "id": 7, "type": "image", "props": {"x": 10, "y": 10, "w": 50, "h": 70}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 3, "child": 4, "index": 0},
                {"op": "insert", "parent": 3, "child": 5, "index": 1},
                {"op": "insert", "parent": 2, "child": 6, "index": 1},
                {"op": "insert", "parent": 6, "child": 7, "index": 0},
                {"op": "listen", "id": 4, "events": ["click"]},
                {"op": "listen", "id": 6, "events": ["key"]},
                {"op": "listen", "id": 7, "events": ["click"]}
            ]),
        )
    }

    fn keys_heard(out: &[Out]) -> Vec<(NodeId, Value)> {
        events(out).into_iter().filter(|(_, e, _)| e == "key").map(|(n, _, v)| (n, v)).collect()
    }

    /// With nothing focused, a window's key listener hears the keys, named as the
    /// web names them, with the modifiers held.
    #[test]
    fn a_key_listener_hears_keys_when_nothing_is_focused() {
        let mut d = desk();
        key_window(&mut d, false);
        assert_eq!(d.focus, None);
        let out = key(&mut d, Key::Left);
        let no_mods = json!({"shift": false, "ctrl": false, "alt": false, "logo": false});
        assert_eq!(keys_heard(&out), [(6, json!({"key": "ArrowLeft", "mods": no_mods}))]);
        let out = d
            .input(Input::Key {
                key: Key::Char('z'),
                mods: Mods { logo: true, shift: true, ..Mods::default() },
            })
            .1;
        assert_eq!(
            keys_heard(&out),
            [(6, json!({"key": "z", "mods": {"shift": true, "ctrl": false, "alt": false, "logo": true}}))]
        );
        assert_eq!(keys_heard(&key(&mut d, Key::Escape))[0].1["key"], "Escape", "Escape too, with no dialog");
    }

    /// A clicked card is focused; the keys it doesn't use go up to the table.
    /// What a focused widget uses stays with it.
    #[test]
    fn keys_a_focused_node_does_not_use_go_up_to_its_key_listener() {
        let mut d = desk();
        let w = key_window(&mut d, false);
        let (button, field, card) = (global(&d, w, 4), global(&d, w, 5), global(&d, w, 7));
        let at = center(&mut d, card);
        click(&mut d, at);
        assert_eq!(d.focus, Some(card));
        assert_eq!(
            keys_heard(&key(&mut d, Key::Enter)),
            [(
                6,
                json!({"key": "Enter", "mods": {"shift": false, "ctrl": false, "alt": false, "logo": false}})
            )]
        );
        // The button is outside the table: Enter presses it, and an arrow goes nowhere.
        d.set_focus(Some(button));
        let out = key(&mut d, Key::Enter);
        assert!(keys_heard(&out).is_empty());
        assert!(events(&out).iter().any(|(n, e, _)| *n == 4 && e == "click"), "{out:?}");
        assert!(keys_heard(&key(&mut d, Key::Down)).is_empty(), "no listener above the button");
        // Typing in the field is the field's.
        d.set_focus(Some(field));
        assert!(keys_heard(&typed(&mut d, "ab")).is_empty());
        assert_eq!(d.text_value(field), "ab");
    }

    /// An open dialog keeps the keys: Escape cancels it, and the table behind
    /// hears nothing.
    #[test]
    fn a_dialog_keeps_keys_from_the_listeners_behind_it() {
        let mut d = desk();
        let w = key_window(&mut d, false);
        commit(
            &mut d,
            9,
            w,
            json!([
                {"op": "create", "id": 20, "type": "dialog", "props": {}},
                {"op": "create", "id": 21, "type": "label", "props": {"text": "Won"}},
                {"op": "insert", "parent": 2, "child": 20, "index": 2},
                {"op": "insert", "parent": 20, "child": 21, "index": 0},
                {"op": "listen", "id": 20, "events": ["cancel"]}
            ]),
        );
        assert!(keys_heard(&key(&mut d, Key::Left)).is_empty());
        let out = key(&mut d, Key::Escape);
        assert!(keys_heard(&out).is_empty());
        assert!(events(&out).iter().any(|(n, e, _)| *n == 20 && e == "cancel"), "{out:?}");
    }

    /// A slider uses the arrows, and passes the keys it doesn't use on: a video
    /// player's Space reaches its dialog while the seek slider has the focus.
    #[test]
    fn keys_a_focused_slider_does_not_use_go_up_to_its_key_listener() {
        let mut d = desk();
        let w = key_window(&mut d, false);
        commit(
            &mut d,
            9,
            w,
            json!([
                {"op": "create", "id": 20, "type": "dialog", "props": {}},
                {"op": "create", "id": 21, "type": "slider", "props": {"value": 0, "min": 0, "max": 60, "step": 5}},
                {"op": "insert", "parent": 2, "child": 20, "index": 2},
                {"op": "insert", "parent": 20, "child": 21, "index": 0},
                {"op": "listen", "id": 20, "events": ["key"]}
            ]),
        );
        let slider = global(&d, w, 21);
        assert_eq!(d.focus, Some(slider), "the dialog focused its slider");
        assert!(keys_heard(&key(&mut d, Key::Right)).is_empty(), "the slider's own");
        assert_eq!(d.scene.node(slider).unwrap().props.get("value").and_then(Value::as_f64), Some(5.0));
        assert_eq!(
            keys_heard(&key(&mut d, Key::Char(' '))),
            [(20, json!({"key": " ", "mods": {"shift": false, "ctrl": false, "alt": false, "logo": false}}))]
        );
        assert_eq!(keys_heard(&key(&mut d, Key::Char('l'))).len(), 1);
    }

    /// A key listener marked `focusable` is a Tab stop, so the keyboard can get
    /// back to it from the toolbar; one that isn't, isn't.
    #[test]
    fn a_focusable_key_listener_is_a_tab_stop() {
        let mut d = desk();
        let w = key_window(&mut d, true);
        let (button, field, table) = (global(&d, w, 4), global(&d, w, 5), global(&d, w, 6));
        let stops: Vec<NodeId> = (0..3)
            .map(|_| {
                key(&mut d, Key::Tab);
                d.focus.unwrap()
            })
            .collect();
        assert_eq!(stops, [button, field, table]);
        assert_eq!(keys_heard(&key(&mut d, Key::Right))[0].0, 6, "focused, it hears keys");
        let mut d = desk();
        let w = key_window(&mut d, false);
        let stops: Vec<NodeId> = (0..3)
            .map(|_| {
                key(&mut d, Key::Tab);
                d.focus.unwrap()
            })
            .collect();
        assert_eq!(stops, [global(&d, w, 4), global(&d, w, 5), global(&d, w, 4)]);
    }

    /// Apps that listen hear where the caret and selection are, and can select
    /// text and focus a field; Command-Up stays in a text area.
    #[test]
    fn apps_hear_and_move_the_caret_and_selection() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 8, "gap": 8}},
                {"op": "create", "id": 3, "type": "text_area", "props": {"value": "hello world", "w": 300, "h": 120}},
                {"op": "create", "id": 4, "type": "text_field", "props": {}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1},
                {"op": "listen", "id": 3, "events": ["select"]}
            ]),
        );
        let (area, field) = (global(&d, w, 3), global(&d, w, 4));
        let commit = |d: &mut Desktop, ops: Value| {
            d.call(request(9, "commit", json!({"window": w, "ops": ops}), false))
        };
        let out = commit(&mut d, json!([{"op": "set", "id": 3, "props": {"undo_group": "x"}}]));
        assert!(matches!(out.last(), Some(Out::Respond { result: Err(_), .. })), "{out:?}");
        let selects = |out: &[Out]| -> Vec<Value> {
            events(out).into_iter().filter(|(_, e, _)| e == "select").map(|(_, _, v)| v).collect()
        };
        let out = commit(&mut d, json!([{"op": "set", "id": 3, "props": {"selection": [6, 11]}}]));
        assert_eq!(selects(&out), [json!([6, 11])]);
        assert_eq!(d.edits[&area].selected_text(), "world");
        assert_eq!(
            prop(&d, area, "_sel").as_array().map(Vec::len),
            Some(1),
            "highlighted, though not focused"
        );
        assert_eq!(prop(&d, area, "selection"), Value::Null, "a request, not a prop");
        // The same selection again is no news; a key that moves the caret is.
        assert!(
            selects(&commit(&mut d, json!([{"op": "set", "id": 3, "props": {"selection": [6, 11]}}])))
                .is_empty()
        );
        commit(&mut d, json!([{"op": "set", "id": 3, "props": {"focus": true}}]));
        assert_eq!(d.focus, Some(area));
        let out = d.input(Input::Key { key: Key::Up, mods: Mods { logo: true, ..Mods::default() } }).1;
        assert_eq!(selects(&out), [json!([0, 0])], "Command-Up: the text's start");
        assert!(
            d.apps.frame_of(w).is_some_and(|f| prop(&d, f, "w").as_f64() != Some(1280.0)),
            "not maximized"
        );
        // A field that doesn't listen says nothing; focus moves to it on request.
        commit(&mut d, json!([{"op": "set", "id": 4, "props": {"focus": true}}]));
        assert_eq!(d.focus, Some(field));
        assert!(selects(&typed(&mut d, "hi")).is_empty());
        let out = commit(&mut d, json!([{"op": "set", "id": 3, "props": {"selection": "all"}}]));
        assert!(matches!(out.last(), Some(Out::Respond { result: Err(_), .. })), "{out:?}");
    }

    /// Command-Z undoes a bound field's last run of typing through db, by its
    /// change sets; Command-Shift-Z undoes the undos.
    #[test]
    fn command_z_undoes_a_bound_fields_edits_through_db() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "text_area", "props": {"bind": {"doc": "d1", "path": "body"}, "w": 300, "h": 120}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0}
            ]),
        );
        let area = global(&d, w, 2);
        let requests = |out: &[Out], m: &str| -> Vec<(u64, Value)> {
            out.iter()
                .filter_map(|o| match o {
                    Out::Request { token, method, params, .. } if method == m => {
                        Some((*token, params.clone()))
                    }
                    _ => None,
                })
                .collect()
        };
        let at = center(&mut d, area);
        click(&mut d, at);
        let typing = requests(&typed(&mut d, "ab"), "splice");
        assert_eq!(typing.len(), 2);
        for (i, (token, _)) in typing.iter().enumerate() {
            d.call(Call::Reply { token: *token, result: Ok(json!({"change_set": 10 + i})) });
        }
        let cmd = |shift| Mods { logo: true, shift, ..Mods::default() };
        let undos = requests(&d.input(Input::Key { key: Key::Char('z'), mods: cmd(false) }).1, "undo");
        assert_eq!(
            undos.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(),
            [
                json!({"change_set": 11, "as": "org.example.test"}),
                json!({"change_set": 10, "as": "org.example.test"})
            ],
            "the run of typing, newest first, as the app"
        );
        for (i, (token, _)) in undos.iter().enumerate() {
            d.call(Call::Reply { token: *token, result: Ok(json!({"change_set": 20 + i})) });
        }
        assert!(
            requests(&d.input(Input::Key { key: Key::Char('z'), mods: cmd(false) }).1, "undo").is_empty()
        );
        // The app's own change sets (a replace, say) undo as a step too.
        let ops = json!([{"op": "set", "id": 2, "props": {"undo_group": [30, 31]}}]);
        d.call(request(9, "commit", json!({"window": w, "ops": ops}), false));
        let undos = requests(&d.input(Input::Key { key: Key::Char('z'), mods: cmd(false) }).1, "undo");
        let sets: Vec<Value> = undos.iter().map(|(_, p)| p["change_set"].clone()).collect();
        assert_eq!(sets, [json!(31), json!(30)]);
        // Redo waits for db to answer the undo.
        assert!(requests(&d.input(Input::Key { key: Key::Char('Z'), mods: cmd(true) }).1, "undo").is_empty());
        for (i, (token, _)) in undos.iter().enumerate() {
            d.call(Call::Reply { token: *token, result: Ok(json!({"change_set": 40 + i})) });
        }
        let redos = requests(&d.input(Input::Key { key: Key::Char('Z'), mods: cmd(true) }).1, "undo");
        let sets: Vec<Value> = redos.iter().map(|(_, p)| p["change_set"].clone()).collect();
        assert_eq!(sets, [json!(41), json!(40)], "redo undoes the undos");
    }

    #[test]
    fn images_load_their_blob_once_and_draw_its_pixels() {
        let mut d = desk();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 3, 2);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&[200u8; 18]).unwrap();
        }
        let hash = "ab".repeat(32);
        let out = d.call(request(7, "open_window", json!({"title": "Pics"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        let ops = json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {}},
            {"op": "create", "id": 3, "type": "image", "props": {"blob": hash}},
            {"op": "create", "id": 4, "type": "image", "props": {"blob": hash}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1}
        ]);
        let out = d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let fetches: Vec<_> = out.iter().filter(|o| matches!(o, Out::FetchBlob { .. })).collect();
        let me = Some("org.example.test".to_owned());
        assert_eq!(
            fetches,
            [&Out::FetchBlob { hash: hash.clone(), app: me.clone() }],
            "once for both, as the app"
        );
        assert!(d.draw_list().layers.iter().all(|l| l.images.is_empty()), "a placeholder until it loads");
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(png) });
        let img = global(&d, window, 3);
        assert!(d.prop(img, "_px").is_none(), "still a placeholder while it decodes");
        assert_eq!(prop(&d, img, "_iw"), json!(3), "though laid out at its size, from its header");
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!((prop(&d, img, "_iw"), prop(&d, img, "_ih")), (json!(3), json!(2)));
        let list = d.draw_list();
        let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
        assert_eq!(drawn.len(), 2);
        assert!(drawn.iter().all(|i| i.pixels.as_ref().is_some_and(|p| p.width == 3)));
        // A bad blob is logged and leaves the placeholder.
        d.call(Call::Blob { hash: "cd".repeat(32), app: me.clone(), result: Ok(b"junk".to_vec()) });
        d.call(Call::Blob { hash: "é".repeat(40), app: me.clone(), result: Err("gone".into()) });
        assert!(d.finish_decoding(DECODE_WAIT));
        assert!(!d.decoding_images());
        // A name that isn't a hash (here, one a byte-slicing log line would have
        // cut mid-character) is never fetched.
        let ops = json!([
            {"op": "create", "id": 5, "type": "image", "props": {"blob": "é".repeat(40)}},
            {"op": "create", "id": 6, "type": "image", "props": {"blob": "../../etc/passwd"}},
            {"op": "insert", "parent": 2, "child": 5, "index": 2},
            {"op": "insert", "parent": 2, "child": 6, "index": 3}
        ]);
        let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
        assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
    }

    #[test]
    fn an_image_given_another_blob_loads_and_draws_the_new_one() {
        let mut d = desk();
        let png = |w: u32| {
            let mut out = Vec::new();
            let mut enc = png::Encoder::new(&mut out, w, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&vec![50u8; 3 * w as usize]).unwrap();
            out
        };
        let (back, face) = ("ba".repeat(32), "fa".repeat(32));
        let out = d.call(request(7, "open_window", json!({"title": "Cards"}), true));
        let window = match &out[..] {
            [Out::Part { data, .. }] => data["window"].as_u64().unwrap(),
            other => panic!("{other:?}"),
        };
        let ops = json!([
            {"op": "create", "id": 2, "type": "image", "props": {"blob": back}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let me = Some("org.example.test".to_owned());
        d.call(Call::Blob { hash: back.clone(), app: me.clone(), result: Ok(png(2)) });
        assert!(d.finish_decoding(DECODE_WAIT));
        // Turned face up: the same node shows another blob.
        let ops = json!([{"op": "set", "id": 2, "props": {"blob": face}}]);
        let out = d.call(request(9, "commit", json!({"window": window, "ops": ops}), false));
        let fetches: Vec<_> = out.iter().filter(|o| matches!(o, Out::FetchBlob { .. })).collect();
        assert_eq!(
            fetches,
            [&Out::FetchBlob { hash: face.clone(), app: me.clone() }],
            "the new blob is fetched"
        );
        d.call(Call::Blob { hash: face.clone(), app: me.clone(), result: Ok(png(5)) });
        assert!(d.finish_decoding(DECODE_WAIT));
        let img = global(&d, window, 2);
        assert_eq!(prop(&d, img, "_iw"), json!(5), "laid out at the new picture's size");
        let list = d.draw_list();
        let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].blob, face);
        assert!(drawn[0].pixels.as_ref().is_some_and(|p| p.width == 5), "drawing the new pixels");
        // Back again: already loaded, so nothing to fetch.
        let ops = json!([{"op": "set", "id": 2, "props": {"blob": back}}]);
        let out = d.call(request(10, "commit", json!({"window": window, "ops": ops}), false));
        assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
        assert_eq!(prop(&d, img, "_iw"), json!(2));
    }

    fn grant(d: &mut Desktop, version: i64, grants: Value) {
        d.call(Call::Grants(serde_json::from_value(json!({"version": version, "grants": grants})).unwrap()));
    }

    #[test]
    fn an_apps_images_show_only_once_it_may_read_them() {
        let mut d = desk();
        let mut png = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png, 1, 1);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&[9u8; 3]).unwrap();
        }
        let hash = "ef".repeat(32);
        let image = json!([{"op": "create", "id": 2, "type": "image", "props": {"blob": hash}}, {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
        let a = open(&mut d, 10, image.clone());
        d.call(Call::Blob {
            hash: hash.clone(),
            app: Some("org.example.test".into()),
            result: Ok(png.clone()),
        });
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(1));
        // Another app showing the same blob is checked on its own: the cached
        // pixels aren't shown until db says it may read it.
        let other = Some(Sender::App { app: "org.example.other".into(), conn: 4 });
        let out = d.call(Call::Request {
            id: 20,
            from: other.clone(),
            method: "open_window".into(),
            params: json!({"title": "B"}),
            stream: true,
        });
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let b = data["window"].as_u64().unwrap();
        let out = d.call(Call::Request {
            id: 21,
            from: other,
            method: "commit".into(),
            params: json!({"window": b, "ops": image}),
            stream: false,
        });
        assert!(
            out.contains(&Out::FetchBlob { hash: hash.clone(), app: Some("org.example.other".into()) }),
            "{out:?}"
        );
        assert!(d.prop(global(&d, b, 2), "_iw").is_none(), "nothing shown yet");
        d.call(Call::Blob {
            hash: hash.clone(),
            app: Some("org.example.other".into()),
            result: Err("permission_denied".into()),
        });
        assert!(d.prop(global(&d, b, 2), "_iw").is_none(), "denied: still nothing");
        assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(1), "the first app's stays");
        // When the first app's grants change, its image is checked again.
        grant(
            &mut d,
            3,
            json!([{"id": 1, "app": "org.example.test", "capability": "network", "granted": 0, "by": "t"}]),
        );
        assert_eq!(prop(&d, global(&d, a, 2), "_iw"), json!(0));
    }

    /// Long enough for a worker to decode a few small PNGs on a loaded machine.
    const DECODE_WAIT: Duration = Duration::from_secs(20);

    /// A grey PNG `w` by `h`.
    fn grey_png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&vec![99; (w * h) as usize]).unwrap();
        out
    }

    /// A window of `n` image nodes (ids 10 on), each its own blob, and the blobs.
    fn image_grid(d: &mut Desktop, request_id: u64, n: usize) -> (u64, Vec<String>) {
        let hashes: Vec<String> = (0..n).map(|i| format!("{request_id:032x}{:032x}", i + 1)).collect();
        let mut ops = vec![json!({"op": "create", "id": 2, "type": "grid", "props": {"columns": 8}})];
        ops.push(json!({"op": "insert", "parent": 1, "child": 2, "index": 0}));
        for (i, hash) in hashes.iter().enumerate() {
            let id = 10 + i as u64;
            ops.push(
                json!({"op": "create", "id": id, "type": "image", "props": {"blob": hash, "w": 40, "h": 40}}),
            );
            ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
        }
        (open(d, request_id, Value::Array(ops)), hashes)
    }

    /// Start decoding what's arrived, as the next frame would, and wait for it
    /// all, without showing any of it.
    fn decode_all(d: &mut Desktop) {
        d.relayout();
        d.start_arrived();
        assert!(d.decodes.wait(DECODE_WAIT));
    }

    /// How many of the window's image nodes show their pixels.
    fn images_shown(d: &mut Desktop) -> usize {
        d.draw_list().layers.iter().flat_map(|l| &l.images).filter(|i| i.pixels.is_some()).count()
    }

    #[test]
    fn images_decode_off_the_frame_loop_and_show_placeholders_until_then() {
        let mut d = desk();
        let (w, hashes) = image_grid(&mut d, 30, 3);
        let me = Some("org.example.test".to_owned());
        let placeholders = |d: &mut Desktop| {
            let list = d.draw_list();
            let quads =
                list.layers.iter().flat_map(|l| &l.quads).filter(|q| q.rect.w == 40.0 && q.rect.h == 40.0);
            quads.count()
        };
        assert_eq!(placeholders(&mut d), 3, "grey boxes until the blobs come");
        for hash in &hashes {
            d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(40, 40)) });
        }
        // Arriving decodes nothing here: the tiles are still boxes, however long
        // the workers take, until a frame picks the pixels up.
        assert!(d.decoding_images());
        assert_eq!(images_shown(&mut d), 0);
        assert_eq!(placeholders(&mut d), 3);
        let now = Instant::now();
        assert!(d.next_wake(now) <= now + Duration::from_millis(16), "frames come while images decode");
        decode_all(&mut d);
        assert_eq!(images_shown(&mut d), 0, "decoded, but not until the next frame");
        d.tick(Instant::now());
        assert_eq!(images_shown(&mut d), 3);
        assert_eq!(placeholders(&mut d), 0);
        assert_eq!(prop(&d, global(&d, w, 10), "_iw"), json!(40));
        assert!(!d.decoding_images());
        // (Once the window has finished opening.)
        let later = Instant::now() + Duration::from_secs(5);
        d.tick(later);
        assert!(d.next_wake(later) > later + Duration::from_millis(16), "and no more frames for them");
        // Shown again, they come from the cache, at once.
        let ops = json!([
            {"op": "create", "id": 50, "type": "image", "props": {"blob": hashes[0]}},
            {"op": "insert", "parent": 2, "child": 50, "index": 3}
        ]);
        let out = d.call(request(31, "commit", json!({"window": w, "ops": ops}), false));
        assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
        assert_eq!(prop(&d, global(&d, w, 50), "_iw"), json!(40));
        assert!(!d.decoding_images());
    }

    #[test]
    fn a_frame_uploads_only_a_few_new_images() {
        let mut d = desk();
        // 256x256 is 256 KB of pixels: four fit in a megabyte.
        d.set_upload_budget(1024 * 1024, 16);
        let (_, hashes) = image_grid(&mut d, 30, 18);
        let me = Some("org.example.test".to_owned());
        for hash in &hashes {
            d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
        }
        decode_all(&mut d);
        let mut shown = Vec::new();
        while d.decoding_images() {
            d.tick(Instant::now());
            shown.push(images_shown(&mut d));
        }
        assert_eq!(shown, [4, 8, 12, 16, 18], "four a frame");
    }

    /// A 32x16 JPEG, red on the left and blue on the right.
    const COLOR_JPEG: &[u8] = include_bytes!("../testdata/color.jpg");

    /// A window with image nodes (ids 10 on) of `sizes`, each with `fit`, all
    /// showing one blob; returns the window, the blob, and the fetch answered.
    fn same_blob_at(d: &mut Desktop, sizes: &[(u32, u32)], fit: &str) -> (u64, String) {
        let hash = "4a".repeat(32);
        let mut ops = vec![json!({"op": "create", "id": 2, "type": "vstack", "props": {}})];
        ops.push(json!({"op": "insert", "parent": 1, "child": 2, "index": 0}));
        for (i, (w, h)) in sizes.iter().enumerate() {
            let id = 10 + i as u64;
            let props = json!({"blob": hash, "w": w, "h": h, "fit": fit});
            ops.push(json!({"op": "create", "id": id, "type": "image", "props": props}));
            ops.push(json!({"op": "insert", "parent": 2, "child": id, "index": i}));
        }
        let w = open(d, 40, Value::Array(ops));
        let me = Some("org.example.test".to_owned());
        d.call(Call::Blob { hash: hash.clone(), app: me, result: Ok(COLOR_JPEG.to_vec()) });
        (w, hash)
    }

    /// The size of the pixels the desktop holds for `hash`.
    fn decoded_size(d: &Desktop, hash: &str) -> Option<(u32, u32)> {
        d.images.get(hash)?.image.as_ref().map(|i| (i.width, i.height))
    }

    #[test]
    fn images_decode_at_the_size_they_are_shown() {
        let mut d = desk();
        // Shown 4x2, the 32x16 JPEG decodes at an eighth; laid out at its own
        // size from its header first, though its node gives a box.
        let (w, hash) = same_blob_at(&mut d, &[(4, 2)], "fill");
        let img = global(&d, w, 10);
        assert_eq!((prop(&d, img, "_iw"), prop(&d, img, "_ih")), (json!(32), json!(16)));
        assert!(prop(&d, img, "_px").is_null());
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!(decoded_size(&d, &hash), Some((4, 2)));
        assert_eq!(prop(&d, img, "_px"), json!(true));
        assert_eq!(prop(&d, img, "_iw"), json!(32), "still its own size, not the decoded one");

        // Grown, it's fetched again and decoded bigger; the small one shows
        // meanwhile.
        let ops = json!([{"op": "set", "id": 10, "props": {"w": 16, "h": 8}}]);
        let out = d.call(request(41, "commit", json!({"window": w, "ops": ops}), false));
        let me = Some("org.example.test".to_owned());
        assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: me.clone() }), "{out:?}");
        assert_eq!(images_shown(&mut d), 1, "the small pixels, stretched, until then");
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
        let list = d.draw_list();
        let drawn: Vec<_> = list.layers.iter().flat_map(|l| &l.images).collect();
        assert_eq!(drawn[0].pixels.as_ref().map(|p| p.width), Some(16), "drawn with the new pixels");

        // Shrunk again, it keeps the bigger pixels (no decoding back and forth).
        let ops = json!([{"op": "set", "id": 10, "props": {"w": 4, "h": 2}}]);
        let out = d.call(request(42, "commit", json!({"window": w, "ops": ops}), false));
        assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "{out:?}");
        assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
        // Shown whole, it decodes whole, and that's as big as it gets.
        let ops = json!([{"op": "set", "id": 10, "props": {"w": 64, "h": 32}}]);
        d.call(request(43, "commit", json!({"window": w, "ops": ops}), false));
        d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(COLOR_JPEG.to_vec()) });
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
        let ops = json!([{"op": "set", "id": 10, "props": {"w": 128, "h": 64}}]);
        let out = d.call(request(44, "commit", json!({"window": w, "ops": ops}), false));
        assert!(!out.iter().any(|o| matches!(o, Out::FetchBlob { .. })), "already whole: {out:?}");
    }

    #[test]
    fn one_blob_shown_at_two_sizes_decodes_once_for_the_bigger() {
        let mut d = desk();
        let (_, hash) = same_blob_at(&mut d, &[(4, 2), (16, 8)], "fill");
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!(decoded_size(&d, &hash), Some((16, 8)));
        assert_eq!(images_shown(&mut d), 2);
        d.relayout();
        assert!(!d.take_outs().iter().any(|o| matches!(o, Out::FetchBlob { .. })), "nothing to grow");
        // At a 2x scale both need twice the pixels.
        let mut d2 = desk();
        d2.set_pixel_scale(2.0);
        let (_, hash) = same_blob_at(&mut d2, &[(4, 2), (8, 4)], "fill");
        assert!(d2.finish_decoding(DECODE_WAIT));
        assert_eq!(decoded_size(&d2, &hash), Some((16, 8)));
    }

    #[test]
    fn cover_crops_to_the_box_and_contain_fits_inside_it() {
        let mut d = desk();
        // The 32x16 picture in 10x10 boxes.
        let (_, hash) = same_blob_at(&mut d, &[(10, 10)], "cover");
        assert!(d.finish_decoding(DECODE_WAIT));
        // Covering a 10x10 box it's drawn 20x10, more than a half (16x8) gives,
        // so it decodes whole.
        assert_eq!(decoded_size(&d, &hash), Some((32, 16)));
        let list = d.draw_list();
        let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
        assert_eq!((item.rect.w, item.rect.h), (10.0, 10.0), "the box");
        assert_eq!(item.uv, crate::scene::Rect { x: 0.25, y: 0.0, w: 0.5, h: 1.0 }, "the middle half");

        let mut d = desk();
        let (_, _) = same_blob_at(&mut d, &[(10, 10)], "contain");
        assert!(d.finish_decoding(DECODE_WAIT));
        let list = d.draw_list();
        let item = list.layers.iter().flat_map(|l| &l.images).next().unwrap().clone();
        assert_eq!((item.rect.w, item.rect.h), (10.0, 5.0), "all of it, inside the box");
        assert_eq!(item.uv, crate::scene::Rect::UNIT);
    }

    #[test]
    fn decodes_for_images_gone_are_cancelled() {
        let mut d = desk();
        let (w, hashes) = image_grid(&mut d, 30, 40);
        let me = Some("org.example.test".to_owned());
        for hash in &hashes {
            d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(256, 256)) });
        }
        // All but the first two go, before (most likely) the workers reach them.
        let ops: Vec<Value> = (12..50).map(|id| json!({"op": "destroy", "id": id})).collect();
        let out = d.call(request(31, "commit", json!({"window": w, "ops": ops}), false));
        assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
        d.tick(Instant::now());
        assert!(d.decodes.has(&hashes[0]) || d.images.contains_key(&hashes[0]));
        assert!(hashes[2..].iter().all(|h| !d.decodes.has(h)), "cancelled");
        assert!(d.finish_decoding(DECODE_WAIT));
        assert_eq!(images_shown(&mut d), 2);
        // What the workers had finished of the rest is thrown away, not cached.
        std::thread::sleep(Duration::from_millis(100));
        d.tick(Instant::now());
        assert!(!d.decoding_images());
        assert!(hashes[2..].iter().all(|h| !d.images.contains_key(h)), "none of the rest cached");
        // A window closed with its decodes under way leaves nothing behind either.
        let (_, more) = image_grid(&mut d, 33, 5);
        for hash in &more {
            d.call(Call::Blob { hash: hash.clone(), app: me.clone(), result: Ok(grey_png(64, 64)) });
        }
        d.call(Call::Cancel { id: 33 });
        d.tick(Instant::now());
        assert!(!d.decoding_images(), "cancelled with the window");
        assert!(d.finish_decoding(DECODE_WAIT));
        assert!(more.iter().all(|h| !d.images.contains_key(h)));
    }

    #[test]
    fn secret_fields_show_bullets_and_keep_off_the_clipboard() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10}},
                {"op": "create", "id": 3, "type": "text_field", "props": {"secret": true}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0}
            ]),
        );
        let field = global(&d, w, 3);
        let at = center(&mut d, field);
        click(&mut d, at);
        let out = typed(&mut d, "hunter2");
        assert!(
            out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["value"] == "hunter2")),
            "the app hears the text"
        );
        let list = d.draw_list();
        let shown: Vec<_> = list
            .layers
            .iter()
            .flat_map(|l| &l.texts)
            .filter(|t| t.node == field)
            .map(|t| t.text.clone())
            .collect();
        assert_eq!(shown, ["•••••••"]);
        d.clipboard.text = "before".into();
        let cmd = Mods { logo: true, ..Mods::default() };
        d.input(Input::Key { key: Key::Char('a'), mods: cmd });
        d.input(Input::Key { key: Key::Char('c'), mods: cmd });
        d.input(Input::Key { key: Key::Char('x'), mods: cmd });
        assert_eq!(d.clipboard.text, "before");
        assert_eq!(prop(&d, field, "_value"), "hunter2", "cut did nothing");
    }

    #[test]
    fn a_dialog_takes_the_focus_when_it_opens() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10}},
                {"op": "create", "id": 3, "type": "button", "props": {"label": "Join"}},
                {"op": "create", "id": 4, "type": "dialog", "props": {"hidden": true}},
                {"op": "create", "id": 5, "type": "text_field", "props": {"secret": true}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1},
                {"op": "insert", "parent": 4, "child": 5, "index": 0}
            ]),
        );
        assert_eq!(d.focus, None);
        let show = json!({"window": w, "ops": [{"op": "set", "id": 4, "props": {"hidden": false}}]});
        d.call(request(9, "commit", show, false));
        assert_eq!(d.focus, Some(global(&d, w, 5)), "typing goes to the password field");
        let out = typed(&mut d, "pw");
        assert!(out.iter().any(|o| matches!(o, Out::Part { data, .. } if data["value"] == "pw")));
    }

    #[test]
    fn apps_can_ask_about_the_screen() {
        let mut d = desk();
        let out = d.call(request(1, "screen", Value::Null, false));
        assert_eq!(
            out,
            [Out::Respond {
                id: 1,
                result: Ok(json!({"width": 1280, "height": 800, "workspaces": 4, "workspace": 1}))
            }]
        );
    }

    #[test]
    fn reading_the_clipboard_takes_a_grant() {
        let mut d = desk();
        d.call(request(1, "set_clipboard", json!({"text": "secret"}), false));
        let out = d.call(request(2, "get_clipboard", Value::Null, false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"),
            "{out:?}"
        );
        grant(
            &mut d,
            1,
            json!([{"id": 1, "app": "org.example.test", "capability": "clipboard", "granted": 0, "by": "t"}]),
        );
        let out = d.call(request(3, "get_clipboard", Value::Null, false));
        assert_eq!(out, [Out::Respond { id: 3, result: Ok(json!({"text": "secret"})) }]);
        // An older table doesn't undo a newer one.
        grant(&mut d, 0, json!([]));
        assert!(matches!(
            &d.call(request(4, "get_clipboard", Value::Null, false))[..],
            [Out::Respond { result: Ok(_), .. }]
        ));
    }

    fn prompt_call(id: u64, from: Option<Sender>) -> Call {
        let params =
            json!({"app": "org.example.photos", "name": "Photos", "asks": ["read your Image documents"]});
        Call::Request { id, from, method: "prompt".into(), params, stream: false }
    }

    fn perm() -> Option<Sender> {
        Some(Sender::Service("perm".into()))
    }

    #[test]
    fn prompts_come_only_from_perm_and_take_all_input_until_answered() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let out = d.call(prompt_call(1, app()));
        assert!(matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "permission_denied"));
        assert!(d.scene.node(prompt::PROMPT).is_none());

        assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the user");
        assert!(d.call(prompt_call(3, perm())).is_empty(), "queued behind the first");
        // It's drawn over everything, the top bar included.
        let list = d.draw_list();
        let last = list.layers.last().unwrap();
        assert!(last.texts.iter().any(|t| t.text == "“Photos” would like to"), "the top layer");
        // Clicking a window under it does nothing.
        let button = global(&d, w, 3);
        let at = center(&mut d, button);
        let out = click(&mut d, at);
        assert!(out.is_empty(), "{out:?}");
        // Enter refuses (Don't allow has the focus); then Tab and Enter allow the next.
        let (_, out) = d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
        assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
        assert!(d.scene.node(prompt::PROMPT).is_some(), "the next one");
        d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
        let (_, out) = d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
        assert_eq!(out, [Out::Respond { id: 3, result: Ok(json!({"allow": true})) }]);
        assert!(d.scene.node(prompt::PROMPT).is_none());
        assert!(!click(&mut d, at).is_empty(), "windows hear presses again");
    }

    fn inject(id: u64, from: Option<Sender>, events: Value) -> Call {
        Call::Request {
            id,
            from,
            method: "inspect_input".into(),
            params: json!({ "events": events }),
            stream: false,
        }
    }

    fn refused(out: &[Out], id: u64) -> String {
        match out.last() {
            Some(Out::Respond { id: i, result: Err(e) }) if *i == id && e.code == "permission_denied" => {
                e.message.clone()
            }
            _ => panic!("expected a refusal of {id}: {out:?}"),
        }
    }

    #[test]
    fn injected_clicks_reach_apps_as_a_persons_do() {
        let mut d = desk();
        d.allow_injected_input(true);
        let w = open(&mut d, 7, widgets());
        let button = global(&d, w, 3);
        let (x, y) = center(&mut d, button);
        let out = d.call(inject(1, Some(Sender::Conn(9)), json!([{"kind": "click", "x": x, "y": y}])));
        let (answer, sent) = out.split_last().unwrap();
        assert_eq!(answer, &Out::Respond { id: 1, result: Ok(json!({"applied": 1})) });
        // What the click sent the app goes out ahead of the answer, as a real click's would.
        let mut real = desk();
        let rw = open(&mut real, 7, widgets());
        let rb = global(&real, rw, 3);
        let at = center(&mut real, rb);
        assert_eq!(sent, &click(&mut real, at)[..]);
        assert!(!sent.is_empty());
        // Unreadable events are refused before any is handled.
        let out = d.call(inject(2, Some(Sender::Conn(9)), json!([{"kind": "key", "key": "hyper"}])));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "bad_request"),
            "{out:?}"
        );
    }

    #[test]
    fn injected_input_is_refused_unless_allowed_and_never_from_apps() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let b = global(&d, w, 3);
        let at = center(&mut d, b);
        let click_at = json!([{"kind": "click", "x": at.0, "y": at.1}]);
        // Off unless the backend was started with --inject.
        assert!(refused(&d.call(inject(1, Some(Sender::Conn(9)), click_at.clone())), 1).contains("--inject"));
        d.allow_injected_input(true);
        // No app may, whatever it's granted.
        assert!(refused(&d.call(inject(2, app(), click_at.clone())), 2).contains("may not inject"));
        assert!(matches!(
            d.call(inject(3, perm(), click_at)).last(),
            Some(Out::Respond { result: Ok(_), .. })
        ));
    }

    #[test]
    fn injected_input_never_answers_a_prompt() {
        let mut d = desk();
        d.allow_injected_input(true);
        assert!(d.call(prompt_call(2, perm())).is_empty(), "waits for the person");
        let out = d.call(inject(
            1,
            Some(Sender::Conn(9)),
            json!([{"kind": "key", "key": "tab"}, {"kind": "key", "key": "enter"}]),
        ));
        assert!(refused(&out, 1).contains("prompt"));
        assert_eq!(out.len(), 1, "nothing answered the prompt: {out:?}");
        assert!(d.scene.node(prompt::PROMPT).is_some(), "still asking");
    }

    #[test]
    fn a_dragged_rows_line_follows_the_system_sheets_edits_unlike_the_prompt() {
        let mut d = desk();
        let (_, list) = reorderable(&mut d);
        d.call(Call::StyleSheets { sheets: vec![("system".into(), ":root { --accent: #ff0000 }".into())] });
        let red = crate::scene::Rgba([255, 0, 0, 255]);
        let r = list_rect(&mut d, list);
        press_at(&mut d, (r.x + r.w - 60.0, r.y + 30.0));
        move_to(&mut d, (r.x + r.w - 60.0, r.y + 50.0));
        assert!(d.scene.node(DROP + 2).is_some(), "the line shows");
        assert_eq!(d.scene.style(DROP + 2).var("accent"), red, "the line is in the edited accent");
        // The prompt keeps the built-in look, whatever the edits say.
        d.input(Input::Button { pressed: false });
        d.call(prompt_call(1, perm()));
        assert_ne!(d.scene.style(prompt::PROMPT).var("accent"), red);
    }

    #[test]
    fn prompts_answer_to_presses_and_go_when_perm_gives_up() {
        let mut d = desk();
        d.call(prompt_call(5, perm()));
        let shown = d.shown_prompt.unwrap();
        let mid = |r: Rect| (r.x + r.w / 2.0, r.y + r.h / 2.0);
        let (x, y) = mid(shown.allow);
        d.input(Input::MotionTo { x, y });
        let (_, out) = d.input(Input::Button { pressed: true });
        assert_eq!(out, [Out::Respond { id: 5, result: Ok(json!({"allow": true})) }]);
        d.call(prompt_call(6, perm()));
        d.call(Call::Cancel { id: 6 });
        assert!(d.scene.node(prompt::PROMPT).is_none(), "taken down");
        d.call(prompt_call(7, perm()));
        let (_, out) = d.input(Input::Key { key: Key::Escape, mods: Mods::default() });
        assert_eq!(out, [Out::Respond { id: 7, result: Ok(json!({"allow": false})) }]);
    }

    fn share_call(id: u64, from: Option<Sender>, method: &str, stream: bool) -> Call {
        Call::Request { id, from, method: method.into(), params: Value::Null, stream }
    }

    /// Put `d` to sleep as a tool would, then pretend the grace period has passed.
    fn sleep_past_grace(d: &mut Desktop) {
        let out = d.call(share_call(50, Some(Sender::Conn(9)), "sleep", false));
        assert_eq!(out, [Out::Respond { id: 50, result: Ok(Value::Null) }]);
        assert!(d.asleep());
        d.sleep.wake(Instant::now());
        d.sleep.sleep(Instant::now() - crate::sleep::GRACE);
    }

    #[test]
    fn the_display_sleeps_by_itself_after_no_input_for_the_set_time() {
        let mut d = desk();
        d.call(Call::SleepAfter { after: Some(Duration::from_secs(60)) });
        let t0 = Instant::now();
        assert!(d.next_wake(t0) <= t0 + Duration::from_secs(60), "the frame loop comes back for it");
        d.tick(t0 + Duration::from_secs(30));
        assert!(!d.asleep());
        // Input puts it off.
        d.input(Input::Motion { dx: 1.0, dy: 0.0 });
        let t1 = Instant::now();
        d.tick(t1 + Duration::from_secs(59));
        assert!(!d.asleep());
        d.tick(t1 + Duration::from_secs(60));
        assert!(d.asleep());
        // Set to never, it doesn't.
        d.wake();
        d.call(Call::SleepAfter { after: None });
        d.tick(Instant::now() + Duration::from_secs(24 * 60 * 60));
        assert!(!d.asleep());
    }

    #[test]
    fn a_shared_screen_doesnt_sleep_by_itself() {
        let mut d = desk();
        d.call(Call::SleepAfter { after: Some(Duration::from_secs(60)) });
        d.share_available(5900);
        d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
        assert!(d.share_wanted());
        let later = Instant::now() + Duration::from_secs(600);
        d.tick(later);
        assert!(!d.asleep());
        assert!(d.next_wake(later) > later, "and nothing's due");
    }

    #[test]
    fn apps_may_not_put_the_display_to_sleep() {
        let mut d = desk();
        for method in ["sleep", "wake"] {
            let out = d.call(share_call(1, settings(), method, false));
            assert!(
                matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
                "{out:?}"
            );
        }
        assert!(!d.asleep());
        // A tool may, and may wake it too.
        d.call(share_call(2, Some(Sender::Conn(9)), "sleep", false));
        assert!(d.asleep());
        let out = d.call(share_call(3, Some(Sender::Conn(9)), "wake", false));
        assert_eq!(out, [Out::Respond { id: 3, result: Ok(Value::Null) }]);
        assert!(!d.asleep());
    }

    #[test]
    fn the_click_that_wakes_the_display_lands_nowhere() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let go = global(&d, w, 8);
        let at = center(&mut d, go);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        sleep_past_grace(&mut d);
        // Pressed and let go on the button, but the display was dark.
        let mut out = d.input(Input::Button { pressed: true }).1;
        out.extend(d.input(Input::Button { pressed: false }).1);
        assert!(events(&out).is_empty(), "{out:?}");
        assert!(!d.asleep());
        assert!(d.scene.is_dirty(), "waking redraws");
        // Awake, the next click is the button's.
        let out = click(&mut d, at);
        assert_eq!(events(&out), [(8, "click".into(), Value::Null)]);
    }

    #[test]
    fn the_key_that_wakes_the_display_types_nothing() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let field = global(&d, w, 7);
        let at = center(&mut d, field);
        click(&mut d, at);
        sleep_past_grace(&mut d);
        assert!(typed(&mut d, "x").is_empty());
        assert!(!d.asleep());
        assert_eq!(prop(&d, field, "_value"), Value::Null, "the waking key typed nothing");
        let out = typed(&mut d, "y");
        assert!(events(&out).iter().any(|(_, e, v)| e == "change" && v == "y"), "{out:?}");
    }

    #[test]
    fn asleep_media_keys_work_and_input_in_the_grace_period_is_ignored() {
        let mut d = desk();
        d.call(share_call(1, Some(Sender::Conn(9)), "sleep", false));
        // Just gone to sleep: the hand leaving the mouse doesn't wake it.
        d.input(Input::Motion { dx: 3.0, dy: 1.0 });
        assert!(d.asleep());
        let (_, out) = d.input(Input::Media(crate::input::MediaKey::PlayPause));
        assert!(
            out.iter().any(|o| matches!(o, Out::Request { to, .. } if to == protocol::audio::SERVICE)),
            "{out:?}"
        );
        assert!(d.asleep(), "media keys don't wake it");
    }

    /// Answer the Apps menu's request for the installed apps: one, Notes.
    fn answer_apps(d: &mut Desktop, out: &[Out]) {
        let [Out::Request { token, .. }] = out else { panic!("{out:?}") };
        let docs = json!({"docs": [
            {"id": "a", "type": "App", "created": 1, "updated": 1, "data": {"id": "org.idealos.notes", "name": "Notes"}}
        ]});
        d.call(Call::Reply { token: *token, result: Ok(docs) });
    }

    #[test]
    fn the_apps_menu_ends_with_sleep_and_shut_down() {
        let mut d = desk();
        let out = click(&mut d, (20.0, 15.0));
        answer_apps(&mut d, &out);
        assert_eq!(d.menu.as_ref().unwrap().labels, ["Notes", "Sleep", "Shut Down"]);
        key(&mut d, Key::Down);
        let out = key(&mut d, Key::Enter);
        assert!(out.is_empty(), "launches nothing: {out:?}");
        assert!(d.asleep());
        assert!(d.scene.node(MENU).is_none());
    }

    #[test]
    fn shut_down_asks_first_and_then_asks_session() {
        let shutdowns = |out: &[Out]| {
            out.iter()
                .filter(|o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "shutdown"))
                .count()
        };
        let mut d = desk();
        let choose_shut_down = |d: &mut Desktop| {
            let out = click(d, (20.0, 15.0));
            answer_apps(d, &out);
            key(d, Key::End);
            key(d, Key::Up);
            key(d, Key::Down);
            key(d, Key::Down);
            key(d, Key::Enter)
        };
        // Chosen: nothing stops yet; a prompt asks, with Cancel focused.
        let out = choose_shut_down(&mut d);
        assert_eq!(shutdowns(&out), 0);
        assert!(d.scene.node(prompt::PROMPT).is_some(), "asks first");
        let out = key(&mut d, Key::Enter);
        assert_eq!(shutdowns(&out), 0, "Enter is Cancel");
        assert!(d.scene.node(prompt::PROMPT).is_none());
        // Chosen again and Shut Down pressed: session is asked to shut down.
        choose_shut_down(&mut d);
        let shown = d.shown_prompt.unwrap();
        let (x, y) = (shown.allow.x + 10.0, shown.allow.y + 10.0);
        d.input(Input::MotionTo { x, y });
        let mut out = d.input(Input::Button { pressed: true }).1;
        out.extend(d.input(Input::Button { pressed: false }).1);
        assert_eq!(shutdowns(&out), 1, "{out:?}");
        assert!(d.scene.node(prompt::PROMPT).is_none());
    }

    #[test]
    fn a_right_click_on_the_desktop_opens_the_apps_menu_there() {
        let mut d = desk();
        let out = right_click(&mut d, (600.0, 500.0));
        answer_apps(&mut d, &out);
        let m = d.menu.as_ref().expect("the menu is open");
        assert_eq!(m.labels, ["Notes", "Sleep", "Shut Down"]);
        assert_eq!((m.rect.x, m.rect.y), (600.0, 500.0), "at the pointer");
        let out = key(&mut d, Key::Enter);
        assert!(
            out.iter().any(
                |o| matches!(o, Out::Request { to, method, .. } if to == "session" && method == "launch")
            ),
            "{out:?}"
        );
        // Not on the top bar.
        assert!(right_click(&mut d, (600.0, 10.0)).is_empty());
    }

    fn settings() -> Option<Sender> {
        Some(Sender::App { app: "org.idealos.settings".into(), conn: 4 })
    }

    #[test]
    fn only_tools_and_apps_granted_share_may_turn_sharing_on() {
        let mut d = desk();
        d.share_available(5901);
        let denied = d.call(share_call(1, settings(), "share_start", false));
        assert!(
            matches!(&denied[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{denied:?}"
        );
        assert!(!d.share_wanted());
        grant(
            &mut d,
            1,
            json!([{"id": 1, "app": "org.idealos.settings", "capability": "share", "granted": 0, "by": "t"}]),
        );
        assert!(d.call(share_call(2, settings(), "share_start", false)).is_empty(), "waits for the backend");
        assert!(d.share_wanted());
        let not_streamed = d.call(share_call(3, settings(), "share_watch", false));
        assert!(matches!(&not_streamed[..], [Out::Respond { result: Err(_), .. }]), "{not_streamed:?}");
        // A tool may too.
        let watch = d.call(share_call(4, Some(Sender::Conn(9)), "share_watch", true));
        assert_eq!(watch, [Out::Part { id: 4, data: json!({"state": "off", "port": 5901}) }]);
    }

    #[test]
    fn sharing_is_unavailable_until_the_backend_says_it_can() {
        let mut d = desk();
        let out = d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == "unavailable"),
            "{out:?}"
        );
        assert!(!d.share_wanted());
    }

    #[test]
    fn a_viewer_is_asked_about_and_the_top_bar_stops_sharing() {
        let mut d = desk();
        d.share_available(5901);
        let tool = || Some(Sender::Conn(9));
        d.call(share_call(1, tool(), "share_start", false));
        d.share_started(Ok(()));
        let out = d.take_outs();
        assert!(matches!(&out[..], [Out::Respond { id: 1, result: Ok(_) }]), "{out:?}");
        assert_eq!(prop(&d, 25, "label"), "● Sharing");
        assert_eq!(prop(&d, 25, "hidden"), false);

        // A viewer connects: the trusted prompt asks, and it gets nothing yet.
        assert!(d.share_viewer_joined(7, "192.168.1.30:51234"));
        let list = d.draw_list();
        let top = list.layers.last().unwrap();
        assert!(top.texts.iter().any(|t| t.text == "Let another computer watch your screen?"));
        assert!(top.texts.iter().any(|t| t.text == "Connected to screen sharing from 192.168.1.30:51234"));
        assert!(d.take_share_verdicts().is_empty());
        // Enter refuses (Don't allow has the focus), and the address can't ask again soon.
        d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
        assert_eq!(d.take_share_verdicts(), [(7, false)]);
        assert!(d.scene.node(prompt::PROMPT).is_none());
        assert!(!d.share_viewer_joined(8, "192.168.1.30:51300"), "turned down a moment ago");
        assert!(d.scene.node(prompt::PROMPT).is_none());

        // Another computer, allowed.
        assert!(d.share_viewer_joined(9, "192.168.1.40:40000"));
        d.input(Input::Key { key: Key::Tab, mods: Mods::default() });
        d.input(Input::Key { key: Key::Enter, mods: Mods::default() });
        assert_eq!(d.take_share_verdicts(), [(9, true)]);
        d.take_outs();
        assert_eq!(prop(&d, 25, "label"), "● Sharing, watched");

        // A viewer that leaves while being asked about takes its prompt with it.
        assert!(d.share_viewer_joined(10, "192.168.1.50:1"));
        d.share_viewer_left(10);
        assert!(d.scene.node(prompt::PROMPT).is_none());

        // The indicator stops sharing.
        let at = center(&mut d, 25);
        click(&mut d, at);
        assert!(!d.share_wanted());
        d.take_outs();
        assert_eq!(prop(&d, 25, "hidden"), true);
    }

    #[test]
    fn stopping_sharing_takes_down_the_viewer_prompt_but_not_permds() {
        let mut d = desk();
        d.share_available(5901);
        d.call(share_call(1, Some(Sender::Conn(9)), "share_start", false));
        d.share_started(Ok(()));
        d.call(prompt_call(2, perm()));
        assert!(d.share_viewer_joined(7, "10.0.0.2:5"));
        d.call(share_call(3, Some(Sender::Conn(9)), "share_stop", false));
        assert_eq!(d.prompts.len(), 1, "permd's prompt stays");
        let (_, out) = d.input(Input::Key { key: Key::Escape, mods: Mods::default() });
        assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"allow": false})) }]);
        assert!(d.scene.node(prompt::PROMPT).is_none(), "nothing left to ask");
    }

    #[test]
    fn the_clipboard_is_shared_with_apps_and_bad_requests_get_errors() {
        let mut d = desk();
        grant(
            &mut d,
            1,
            json!([{"id": 1, "app": "org.example.test", "capability": "clipboard", "granted": 0, "by": "t"}]),
        );
        d.call(request(1, "set_clipboard", json!({"text": "copied", "doc": "d9"}), false));
        let out = d.call(request(2, "get_clipboard", Value::Null, false));
        assert_eq!(out, [Out::Respond { id: 2, result: Ok(json!({"text": "copied", "doc": "d9"})) }]);
        let err = |out: Vec<Out>| match &out[..] {
            [Out::Respond { result: Err(e), .. }] => e.message.clone(),
            other => panic!("{other:?}"),
        };
        assert!(err(d.call(request(3, "open_window", json!({"title": "x"}), false))).contains("streamed"));
        assert!(
            err(d.call(request(4, "commit", json!({"window": 5, "ops": []}), false))).contains("no window")
        );
        assert!(err(d.call(request(5, "explode", Value::Null, false))).contains("no method"));
        assert!(
            err(d.call(Call::Request {
                id: 6,
                from: None,
                method: "get_clipboard".into(),
                params: Value::Null,
                stream: false
            }))
            .contains("sender")
        );
    }

    #[test]
    fn styles_follow_the_theme_and_an_apps_own_sheet() {
        use crate::scene::Rgba;
        let hex = |h: &str| Rgba::parse(h).unwrap();
        let mut d = desk();
        let css = ":root { --accent: #ff0000 } label.big { color: var(--accent); font-size: 20px }";
        let out = d.call(request(7, "open_window", json!({"title": "Styled", "style": css}), true));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!()
        };
        let ops = json!([
            {"op": "create", "id": 2, "type": "label", "props": {"text": "Hi", "class": "big"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let label = global(&d, window, 2);
        let s = d.scene.style(label);
        assert_eq!((s.color, s.font.size), (hex("#ff0000"), 20.0));
        // The app's sheet stops at its content area: the frame keeps the system's.
        let frame = d.apps.frame_of(window).unwrap();
        assert_eq!(d.scene.style(frame).var("accent"), hex("#3b82f6"));
        // A mistake doesn't fail open_window: it leaves out only what it's in, and
        // comes back with the opened window, saying where it is.
        let out = d.call(request(
            9,
            "open_window",
            json!({"title": "x", "style": "label {\n  colour: #fff; color: #00ff00 }"}),
            true,
        ));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let WindowEvent::Opened { style_errors, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!("{data}")
        };
        let at: Vec<(u32, u32)> = style_errors.iter().map(|e| (e.line, e.col)).collect();
        assert_eq!(at, [(2, 3)], "{style_errors:?}");
        assert!(style_errors[0].message.contains("no property \"colour\""), "{style_errors:?}");
        // The dark theme restyles everything, the desktop included, fading over
        // THEME_FADE: both ends of its gradient.
        let desktop = |d: &mut Desktop| {
            let q = d.draw_list().layers[0].quads[0].clone();
            let stops = q.gradient.expect("the desktop is a gradient").stops(1.0).to_vec();
            (stops[0].color, stops[stops.len() - 1].color)
        };
        let light = (hex("#e6edf5"), hex("#b3c2d6"));
        let dark = (hex("#1b2a44"), hex("#070b14"));
        let t0 = Instant::now();
        d.tick(t0);
        assert_eq!(desktop(&mut d), light);
        d.call(Call::Theme { dark: true });
        assert_eq!(desktop(&mut d), light, "it starts from where it was");
        d.tick(t0 + crate::anim::THEME_FADE / 2);
        let (top, bottom) = desktop(&mut d);
        assert!(top != light.0 && top != dark.0, "{top:?}");
        assert!(bottom != light.1 && bottom != dark.1, "{bottom:?}");
        d.tick(t0 + crate::anim::THEME_FADE);
        assert_eq!(desktop(&mut d), dark);
        assert_eq!(d.scene.style(label).color, hex("#ff0000"), "the app's own colour stays");
    }

    #[test]
    fn the_control_under_the_pointer_shows_its_hover_style() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let window = open(&mut d, 7, ops);
        let button = global(&d, window, 2);
        let at = center(&mut d, button);
        let plain = d.scene.style(button).background;
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        assert_eq!(d.scene.node(button).unwrap().props.get("_hover"), Some(&json!(true)));
        let hovered = d.scene.style(button);
        assert_eq!(hovered.background, Some(hovered.var("control-hover")));
        assert_ne!(hovered.background, plain);
        d.input(Input::MotionTo { x: 5.0, y: 790.0 });
        assert_ne!(d.scene.node(button).unwrap().props.get("_hover"), Some(&json!(true)));
        assert_eq!(d.scene.style(button).background, plain);
    }

    /// The first quad node `node` draws, in `d`'s draw list now.
    fn quad_of(d: &mut Desktop, node: NodeId) -> crate::scene::QuadItem {
        d.relayout();
        let (rect, _) = d.scene.screen_rects()[&node];
        d.draw_list()
            .layers
            .iter()
            .flat_map(|l| l.quads.iter())
            .find(|q| q.rect == rect)
            .cloned()
            .unwrap_or_else(|| panic!("node {node} draws no quad at {rect:?}"))
    }

    #[test]
    fn a_declared_transition_moves_a_prop_to_its_new_value() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "rect",
             "props": {"x": 0, "y": 0, "w": 40, "h": 20, "color": "#000000", "transition": {"x": 100, "color": [100, "linear"]}}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let window = open(&mut d, 7, ops);
        let rect = global(&d, window, 2);
        let t0 = Instant::now();
        d.tick(t0);
        let x0 = quad_of(&mut d, rect).rect.x;
        let set = json!([{"op": "set", "id": 2, "props": {"x": 100, "color": "#ffffff"}}]);
        d.call(request(9, "commit", json!({"window": window, "ops": set}), false));
        assert_eq!(d.scene.node(rect).unwrap().props["x"], 100, "the prop holds where it ends up");
        assert_eq!(quad_of(&mut d, rect).rect.x, x0, "drawn where it was");
        d.tick(t0 + Duration::from_millis(50));
        let mid = quad_of(&mut d, rect);
        assert!(mid.rect.x > x0 + 10.0 && mid.rect.x < x0 + 100.0, "{:?}", mid.rect);
        assert!(mid.color.0[0] > 60 && mid.color.0[0] < 200, "halfway grey: {:?}", mid.color);
        assert!(d.tick(t0 + Duration::from_millis(60)), "still moving");
        assert!(d.next_wake(t0) <= t0 + Duration::from_millis(16), "frames come while it moves");
        d.tick(t0 + Duration::from_millis(100));
        let end = quad_of(&mut d, rect);
        assert_eq!((end.rect.x, end.color), (x0 + 100.0, crate::scene::Rgba::parse("#ffffff").unwrap()));
        assert!(!d.tick(t0 + MOVE + Duration::from_millis(10)), "and stops");
    }

    #[test]
    fn the_buffered_windows_setting_switches_drawing_and_redraws() {
        let mut d = desk();
        assert!(!d.buffered_windows(), "off unless asked for");
        d.scene.clear_dirty();
        d.call(Call::BufferedWindows { on: true });
        assert!(d.buffered_windows());
        assert!(d.scene.is_dirty(), "a frame follows, drawn the new way");
        d.scene.clear_dirty();
        d.call(Call::BufferedWindows { on: true });
        assert!(!d.scene.is_dirty(), "the same again draws nothing");
        d.call(Call::BufferedWindows { on: false });
        assert!(!d.buffered_windows() && d.scene.is_dirty());
    }

    /// The shadow window `frame` casts in `d`'s draw list now: its layer's first
    /// quad, if that's a shadow. Panics if any other quad anywhere is one.
    fn shadow_of(d: &mut Desktop, frame: NodeId) -> Option<crate::scene::QuadItem> {
        d.relayout();
        let list = d.draw_list();
        for l in &list.layers {
            let stray = l.quads.iter().skip(usize::from(l.key.0 == frame && l.key.1 == 0));
            assert!(stray.clone().all(|q| !q.is_shadow() || l.key.0 != frame), "only first in its layer");
        }
        let layer = list.layers.iter().find(|l| l.key == (frame, 0))?;
        layer.quads.first().filter(|q| q.is_shadow()).cloned()
    }

    #[test]
    fn a_window_casts_a_shadow_under_its_frame_but_not_maximized() {
        use crate::theme::shadow;
        let mut d = desk();
        // Opened at once, not sliding in, so the frame is where it'll stay.
        d.call(Call::ReduceMotion { on: true });
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        let q = shadow_of(&mut d, frame).expect("a shadow");
        // The frame's own body comes right after it, so it draws over the shadow.
        let list = d.draw_list();
        let layer = list.layers.iter().find(|l| l.key == (frame, 0)).unwrap();
        let at = layer.quads[1].rect;
        assert_eq!(at, d.scene.local_rect(frame).unwrap(), "the frame next, over it");
        // Its rect is the frame moved down, grown by the blur, which it fades over.
        let shape = Rect { y: at.y + shadow::OFFSET_Y, ..at };
        assert_eq!(q.rect, shape.expand(shadow::BLUR));
        assert_eq!(q.blur, shadow::BLUR);
        assert_eq!(q.color, shadow::LIGHT);
        // Nothing that isn't a window has one: the wallpaper, top bar and dock.
        for l in list.layers.iter().filter(|l| l.key.0 != frame) {
            assert!(l.quads.iter().all(|q| !q.is_shadow()), "shell layer {:?} has none", l.key);
        }
        // It isn't a node: clicking where only the shadow is hits nothing in the window.
        let below = at.y + at.h + shadow::OFFSET_Y;
        assert_eq!(d.wm.window_at(&d.scene, at.x + at.w / 2.0, below), None);
        // Maximized, none; restored, back.
        d.maximize_top();
        assert!(d.apps.is_maximized(window));
        assert_eq!(shadow_of(&mut d, frame), None, "maximized casts none");
        d.maximize_top();
        assert!(shadow_of(&mut d, frame).is_some(), "restored casts one again");
        // The dark theme's is darker.
        d.call(Call::Theme { dark: true });
        assert_eq!(shadow_of(&mut d, frame).unwrap().color, shadow::DARK);
    }

    #[test]
    fn a_menu_casts_a_tighter_shadow_that_fades_in_with_it() {
        use crate::theme::{radius, shadow};
        let mut d = desk();
        let (_, list) = song_table(&mut d);
        d.set(list, json!({"context_menu": ["Play next", "Remove"]}));
        let at = row_at(list_rect(&mut d, list), 1);
        d.scene.set_reduce_motion(false); // the table turns it on
        right_click(&mut d, at);
        let m = d.menu.as_ref().expect("the menu opens").rect;
        // Just opened, it and its shadow are still clear; once faded in, the shadow
        // is the theme's, nearer and tighter than a window's.
        let t0 = Instant::now();
        d.tick(t0);
        let start = shadow_of(&mut d, MENU).expect("a menu casts one");
        assert!(start.color.0[3] < shadow::LIGHT.0[3] / 2, "fading in: {:?}", start.color);
        d.tick(t0 + Duration::from_millis(60));
        let mid = shadow_of(&mut d, MENU).unwrap().color.0[3];
        assert!(mid > start.color.0[3] && mid < shadow::LIGHT.0[3], "part way: {mid}");
        d.tick(t0 + Duration::from_millis(400));
        let q = shadow_of(&mut d, MENU).unwrap();
        assert_eq!(q.color, shadow::LIGHT);
        assert_eq!((q.radius, q.blur), (radius::M, shadow::MENU_BLUR));
        const { assert!(shadow::MENU_BLUR < shadow::BLUR && shadow::MENU_OFFSET_Y < shadow::OFFSET_Y) };
        assert_eq!(q.rect, Rect { y: m.y + shadow::MENU_OFFSET_Y, ..m }.expand(shadow::MENU_BLUR));
        assert!(q.is_shadow(), "so occlusion and buffering never count it opaque");
        // The same setting as windows' turns it off.
        d.call(Call::WindowShadows { on: false });
        assert_eq!(shadow_of(&mut d, MENU), None);
        d.call(Call::WindowShadows { on: true });
        assert!(shadow_of(&mut d, MENU).is_some());
        key(&mut d, Key::Escape);
        assert_eq!(shadow_of(&mut d, MENU), None, "gone with it");
    }

    #[test]
    fn the_window_shadows_setting_turns_them_off_and_on_at_once() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        assert!(d.scene.shadows(), "on unless turned off");
        assert!(shadow_of(&mut d, frame).is_some());
        d.scene.clear_dirty();
        d.call(Call::WindowShadows { on: false });
        assert!(d.scene.is_dirty(), "a frame follows, without them");
        assert_eq!(shadow_of(&mut d, frame), None);
        assert!(d.draw_list().layers.iter().flat_map(|l| &l.quads).all(|q| !q.is_shadow()));
        d.scene.clear_dirty();
        d.call(Call::WindowShadows { on: false });
        assert!(!d.scene.is_dirty(), "the same again draws nothing");
        d.call(Call::WindowShadows { on: true });
        assert!(d.scene.is_dirty() && shadow_of(&mut d, frame).is_some());
    }

    /// The desktop's rect as drawn: the first quad of the first layer.
    fn desktop_quad(d: &mut Desktop) -> crate::scene::QuadItem {
        d.draw_list().layers[0].quads[0].clone()
    }

    fn background(d: &mut Desktop, value: Value) {
        d.call(Call::Background { value: Some(value) });
    }

    /// A radial gradient's rings fill the screen round its middle, drawn by the
    /// backdrop; going back to straight bands, or another kind, leaves none behind.
    #[test]
    fn a_radial_gradient_background_rings_the_middle_of_the_screen() {
        use crate::scene::{Extent, GradientShape};
        let mut d = desk();
        for (shape, circle) in [("circle", true), ("ellipse", false)] {
            background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "shape": shape}));
            let q = desktop_quad(&mut d);
            let want = GradientShape::Radial {
                circle,
                center: [crate::scene::Length::fraction(0.5); 2],
                size: Extent::FarthestCorner,
            };
            assert_eq!(q.gradient.expect("a gradient").shape, want);
            let list = d.draw_list();
            assert!(
                crate::render::backdrop(&list, (1280, 800), 1.0).is_some(),
                "the backdrop's rings draw it"
            );
        }
        background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "angle": 90}));
        assert_eq!(desktop_quad(&mut d).gradient.unwrap().shape, GradientShape::Linear { angle: 90.0 });
        background(&mut d, json!({"kind": "gradient", "colors": ["#ffffff", "#000000"], "shape": "circle"}));
        background(&mut d, json!({"kind": "drift", "palette": "ocean"}));
        assert!(
            matches!(desktop_quad(&mut d).gradient.unwrap().shape, GradientShape::Linear { .. }),
            "drift is straight"
        );
    }

    #[test]
    fn choosing_a_colour_or_a_gradient_changes_the_desktop_at_once() {
        let mut d = desk();
        d.scene.clear_dirty();
        background(&mut d, json!({"kind": "color", "color": "#336699"}));
        assert!(d.scene.is_dirty());
        let q = desktop_quad(&mut d);
        assert_eq!((q.color, q.gradient), (crate::scene::Rgba([0x33, 0x66, 0x99, 255]), None));

        background(
            &mut d,
            json!({"kind": "gradient", "colors": ["#000000", "#ff0000", "#ffffff"], "stops": [0, 0.2, 1], "angle": 90}),
        );
        let g = desktop_quad(&mut d).gradient.expect("a gradient");
        assert_eq!(g.stops(1.0).len(), 3);
        assert_eq!(g.stops(1.0)[1].at, 0.2);
        assert_eq!(g.shape, crate::scene::GradientShape::Linear { angle: 90.0 }, "to the right");

        // No setting: the theme's gradient, as before.
        d.call(Call::Background { value: None });
        let theme = desktop_quad(&mut d);
        assert!(theme.gradient.is_some());
        assert_eq!(theme.color, d.scene.style(DESKTOP).resolve("$desktop").unwrap());
        let list = d.draw_list();
        assert_eq!((list.particles, list.backdrop_damage), (None, None), "a still background is still");
        // The menu bar's clock wakes it at the next minute, as little as a second
        // away; frames would be 16 ms apart.
        let now = Instant::now();
        assert!(d.next_wake(now) >= now + Duration::from_millis(500), "and wants no frames");
    }

    #[test]
    fn a_photo_background_is_an_image_over_the_desktop_the_compositor_fetches() {
        let mut d = desk();
        let hash = "ab".repeat(32);
        let mut out = d.call(Call::Background {
            value: Some(json!({"kind": "photo", "blob": hash, "fit": "contain", "fill": "#102030"})),
        });
        let node = d.scene.node(DESKTOP_PHOTO).expect("an image node");
        assert_eq!(node.kind, NodeKind::Image);
        assert_eq!(node.props.get("fit"), Some(&json!("contain")));
        assert_eq!((num(&node.props, "w", 0.0), num(&node.props, "h", 0.0)), (1280.0, 800.0));
        assert_eq!(d.scene.top_level()[..2], [DESKTOP, DESKTOP_PHOTO], "just over the desktop");
        assert_eq!(desktop_quad(&mut d).color, crate::scene::Rgba([0x10, 0x20, 0x30, 255]), "on the fill");
        d.relayout();
        out.extend(d.take_outs());
        assert!(out.contains(&Out::FetchBlob { hash: hash.clone(), app: None }), "{out:?}");

        // The screen growing grows it.
        d.scene.apply_all(demo::resize(1600.0, 900.0));
        d.tick(Instant::now());
        let p = &d.scene.node(DESKTOP_PHOTO).unwrap().props;
        assert_eq!((num(p, "w", 0.0), num(p, "h", 0.0)), (1600.0, 900.0));

        background(&mut d, json!({"kind": "color", "color": "#000000"}));
        assert!(d.scene.node(DESKTOP_PHOTO).is_none(), "another kind takes it away");
    }

    #[test]
    fn a_background_set_before_the_desktop_exists_waits_for_it() {
        let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
        background(&mut d, json!({"kind": "color", "color": "#336699"}));
        d.scene.apply_all(demo::build(1280.0, 800.0, 0));
        d.set_screen(1280.0, 800.0);
        d.tick(Instant::now());
        assert_eq!(desktop_quad(&mut d).color, crate::scene::Rgba([0x33, 0x66, 0x99, 255]));
    }

    #[test]
    fn a_drifting_gradient_changes_at_its_rate_and_damages_only_the_desktop() {
        let mut d = desk();
        background(&mut d, json!({"kind": "drift", "palette": "ocean", "speed": "fast"}));
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        let list = d.draw_list();
        let shows = list.backdrop_damage.clone().expect("where the desktop shows");
        let layer = list.layers.iter().find(|l| l.key.0 == frame).expect("the window's layer");
        let body = layer
            .quads
            .iter()
            .filter(|q| !q.is_shadow())
            .map(|q| q.rect)
            .max_by(|a, b| a.area().total_cmp(&b.area()))
            .unwrap();
        let middle = Rect { x: body.x + 20.0, y: body.y + 40.0, w: body.w - 40.0, h: body.h - 60.0 };
        assert!(shows.iter().all(|r| r.intersect(&middle).is_empty()), "not under the window: {shows:?}");
        assert!(!shows.is_empty());

        let t0 = Instant::now();
        d.tick(t0);
        assert!(d.next_wake(t0) <= t0 + background::DRIFT_RATE);
        let before = desktop_quad(&mut d).gradient;
        d.scene.clear_dirty();
        d.tick(t0 + background::DRIFT_RATE / 2);
        assert!(!d.scene.is_dirty(), "not due yet");
        d.tick(t0 + background::DRIFT_RATE);
        assert!(d.scene.is_dirty());
        assert_ne!(desktop_quad(&mut d).gradient, before, "it moved on");

        // What that change damages: the desktop that shows, not the window.
        let before = d.draw_list();
        d.tick(t0 + background::DRIFT_RATE * 2);
        let rects = crate::damage::diff(&before, &d.draw_list()).unwrap();
        assert!(!rects.is_empty());
        assert!(rects.iter().all(|r| r.intersect(&middle).is_empty()), "{rects:?}");
    }

    #[test]
    fn an_animated_background_pauses_with_reduce_motion_asleep_and_covered() {
        let mut d = desk();
        background(&mut d, json!({"kind": "drift"}));
        d.draw_list();
        let t0 = Instant::now();
        d.tick(t0);
        let soon = |d: &Desktop, at: Instant| d.next_wake(at) <= at + background::DRIFT_RATE;
        assert!(soon(&d, t0));
        let moves = |d: &mut Desktop, at: Instant| {
            let before = desktop_quad(d).gradient;
            d.tick(at);
            desktop_quad(d).gradient != before
        };
        let mut t = t0;
        let mut step = || {
            t += background::DRIFT_RATE;
            t
        };

        d.call(Call::ReduceMotion { on: true });
        let at = step();
        assert!(!moves(&mut d, at), "reduce motion stops it");
        assert!(!soon(&d, at), "and its frames");
        d.call(Call::ReduceMotion { on: false });
        let at = step();
        d.tick(at);
        let at = step();
        assert!(moves(&mut d, at), "and it carries on");

        // A maximized window hides the whole desktop.
        open(&mut d, 1, json!([]));
        d.maximize_top();
        d.tick(step());
        let shows: f32 = d.draw_list().backdrop_damage.unwrap().iter().map(Rect::area).sum();
        assert!(shows < COVERED * 1280.0 * 800.0, "next to nothing of it shows: {shows}");
        let at = step();
        assert!(!moves(&mut d, at));
        assert!(!soon(&d, at));
        d.maximize_top();
        d.draw_list();
        let at = step();
        d.tick(at);
        let at = step();
        assert!(moves(&mut d, at), "restored, it moves again");

        d.take_outs();
        sleep_past_grace(&mut d);
        let at = step();
        assert!(!moves(&mut d, at), "asleep, it stops");
    }

    #[test]
    fn the_inspector_sees_what_the_background_costs_and_why_it_paused() {
        let mut d = desk();
        let report = |d: &mut Desktop| -> protocol::scene::InspectBackgroundResult {
            d.take_outs();
            serde_json::from_value(answer(&d.call(tool(1, "inspect_background", json!({}))))).unwrap()
        };
        let still = report(&mut d);
        assert_eq!((still.kind.as_str(), still.rate, still.paused, still.frames), ("theme", None, None, 0));

        background(&mut d, json!({"kind": "snow"}));
        d.draw_list();
        let t0 = Instant::now();
        d.tick(t0);
        d.drew_frame(Instant::now(), Duration::from_millis(5));
        assert_eq!(report(&mut d).frames, 0, "a frame before it moved isn't its");
        d.tick(t0 + background::SNOW_RATE);
        d.drew_frame(Instant::now(), Duration::from_millis(20));
        d.drew_frame(Instant::now(), Duration::from_millis(7));
        let r = report(&mut d);
        assert_eq!(
            (r.kind.as_str(), r.paused.as_deref(), r.frames),
            ("snow", None, 1),
            "only the frame it moved in"
        );
        assert!((r.rate.unwrap() - 1.0 / background::SNOW_RATE.as_secs_f64()).abs() < 1e-9, "{r:?}");
        assert!((r.frame_ms - 20.0).abs() < 1e-9 && (r.share - 0.02).abs() < 1e-9, "{r:?}");

        d.call(Call::ReduceMotion { on: true });
        assert_eq!(report(&mut d).paused.as_deref(), Some("reduce motion is on"));
        d.call(Call::ReduceMotion { on: false });
        open(&mut d, 1, json!([]));
        d.maximize_top();
        d.draw_list();
        assert_eq!(report(&mut d).paused.as_deref(), Some("windows cover the desktop"));
        // A still background is never paused, covered or not.
        background(&mut d, json!({"kind": "color", "color": "#336699"}));
        assert_eq!(report(&mut d).paused, None);
    }

    #[test]
    fn snow_falls_in_the_draw_list_at_its_rate() {
        let mut d = desk();
        background(&mut d, json!({"kind": "snow", "density": "heavy", "speed": "slow"}));
        let list = d.draw_list();
        let p = list.particles.expect("snow");
        assert_eq!((p.time, p.per_megapixel), (0.0, background::Density::Heavy.per_megapixel()));
        assert!(desktop_quad(&mut d).gradient.is_some(), "over a night sky");
        let t0 = Instant::now();
        d.tick(t0);
        assert!(d.next_wake(t0) <= t0 + background::SNOW_RATE);
        d.scene.clear_dirty();
        d.tick(t0 + background::SNOW_RATE);
        assert!(d.scene.is_dirty(), "a frame follows");
        let p = d.draw_list().particles.unwrap();
        assert!(
            (p.time - background::SNOW_RATE.as_secs_f32() * 0.5).abs() < 1e-4,
            "slow is half speed: {p:?}"
        );
    }

    /// Heavy, fast snow for `seconds` of the desktop's clock from `t0`, a step at
    /// a time; returns the time it got to.
    fn snow_for(d: &mut Desktop, t0: Instant, seconds: f32) -> Instant {
        let mut t = t0;
        while t < t0 + Duration::from_secs_f32(seconds) {
            d.tick(t);
            t += background::SNOW_RATE;
        }
        t
    }

    fn heavy_snow(d: &mut Desktop) {
        background(d, json!({"kind": "snow", "density": "heavy", "speed": "fast"}));
        d.draw_list();
    }

    /// Put an app window's frame at `x`, `y`, `w` wide.
    fn place(d: &mut Desktop, frame: NodeId, x: f32, y: f32, w: f32) {
        d.set(frame, json!({"x": x, "y": y, "w": w}));
    }

    fn cap_of(d: &Desktop, frame: NodeId) -> Option<&Cap> {
        d.snow_caps.get(&frame).map(|(c, _)| c)
    }

    #[test]
    fn snow_settles_on_a_windows_top_while_it_snows() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        place(&mut d, frame, 300.0, 300.0, 500.0);
        heavy_snow(&mut d);
        let t = snow_for(&mut d, Instant::now(), 20.0);
        let cap = cap_of(&d, frame).expect("a cap").clone();
        assert_eq!(cap.heights().len(), 125, "as wide as the window");
        assert!(cap.area() > 500.0, "snow settled: {}", cap.area());
        // What osctl and the Inspector see.
        d.take_outs();
        let r: protocol::scene::InspectBackgroundResult =
            serde_json::from_value(answer(&d.call(tool(9, "inspect_background", json!({}))))).unwrap();
        let settled = r.settled.expect("settled snow");
        assert_eq!(settled.windows, 1);
        assert!((settled.area - f64::from(cap.area())).abs() < 1e-3);
        // A still background settles none, and what had melts away.
        background(&mut d, json!({"kind": "color", "color": "#336699"}));
        let t = snow_for(&mut d, t, 1.0);
        let melting = cap_of(&d, frame).expect("melting, not gone at once").area();
        assert!(melting < cap.area(), "{melting} of {}", cap.area());
        assert!(d.tick(t), "it wants frames while it melts");
        assert_eq!(d.next_wake(t), t + Duration::from_millis(16));
        let t = snow_for(&mut d, t, 3.0);
        assert!(d.snow_caps.is_empty());
        assert!(d.next_wake(t) > t + Duration::from_millis(16));
    }

    #[test]
    fn turning_settling_off_melts_the_caps_but_the_snow_falls_on() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        place(&mut d, frame, 300.0, 300.0, 500.0);
        heavy_snow(&mut d);
        let t = snow_for(&mut d, Instant::now(), 10.0);
        assert!(cap_of(&d, frame).unwrap().area() > 0.0);
        d.fill_snow_caps();
        let settled = cap_of(&d, frame).unwrap().area();
        let falling = d.background_clock.seconds();
        background(&mut d, json!({"kind": "snow", "density": "heavy", "speed": "fast", "settle": false}));
        assert_eq!(d.background_clock.seconds(), falling, "the snow's clock isn't reset");
        let t = snow_for(&mut d, t, 1.0);
        assert!(cap_of(&d, frame).unwrap().area() < settled, "melting");
        snow_for(&mut d, t, 4.0);
        assert!(d.snow_caps.is_empty(), "melted, and none settles");
    }

    /// A window with a full cap, at 300, 300, 500 wide.
    fn capped(d: &mut Desktop) -> NodeId {
        let window = open(d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        place(d, frame, 300.0, 300.0, 500.0);
        d.relayout();
        d.fill_snow_caps();
        frame
    }

    #[test]
    fn minimizing_a_window_bursts_its_snow_off() {
        let mut d = desk();
        let frame = capped(&mut d);
        d.minimize_top();
        assert!(cap_of(&d, frame).is_none());
        assert!(d.flying_snow() > 0);
    }

    #[test]
    fn closing_a_window_bursts_its_snow_off() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        d.fill_snow_caps();
        d.call(Call::Cancel { id: 1 });
        assert!(cap_of(&d, frame).is_none());
        assert!(d.flying_snow() > 0);
    }

    #[test]
    fn with_reduce_motion_a_closing_windows_snow_fades_with_it() {
        let mut d = desk();
        d.scene.set_reduce_motion(true);
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        d.fill_snow_caps();
        d.call(Call::Cancel { id: 1 });
        assert_eq!(d.flying_snow(), 0);
        // Its layer fades with the window's ghost, then it's forgotten.
        let t = Instant::now();
        d.tick(t);
        d.tick(t + Duration::from_millis(30));
        let list = d.draw_list();
        let effect = |key| list.layers.iter().find(|l| l.key == key).map(|l| l.effect);
        if let Some(e) = effect((frame, 0)) {
            assert_eq!(effect((frame, CAP_PART)), Some(e));
        }
        d.tick(t + Duration::from_secs(3));
        d.draw_list();
        assert!(d.snow_caps.is_empty());
    }

    #[test]
    fn narrowing_a_window_spills_its_snow_off_the_end_as_it_goes() {
        let mut d = desk();
        let frame = capped(&mut d);
        let full = cap_of(&d, frame).unwrap().area();
        place(&mut d, frame, 300.0, 300.0, 300.0);
        d.draw_list();
        let left = cap_of(&d, frame).unwrap();
        assert_eq!(left.heights().len(), 75);
        assert!(left.area() < full * 0.7);
        assert!(d.flying_snow() > 0, "spilled at once, not at the next snowfall step");
        // Widened again, it spills nothing.
        let flying = d.flying_snow();
        place(&mut d, frame, 300.0, 300.0, 500.0);
        d.draw_list();
        assert_eq!(d.flying_snow(), flying);
    }

    #[test]
    fn with_reduce_motion_spilled_snow_just_goes() {
        let mut d = desk();
        d.scene.set_reduce_motion(true);
        let frame = capped(&mut d);
        place(&mut d, frame, 300.0, 300.0, 300.0);
        d.draw_list();
        assert_eq!(cap_of(&d, frame).unwrap().heights().len(), 75);
        d.minimize_top();
        assert_eq!(d.flying_snow(), 0);
    }

    #[test]
    fn snow_settles_only_where_no_other_window_is_over_the_edge() {
        let mut d = desk();
        let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        // b, on top, holds a's top edge from 200 to 600; a, under it, holds b's
        // edge nowhere (b's top is above a's).
        place(&mut d, fa, 200.0, 400.0, 800.0);
        place(&mut d, fb, 100.0, 200.0, 500.0);
        heavy_snow(&mut d);
        snow_for(&mut d, Instant::now(), 40.0);
        let (ca, cb) = (cap_of(&d, fa).unwrap(), cap_of(&d, fb).unwrap());
        assert!(cb.area() > 500.0 && ca.area() > 500.0, "{} {}", ca.area(), cb.area());
        // a's columns under b (to x 600: 100 columns) have only what rolled there.
        let under: f32 = ca.heights()[..90].iter().sum();
        assert_eq!(under, 0.0, "none under the window on top: {:?}", &ca.heights()[..100]);
        assert!(ca.heights()[110..190].iter().sum::<f32>() > 0.0, "some where it's open");
    }

    #[test]
    fn no_snow_settles_on_an_edge_inside_a_window_below() {
        // b is on top, but its top edge lies across a's middle: flakes there have
        // fallen (or drifted) behind a, so none land on b.
        let mut d = desk();
        let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        place(&mut d, fa, 200.0, 200.0, 800.0);
        let a_rect = d.scene.local_rect(fa).unwrap();
        assert!(a_rect.h > 150.0);
        place(&mut d, fb, 400.0, 300.0, 400.0);
        let edges = d.snow_edges();
        let eb = edges.iter().find(|e| e.key == fb).unwrap();
        assert!(eb.open.is_empty(), "{:?}", eb.open);
        heavy_snow(&mut d);
        snow_for(&mut d, Instant::now(), 20.0);
        assert!(cap_of(&d, fb).unwrap().is_bare());
        assert!(cap_of(&d, fa).unwrap().area() > 100.0);
    }

    #[test]
    fn a_cap_moves_with_its_window_and_keeps_its_snow_on_a_resize() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        place(&mut d, frame, 300.0, 300.0, 400.0);
        heavy_snow(&mut d);
        let mut t = snow_for(&mut d, Instant::now(), 30.0);
        let before = cap_of(&d, frame).unwrap().clone();
        assert!(before.area() > 500.0);
        // Moved: the same snow, carried along (and some more lands).
        background(&mut d, json!({"kind": "snow", "density": "light", "speed": "slow"}));
        place(&mut d, frame, 500.0, 350.0, 400.0);
        // (A new kind of snow starts its clock again: a step or two to see the move.)
        t = snow_for(&mut d, t, 1.0);
        assert_eq!(cap_of(&d, frame).unwrap().heights().len(), 100);
        assert!(cap_of(&d, frame).unwrap().area() >= before.area(), "carried along");
        // The left edge dragged 40 left: the snow stays where it was on screen.
        let held = cap_of(&d, frame).unwrap().heights().to_vec();
        place(&mut d, frame, 460.0, 350.0, 440.0);
        t = snow_for(&mut d, t, 0.2);
        let now = cap_of(&d, frame).unwrap().heights();
        assert_eq!(now.len(), 110);
        assert!(now[..10].iter().all(|h| *h < 1.6), "new room at the left: {:?}", &now[..12]);
        assert!(now[10..].iter().zip(&held).all(|(a, b)| a >= b), "the rest kept, plus any new snow");
        // Closed: its cap goes with it.
        d.call(Call::Cancel { id: 1 });
        d.tick(t + background::SNOW_RATE);
        assert!(cap_of(&d, frame).is_none());
    }

    #[test]
    fn a_cap_is_drawn_as_a_layer_of_its_own_just_under_its_window() {
        let mut d = desk();
        let (a, b) = (open(&mut d, 1, json!([])), open(&mut d, 2, json!([])));
        let (fa, fb) = (d.apps.frame_of(a).unwrap(), d.apps.frame_of(b).unwrap());
        place(&mut d, fa, 100.0, 300.0, 400.0);
        place(&mut d, fb, 600.0, 200.0, 400.0);
        d.relayout();
        let bare = d.draw_list();
        assert!(bare.layers.iter().all(|l| l.key.1 != CAP_PART), "no snow, no caps");

        d.fill_snow_caps();
        let list = d.draw_list();
        let at = |key: (NodeId, u32)| list.layers.iter().position(|l| l.key == key);
        let (wa, ca) = (at((fa, 0)).unwrap(), at((fa, CAP_PART)).expect("a's cap"));
        let (wb, cb) = (at((fb, 0)).unwrap(), at((fb, CAP_PART)).expect("b's cap"));
        assert_eq!((ca, cb), (wa - 1, wb - 1), "each just under its window, over the one below");
        assert!(cb > wa, "b's cap over a");
        let cap = &list.layers[ca];
        assert!(cap.quads.iter().all(|q| q.rect.y >= 300.0 - 11.0 && q.rect.x >= 98.0 && q.rect.x <= 502.0));
        // Snow on a cap changes only the cap's layer, not its window's.
        let window_layer = list.layers[wa].clone();
        let mut shed = Vec::new();
        d.snow_caps.get_mut(&fa).unwrap().0.shed(0.5, 0.0, &mut shed);
        let after = d.draw_list();
        let layer = |l: &crate::scene::DrawList, key| l.layers.iter().find(|x| x.key == key).cloned();
        assert_eq!(layer(&after, (fa, 0)), Some(window_layer));
        assert_ne!(layer(&after, (fa, CAP_PART)), Some(cap.clone()));
        // Moved, its cap goes with it at once, without waiting for the snow.
        place(&mut d, fa, 150.0, 350.0, 400.0);
        let moved = layer(&d.draw_list(), (fa, CAP_PART)).unwrap();
        let left = moved.quads.iter().map(|q| q.rect.x).fold(f32::MAX, f32::min);
        assert!((148.0..=150.0).contains(&left), "{left}");
        // A bare cap draws no layer.
        d.snow_caps.get_mut(&fb).unwrap().0.shed(1.0, 0.0, &mut shed);
        assert!(layer(&d.draw_list(), (fb, CAP_PART)).is_none());
    }

    #[test]
    fn a_cap_fades_and_moves_with_its_window() {
        let mut d = desk();
        let t0 = Instant::now();
        d.tick(t0);
        let ops = json!([{"op": "create", "id": 2, "type": "label", "props": {"text": "hello"}},
                         {"op": "insert", "parent": 1, "child": 2, "index": 0}]);
        // Opened as an app does (`open` ends the animation at once).
        let out = d.call(request(1, "open_window", json!({"title": "T", "width": 400, "height": 300}), true));
        let window = out.iter().find_map(|o| match o {
            Out::Part { data, .. } => data["window"].as_u64(),
            _ => None,
        });
        let window = window.unwrap();
        d.call(request(2, "commit", json!({"window": window, "ops": ops}), false));
        let frame = d.apps.frame_of(window).unwrap();
        d.fill_snow_caps();
        // Opening, the window grows and fades in: its cap does too.
        d.tick(t0 + Duration::from_millis(16));
        d.tick(t0 + Duration::from_millis(60));
        let list = d.draw_list();
        let effect = |key| list.layers.iter().find(|l| l.key == key).map(|l| l.effect);
        let e = effect((frame, 0)).expect("the window");
        assert!(e.is_some(), "animating");
        assert_eq!(effect((frame, CAP_PART)), Some(e));
    }

    /// Shake window `frame` side to side, 80 px each way 6 times a second, for
    /// half a second from `t0`, as a drag would move it.
    fn shake(d: &mut Desktop, frame: NodeId, t0: Instant) {
        let r = d.scene.local_rect(frame).unwrap();
        for i in 0..=50 {
            let t = i as f64 * 0.01;
            let x = r.x + 80.0 * (t * 6.0 * std::f64::consts::TAU).sin() as f32;
            d.shake_window(frame, t0 + Duration::from_secs_f64(t), x, r.y);
        }
    }

    #[test]
    fn shaking_a_window_knocks_its_snow_off_in_a_burst_that_falls_away() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        d.fill_snow_caps();
        let full = cap_of(&d, frame).unwrap().area();
        let t0 = Instant::now();
        d.tick(t0);
        shake(&mut d, frame, t0);
        let left = cap_of(&d, frame).unwrap().area();
        assert!(left < full * 0.7, "{left} of {full} left");
        assert!(left > 0.0, "partly, not all at once");
        assert!(!d.burst.is_empty());
        let list = d.draw_list();
        let burst = list.layers.iter().position(|l| l.key == BURST_KEY).expect("drawn");
        let window_at = list.layers.iter().position(|l| l.key.0 == frame).unwrap();
        assert!(burst > window_at, "over the window");
        assert!(!list.layers[burst].quads.is_empty());
        // It wants frames while it flies, then is gone.
        let t = t0 + Duration::from_millis(500);
        assert!(d.tick(t));
        assert_eq!(d.next_wake(t), t + Duration::from_millis(16));
        for i in 1..=100 {
            d.tick(t + Duration::from_millis(16 * i));
        }
        assert!(d.burst.is_empty());
        assert!(d.draw_list().layers.iter().all(|l| l.key != BURST_KEY));
    }

    #[test]
    fn moving_a_window_smoothly_keeps_its_snow() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        d.fill_snow_caps();
        let full = cap_of(&d, frame).unwrap().area();
        let r = d.scene.local_rect(frame).unwrap();
        let t0 = Instant::now();
        for i in 0..=50 {
            d.shake_window(frame, t0 + Duration::from_millis(10 * i), r.x + 6.0 * i as f32, r.y);
        }
        assert_eq!(cap_of(&d, frame).unwrap().area(), full);
        assert!(d.burst.is_empty());
    }

    #[test]
    fn with_reduce_motion_shaken_snow_just_goes() {
        let mut d = desk();
        d.scene.set_reduce_motion(true);
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        d.fill_snow_caps();
        let full = cap_of(&d, frame).unwrap().area();
        shake(&mut d, frame, Instant::now());
        assert!(cap_of(&d, frame).unwrap().area() < full);
        assert!(d.burst.is_empty());
    }

    #[test]
    fn dragging_a_window_by_its_title_bar_watches_it_for_shakes() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        let r = d.scene.local_rect(frame).unwrap();
        press_at(&mut d, (r.x + r.w / 2.0, r.y + 10.0));
        move_to(&mut d, (r.x + r.w / 2.0 + 30.0, r.y + 10.0));
        assert_eq!(d.shaking.as_ref().map(|(f, ..)| *f), Some(frame));
        d.input(Input::Button { pressed: false });
        move_to(&mut d, (r.x, r.y + 200.0));
        assert!(d.shaking.is_none());
    }

    #[test]
    fn a_maximized_window_settles_no_snow() {
        let mut d = desk();
        open(&mut d, 1, json!([]));
        d.maximize_top();
        heavy_snow(&mut d);
        // Covered, the snow pauses: give it a frame of desktop to fall past.
        let frame = d.top_window().unwrap();
        assert!(d.snow_edges().iter().all(|e| e.key != frame));
    }

    #[test]
    fn the_top_bar_closes_the_edge_of_a_window_under_it() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        place(&mut d, frame, 100.0, BAR_HEIGHT / 2.0, 600.0);
        assert!(d.snow_edges().iter().find(|e| e.key == frame).is_none_or(|e| e.open.is_empty()));
        place(&mut d, frame, 100.0, BAR_HEIGHT + 40.0, 600.0);
        let edges = d.snow_edges();
        let e = edges.iter().find(|e| e.key == frame).expect("its edge");
        assert_eq!(e.open, vec![[100.0, 700.0]], "open all along, under nothing");
    }

    #[test]
    fn a_budget_slows_snow_on_a_big_screen() {
        let rate_at = |w: f32, h: f32, budget: Option<f64>| {
            let mut d = Desktop::with_fonts(w, h, crate::fonts::ui_only());
            d.scene.apply_all(demo::build(w, h, 0));
            d.set_screen(w, h);
            d.set_animation_budget(budget);
            background(&mut d, json!({"kind": "snow"}));
            d.draw_list();
            let rate = d.background_rate().unwrap();
            // And it wakes for it.
            let t0 = Instant::now();
            d.tick(t0);
            assert_eq!(d.next_wake(t0), t0 + rate);
            rate
        };
        let budget = Some(background::V3D_BUDGET);
        let wide = rate_at(3440.0, 1440.0, budget);
        assert!(
            wide > background::SNOW_RATE + Duration::from_millis(20) && wide <= background::SLOWEST,
            "{wide:?}"
        );
        assert_eq!(rate_at(1920.0, 1080.0, budget), background::SNOW_RATE, "1080p");
        assert_eq!(rate_at(3440.0, 1440.0, None), background::SNOW_RATE, "no budget");
    }

    #[test]
    fn moving_a_window_redraws_where_its_shadow_was_and_is() {
        let mut d = desk();
        let window = open(&mut d, 1, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        let screen = (1280.0, 800.0);
        let mut damage = crate::damage::DamageTracker::new(1);
        let before = shadow_of(&mut d, frame).unwrap().rect;
        damage.next_frame(&d.draw_list(), screen);
        let at = d.scene.local_rect(frame).unwrap();
        d.scene
            .apply(SceneOp::Set { id: frame, props: props(json!({"x": at.x + 200.0, "y": at.y + 100.0})) });
        let after = shadow_of(&mut d, frame).unwrap().rect;
        let rects = damage.next_frame(&d.draw_list(), screen).expect("a partial redraw");
        // Every part of both shadows, out to the ends of their falloff, is redrawn.
        let covered = |r: Rect| {
            (0..=8).all(|i| {
                (0..=8).all(|j| {
                    let (x, y) =
                        (r.x + 0.5 + (r.w - 1.0) * i as f32 / 8.0, r.y + 0.5 + (r.h - 1.0) * j as f32 / 8.0);
                    rects.iter().any(|d| d.contains(x, y))
                })
            })
        };
        assert!(covered(before), "the old shadow: {before:?} in {rects:?}");
        assert!(covered(after), "the new shadow: {after:?} in {rects:?}");
    }

    #[test]
    fn hovering_fades_a_controls_colours_and_reduce_motion_skips_it() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let window = open(&mut d, 7, ops);
        let button = global(&d, window, 2);
        let at = center(&mut d, button);
        let t0 = Instant::now();
        d.tick(t0);
        let plain = quad_of(&mut d, button).color;
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        let hover = d.scene.style(button).var("control-hover");
        assert_eq!(quad_of(&mut d, button).color, plain, "the fade starts from the old colour");
        d.tick(t0 + crate::anim::STATE_FADE);
        assert_eq!(quad_of(&mut d, button).color, hover);
        // With reduce motion, it changes at once.
        d.call(Call::ReduceMotion { on: true });
        d.input(Input::MotionTo { x: 5.0, y: 790.0 });
        assert_eq!(quad_of(&mut d, button).color, plain);
        assert!(!d.scene.animating());
    }

    #[test]
    fn windows_slide_in_when_switching_workspaces() {
        let mut d = desk();
        let window = open(&mut d, 7, json!([]));
        let frame = d.apps.frame_of(window).unwrap();
        let t0 = Instant::now();
        d.tick(t0);
        d.tick(t0 + MOVE); // the new window has risen into place
        let x = d.scene.screen_rects()[&frame].0.x;
        d.switch_workspace(2);
        d.switch_workspace(1);
        d.relayout();
        assert_eq!(d.scene.screen_rects()[&frame].0.x, x - SLIDE, "coming back to 1, from the left");
        d.tick(t0 + MOVE + MOVE);
        d.relayout();
        assert_eq!(d.scene.screen_rects()[&frame].0.x, x);
    }

    #[test]
    fn a_dialogs_backdrop_fades_in() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "dialog", "props": {"hidden": true, "w": 200, "h": 100}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let window = open(&mut d, 7, ops);
        let t0 = Instant::now();
        d.tick(t0);
        d.call(request(
            9,
            "commit",
            json!({"window": window, "ops": [{"op": "set", "id": 2, "props": {"hidden": false}}]}),
            false,
        ));
        let dialog = global(&d, window, 2);
        let backdrop = |d: &mut Desktop| {
            let style = d.scene.style(dialog);
            let full = style.var("backdrop");
            let list = d.draw_list();
            let alpha = list
                .layers
                .iter()
                .flat_map(|l| l.quads.iter())
                .find(|q| q.color.0[..3] == full.0[..3])
                .map(|q| q.color.0[3]);
            (alpha, full.0[3])
        };
        let (start, full) = backdrop(&mut d);
        assert_eq!(start, Some(0), "invisible as it appears");
        d.tick(t0 + crate::anim::STATE_FADE);
        assert_eq!(backdrop(&mut d).0, Some(full));
    }

    #[test]
    fn style_sheet_edits_restyle_live_and_a_mistake_leaves_out_only_what_it_is_in() {
        use crate::scene::Rgba;
        let hex = |h: &str| Rgba::parse(h).unwrap();
        let mut d = desk();
        let out = d.call(request(
            7,
            "open_window",
            json!({"title": "A", "style": "label { color: #111111 }"}),
            true,
        ));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else {
            panic!()
        };
        let ops = json!([
            {"op": "create", "id": 2, "type": "label", "props": {"text": "Hi"}},
            {"op": "create", "id": 3, "type": "button", "props": {"label": "Go"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]);
        d.call(request(8, "commit", json!({"window": window, "ops": ops}), false));
        let (label, button) = (global(&d, window, 2), global(&d, window, 3));
        let sheets = |v: &[(&str, &str)]| Call::StyleSheets {
            sheets: v.iter().map(|(t, c)| (t.to_string(), c.to_string())).collect(),
        };
        // System edits come after the built-in sheet; the app's own rule still wins
        // for its label, and the app's edits come after that.
        d.call(sheets(&[("system", "button { background: #ff0000 } label { color: #00ff00 }")]));
        assert_eq!(d.scene.style(button).background, Some(hex("#ff0000")));
        assert_eq!(d.scene.style(label).color, hex("#111111"));
        d.call(sheets(&[
            ("system", "button { background: #ff0000 }"),
            ("app:org.example.test", "label { color: #222222 }"),
        ]));
        assert_eq!(d.scene.style(label).color, hex("#222222"));
        // A mistake leaves out only what it's in, as in a browser, for each target:
        // a bad declaration, and the rest of a rule that never closes still counts.
        d.call(sheets(&[
            ("system", "button { background: reddish; border-color: #00ff00 }"),
            ("app:org.example.test", "label { colour: #fff; color: #333333"),
        ]));
        assert_eq!(d.scene.style(button).background, Some(d.scene.style(button).var("control")));
        assert_eq!(d.scene.style(button).border, Some(hex("#00ff00")));
        assert_eq!(d.scene.style(label).color, hex("#333333"));
        // Empty edits, or none, put things back.
        d.call(sheets(&[("system", "")]));
        assert_eq!(d.scene.style(button).background, Some(d.scene.style(button).var("control")));
        assert_eq!(d.scene.style(label).color, hex("#111111"));
        // The prompt keeps the built-in look whatever the edits say.
        d.call(sheets(&[("system", ":root { --text: #ff00ff }")]));
        d.call(prompt_call(9, perm()));
        assert!(d.scene.node(crate::prompt::PROMPT).is_some(), "the prompt is up");
        assert_eq!(d.scene.style(crate::prompt::PROMPT).var("text"), hex("#1f2937"));
        assert_eq!(d.scene.style(button).var("text"), hex("#ff00ff"));
    }

    #[test]
    fn the_compositor_checks_style_sheets_and_hands_out_its_own() {
        let mut d = desk();
        let out = d.call(request(
            1,
            "check_style",
            json!({"css": "label {\n  colour: #fff; color: reddish }"}),
            false,
        ));
        assert_eq!(
            out,
            [Out::Respond {
                id: 1,
                result: Ok({
                    let colour = json!({"line": 2, "col": 3, "message": "no property \"colour\" (styles set colours, fonts and borders only)"});
                    let red = json!({"line": 2, "col": 24, "message": "\"reddish\" isn't a colour: #rgb, #rrggbb (with alpha: #rgba, #rrggbbaa), rgb(), hsl(), a colour name, transparent, currentcolor or var(--name[, fallback])"});
                    json!({"error": colour, "errors": [colour, red]})
                })
            }]
        );
        assert_eq!(
            d.call(request(2, "check_style", json!({"css": "label { color: #fff }"}), false)),
            [Out::Respond { id: 2, result: Ok(json!({})) }]
        );
        let [Out::Respond { result: Ok(v), .. }] =
            &d.call(request(3, "system_style", Value::Null, false))[..]
        else {
            panic!()
        };
        assert!(v["css"].as_str().unwrap().contains("--accent"));
    }

    #[test]
    fn a_press_shows_at_once_and_letting_go_fades() {
        let mut d = desk();
        let ops = json!([
            {"op": "create", "id": 2, "type": "button", "props": {"label": "Go", "x": 20, "y": 20, "w": 80, "h": 32}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "listen", "id": 2, "events": ["click"]}
        ]);
        let window = open(&mut d, 7, ops);
        let button = global(&d, window, 2);
        let at = center(&mut d, button);
        let t0 = Instant::now();
        d.tick(t0);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        d.tick(t0 + crate::anim::STATE_FADE);
        let hover = quad_of(&mut d, button).color;
        d.input(Input::Button { pressed: true });
        let pressed = d.scene.style(button).var("control-pressed");
        assert_eq!(quad_of(&mut d, button).color, pressed, "no fade into a press");
        d.input(Input::Button { pressed: false });
        assert_eq!(quad_of(&mut d, button).color, pressed, "letting go starts from the pressed colour");
        d.tick(t0 + crate::anim::STATE_FADE * 2);
        assert_eq!(quad_of(&mut d, button).color, hover);
        // Toggles and sliders draw their tracks in --track, not the pressed colour.
        assert!(crate::style::SYSTEM.contains("toggle, slider { background: var(--track); }"));
    }

    #[test]
    fn app_style_edits_find_windows_by_the_brokers_word_or_a_hosts_on_a_mac() {
        use crate::scene::Rgba;
        let red = Rgba::parse("#ff0000").unwrap();
        let mut d = desk();
        let open_as = |d: &mut Desktop, id: u64, from: Option<Sender>, app: &str| {
            let params = json!({"title": "W", "app": app});
            let out = d.call(Call::Request { id, from, method: "open_window".into(), params, stream: true });
            let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
            let WindowEvent::Opened { window, .. } = serde_json::from_value(data.clone()).unwrap() else {
                panic!()
            };
            d.apps.content_of(window).unwrap()
        };
        // An app run by hand on a Mac connects with no identity: its host's word counts.
        let mac = open_as(&mut d, 1, Some(Sender::Conn(9)), "org.idealos.gallery");
        // An app the broker knows can't claim to be another.
        let liar = open_as(&mut d, 2, app(), "org.idealos.gallery");
        d.call(Call::StyleSheets {
            sheets: vec![("app:org.idealos.gallery".into(), ":root { --accent: #ff0000 }".into())],
        });
        assert_eq!(d.scene.style(mac).var("accent"), red);
        assert_ne!(d.scene.style(liar).var("accent"), red);
    }

    #[test]
    fn checkboxes_toggles_sliders_and_open_lists_follow_the_pointer() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let hovered = |d: &mut Desktop, n: NodeId| {
            let at = center(d, n);
            d.input(Input::MotionTo { x: at.0, y: at.1 });
            let s = d.scene.style(n);
            (s.background, s.clone())
        };
        let checkbox = global(&d, w, 3);
        let (bg, s) = hovered(&mut d, checkbox);
        assert_eq!(bg, Some(s.var("control-hover")), "checkbox");
        for id in [4, 5] {
            let node = global(&d, w, id);
            let (bg, s) = hovered(&mut d, node);
            assert_eq!(bg, Some(s.var("track-hover")), "toggle and slider: node {id}");
        }
        // Open the select: the item under the pointer is the highlighted one.
        let select = global(&d, w, 6);
        let at = center(&mut d, select);
        click(&mut d, at);
        let menu = d.scene.screen_rects()[&MENU].0;
        let row_y = |d: &Desktop| d.scene.node(MENU + 2).unwrap().props["y"].as_f64().unwrap() as f32;
        assert_eq!(row_y(&d), 4.0, "the chosen value, A, starts highlighted");
        d.input(Input::MotionTo { x: menu.x + 20.0, y: menu.y + 4.0 + 2.5 * ROW });
        assert_eq!(row_y(&d), 4.0 + 2.0 * ROW, "C, under the pointer");
        // Choosing goes by the highlight, so a click there chooses C.
        d.input(Input::Button { pressed: true });
        d.input(Input::Button { pressed: false });
        assert_eq!(d.scene.node(select).unwrap().props["value"], "C");
    }

    fn key_with(d: &mut Desktop, key: Key, mods: Mods) {
        d.input(Input::Key { key, mods });
    }

    /// A window with a scroll view of 40 rows; returns it and the scroll view.
    fn scrolling(d: &mut Desktop) -> (u64, NodeId) {
        let mut ops = vec![
            json!({"op": "create", "id": 2, "type": "scroll", "props": {"padding": 4}}),
            json!({"op": "insert", "parent": 1, "child": 2, "index": 0}),
        ];
        for i in 0..40u64 {
            ops.push(
                json!({"op": "create", "id": 10 + i, "type": "label", "props": {"text": format!("Row {i}")}}),
            );
            ops.push(json!({"op": "insert", "parent": 2, "child": 10 + i, "index": i}));
        }
        let w = open(d, 7, Value::Array(ops));
        let scroll = d.scene.parent(global(d, w, 10)).unwrap();
        d.relayout();
        (w, scroll)
    }

    #[test]
    fn text_fields_take_emacs_and_mac_keys() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let field = global(&d, w, 7);
        let at = center(&mut d, field);
        click(&mut d, at);
        for c in "hello world".chars() {
            key(&mut d, Key::Char(c));
        }
        let ctrl = Mods { ctrl: true, ..Mods::default() };
        let cmd = Mods { logo: true, ..Mods::default() };
        let alt = Mods { alt: true, ..Mods::default() };
        let caret = |d: &Desktop| d.edits[&field].caret();
        key_with(&mut d, Key::Char('a'), ctrl);
        assert_eq!(caret(&d), 0, "Ctrl-A: the line's start");
        key_with(&mut d, Key::Char('e'), ctrl);
        assert_eq!(caret(&d), 11, "Ctrl-E: its end");
        key_with(&mut d, Key::Char('b'), ctrl);
        key_with(&mut d, Key::Char('b'), ctrl);
        key_with(&mut d, Key::Char('f'), ctrl);
        assert_eq!(caret(&d), 10, "Ctrl-B, -B, -F");
        key_with(&mut d, Key::Char('d'), ctrl);
        assert_eq!(d.text_value(field), "hello worl", "Ctrl-D deletes forward");
        key_with(&mut d, Key::Left, cmd);
        assert_eq!(caret(&d), 0, "Command-Left");
        key_with(&mut d, Key::Right, alt);
        assert_eq!(caret(&d), 5, "Option-Right: a word");
        key_with(&mut d, Key::Char('k'), ctrl);
        assert_eq!(d.text_value(field), "hello", "Ctrl-K kills to the end");
        key_with(&mut d, Key::Char('a'), ctrl);
        key_with(&mut d, Key::Char('y'), ctrl);
        assert_eq!(d.text_value(field), " worlhello", "Ctrl-Y yanks it back");
        key_with(&mut d, Key::Backspace, alt);
        assert_eq!(d.text_value(field), " hello", "Option-Backspace deletes the word before the caret");
        // Command-A selects everything; Ctrl-C still copies.
        key_with(&mut d, Key::Char('a'), cmd);
        key_with(&mut d, Key::Char('c'), ctrl);
        assert_eq!(d.clipboard.text, " hello");
        key_with(&mut d, Key::Char('q'), ctrl);
        assert_eq!(d.text_value(field), " hello", "other Ctrl letters type nothing");
    }

    #[test]
    fn windows_resize_from_any_edge_with_the_matching_cursor() {
        let mut d = desk();
        let w = open(&mut d, 7, json!([]));
        let frame = d.apps.frame_of(w).unwrap();
        let f = d.scene.local_rect(frame).unwrap();
        let size = d.apps.size_of(w).unwrap();
        // The left edge: the cursor says so, and dragging moves the window too.
        let at = (f.x + 2.0, f.y + f.h / 2.0);
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        assert_eq!(d.cursor_shape(), Shape::ResizeEw);
        d.input(Input::Button { pressed: true });
        d.input(Input::MotionTo { x: at.0 - 50.0, y: at.1 });
        d.input(Input::Button { pressed: false });
        assert_eq!(d.apps.size_of(w).unwrap().0, size.0 + 50);
        assert_eq!(d.scene.local_rect(frame).unwrap().x, f.x - 50.0, "the right edge stays put");
        // Corners and the other edges show their cursors.
        let f = d.scene.local_rect(frame).unwrap();
        let shape_at = |d: &mut Desktop, x: f32, y: f32| {
            d.input(Input::MotionTo { x, y });
            d.cursor_shape()
        };
        assert_eq!(shape_at(&mut d, f.x + f.w - 2.0, f.y + f.h - 2.0), Shape::ResizeNwse);
        assert_eq!(shape_at(&mut d, f.x + 2.0, f.y + f.h - 2.0), Shape::ResizeNesw);
        assert_eq!(shape_at(&mut d, f.x + f.w / 2.0, f.y + f.h - 2.0), Shape::ResizeNs);
        assert_eq!(shape_at(&mut d, f.x + f.w / 2.0, f.y + f.h / 2.0), Shape::Arrow);
    }

    #[test]
    fn holding_says_what_a_press_is_dragging_until_it_lets_go() {
        let mut d = desk();
        let w = open(&mut d, 7, json!([]));
        let f = d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap();
        assert_eq!(d.holding(), None);
        // The title bar moves the window.
        d.input(Input::MotionTo { x: f.x + 60.0, y: f.y + 18.0 });
        assert_eq!(d.holding(), None, "hovering holds nothing");
        d.input(Input::Button { pressed: true });
        assert_eq!(d.holding(), Some("move"));
        d.input(Input::MotionTo { x: f.x + 90.0, y: f.y + 40.0 });
        assert_eq!(d.holding(), Some("move"));
        d.input(Input::Button { pressed: false });
        assert_eq!(d.holding(), None);
        // A corner resizes it.
        let f = d.scene.local_rect(d.apps.frame_of(w).unwrap()).unwrap();
        d.input(Input::MotionTo { x: f.x + f.w - 2.0, y: f.y + f.h - 2.0 });
        d.input(Input::Button { pressed: true });
        assert_eq!(d.holding(), Some("resize"));
        d.input(Input::Button { pressed: false });
        assert_eq!(d.holding(), None);
    }

    #[test]
    fn a_window_being_resized_is_drawn_directly_only_when_the_setting_says() {
        let mut d = desk();
        let w = open(&mut d, 7, json!([]));
        let frame = d.apps.frame_of(w).unwrap();
        let f = d.scene.local_rect(frame).unwrap();
        let resize = |d: &mut Desktop| {
            d.input(Input::MotionTo { x: f.x + f.w - 2.0, y: f.y + f.h - 2.0 });
            d.input(Input::Button { pressed: true });
            assert_eq!(d.holding(), Some("resize"));
        };
        // Off: buffered as any other window, even while resized.
        resize(&mut d);
        assert_eq!(d.buffering(), crate::render::Buffering::default());
        d.input(Input::Button { pressed: false });
        // On: only while it's being resized.
        d.call(Call::BufferedDirectResize { on: true });
        d.call(Call::BufferedOpaque { on: true });
        assert!(d.buffering().direct.is_empty(), "nothing is being resized");
        assert!(d.buffering().opaque);
        resize(&mut d);
        assert_eq!(d.buffering().direct, vec![frame]);
        d.input(Input::Button { pressed: false });
        assert!(d.buffering().direct.is_empty(), "the resize ended");
    }

    #[test]
    fn a_resizing_app_hears_its_size_during_the_drag_at_most_every_100_ms() {
        let mut d = desk();
        let w = open(&mut d, 7, json!([]));
        let frame = d.apps.frame_of(w).unwrap();
        let f = d.scene.local_rect(frame).unwrap();
        let (w0, h0) = d.apps.size_of(w).unwrap();
        // The sizes the app was told, among what went out.
        let sizes = |outs: Vec<Out>| -> Vec<(u64, u64)> {
            outs.into_iter()
                .filter_map(|o| match o {
                    Out::Part { id: 7, data } if data["kind"] == "resized" => {
                        Some((data["width"].as_u64().unwrap(), data["height"].as_u64().unwrap()))
                    }
                    _ => None,
                })
                .collect()
        };
        let corner = (f.x + f.w - 2.0, f.y + f.h - 2.0);
        d.input(Input::MotionTo { x: corner.0, y: corner.1 });
        d.input(Input::Button { pressed: true });
        let to =
            |d: &mut Desktop, dx: f32| sizes(d.input(Input::MotionTo { x: corner.0 + dx, y: corner.1 }).1);
        // The first change is told at once; the next ones, within 100 ms, wait.
        assert_eq!(to(&mut d, 10.0), [(u64::from(w0) + 10, u64::from(h0))]);
        assert_eq!(to(&mut d, 20.0), []);
        assert_eq!(to(&mut d, 30.0), []);
        // The pointer stops: once it's due, the next tick tells the newest size.
        d.tick(Instant::now());
        assert_eq!(sizes(d.take_outs()), [], "not due yet");
        assert!(d.next_wake(Instant::now()) <= Instant::now() + LIVE_RESIZE, "it wakes the loop for it");
        d.tick(Instant::now() + LIVE_RESIZE);
        assert_eq!(sizes(d.take_outs()), [(u64::from(w0) + 30, u64::from(h0))]);
        d.tick(Instant::now() + 2 * LIVE_RESIZE);
        assert_eq!(sizes(d.take_outs()), [], "told once");
        // A last move, then letting go: the final size, once.
        assert_eq!(to(&mut d, 45.0), []);
        let (_, outs) = d.input(Input::Button { pressed: false });
        assert_eq!(sizes(outs), [(u64::from(w0) + 45, u64::from(h0))]);
        assert_eq!(d.apps.size_of(w), Some((w0 + 45, h0)));
    }

    #[test]
    fn title_bars_show_hover_pressed_and_which_window_is_active() {
        let mut d = desk();
        let a = open(&mut d, 7, json!([]));
        let b = open(&mut d, 8, json!([]));
        d.draw_list();
        let bar = |d: &Desktop, w: u64| d.apps.title_parts(w).unwrap()[0];
        let has =
            |d: &Desktop, n: NodeId, k: &str| d.scene.node(n).unwrap().props.get(k) == Some(&json!(true));
        assert!(has(&d, bar(&d, b), "_active") && !has(&d, bar(&d, a), "_active"), "the frontmost is active");
        let s = d.scene.style(bar(&d, b));
        assert_eq!(s.background, Some(s.var("titlebar-active")));
        assert_eq!(d.scene.style(bar(&d, a)).background, Some(s.var("titlebar")));
        assert!(s.background_image.is_none(), "plain, without the candy-cane setting");
        // Hover the active one's title bar, then press it to drag.
        let f = d.scene.local_rect(d.apps.frame_of(b).unwrap()).unwrap();
        d.input(Input::MotionTo { x: f.x + 60.0, y: f.y + 18.0 });
        assert!(has(&d, bar(&d, b), "_hover"));
        assert_eq!(d.scene.style(bar(&d, b)).background, Some(s.var("titlebar-hover")));
        d.input(Input::Button { pressed: true });
        assert_eq!(d.scene.style(bar(&d, b)).background, Some(s.var("titlebar-pressed")));
        d.input(Input::Button { pressed: false });
        assert!(!has(&d, bar(&d, b), "pressed"));
    }

    #[test]
    fn a_candy_cane_title_has_a_backing_that_fits_it_and_follows_the_setting() {
        let mut d = desk();
        let a = open(&mut d, 7, json!([]));
        d.draw_list();
        let back = d.apps.title_back(a).unwrap();
        let title = d.apps.title_parts(a).unwrap()[2];
        let hidden = |d: &Desktop| d.scene.node(back).unwrap().props.get("hidden") == Some(&json!(true));
        let rect = |d: &Desktop, n: NodeId| d.scene.local_rect(n).unwrap();
        assert!(hidden(&d), "no backing on a plain title bar");
        d.call(Call::CandyCaneTitleBars { on: true });
        assert!(!hidden(&d));
        // As wide as the title's text and a margin each side, starting before it.
        let text = d.scene.node(title).unwrap().props["text"].as_str().unwrap().to_owned();
        let width = d.layout.text_width(&text, &d.font_of(title));
        let (b, t) = (rect(&d, back), rect(&d, title));
        assert!(width > 0.0 && (b.w - (width + 16.0)).abs() < 0.5, "{} for a title {width} wide", b.w);
        assert!(b.x < t.x && b.y < t.y && b.y + b.h > t.y + t.h, "around the title: {b:?} {t:?}");
        assert_eq!(d.scene.style(back).background, Some(d.scene.style(back).var("candy-label")));
        // A window opened now has one too, and turning it off hides them.
        let b2 = open(&mut d, 8, json!([]));
        assert!(
            d.scene.node(d.apps.title_back(b2).unwrap()).unwrap().props.get("hidden") != Some(&json!(true))
        );
        d.call(Call::CandyCaneTitleBars { on: false });
        assert!(hidden(&d));
    }

    #[test]
    fn the_candy_cane_setting_stripes_every_title_bar_in_each_state_and_back() {
        let mut d = desk();
        let a = open(&mut d, 7, json!([]));
        let b = open(&mut d, 8, json!([]));
        d.draw_list();
        let parts = |d: &Desktop, w: u64| d.apps.title_parts(w).unwrap();
        let s = d.scene.style(parts(&d, b)[0]);
        // The state's stripe colour (two stops), then its base, repeating; for the
        // rounded top and the filler under it alike.
        let stripes = |d: &Desktop, n: NodeId| {
            d.scene.style(n).background_image.as_deref().map(|g| {
                let colors: Vec<_> = g.colors().collect();
                (g.repeating, colors[0], colors[2])
            })
        };
        let want = |state: &str| {
            Some((true, s.var(&format!("candy-stripe{state}")), s.var(&format!("candy{state}"))))
        };
        d.call(Call::CandyCaneTitleBars { on: true });
        for n in &parts(&d, b)[..2] {
            assert_eq!(stripes(&d, *n), want("-active"));
        }
        assert_eq!(stripes(&d, parts(&d, a)[0]), want(""));
        // A window opened now has them too.
        let c = open(&mut d, 9, json!([]));
        d.draw_list();
        assert_eq!(stripes(&d, parts(&d, c)[1]), want("-active"));
        assert_eq!(stripes(&d, parts(&d, b)[0]), want(""), "no longer the active one");
        // Hovered and pressed.
        let f = d.scene.local_rect(d.apps.frame_of(c).unwrap()).unwrap();
        d.input(Input::MotionTo { x: f.x + 60.0, y: f.y + 18.0 });
        assert_eq!(stripes(&d, parts(&d, c)[0]), want("-hover"));
        d.input(Input::Button { pressed: true });
        assert_eq!(stripes(&d, parts(&d, c)[0]), want("-pressed"));
        d.input(Input::Button { pressed: false });
        // Off again: plain.
        d.call(Call::CandyCaneTitleBars { on: false });
        for w in [a, b, c] {
            assert_eq!(stripes(&d, parts(&d, w)[0]), None);
            assert_eq!(stripes(&d, parts(&d, w)[1]), None);
        }
    }

    #[test]
    fn holding_a_select_open_and_letting_go_on_an_item_chooses_it() {
        let mut d = desk();
        let w = open(&mut d, 7, widgets());
        let select = global(&d, w, 6);
        let at = center(&mut d, select);
        // A click opens the list and leaves it open.
        click(&mut d, at);
        assert!(d.menu.is_some());
        d.close_menu();
        // Press, drag to the third item and let go: chosen.
        d.input(Input::MotionTo { x: at.0, y: at.1 });
        d.input(Input::Button { pressed: true });
        let m = d.menu.as_ref().unwrap().rect;
        d.input(Input::MotionTo { x: m.x + 20.0, y: m.y + 4.0 + 2.5 * ROW });
        d.input(Input::Button { pressed: false });
        assert!(d.menu.is_none());
        assert_eq!(d.scene.node(select).unwrap().props["value"], "C");
    }

    #[test]
    fn scroll_thumbs_drag_and_show_hover_while_mouse_drags_on_content_dont_scroll() {
        let mut d = desk();
        let (_, scroll) = scrolling(&mut d);
        let (r, _) = d.scene.screen_rects()[&scroll];
        // A mouse drag on the content leaves it where it is.
        let mid = (r.x + r.w / 2.0, r.y + r.h / 2.0);
        d.input(Input::MotionTo { x: mid.0, y: mid.1 });
        d.input(Input::Button { pressed: true });
        d.input(Input::MotionTo { x: mid.0, y: mid.1 - 100.0 });
        d.input(Input::Button { pressed: false });
        assert_eq!(prop(&d, scroll, "_scroll").as_f64().unwrap_or(0.0), 0.0);
        // Over the thumb: it shows hover; dragging it to the bottom scrolls to the end.
        let t = crate::draw::scroll_thumb(r, &d.scene.node(scroll).unwrap().props).unwrap();
        d.input(Input::MotionTo { x: t.x + 2.0, y: t.y + 5.0 });
        assert_eq!(prop(&d, scroll, "_thumb"), "hover");
        d.input(Input::Button { pressed: true });
        assert_eq!(prop(&d, scroll, "_thumb"), "active");
        d.input(Input::MotionTo { x: t.x + 2.0, y: r.y + r.h + 50.0 });
        d.input(Input::Button { pressed: false });
        let extent = d.scroll_extent(scroll);
        assert_eq!(prop(&d, scroll, "_scroll").as_f64().unwrap() as f32, extent);
    }

    #[test]
    fn a_split_divider_shows_hover_and_a_resize_cursor() {
        let mut d = desk();
        let w = open(
            &mut d,
            7,
            json!([
                {"op": "create", "id": 2, "type": "split", "props": {"ratio": 0.5}},
                {"op": "create", "id": 3, "type": "vstack", "props": {}},
                {"op": "create", "id": 4, "type": "vstack", "props": {}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1}
            ]),
        );
        let split = global(&d, w, 2);
        d.relayout();
        let (r, _) = d.scene.screen_rects()[&split];
        let divider = r.x + prop(&d, split, "_divider").as_f64().unwrap() as f32 + DIVIDER / 2.0;
        d.input(Input::MotionTo { x: divider, y: r.y + 50.0 });
        assert_eq!(d.cursor_shape(), Shape::ResizeEw);
        let s = d.scene.style(split);
        assert_eq!(s.border, Some(s.var("divider-hover")));
        d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 50.0 });
        assert_eq!(d.cursor_shape(), Shape::Arrow);
        assert_eq!(d.scene.style(split).border, Some(s.var("control")));
    }

    // --- The media control ---------------------------------------------------------

    fn audio_status(state: &str, volume: f32) -> Call {
        let status = json!({
            "state": state,
            "queue": [{"id": "t1", "title": "Shadowboxer", "artist": "Fiona Apple"}],
            "current": 0, "position": 0.0, "at": 0, "volume": volume,
            "shuffle": false, "repeat": "off",
        });
        Call::Audio(Some(Box::new(serde_json::from_value(status).unwrap())))
    }

    /// The audiod requests in `out`, as (method, params).
    fn audio_requests(out: &[Out]) -> Vec<(String, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { to, method, params, .. } if to == "audio" => {
                    Some((method.clone(), params.clone()))
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn media_keys_go_to_audiod_wherever_the_focus_is() {
        use crate::input::MediaKey;
        let mut d = desk();
        let window = open(&mut d, 1, widgets());
        let field = global(&d, window, 7);
        let at = center(&mut d, field);
        click(&mut d, at);
        assert_eq!(d.focus, Some(field), "a text field has the focus");
        let out = d.input(Input::Media(MediaKey::PlayPause)).1;
        assert_eq!(audio_requests(&out), [("toggle".to_owned(), json!({}))]);
        assert!(events(&out).is_empty(), "the app hears nothing of it");
        // The volume keys step from the volume audiod last reported.
        assert!(audio_requests(&d.input(Input::Media(MediaKey::VolumeUp)).1).is_empty(), "no status yet");
        d.call(audio_status("playing", 0.5));
        let out = d.input(Input::Media(MediaKey::VolumeUp)).1;
        assert_eq!(audio_requests(&out), [("volume".to_owned(), json!({"volume": 0.55}))]);
    }

    #[test]
    fn media_keys_work_while_a_prompt_asks() {
        use crate::input::MediaKey;
        let mut d = desk();
        d.prompts.push_back(Ask::Perm {
            id: 9,
            params: serde_json::from_value(json!({"app": "x", "name": "X", "asks": ["a"]})).unwrap(),
        });
        let out = d.input(Input::Media(MediaKey::Next)).1;
        assert_eq!(audio_requests(&out), [("next".to_owned(), json!({}))]);
        assert_eq!(d.prompts.len(), 1, "the prompt is still waiting for its answer");
    }

    #[test]
    fn the_top_bar_follows_audiod_and_controls_it() {
        let mut d = desk();
        let hidden = |d: &Desktop| prop(d, 22, "hidden") == json!(true);
        assert!(hidden(&d), "nothing playing: no control");
        d.call(audio_status("playing", 1.0));
        assert!(!hidden(&d));
        assert_eq!(prop(&d, 24, "text"), "Shadowboxer — Fiona Apple");
        assert_eq!(prop(&d, 22, "icon"), "pause");
        let play = center(&mut d, 22);
        assert_eq!(audio_requests(&click(&mut d, play)), [("toggle".to_owned(), json!({}))]);
        let next = center(&mut d, 23);
        assert_eq!(audio_requests(&click(&mut d, next)), [("next".to_owned(), json!({}))]);
        d.call(audio_status("paused", 1.0));
        assert_eq!(prop(&d, 22, "icon"), "play");
        // A resize puts the bar back together, with what's playing still on it.
        d.set_screen(1024.0, 768.0);
        assert!(!hidden(&d));
        // audiod went away: the control goes with it.
        d.call(Call::Audio(None));
        assert!(hidden(&d));
        assert!(audio_requests(&click(&mut d, play)).is_empty());
    }

    #[test]
    fn clicking_whats_playing_shows_music() {
        let mut d = desk();
        d.call(audio_status("playing", 1.0));
        let title = center(&mut d, 24);
        // Not running: session starts it.
        let out = click(&mut d, title);
        assert!(
            out.iter().any(|o| matches!(o, Out::Request { to, method, params, .. }
                if to == "session" && method == "launch" && params["app"] == media::MUSIC_APP)),
            "{out:?}"
        );
        // Running on another workspace: that workspace, with its window on top.
        let music = Some(Sender::App { app: media::MUSIC_APP.into(), conn: 4 });
        let out = d.call(Call::Request {
            id: 50,
            from: music,
            method: "open_window".into(),
            params: json!({"title": "Music", "width": 400, "height": 300}),
            stream: true,
        });
        assert!(matches!(&out[..], [Out::Part { .. }]), "{out:?}");
        let frame = d.apps.frame_of_app(media::MUSIC_APP).unwrap();
        d.set(frame, json!({"workspace": 3}));
        d.switch_workspace(1);
        open(&mut d, 1, widgets()); // another app's window above it
        let out = click(&mut d, title);
        assert!(
            !out.iter().any(|o| matches!(o, Out::Request { to, .. } if to == "session")),
            "not restarted"
        );
        assert_eq!(d.workspace, 3);
        assert_eq!(d.top_window(), Some(frame));
    }

    // --- The layout inspector ------------------------------------------------------

    fn tool(id: u64, method: &str, params: Value) -> Call {
        Call::Request { id, from: Some(Sender::Conn(9)), method: method.into(), params, stream: false }
    }

    fn answer(out: &[Out]) -> Value {
        match out {
            [Out::Respond { result: Ok(v), .. }] => v.clone(),
            other => panic!("{other:?}"),
        }
    }

    /// A window with a padded stack of a button, a password field and a long label,
    /// done rising into place.
    fn inspected(d: &mut Desktop) -> u64 {
        let long = "x".repeat(300);
        let w = open(
            d,
            1,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10, "gap": 6, "debug": "saveForm"}},
                {"op": "create", "id": 3, "type": "button", "props": {"label": "Save", "class": "primary"}},
                {"op": "create", "id": 4, "type": "text_field", "props": {"secret": true, "value": "hunter2"}},
                {"op": "create", "id": 5, "type": "label", "props": {"text": long}},
                {"op": "create", "id": 6, "type": "label", "props": {"text": "gone", "hidden": true}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1},
                {"op": "insert", "parent": 2, "child": 5, "index": 2},
                {"op": "insert", "parent": 2, "child": 6, "index": 3}
            ]),
        );
        // Drawing marks it active, which fades its title bar in; let that finish too.
        d.draw_list();
        d.tick(Instant::now() + Duration::from_secs(1));
        w
    }

    #[test]
    fn tools_see_what_each_window_takes_in_the_compositor() {
        let mut d = desk();
        let w = inspected(&mut d);
        let frame = d.apps.frame_of(w).unwrap();
        let memory = |d: &mut Desktop| {
            let r: protocol::scene::InspectWindowsResult =
                serde_json::from_value(answer(&d.call(tool(1, "inspect_windows", json!({}))))).unwrap();
            r.windows.iter().find(|x| x.window == w).unwrap().memory
        };
        let before = memory(&mut d);
        assert_eq!((before.buffer, before.images, before.surfaces), (0, 0, 0), "not drawn buffered yet");
        assert!(before.nodes >= 6, "its five nodes, its content and its frame: {before:?}");

        // The buffer is the renderer's to say, by the root child it drew a layer
        // from: the window's frame. A picture shown twice counts once.
        assert!(d.draw_list().layers.iter().any(|l| l.key.0 == frame), "a layer drawn from its frame");
        d.set_buffer_bytes(HashMap::from([(frame, 4_194_304), (frame + 1000, 1)]));
        let hash = "ab".repeat(32);
        let image = crate::image::Image { width: 4, height: 2, rgba: vec![0; 32] };
        d.images.insert(hash.clone(), Cached::frame(Some(std::sync::Arc::new(image)), None, (4, 2), 0));
        let ops = json!([
            {"op": "create", "id": 20, "type": "image", "props": {"blob": hash}},
            {"op": "create", "id": 21, "type": "image", "props": {"blob": hash}},
            {"op": "insert", "parent": 1, "child": 20, "index": 0},
            {"op": "insert", "parent": 1, "child": 21, "index": 1}
        ]);
        let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
        assert!(out.iter().any(|o| matches!(o, Out::Respond { result: Ok(_), .. })), "{out:?}");
        let after = memory(&mut d);
        assert_eq!(after.buffer, 4_194_304);
        assert_eq!(after.images, 32);
        assert_eq!(after.nodes, before.nodes + 2);

        // The window's own answers say the same.
        let tree: protocol::scene::InspectTreeResult =
            serde_json::from_value(answer(&d.call(tool(3, "inspect_tree", json!({"window": w}))))).unwrap();
        assert_eq!(tree.window.memory, after);
    }

    #[test]
    fn tools_see_a_windows_tree_with_where_each_node_is_drawn_but_not_secrets() {
        let mut d = desk();
        let w = inspected(&mut d);
        let tree: protocol::scene::InspectTreeResult =
            serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap();
        assert_eq!(tree.window.window, w);
        assert_eq!(tree.window.owner.as_deref(), Some("org.example.test"));
        assert!(tree.window.active);
        assert_eq!(tree.omitted, 0);
        let content = &tree.root;
        assert_eq!((content.id, content.system, content.kind), (1, false, NodeKind::Group));
        let stack = &content.children[0];
        assert_eq!((stack.id, stack.kind), (2, NodeKind::Vstack));
        let [button, field, label, hidden] = &stack.children[..] else { panic!("{:?}", stack.children) };

        // Where layout put them: inside the stack's padding, a gap of 6 apart.
        let s = stack.rect.unwrap();
        let b = button.rect.unwrap();
        let f = field.rect.unwrap();
        assert_eq!((b.x, b.y), (s.x + 10.0, s.y + 10.0));
        assert_eq!(f.y, b.y + b.h + 6.0);
        assert_eq!(button.props["class"], "primary");
        assert!(button.style.font_size > 0.0);
        // The SDK's name for the app function that made a node goes through as it is.
        assert_eq!(stack.props["debug"], "saveForm");

        // A password's text never leaves; long strings are cut short.
        assert!(!field.props.contains_key("value"), "{:?}", field.props);
        let text = label.props["text"].as_str().unwrap();
        assert_eq!(text.chars().count(), 201);
        assert!(text.ends_with('…'));
        // A hidden node is there, but not drawn.
        assert_eq!((hidden.id, hidden.rect), (6, None));

        // By app, or the frontmost window.
        let by_app = answer(&d.call(tool(2, "inspect_tree", json!({"app": "org.example.test"}))));
        assert_eq!(by_app["window"]["window"], w);
        let front = answer(&d.call(tool(3, "inspect_tree", json!({}))));
        assert_eq!(front["window"]["window"], w);
        let none = d.call(tool(4, "inspect_tree", json!({"window": 99})));
        assert!(
            matches!(&none[..], [Out::Respond { result: Err(e), .. }] if e.code == "not_found"),
            "{none:?}"
        );
    }

    #[test]
    fn the_tree_says_what_text_needs_and_whether_the_content_takes_more_height() {
        let mut d = desk();
        let tree = |d: &mut Desktop, w: u64| -> protocol::scene::InspectTreeResult {
            serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap()
        };
        // A column of things all their own height, one a button too narrow for its label.
        let fixed = open(
            &mut d,
            1,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 10, "align": "start"}},
                {"op": "create", "id": 3, "type": "button", "props": {"label": "A rather long label", "w": 40}},
                {"op": "create", "id": 4, "type": "label", "props": {"text": "Fits"}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1}
            ]),
        );
        let t = tree(&mut d, fixed);
        let [button, label] = &t.root.children[0].children[..] else { panic!("{:?}", t.root) };
        let (b, need) = (button.rect.unwrap(), button.content.unwrap());
        assert_eq!(b.w, 40.0);
        assert!(need.w > 100.0, "the label and the button's padding: {need:?}");
        let (l, need) = (label.rect.unwrap(), label.content.unwrap());
        assert!(need.w <= l.w && need.h <= l.h, "{need:?} in {l:?}");
        assert_eq!(t.root.children[0].content, None, "a stack has no text of its own");
        assert_eq!(t.follows_height, Some(false), "nothing in it grows when the window does");

        // The same with a scroll view taking what's left: it grows with the window.
        let growing = open(
            &mut d,
            2,
            json!([
                {"op": "create", "id": 2, "type": "vstack", "props": {}},
                {"op": "create", "id": 3, "type": "label", "props": {"text": "Title"}},
                {"op": "create", "id": 4, "type": "scroll", "props": {"grow": 1}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0},
                {"op": "insert", "parent": 2, "child": 3, "index": 0},
                {"op": "insert", "parent": 2, "child": 4, "index": 1}
            ]),
        );
        assert_eq!(tree(&mut d, growing).follows_height, Some(true));
        // Laying it out taller to see left the window as it was.
        let scroll = global(&d, growing, 4);
        let before = d.scene.layout_rect(scroll);
        tree(&mut d, growing);
        assert_eq!(d.scene.layout_rect(scroll), before);
    }

    #[test]
    fn apps_may_not_inspect_or_change_the_overlay() {
        let mut d = desk();
        let w = inspected(&mut d);
        let label = global(&d, w, 3);
        for method in [
            "inspect_windows",
            "inspect_tree",
            "inspect_at",
            "inspect_overlay",
            "inspect_set",
            "inspect_reset",
            "inspect_background",
            "inspect_pick",
        ] {
            let params = json!({"x": 1, "y": 1, "hover": true, "node": 3, "props": {"label": "Mine now"}});
            let out = d.call(request(1, method, params, false));
            assert!(
                matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
                "{method}: {out:?}"
            );
        }
        assert!(!d.inspector.active());
        assert_eq!(d.prop(label, "label"), Some(&json!("Save")));
    }

    #[test]
    fn an_app_granted_inspect_may_inspect_and_change_other_windows() {
        let mut d = desk();
        let w = inspected(&mut d);
        let inspector = || Some(Sender::App { app: "org.idealos.inspector".into(), conn: 8 });
        let ask = |d: &mut Desktop, id: u64, method: &str, params: Value| {
            d.call(Call::Request { id, from: inspector(), method: method.into(), params, stream: false })
        };
        let denied = ask(&mut d, 1, "inspect_tree", json!({"window": w}));
        assert!(
            matches!(&denied[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{denied:?}"
        );
        grant(
            &mut d,
            1,
            json!([{"id": 1, "app": "org.idealos.inspector", "capability": "inspect", "granted": 0, "by": "t"}]),
        );
        let tree = answer(&ask(&mut d, 2, "inspect_tree", json!({"window": w})));
        assert_eq!(tree["window"]["window"], w);
        answer(&ask(&mut d, 3, "inspect_set", json!({"window": w, "node": 3, "props": {"label": "Mine"}})));
        assert_eq!(d.prop(global(&d, w, 3), "label"), Some(&json!("Mine")));
        // Screenshots are still for tools only.
        let shot = d.call(Call::Screenshot { id: 4, from: inspector(), params: json!({}), fd: None });
        assert!(
            matches!(&shot[..], [Out::Respond { result: Err(e), .. }] if e.code == code::PERMISSION_DENIED),
            "{shot:?}"
        );
    }

    fn pick(d: &mut Desktop, id: u64) -> Vec<Out> {
        d.call(Call::Request {
            id,
            from: Some(Sender::Conn(9)),
            method: "inspect_pick".into(),
            params: Value::Null,
            stream: true,
        })
    }

    #[test]
    fn a_pick_takes_the_next_click_on_an_apps_node_instead_of_the_app() {
        let mut d = desk();
        let w = inspected(&mut d);
        let listen = json!([{"op": "listen", "id": 3, "events": ["click"]}]);
        d.call(request(2, "commit", json!({"window": w, "ops": listen}), false));
        assert!(pick(&mut d, 50).is_empty(), "nothing yet: it waits for a click");
        assert!(d.inspector.state.hover, "the hover box shows what a click would pick");

        // A click on the button: picked, and the app hears nothing.
        let button = global(&d, w, 3);
        let at = center(&mut d, button);
        let out = click(&mut d, at);
        let picked: Vec<&Value> = out
            .iter()
            .filter_map(|o| match o {
                Out::Part { id: 50, data } => Some(data),
                _ => None,
            })
            .collect();
        assert_eq!(picked, [&json!({"window": w, "node": 3})], "{out:?}");
        assert!(out.iter().any(|o| matches!(o, Out::Respond { id: 50, result: Ok(Value::Null) })), "it ends");
        assert!(events(&out).is_empty(), "the app got no click: {out:?}");
        assert!(!d.inspector.state.hover, "the hover box goes back off");
        // The next click is the app's again.
        assert_eq!(events(&click(&mut d, at)), [(3, "click".into(), Value::Null)]);

        // A click in the stack's padding picks the stack.
        pick(&mut d, 51);
        let (s, _) = d.scene.screen_rects()[&global(&d, w, 2)];
        let out = click(&mut d, (s.x + 3.0, s.y + 3.0));
        assert!(out.contains(&Out::Part { id: 51, data: json!({"window": w, "node": 2}) }), "{out:?}");
    }

    #[test]
    fn escape_or_cancelling_ends_a_pick_and_the_hover_box_goes_back_as_it_was() {
        let mut d = desk();
        let w = inspected(&mut d);
        pick(&mut d, 60);
        let out = key(&mut d, Key::Escape);
        assert_eq!(out, [Out::Respond { id: 60, result: Ok(Value::Null) }]);
        assert!(!d.inspector.state.hover);

        // With the hover box on already, it stays on after.
        d.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(true), ..Default::default() });
        pick(&mut d, 61);
        assert!(d.call(Call::Cancel { id: 61 }).is_empty(), "a cancelled pick isn't answered");
        assert!(d.inspector.state.hover);
        d.set_inspector(protocol::scene::InspectOverlayParams { hover: Some(false), ..Default::default() });
        let button = global(&d, w, 3);
        let at = center(&mut d, button);
        assert!(click(&mut d, at).iter().all(|o| !matches!(o, Out::Part { id: 61, .. })));

        // A second pick replaces the first, which ends without a node.
        pick(&mut d, 62);
        let out = pick(&mut d, 63);
        assert_eq!(out, [Out::Respond { id: 62, result: Ok(Value::Null) }]);
        let out = click(&mut d, at);
        assert!(out.contains(&Out::Part { id: 63, data: json!({"window": w, "node": 3}) }), "{out:?}");
        assert!(!d.inspector.state.hover, "back as it was before the first");

        // Not streamed: refused.
        let out = d.call(tool(64, "inspect_pick", Value::Null));
        assert!(matches!(&out[..], [Out::Respond { result: Err(_), .. }]), "{out:?}");
    }

    #[test]
    fn tools_change_how_an_apps_node_looks_until_they_reset_it() {
        let mut d = desk();
        let w = inspected(&mut d);
        let button = global(&d, w, 3);
        let tree = |d: &mut Desktop| -> protocol::scene::InspectTreeResult {
            serde_json::from_value(answer(&d.call(tool(1, "inspect_tree", json!({"window": w}))))).unwrap()
        };
        let before = tree(&mut d).root.children[0].children[0].content.unwrap();

        let set = json!({"window": w, "node": 3, "props": {"label": "Save everything", "icon": "save"}});
        let node: protocol::scene::InspectNode =
            serde_json::from_value(answer(&d.call(tool(2, "inspect_set", set)))).unwrap();
        assert_eq!((node.id, node.kind), (3, NodeKind::Button));
        assert_eq!((&node.props["label"], &node.props["icon"]), (&json!("Save everything"), &json!("save")));
        // What the app had: its label, and no icon at all.
        assert_eq!(node.overridden, props(json!({"label": "Save", "icon": null})));
        assert!(node.content.unwrap().w > before.w, "laid out again: {before:?} → {:?}", node.content);
        assert!(d.scene.is_dirty(), "and drawn again");
        assert_eq!(d.prop(button, "label"), Some(&json!("Save everything")));

        // The app keeps the label current: its new value waits, and the inspector's
        // stays. Props the inspector didn't set still change.
        let ops = json!([{"op": "set", "id": 3, "props": {"label": "Saved", "class": "done"}}]);
        let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
        assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
        assert_eq!(d.prop(button, "label"), Some(&json!("Save everything")));
        assert_eq!(d.prop(button, "class"), Some(&json!("done")));
        let shown = tree(&mut d).root.children[0].children[0].clone();
        assert_eq!(shown.overridden["label"], "Saved", "the app's newest value, kept aside");

        // Resetting the label brings back the app's newest value; the icon stays.
        let r =
            answer(&d.call(tool(3, "inspect_reset", json!({"window": w, "node": 3, "props": ["label"]}))));
        assert_eq!(r["reset"], 1);
        assert_eq!(d.prop(button, "label"), Some(&json!("Saved")));
        assert_eq!(d.prop(button, "icon"), Some(&json!("save")));
        // Resetting the window takes away the icon the app never had.
        let r = answer(&d.call(tool(4, "inspect_reset", json!({"window": w}))));
        assert_eq!(r["reset"], 1);
        assert_eq!(d.prop(button, "icon"), None);
        assert!(tree(&mut d).root.children[0].children[0].overridden.is_empty());
        let r = answer(&d.call(tool(5, "inspect_reset", json!({"window": w}))));
        assert_eq!(r["reset"], 0, "nothing left to reset");
    }

    #[test]
    fn the_inspector_changes_how_nodes_look_not_what_they_hold() {
        let mut d = desk();
        let w = inspected(&mut d);
        let mut refused = |node: u64, props: Value| -> (String, String) {
            let params = json!({"window": w, "node": node, "props": props});
            match &d.call(tool(9, "inspect_set", params))[..] {
                [Out::Respond { result: Err(e), .. }] => (e.code.clone(), e.message.clone()),
                other => panic!("{props}: {other:?}"),
            }
        };
        let bad = code::BAD_REQUEST.to_owned();
        // A password field's text, a widget's value, a terminal's session: not its to change.
        assert_eq!(refused(4, json!({"secret": false})).0, bad);
        assert_eq!(refused(4, json!({"value": "shown"})).0, bad);
        assert_eq!(refused(3, json!({"pty": 7})).0, bad);
        // Values of the wrong kind, and icons Lucide doesn't have.
        assert_eq!(refused(3, json!({"size": "big"})).0, bad);
        assert_eq!(refused(2, json!({"padding": [1, 2, 3]})).0, bad);
        assert_eq!(refused(2, json!({"wrap": "yes"})).0, bad, "wrap is true or false");
        let (code, message) = refused(3, json!({"icon": "no-such-icon"}));
        assert_eq!(code, bad);
        assert!(message.contains("no-such-icon"), "{message}");
        assert_eq!(refused(3, json!({})).0, bad);
        // `name` is an icon node's icon; on anything else it isn't the inspector's.
        assert_eq!(refused(5, json!({"name": "play"})).0, bad);
        // Nodes that aren't there.
        assert_eq!(refused(99, json!({"label": "x"})).0, "not_found");
        // One refused prop refuses the lot.
        assert_eq!(refused(3, json!({"label": "Kept?", "secret": false})).0, bad);
        assert_eq!(d.prop(global(&d, w, 3), "label"), Some(&json!("Save")));
        assert!(d.scene.overridden(global(&d, w, 3)).is_none());
    }

    #[test]
    fn an_icon_nodes_name_is_its_icon_and_can_change_to_another() {
        let mut d = desk();
        let w = open(
            &mut d,
            1,
            json!([
                {"op": "create", "id": 2, "type": "icon", "props": {"name": "music", "size": 20}},
                {"op": "insert", "parent": 1, "child": 2, "index": 0}
            ]),
        );
        let set = |d: &mut Desktop, id: u64, name: &str| {
            d.call(tool(id, "inspect_set", json!({"window": w, "node": 2, "props": {"name": name}})))
        };
        answer(&set(&mut d, 1, "play"));
        assert_eq!(d.prop(global(&d, w, 2), "name"), Some(&json!("play")));
        let out = set(&mut d, 2, "no-such-icon");
        assert!(
            matches!(&out[..], [Out::Respond { result: Err(e), .. }] if e.code == code::BAD_REQUEST),
            "{out:?}"
        );
    }

    #[test]
    fn a_node_the_app_makes_again_starts_without_the_inspectors_props() {
        let mut d = desk();
        let w = inspected(&mut d);
        let set = json!({"window": w, "node": 5, "props": {"text": "Edited", "hidden": true}});
        answer(&d.call(tool(1, "inspect_set", set)));
        let ops = json!([{"op": "create", "id": 5, "type": "label", "props": {"text": "Fresh"}},
                         {"op": "insert", "parent": 2, "child": 5, "index": 2}]);
        let out = d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
        assert!(matches!(&out[..], [Out::Respond { result: Ok(_), .. }]), "{out:?}");
        let label = global(&d, w, 5);
        assert_eq!(d.prop(label, "text"), Some(&json!("Fresh")));
        assert_eq!(d.prop(label, "hidden"), None);
        assert!(d.scene.overridden(label).is_none());
        // The content area is the app's too, and can be changed.
        answer(&d.call(tool(3, "inspect_set", json!({"window": w, "node": 1, "props": {"padding": 4}}))));
        let r = answer(&d.call(tool(4, "inspect_reset", json!({"window": w}))));
        assert_eq!(r["reset"], 1);
    }

    #[test]
    fn the_nodes_under_a_point_come_outermost_first() {
        let mut d = desk();
        let w = inspected(&mut d);
        let button = global(&d, w, 3);
        let (x, y) = center(&mut d, button);
        let at: protocol::scene::InspectAtResult =
            serde_json::from_value(answer(&d.call(tool(1, "inspect_at", json!({"x": x, "y": y}))))).unwrap();
        assert_eq!(at.window.map(|w| w.window), Some(w));
        let path: Vec<(NodeId, bool)> = at.path.iter().map(|n| (n.id, n.system)).collect();
        // The frame and content area the compositor made, then the app's own.
        let (apps_own, frames): (Vec<_>, Vec<_>) = path.iter().partition(|(_, system)| !system);
        assert_eq!(apps_own.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2, 3]);
        assert!(!frames.is_empty());
        assert!(at.path.iter().all(|n| n.children.is_empty()));

        let windows: protocol::scene::InspectWindowsResult =
            serde_json::from_value(answer(&d.call(tool(2, "inspect_windows", Value::Null)))).unwrap();
        assert_eq!(windows.windows.len(), 1);
        assert_eq!(windows.windows[0].title, "Test");
    }

    fn overlay(list: &crate::scene::DrawList) -> Option<&crate::scene::Layer> {
        list.layers.iter().find(|l| l.key == (crate::inspect::OVERLAY, 0))
    }

    #[test]
    fn ctrl_alt_i_boxes_the_node_under_the_pointer_and_labels_it() {
        let mut d = desk();
        let w = inspected(&mut d);
        assert!(overlay(&d.draw_list()).is_none());
        let button = global(&d, w, 3);
        let at = center(&mut d, button);
        d.input(Input::MotionTo { x: at.0, y: at.1 });

        let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
        let out = d.input(Input::Key { key: Key::Char('i'), mods: ctrl_alt }).1;
        assert!(out.is_empty(), "the key goes to no app: {out:?}");
        assert!(d.inspector.state.hover);
        assert_eq!(d.inspector.target, Some(global(&d, w, 3)));
        let list = d.draw_list();
        let layer = overlay(&list).expect("an overlay layer");
        // It's drawn last, over everything.
        assert_eq!(list.layers.last().map(|l| l.key), Some(layer.key));
        let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
        assert!(layer.quads.iter().any(|q| q.rect == button && q.border_width == 1.0), "the button's edge");
        let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.iter().any(|t| t.starts_with("button #3 · ") && t.ends_with(".primary")), "{texts:?}");

        // Over the stack, its padding and the gaps between its children show.
        let stack = global(&d, w, 2);
        let (s, _) = d.scene.screen_rects()[&stack];
        d.input(Input::MotionTo { x: s.x + 3.0, y: s.y + 3.0 });
        assert_eq!(d.inspector.target, Some(stack));
        let list = d.draw_list();
        // Its label starts with the name of the app function that made it.
        let texts: Vec<&str> = overlay(&list).unwrap().texts.iter().map(|t| t.text.as_str()).collect();
        assert!(texts.iter().any(|t| t.starts_with("saveForm: vstack #2 · ")), "{texts:?}");
        let quads = &overlay(&list).unwrap().quads;
        let padding_top = Rect { h: 10.0, ..s };
        assert!(quads.iter().any(|q| q.rect == padding_top), "the top padding band");
        let gaps = quads.iter().filter(|q| q.rect.h == 6.0 && q.rect.w == s.w - 20.0).count();
        assert_eq!(gaps, 2, "between the three drawn children");

        // Over the bare desktop, nothing: boxing the backdrop would tint the screen.
        d.input(Input::MotionTo { x: 1200.0, y: 700.0 });
        assert_eq!(d.inspector.target, None);
        let list = d.draw_list();
        let quads = &overlay(&list).unwrap().quads;
        assert!(
            quads.iter().all(|q| q.color != crate::inspect::FLASH_FILL && q.rect.w < 1280.0),
            "{quads:?}"
        );

        // Again turns it off.
        d.input(Input::Key { key: Key::Char('i'), mods: ctrl_alt });
        assert!(!d.inspector.active());
        assert!(overlay(&d.draw_list()).is_none());
    }

    #[test]
    fn outlines_show_every_node_of_the_frontmost_window() {
        let mut d = desk();
        let w = inspected(&mut d);
        let ctrl_alt = Mods { ctrl: true, alt: true, ..Mods::default() };
        d.input(Input::Key { key: Key::Char('o'), mods: ctrl_alt });
        let list = d.draw_list();
        let layer = overlay(&list).unwrap();
        let rects = d.scene.screen_rects();
        for app_id in [2, 3, 4, 5] {
            let (r, _) = rects[&global(&d, w, app_id)];
            assert!(layer.quads.iter().any(|q| q.rect == r && q.border_width == 1.0), "node {app_id}");
        }
        let texts: Vec<&str> = layer.texts.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["Inspector: outlines — Ctrl+Alt+I / O / P"]);
    }

    #[test]
    fn flashing_tints_what_a_frame_redraws_for_a_moment() {
        let mut d = desk();
        let w = inspected(&mut d);
        let out = d.call(tool(1, "inspect_overlay", json!({"flash": true})));
        assert_eq!(answer(&out), json!({"hover": false, "outlines": false, "flash": true}));
        let flashes = |d: &mut Desktop| -> Vec<Rect> {
            let list = d.draw_list();
            let quads = &overlay(&list).expect("an overlay layer").quads;
            quads.iter().filter(|q| q.color == crate::inspect::FLASH_FILL).map(|q| q.rect).collect()
        };
        assert!(flashes(&mut d).is_empty(), "nothing redrawn yet");

        // The app changes its button's label: that's what flashes.
        let ops = json!([{"op": "set", "id": 3, "props": {"label": "Saved"}}]);
        d.call(request(2, "commit", json!({"window": w, "ops": ops}), false));
        let shown = flashes(&mut d);
        let (button, _) = d.scene.screen_rects()[&global(&d, w, 3)];
        assert!(!shown.is_empty());
        assert!(shown.iter().all(|r| r.intersect(&button.expand(4.0)).area() > 0.0), "{shown:?} {button:?}");
        // Drawing the flash itself flashes nothing more.
        assert_eq!(flashes(&mut d), shown);

        let now = Instant::now();
        assert!(d.next_wake(now) <= now + Duration::from_millis(300));
        d.tick(now + Duration::from_secs(1));
        assert!(d.scene.is_dirty());
        let left = flashes(&mut d);
        assert!(left.is_empty(), "the flash is over: {left:?}");
    }
}

#[cfg(test)]
mod terminal_tests {
    use super::*;
    use crate::demo;
    use crate::input::{Input, Key, Mods};
    use serde_json::json;

    fn desk() -> Desktop {
        let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
        d.scene.apply_all(demo::build(1280.0, 800.0, 0));
        d.set_screen(1280.0, 800.0);
        d
    }

    fn app() -> Option<Sender> {
        Some(Sender::App { app: "org.example.terminal".into(), conn: 3 })
    }

    fn call(d: &mut Desktop, id: u64, method: &str, params: Value, stream: bool) -> Vec<Out> {
        d.call(Call::Request { id, from: app(), method: method.into(), params, stream })
    }

    fn writes(out: &[Out]) -> Vec<Value> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { to, method, params, .. } if to == "pty" && method == "write" => {
                    Some(params.clone())
                }
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_terminal_in_an_app_run_as_a_tool_attaches_as_its_connection() {
        let mut d = desk();
        let request = |d: &mut Desktop, id, method: &str, params| {
            d.call(Call::Request {
                id,
                from: Some(Sender::Conn(9)),
                method: method.into(),
                params,
                stream: id == 1,
            })
        };
        let out =
            request(&mut d, 1, "open_window", json!({"title": "Terminal", "width": 500, "height": 320}));
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 2, "type": "terminal", "props": {"pty": "7", "grow": 1}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]);
        let out = request(&mut d, 2, "commit", json!({"window": window, "ops": ops}));
        let attach = out.iter().find_map(|o| match o {
            Out::Attach { params, .. } => Some(params.clone()),
            _ => None,
        });
        assert_eq!(attach, Some(json!({"id": "7", "as": "conn:9"})), "ptyd knows the session's owner so");
        let resize = out.iter().find_map(|o| match o {
            Out::Request { method, params, .. } if method == "resize" => Some(params["as"].clone()),
            _ => None,
        });
        assert_eq!(resize, Some(json!("conn:9")));
    }

    #[test]
    fn screenshots_are_for_tools_and_need_a_descriptor_and_a_real_app() {
        let mut d = desk();
        let shot = |d: &mut Desktop, from: Option<Sender>, params: Value, fd: bool| {
            let fd = fd.then(|| std::fs::File::open("/dev/null").unwrap().into());
            let out = d.call(Call::Screenshot { id: 9, from, params, fd });
            match &out[..] {
                [Out::Respond { result: Err(e), .. }] => e.code.clone(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(shot(&mut d, app(), json!({}), true), "permission_denied", "not apps");
        assert_eq!(shot(&mut d, Some(Sender::Conn(4)), json!({}), false), "bad_request", "no descriptor");
        assert_eq!(shot(&mut d, Some(Sender::Conn(4)), json!({"app": 3}), true), "bad_request");
        let missing = json!({"app": "org.example.none"});
        assert_eq!(shot(&mut d, Some(Sender::Service("perm".into())), missing, true), "not_found");
    }

    #[test]
    fn a_terminal_attaches_as_its_app_draws_frames_and_types() {
        let mut d = desk();
        let out =
            call(&mut d, 1, "open_window", json!({"title": "Terminal", "width": 500, "height": 320}), true);
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 2, "type": "terminal", "props": {"pty": "7", "grow": 1}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]);
        let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
        let node = out
            .iter()
            .find_map(|o| match o {
                Out::Attach { node, params } => {
                    assert_eq!(params, &json!({"id": "7", "as": "org.example.terminal"}));
                    Some(*node)
                }
                _ => None,
            })
            .expect("attaches");
        // Laying out the commit tells ptyd the size that fits, as the app.
        let resize = out.iter().find_map(|o| match o {
            Out::Request { method, params, .. } if method == "resize" => Some(params.clone()),
            _ => None,
        });
        let resize = resize.expect("a resize");
        assert_eq!(resize["as"], "org.example.terminal");
        assert!(resize["cols"].as_u64().unwrap() > 20 && resize["rows"].as_u64().unwrap() > 5, "{resize}");

        // A frame becomes the node's lines; the cursor shows.
        let frame = json!({"cols": 40, "rows": 3, "lines": [[0, [{"text": "$ ls"}]], [1, [{"text": "a", "fg": "#cd3131"}]]], "cursor": [0, 4]});
        d.call(Call::Screen { node, frame });
        let p = &d.scene.node(node).unwrap().props;
        assert_eq!(p["_lines"][0][0]["text"], "$ ls");
        assert_eq!(p["_cursor"], json!([0, 4]));
        let list = d.draw_list();
        let texts: Vec<_> = list.layers.iter().flat_map(|l| &l.texts).filter(|t| t.node == node).collect();
        assert!(
            texts.iter().all(|t| t.font.families.iter().any(|f| f == "monospace")),
            "drawn in the monospace family"
        );
        assert!(texts.iter().any(|t| t.text == "$ ls") && texts.iter().any(|t| t.text == "a"));

        // Clicking focuses it; keys go to the shell (Tab and Escape too), as bytes.
        let (r, _) = d.scene.screen_rects()[&node];
        d.input(Input::MotionTo { x: r.x + 20.0, y: r.y + 20.0 });
        d.input(Input::Button { pressed: true });
        d.input(Input::Button { pressed: false });
        let key = |d: &mut Desktop, key, mods| d.input(Input::Key { key, mods }).1;
        let mut sent = Vec::new();
        for (k, m) in [
            (Key::Char('l'), Mods::default()),
            (Key::Tab, Mods::default()),
            (Key::Char('c'), Mods { ctrl: true, ..Mods::default() }),
            (Key::Escape, Mods::default()),
        ] {
            sent.extend(writes(&key(&mut d, k, m)));
        }
        let data: Vec<&str> = sent.iter().map(|w| w["data"].as_str().unwrap()).collect();
        assert_eq!(data, ["l", "\t", "\x03", "\x1b"]);
        assert!(sent.iter().all(|w| w["as"] == "org.example.terminal" && w["id"] == "7"));
        // Pasting sends the clipboard.
        d.clipboard.text = "echo hi\n".into();
        let out = key(&mut d, Key::Char('V'), Mods { ctrl: true, shift: true, ..Mods::default() });
        assert_eq!(writes(&out)[0]["data"], "echo hi\r");

        // When the node goes, so does the attachment.
        let ops = json!([{"op": "destroy", "id": 2}]);
        let out = call(&mut d, 3, "commit", json!({"window": window, "ops": ops}), false);
        assert!(out.contains(&Out::Detach { node }), "{out:?}");
    }
}

#[cfg(test)]
mod surface_tests {
    use super::*;
    use crate::demo;
    use crate::input::{Input, Key, Mods};
    use serde_json::json;
    use std::io::Write;

    const APP: &str = "org.example.web";

    fn desk() -> Desktop {
        let mut d = Desktop::with_fonts(1280.0, 800.0, crate::fonts::ui_only());
        d.scene.apply_all(demo::build(1280.0, 800.0, 0));
        d.set_screen(1280.0, 800.0);
        d
    }

    fn call(d: &mut Desktop, id: u64, method: &str, params: Value, stream: bool) -> Vec<Out> {
        let from = Some(Sender::App { app: APP.into(), conn: 3 });
        d.call(Call::Request { id, from, method: method.into(), params, stream })
    }

    /// The requests to `web` with method `method`, by their params.
    fn to_web(out: &[Out], method: &str) -> Vec<Value> {
        out.iter()
            .filter_map(|o| match o {
                Out::Request { to, method: m, params, .. } if to == "web" && m == method => {
                    Some(params.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn buffer(bytes: &[u8]) -> std::os::fd::OwnedFd {
        let path = std::env::temp_dir().join(format!(
            "desktop-surface-{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        f.write_all(bytes).unwrap();
        f.into()
    }

    #[test]
    fn a_surface_shows_dma_bufs_in_place_and_hands_each_back_once_the_gpu_is_done() {
        let mut d = desk();
        d.set_dmabuf_import(true);
        let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]);
        let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
        let (node, params) = out
            .iter()
            .find_map(|o| match o {
                Out::AttachSurface { node, params, .. } => Some((*node, params.clone())),
                _ => None,
            })
            .expect("attaches");
        assert_eq!(params["dmabuf"], true, "offered dma-bufs: {params}");

        // Three dma-bufs (plain files stand in), then frames drawn into them.
        let layout = json!({"fourcc": protocol::surface::DRM_FORMAT_ABGR8888, "modifier": 0});
        let part =
            json!({"part": "buffers", "width": 2, "height": 1, "stride": 8, "count": 3, "dmabuf": layout});
        d.call(Call::SurfacePart {
            node,
            part,
            fds: vec![buffer(&[0; 8]), buffer(&[0; 8]), buffer(&[0; 8])],
        });
        let frame = |d: &mut Desktop, b: u32, seq: u64| {
            let part = json!({"part": "frame", "buffer": b, "seq": seq});
            to_web(&d.call(Call::SurfacePart { node, part, fds: vec![] }), "release")
        };
        let released = |d: &mut Desktop| {
            d.frames_done();
            to_web(&d.drain(), "release")
                .into_iter()
                .map(|p| (p["buffer"].clone(), p["seq"].clone()))
                .collect::<Vec<_>>()
        };
        // Shown in place: nothing copied, so nothing handed back yet.
        assert!(frame(&mut d, 0, 1).is_empty());
        let list = d.draw_list();
        let shown: Vec<_> = list.layers.iter().flat_map(|l| &l.images).filter(|i| i.node == node).collect();
        assert_eq!(shown.len(), 1);
        assert!(shown[0].pixels.is_none());
        let first = shown[0].shared.clone().expect("the dma-buf itself");
        assert!(released(&mut d).is_empty(), "the frame on screen is kept");
        // A newer frame: the old buffer goes back only once that one's been drawn.
        assert!(frame(&mut d, 1, 2).is_empty(), "not while the GPU may still read it");
        let list = d.draw_list();
        let item = list.layers.iter().flat_map(|l| &l.images).find(|i| i.node == node).unwrap();
        assert_ne!(item.shared.as_ref().unwrap().id, first.id);
        assert_eq!(released(&mut d), [(json!(0), json!(1))]);
        // Frames replaced before they were drawn go back too, all at once.
        assert!(frame(&mut d, 2, 3).is_empty());
        assert!(frame(&mut d, 0, 4).is_empty());
        assert_eq!(released(&mut d), [(json!(1), json!(2)), (json!(2), json!(3))]);
        assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 1);
    }

    #[test]
    fn a_surface_attaches_as_its_app_shows_frames_and_gets_input() {
        let mut d = desk();
        let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 3, "type": "vstack", "props": {"grow": 1}},
            {"op": "create", "id": 2, "type": "surface", "props": {"service": "web", "id": "p1", "grow": 1}},
            {"op": "insert", "parent": 1, "child": 3, "index": 0},
            {"op": "insert", "parent": 3, "child": 2, "index": 0}
        ]);
        let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
        // Once laid out, it's attached as the app, at its size in pixels.
        let (node, params) = out
            .iter()
            .find_map(|o| match o {
                Out::AttachSurface { node, service, params } if service == "web" => {
                    Some((*node, params.clone()))
                }
                _ => None,
            })
            .expect("attaches");
        let (r, _) = d.scene.screen_rects()[&node];
        assert_eq!(
            params,
            json!({"id": "p1", "as": APP, "width": r.w.round() as u32, "height": r.h.round() as u32, "scale": 1.0})
        );
        // On a Retina screen it's drawn at twice that.
        d.set_pixel_scale(2.0);
        let resize = to_web(&d.drain(), "resize");
        let (w, h) = ((r.w * 2.0).round() as u32, (r.h * 2.0).round() as u32);
        assert_eq!(resize, [json!({"id": "p1", "as": APP, "width": w, "height": h, "scale": 2.0})]);

        // Buffers, then a frame: it's shown, and its buffer handed back.
        let part = json!({"part": "buffers", "width": 2, "height": 1, "stride": 8, "count": 2});
        d.call(Call::SurfacePart { node, part, fds: vec![buffer(&[1; 8]), buffer(&[2; 8])] });
        let out = d.call(Call::SurfacePart {
            node,
            part: json!({"part": "frame", "buffer": 1, "seq": 1}),
            fds: vec![],
        });
        assert_eq!(to_web(&out, "release"), [json!({"id": "p1", "as": APP, "buffer": 1, "seq": 1})]);
        let list = d.draw_list();
        let shown: Vec<_> = list.layers.iter().flat_map(|l| &l.images).filter(|i| i.node == node).collect();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].pixels.as_ref().unwrap().rgba, [2; 8]);
        // The next frame replaces it in the cache, rather than piling up.
        d.call(Call::SurfacePart {
            node,
            part: json!({"part": "frame", "buffer": 0, "seq": 2}),
            fds: vec![],
        });
        assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 1);

        // A click focuses it and goes to the page, in its pixels. (The window is
        // still sliding into place as it opens, so allow it a pixel or two.)
        let (r, _) = d.scene.screen_rects()[&node];
        let (x, y) = (r.x + 10.0, r.y + 20.0);
        d.input(Input::MotionTo { x, y });
        let mut out = d.input(Input::Button { pressed: true }).1;
        out.extend(d.input(Input::Button { pressed: false }).1);
        let events: Vec<Value> = to_web(&out, "input").into_iter().map(|p| p["event"].clone()).collect();
        let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["focus", "button", "button"], "{events:?}");
        assert_eq!(events[0]["on"], true);
        assert_eq!((events[1]["pressed"].clone(), events[2]["pressed"].clone()), (json!(true), json!(false)));
        let near = |e: &Value, k: &str, v: f64| (e[k].as_f64().unwrap() - v).abs() < 3.0;
        assert!(
            events[1..].iter().all(|e| near(e, "x", 20.0) && near(e, "y", 40.0) && e["button"] == "left")
        );

        // Keys go to it, down then up; Command shortcuts stay the system's.
        let out = d.input(Input::Key { key: Key::Enter, mods: Mods::default() }).1;
        let keys: Vec<Value> = to_web(&out, "input").into_iter().map(|p| p["event"].clone()).collect();
        assert_eq!(
            keys,
            [
                json!({"kind": "key", "key": "Enter", "pressed": true, "mods": {}}),
                json!({"kind": "key", "key": "Enter", "pressed": false, "mods": {}})
            ]
        );
        let out = d.input(Input::Key { key: Key::Char('q'), mods: Mods { logo: true, ..Mods::default() } }).1;
        assert!(to_web(&out, "input").is_empty());

        // The wheel scrolls the page: down the page when content moves up.
        let out = d.input(Input::Scroll { dx: 0.0, dy: -3.0 }).1;
        let wheel = to_web(&out, "input");
        assert_eq!(
            (wheel.len(), &wheel[0]["event"]["kind"], &wheel[0]["event"]["dy"]),
            (1, &json!("wheel"), &json!(6.0))
        );

        // When the node goes, so does the attachment and its frame.
        let ops = json!([{"op": "destroy", "id": 2}]);
        let out = call(&mut d, 3, "commit", json!({"window": window, "ops": ops}), false);
        assert!(out.contains(&Out::Detach { node }), "{out:?}");
        assert_eq!(d.images.keys().filter(|k| k.starts_with("surface:")).count(), 0);
    }

    #[test]
    fn a_surface_naming_no_proper_service_isnt_attached() {
        let mut d = desk();
        let out = call(&mut d, 1, "open_window", json!({"title": "Web", "width": 600, "height": 400}), true);
        let [Out::Part { data, .. }] = &out[..] else { panic!("{out:?}") };
        let window = data["window"].as_u64().unwrap();
        let ops = json!([
            {"op": "create", "id": 2, "type": "surface", "props": {"service": "../db", "id": "p1", "grow": 1}},
            {"op": "create", "id": 3, "type": "surface", "props": {"service": "web", "grow": 1}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 1, "child": 3, "index": 1}
        ]);
        let out = call(&mut d, 2, "commit", json!({"window": window, "ops": ops}), false);
        assert!(!out.iter().any(|o| matches!(o, Out::AttachSurface { .. })), "{out:?}");
    }
}
