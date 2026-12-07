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
mod tests;

#[cfg(test)]
mod terminal_tests;

#[cfg(test)]
mod surface_tests;
