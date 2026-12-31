//! Scene-graph ops: how an app builds and updates its window's UI.
//!
//! Apps allocate node ids themselves (per window) so they never wait on the
//! compositor. A commit carries a batch of ops that the compositor applies
//! atomically before the next frame.
//!
//! An app opens a window with `open_window`, sent as a streamed request: the first
//! part says which window it got, later parts are the window's events (clicks on
//! nodes it listens to, the close button), and the window lasts as long as the
//! request. Cancelling it, or the app's connection closing, removes the window, so
//! nothing is left behind by an app that crashes. In a window's commits, node 1 is
//! the window's content area; every other id is the app's own, created by `create`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub type NodeId = u64;

/// Node properties. Kept as an open JSON map so new widget props do not need a
/// protocol bump; the compositor ignores props it does not understand.
pub type Props = Map<String, Value>;

/// Node types understood by the compositor: primitives (`group`, `rect`, `text`,
/// `image`, `icon`), containers that lay out their children (`vstack`, `hstack`,
/// `toolbar`, `grid`, `split`, `scroll`, `dialog`), and widgets the compositor
/// draws and drives itself (`label`, `button`, `checkbox`, `toggle`, `slider`,
/// `select`, `menu`, `text_field`, `text_area`, `vlist`, `terminal`, `graph`),
/// and `surface`, whose pixels another process draws.
///
/// `button`, `menu` and `select` take an `icon` prop too: a Lucide icon's name
/// (`play`, `skip-forward`), drawn before the label, or alone without one.
///
/// Any node can take `context_menu`, a list of strings: a secondary click on it
/// (the right button, a two-finger click, Control-click on a Mac) opens them as
/// a menu at the pointer, and choosing one sends a `context` event with it. On
/// a selectable `vlist`, the click first selects the row under it unless that
/// row is already selected, so the menu acts on the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Group,
    Rect,
    Text,
    Image,
    Vstack,
    Hstack,
    Toolbar,
    Grid,
    Split,
    Scroll,
    Dialog,
    Label,
    Button,
    Checkbox,
    Toggle,
    Slider,
    Select,
    /// A button labelled `label` that opens a menu of `options`; choosing one
    /// sends a `choose` event with it. Unlike a select, it keeps no value.
    Menu,
    TextField,
    /// Several lines of editable text. With `syntax` (`markdown`, or a language:
    /// `rust`, `javascript`, `typescript`, `python`, `json`, `shell`, `css`,
    /// `c`, `go`) the compositor styles it as it's typed: Markdown's headings,
    /// emphasis, code, links, quotes and lists (its markup kept, muted), fenced
    /// code blocks in their language, and code's keywords, types, strings,
    /// comments, numbers and calls, in the theme's `--syntax-*` colours. For
    /// code, `lineNumbers: true` numbers its lines in a gutter, and `tabs` (a
    /// level of indent, or `true` for a tab) has Tab and Shift-Tab indent and
    /// Enter keep the indent. With `pasteHtml: true` a paste that has styled
    /// text (`html`) goes to the app's `paste` listener instead, to put in
    /// as it likes (the Editor, as Markdown). With `readOnly: true` nothing the
    /// user does changes it: its text can be selected, copied and scrolled.
    /// With `emoji: true` a colon and a letter list the emoji with such a name.
    TextArea,
    /// A virtual list: `count` rows of `row_height`, of which the app creates only
    /// the visible ones (it hears which, as `range` events: `[first, last, end]`,
    /// `end` true when it's scrolled to its end, if it scrolls at all), each with an `index`. Its rows
    /// are as wide as it, or as `content_width` if that's wider: then it scrolls
    /// sideways too (the wheel, Left and Right, a thumb along the bottom).
    /// With `reorder: true` its rows can be dragged to new places: the compositor
    /// runs the drag and sends one `reorder` event when a row is dropped. With
    /// `drag_out: true` its selection can be dragged onto a row of another list
    /// in the window that takes drops (`drop_rows`: `true`, or the rows that
    /// do), which hears a `drop` event, `{row, source}`: the row, and the
    /// dragged list's id. With `tree: true`, Left and Right on the row the
    /// keyboard is on send an `expand` event, `[row, open]` (`open` true for
    /// Right), instead of scrolling sideways: the app opens or closes the row.
    Vlist,
    /// A terminal showing pty session `pty` (see [`crate::pty`]), which the app
    /// opened. The compositor attaches to the session as the app, draws its
    /// screen, and sends it what's typed and the size that fits; the app sees
    /// none of it.
    Terminal,
    /// Pixels drawn by service `service` for its session `id` (a web page from
    /// `web`, say), which the app opened. The compositor attaches to the session
    /// as the app (see [`crate::surface`]), shows its frames at the node's size, and
    /// sends it the pointer and, while focused, the keyboard. Without a `service`,
    /// the app draws the pixels itself, as the surface it offers as `id`
    /// ([`crate::surface::OfferSurfaceParams`]).
    Surface,
    /// A history graph: one bar per number in `values` (each 0 to 1, oldest
    /// first, at most [`MAX_GRAPH_VALUES`]), right-aligned in `count` slots
    /// (default: as many as there are values), in `color` (default: the accent)
    /// over its style's background. It's drawn, not interactive.
    Graph,
    /// A progress bar: `value` (0 to 1) of its track filled, in its
    /// `.progress-fill` part's background (default: the accent) over its own
    /// background (default: the track colour). Without a `value` it's
    /// indeterminate: a soft stripe of the fill across the whole track. Its
    /// sheet's `height` is its thickness. It's drawn, not interactive.
    Progress,
    /// One of the compositor's built-in effects (Shader Lab's library, by file
    /// name: `frosted`, `shadow`, `crt`...) over a picture, run on the GPU:
    /// `effect` names it, blob `blob` is its source and blob `backdrop`
    /// (default: the source) what's beneath it. `params` gives the effect's
    /// parameter values by name (numbers, booleans, or colours as `#rrggbb` or
    /// `[r, g, b, a]`, picked in sRGB); `progress` (0 to 1, default 1) drives
    /// transitions; `padding` (logical px) is room left round the source for
    /// shadows and glows. With `animate: true` it's redrawn every frame, for
    /// effects that move with time. An effect it doesn't have draws nothing.
    Shader,
    /// What's under the window on the screen, enlarged `zoom` times (a whole
    /// number, 1 to 32, default 8) with hard-edged pixels: its middle shows what's
    /// right under its middle. The app can't read what it shows. For a window
    /// opened `on_top`. It's drawn, not interactive.
    Magnifier,
    /// A Lucide icon (`name`, as `play` or `list-music`; see lucide.dev), drawn
    /// at `size` in `color` (default: the text colour) like a character of text.
    /// An unknown name draws nothing.
    Icon,
    /// An HTML email or help page, as a simple HTML tree: `doc`, the tree a
    /// sandboxed worker made with the `simplehtml` crate (its `Doc`, as JSON).
    /// The compositor lays it out at the node's width (as tall as it needs, so
    /// put it in a `scroll`) and draws it; scripts, forms and remote content
    /// were left out when the tree was made. Clicking a link, or Enter on the
    /// one Tab moved to, sends a `link` event, `{href, index}`; a link to a
    /// `#name` in the page scrolls there instead. A tree that isn't valid draws
    /// nothing.
    Html,
    /// A pannable, zoomable area with document coordinates of its own, for
    /// drawings and slides. Its children aren't laid out: each sits at its own
    /// `x` and `y` in the document (logical px at zoom 1), and may be a
    /// transformed group. Scrolling and a trackpad pan it; pinching and
    /// Ctrl+scroll zoom it about the pointer. The compositor does both with no
    /// app round trip and sends a `view` event, `{x, y, zoom}`: the document
    /// point at the canvas's top left, and the zoom. Setting `view` moves it
    /// there; `zoom_min` and `zoom_max` (default 0.1 and 32) bound the zoom, and
    /// `bounds: [w, h]` the pan, to an area that size from the document's origin.
    /// Canvases of a window with the same `link_x` pan sideways as one, and those
    /// with the same `link_y` up and down; each sends its own `view`.
    /// Setting `reveal: [x, y, w, h]` scrolls it, once, as little as shows that.
    /// With `page: [w, h]` it shows that page instead, scaled to fit and
    /// centred, clipped to it, and doesn't pan or zoom. Children wholly out of
    /// view aren't drawn.
    Canvas,
    /// A vector shape, filled: SVG path data in `d` (at most 256 KB), or in blob
    /// `blob` for big artwork (at most 4 MB), drawn by the GPU straight from its
    /// curves, sharp at any zoom or turn. Path units are logical px from the node's
    /// top left, unless `view_box: [x, y, w, h]` names the part of path space to
    /// show: then that's scaled to fit the node, keeping its shape, and centred.
    /// `fill` (default: the style's text colour) is its colour, or a CSS gradient
    /// (`linear-gradient(45deg, red, var(--accent))`), laid out across the path's
    /// bounds with its px as path units, and refused if it isn't valid; and
    /// `fill_rule` (`nonzero`, the default, or `evenodd`) says which parts of a
    /// shape that crosses itself are inside. With `stroke` (a colour, or a gradient
    /// across the same box) it's outlined too, over the fill: `stroke_width` (path
    /// units, default 1; 0 is a hairline, a device pixel wide at any zoom),
    /// `stroke_cap` (`butt`, `round`, `square`), `stroke_join` (`miter`, `round`,
    /// `bevel`), `stroke_miter` (default 4), `stroke_dash` (on and off lengths) and
    /// `stroke_dash_offset`. With a stroke and no `fill`, or with `fill: "none"`,
    /// it's only outlined. `outlines` (`[{width, color}]`, innermost first) ring it
    /// behind, and `shadow` (`{dx, dy, blur, spread, color}`) goes under it, as for
    /// a label. Path data that isn't valid, or makes more than 50,000 curves, draws
    /// nothing: the commit that sends it inline is refused with why, and a blob's
    /// is reported in an `error` event. Without a size, the node is as big as its
    /// `view_box`, or as the path.
    Path,
}

/// Most values a `graph` draws; it shows the newest ones past that.
pub const MAX_GRAPH_VALUES: usize = 600;

/// One change to a window's scene graph.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum SceneOp {
    Create {
        id: NodeId,
        #[serde(rename = "type")]
        kind: NodeKind,
        #[serde(default)]
        props: Props,
    },
    /// Merge `props` into the node's existing props.
    Set {
        id: NodeId,
        props: Props,
    },
    Insert {
        parent: NodeId,
        child: NodeId,
        index: usize,
    },
    Remove {
        parent: NodeId,
        child: NodeId,
    },
    Destroy {
        id: NodeId,
    },
    Listen {
        id: NodeId,
        events: Vec<String>,
    },
}

/// The service name the compositor claims.
pub const SERVICE: &str = "compositor";

/// The compositor's methods.
///
/// | method        | params               | result |
/// |---------------|----------------------|--------|
/// | `open_window` | [`OpenWindowParams`] | streamed [`WindowEvent`]s |
/// | `commit`      | [`Commit`]           | null, or [`CommitResult`] |
/// | `get_clipboard` | none             | [`Clipboard`] |
/// | `set_clipboard` | [`Clipboard`]    | null   |
/// | `prompt`      | [`PromptParams`]     | [`PromptResult`] |
/// | `ask_passphrase` | [`AskPassphraseParams`] | [`AskPassphraseResult`] |
/// | `ask_print`   | [`AskPrintParams`]   | [`AskPrintResult`] |
/// | `ask_computer` | [`AskComputerParams`] | [`PromptResult`] |
/// | `screen`      | none                 | [`ScreenInfo`] |
/// | `gpu_memory`  | none                 | [`CompositorGpuMemory`] |
/// | `check_style` | [`CheckStyleParams`] | [`CheckStyleResult`] |
/// | `set_style`   | [`SetStyleParams`]   | [`CheckStyleResult`] |
/// | `answer_close` | [`AnswerCloseParams`] | null                 |
/// | `raise_window` | [`RaiseWindowParams`] | [`RaiseWindowResult`] |
/// | `raise_app`   | [`RaiseAppParams`]   | [`RaiseWindowResult`] |
/// | `keep_window` | [`KeepWindowParams`] | null                 |
/// | `full_screen` | [`FullScreenParams`] | [`FullScreenResult`] |
/// | `export_canvas` | [`ExportCanvasParams`] | [`ExportCanvasResult`] |
/// | `system_style` | none                | [`SystemStyleResult`] |
/// | `screenshot`  | [`ScreenshotParams`] and one descriptor | [`ScreenshotResult`] |
/// | `inspect_windows` | none             | [`InspectWindowsResult`] |
/// | `inspect_tree` | [`InspectTreeParams`] | [`InspectTreeResult`] |
/// | `inspect_at`  | [`InspectAtParams`]  | [`InspectAtResult`] |
/// | `inspect_overlay` | [`InspectOverlayParams`] | [`InspectOverlayState`] |
/// | `inspect_set` | [`InspectSetParams`] | [`InspectNode`] |
/// | `inspect_reset` | [`InspectResetParams`] | [`InspectResetResult`] |
/// | `inspect_pick` | none                | streamed [`InspectPicked`] |
/// | `inspect_highlight` | [`InspectPicked`] | streamed, nothing sent |
/// | `inspect_input` | [`InspectInputParams`] | [`InspectInputResult`] |
/// | `inspect_background` | none          | [`InspectBackgroundResult`] |
/// | `inspect_source` | [`InspectSourceParams`] | [`InspectSourceResult`] |
/// | `share_start` | none                 | [`ShareStatus`] |
/// | `share_stop`  | none                 | [`ShareStatus`] |
/// | `share_watch` | none                 | streamed [`ShareStatus`] |
/// | `control_start` | none               | streamed [`ControlState`] |
/// | `control_input` | [`ControlInputParams`] | [`ControlState`] |
/// | `sleep`       | none                 | null   |
/// | `wake`        | none                 | null   |
///
/// `sleep` puts the display to sleep, as "Sleep" in the top bar's Apps menu does:
/// nothing is drawn and the display is turned off (on a device; the hosted window
/// goes black), while apps and services keep running. The next key, button press,
/// scroll or pointer motion wakes it, and goes nowhere else; media keys work
/// without waking it. Input in the first moments after going to sleep is ignored,
/// so the hand leaving the mouse doesn't wake it at once. `wake` wakes it without
/// input. Both are for tools and system services, not apps.
///
/// `screenshot` writes a PNG of the screen as it is now (or of one app's window)
/// into the file descriptor sent with it, rendered offscreen at the screen's pixel
/// scale. Only tools and system services may ask: an app could otherwise read
/// every other app's windows.
///
/// The `inspect_*` methods are the layout inspector's: the open windows, a
/// window's node tree with where layout put each node and how it's styled, the
/// nodes under a point, and the on-screen overlay (the box under the pointer,
/// outlines of every node, flashes where the screen is redrawn), which
/// Ctrl+Alt+I, Ctrl+Alt+O and Ctrl+Alt+P also toggle. `inspect_set` changes how
/// one of an app's nodes looks while it runs (a label's text, a button's icon),
/// and `inspect_reset` puts it back. `inspect_pick`, a streamed request, lets
/// the user point at a node: while it's open the overlay boxes what's under the
/// pointer, and the next click on an app's node goes to no app but comes back
/// as an [`InspectPicked`], ending the request; Escape ends it with nothing.
/// `inspect_highlight`, also streamed, boxes one of an app's nodes on screen
/// (window and the app's own id, as an [`InspectPicked`]) for as long as it's
/// open, so what's chosen in the Inspector's tree can be found in the window. It
/// sends nothing; it ends when it's cancelled, when another takes its place, or
/// when the window closes. `inspect_source` reads the source files of the app a
/// window belongs to, as it was installed (its `App` document's `sources.json`):
/// their names, and one's text.
/// They are for tools, system services and apps granted `inspect` (the
/// Inspector); `screenshot` only for tools and system services.
///
/// `inspect_input` feeds pointer and keyboard input to the desktop as if a
/// person had moved, clicked and typed, so tools can drive apps' windows (to
/// check a UI change, say). It answers once every event has been handled, in
/// order, and any app asked to close a window has answered or run out of time. Since such input could do anything a person can, it's refused unless
/// the compositor was started allowing it (`--inject`, off unless given), refused
/// to apps whatever they're granted, and refused while a prompt waits for the
/// person, so it can never answer one.
///
/// The clipboard belongs to the compositor: text fields copy and paste through it
/// without asking the app. Apps can write it, with text and, optionally, the id of
/// a document it refers to; reading it takes the `clipboard` capability.
///
/// `share_start` turns screen sharing on: the screen, coded to H.264 by the
/// device's video hardware, for one viewer on a TCP port. It answers once sharing
/// is running, or with an error where there's no hardware to code it with (the
/// hosted backend, QEMU). Sharing is always off when the compositor starts. Each
/// viewer that connects waits, getting nothing, until the user allows it in a
/// prompt drawn like `prompt`'s; one turned down can't ask again for a minute.
/// While sharing is on, the top bar says so, and pressing that stops it.
/// `share_stop` turns it off. `share_watch` sends the status now and after every
/// change, until cancelled. They are for tools, system services and apps
/// granted `share` (Settings).
///
/// `control_start` lets another computer's mouse and keyboard control the desktop,
/// for `computers` alone, which takes input only from computers the user paired. The
/// request stays open meanwhile: its one part says where the pointer is and how big
/// the screen, and which `control` it is, to say with each `control_input`. It ends when it's cancelled,
/// when the user presses what the top bar shows, or when another takes its place, and
/// whatever keys and buttons were held are let go. Presses and keys go nowhere while a
/// prompt waits for the person at the screen.
///
/// `prompt` is for `perm` alone: it asks the user whether an app may have what it
/// asked for, in a dialog drawn above every window and the top bar, which apps
/// can't draw over or imitate. Prompts queue; each waits for an answer.
///
/// `ask_passphrase` asks for the password vault's passphrase in the same trusted
/// layer, and gives it to passwordsd itself (`unlock`, or `setup` with it typed
/// twice), so the asker never sees it. A wrong one is asked for again in the same
/// prompt. The answer says only whether the vault was opened. Only the Passwords
/// app and Web may ask.
///
/// `ask_print` is for `print` alone: the print dialog, in the same trusted layer, so
/// no app prints without the user's say-so. The compositor asks `print` itself for the
/// printers and what each can do, and answers with what the user chose.
///
/// `ask_computer` is for `computers` alone: whether one of the user's other computers may
/// do what it asks for here, in the same trusted layer. Cancelled, it's taken down.
pub mod method {
    pub const OPEN_WINDOW: &str = "open_window";
    pub const COMMIT: &str = "commit";
    pub const GET_CLIPBOARD: &str = "get_clipboard";
    pub const SET_CLIPBOARD: &str = "set_clipboard";
    pub const PROMPT: &str = "prompt";
    pub const ASK_PASSPHRASE: &str = "ask_passphrase";
    pub const ASK_PRINT: &str = "ask_print";
    pub const ASK_COMPUTER: &str = "ask_computer";
    pub const SCREEN: &str = "screen";
    pub const GPU_MEMORY: &str = "gpu_memory";
    pub const CHECK_STYLE: &str = "check_style";
    pub const SET_STYLE: &str = "set_style";
    pub const ANSWER_CLOSE: &str = "answer_close";
    pub const RAISE_WINDOW: &str = "raise_window";
    pub const SYSTEM_STYLE: &str = "system_style";
    pub const EXPORT_CANVAS: &str = "export_canvas";
    pub const SCREENSHOT: &str = "screenshot";
    pub const INSPECT_WINDOWS: &str = "inspect_windows";
    pub const INSPECT_TREE: &str = "inspect_tree";
    pub const INSPECT_AT: &str = "inspect_at";
    pub const INSPECT_OVERLAY: &str = "inspect_overlay";
    pub const INSPECT_SET: &str = "inspect_set";
    pub const INSPECT_RESET: &str = "inspect_reset";
    pub const INSPECT_PICK: &str = "inspect_pick";
    pub const INSPECT_HIGHLIGHT: &str = "inspect_highlight";
    pub const INSPECT_INPUT: &str = "inspect_input";
    pub const INSPECT_BACKGROUND: &str = "inspect_background";
    pub const INSPECT_SOURCE: &str = "inspect_source";
    pub const SHARE_START: &str = "share_start";
    pub const SHARE_STOP: &str = "share_stop";
    pub const SHARE_WATCH: &str = "share_watch";
    pub const CONTROL_START: &str = "control_start";
    pub const CONTROL_INPUT: &str = "control_input";
    pub const SLEEP: &str = "sleep";
    pub const WAKE: &str = "wake";
    pub const ACTIVATE: &str = "activate";
    pub const RAISE_APP: &str = "raise_app";
    pub const KEEP_WINDOW: &str = "keep_window";
    pub const FULL_SCREEN: &str = "full_screen";
    pub const WINDOW_ACTIONS: &str = "window_actions";
    pub const RUN_ACTION: &str = "run_action";
    pub const OFFER_SURFACE: &str = "offer_surface";
    pub const DRAW_SURFACE: &str = "draw_surface";
    pub const DESCRIBE_KEYMAP: &str = "describe_keymap";
    pub const CAPTURE_CHORD: &str = "capture_chord";
    pub const WATCH_DEVICES: &str = "watch_devices";
}

/// Params of `raise_window`: bring the asking app's window `window` forward
/// (restored if minimized, on its workspace). Only while one of the app's
/// windows is on top, or within a few seconds of the user's last key or press,
/// so an app behind can't take the keyboard: the answer says whether it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RaiseWindowParams {
    pub window: u64,
}

/// Most bytes of `state` one window keeps.
pub const MAX_KEPT: usize = 8 * 1024;

/// Params of `keep_window`: what the asking app's window `window` is showing, in a
/// form of the app's own. After a restart, session's `kept` hands it back to the
/// app, which can show it again. It goes when the window closes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct KeepWindowParams {
    pub window: u64,
    /// At most [`MAX_KEPT`] bytes (more is refused, and what was kept before goes
    /// too, being out of date); `None` keeps nothing.
    pub state: Option<String>,
}

/// Params of `full_screen`: have the asking app's window `window` fill the whole
/// screen, with no title bar and no top bar, or (`on` false) put it back. Only the
/// window on top, within a few seconds of a key or press of the user's meant for it.
/// It ends when the user presses Escape, which the app doesn't hear, or when
/// anything else comes to the front: the app hears each change as
/// [`WindowEvent::FullScreen`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FullScreenParams {
    pub window: u64,
    pub on: bool,
}

/// Result of `full_screen`: whether the window fills the screen now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FullScreenResult {
    pub full_screen: bool,
}

/// Params of `raise_app`: bring app `app`'s topmost window forward (restored if
/// minimized, on its workspace) for app `asker`, which asked session to `launch` it
/// while it was running. Only while `asker`'s window is on top, so an app behind
/// can't rearrange the user's windows. Nothing happens if `app` has no window (it
/// may still be starting). Only session may ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RaiseAppParams {
    pub app: String,
    pub asker: String,
}

/// Result of `raise_window` and `raise_app`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RaiseWindowResult {
    /// False if it wasn't the time for it, or the app had no window (see
    /// [`RaiseWindowParams`] and [`RaiseAppParams`]).
    pub raised: bool,
}

/// What a canvas is exported as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// One canvas. Text is its letters' outlines.
    Svg,
    /// A page for each canvas, a CSS pixel 1/96 inch. Text is text.
    Pdf,
    /// One canvas, a pixel to each of its own, at most 4096 each way. What nothing is
    /// drawn on is white.
    Jpeg,
    /// As a JPEG, but with every pixel as it's drawn, so words stay sharp. What nothing
    /// is drawn on is see-through.
    Png,
}

/// Params of `export_canvas`: write canvases of the asking app's window `window` as a
/// file, drawn as they are on screen, whether or not they show now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportCanvasParams {
    pub window: u64,
    /// The canvas nodes, by the app's ids: one for an SVG, a JPEG or a PNG, a page each in a PDF. A
    /// canvas with a `page` is exported as that, any other as all that's on it.
    pub canvases: Vec<NodeId>,
    pub format: ExportFormat,
    /// What the file says it's called.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// A PDF's sheets, if its pages aren't to be a page each: business cards beside each
    /// other, or a greeting card's sides, turned to be right when it's folded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sheets: Vec<ExportSheet>,
}

/// A sheet of paper with pages placed on it. Lengths are in CSS pixels, 96 to an inch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportSheet {
    pub w: f32,
    pub h: f32,
    /// In the order they're drawn.
    pub places: Vec<PagePlace>,
    /// Thin lines over them, each `[x1, y1, x2, y2]`: where to cut or fold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<[f32; 4]>,
}

/// Where a page goes on a sheet, at its own size. A page can go in several places.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PagePlace {
    /// Which, from 0, of all the pages there'd be without sheets. One there isn't
    /// leaves its place blank.
    pub page: u32,
    /// The left and top of the room it takes once turned.
    pub x: f32,
    pub y: f32,
    /// Quarter turns clockwise, 0 to 3.
    #[serde(default)]
    pub turn: u8,
}

/// Result of `export_canvas`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ExportCanvasResult {
    /// The file, in db, for a document to refer to (`{"$blob": hash}`).
    pub blob: String,
    pub bytes: u64,
    /// What the file doesn't have, or has only roughly: "a video or web page".
    pub left_out: Vec<LeftOut>,
}

/// Something an exported file doesn't have as it is on screen, and how many.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct LeftOut {
    pub what: String,
    pub count: u32,
}

/// The assistant: its floating window is the one the launch key (Command-Space)
/// shows, and only it may `activate` other apps.
pub const ASSISTANT_APP: &str = "org.moxon-os.assistant";

/// The built-in desktop widgets' app. It has no window of its own, so the Apps
/// menu lists only its widgets (in the Widgets submenu), not the app.
pub const WIDGETS_APP: &str = "org.moxon-os.widgets";

/// The type of the document each desktop widget placed is: `{app, kind, x, y,
/// settings?}`. Choosing a widget from the Apps menu's Widgets submenu makes
/// one; app `app` opens a widget window for each of its own (`kind` being one of
/// the `widgets` its manifest lists), keeps `x` and `y` up to date as it's
/// dragged, and deletes it when it's removed.
pub const WIDGET_TYPE: &str = "Widget";

/// Params of `activate`: bring app `app` forward, its topmost window raised and
/// focused (restored if minimized), or launch it if it has none open. Then the
/// caller's floating window hides. Only the assistant may ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActivateParams {
    pub app: String,
}

/// Result of `window_actions`: what the app of the window behind the assistant says
/// it does there, for the assistant to find by name. Only the assistant may ask.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WindowActionsResult {
    /// None if there's no window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    /// The window's title.
    pub title: String,
    pub actions: Vec<WindowAction>,
}

/// One of [`WindowActionsResult::actions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WindowAction {
    /// Its id, such as `print` or `mail.archive`.
    pub action: String,
    pub label: String,
    /// The keys that ask for it now, as they're shown to the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<String>,
    /// Whether the app can do it now.
    pub enabled: bool,
}

/// Params of `run_action`: hide the assistant and have window `window`'s app do
/// `action`, one it declares. Answered with an [`ActionDone`]. Only the assistant
/// may ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RunActionParams {
    pub window: u64,
    pub action: String,
}

/// Settings: the one app that may ask for `describe_keymap`, `capture_chord` and
/// `watch_devices`.
pub const SETTINGS_APP: &str = "org.moxon-os.settings";

/// Params of `describe_keymap`: what every action's keys are with a keymap
/// profile, in use or not. Only Settings and tools may ask.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DescribeKeymapParams {
    /// The profile. One of the shipped ones is itself, whatever `value` says.
    pub name: String,
    /// The user's own as it's stored (the setting `input.keymaps/<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// Result of `describe_keymap`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct KeymapDescription {
    /// The key Mod is: `command`, `ctrl` or `alt`.
    pub mod_key: String,
    /// The key Sys is.
    pub sys_key: String,
    /// The profiles every device has, which can't be changed.
    pub shipped: Vec<String>,
    /// The standard actions, then each app's.
    pub actions: Vec<KeymapAction>,
}

/// One of [`KeymapDescription::actions`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct KeymapAction {
    /// Its id, such as `print` or `mail.archive`.
    pub action: String,
    pub label: String,
    pub kind: KeymapKind,
    /// The app it's for, if its keys are for that app alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// The keys that ask for it.
    pub keys: Vec<KeymapKeys>,
    /// What they'd be without the profile's changes.
    pub defaults: Vec<KeymapKeys>,
}

/// What sort of action a [`KeymapAction`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum KeymapKind {
    System,
    Window,
    Navigation,
    Edit,
    App,
}

/// Keys that ask for a [`KeymapAction`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct KeymapKeys {
    /// As keymaps write them: `Mod+Shift+Z`.
    pub chord: String,
    /// As they're shown to the user: `⇧⌘Z`.
    pub label: String,
    /// Where they hold: `global`, `text`, `terminal`, `surface` or `app:<id>`.
    pub context: String,
    pub from: KeysFrom,
}

/// Who bound some keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum KeysFrom {
    Default,
    App,
    Profile,
}

/// Params of `capture_chord`: the next keys pressed in window `window`, while it's
/// on top, are the answer (a [`CapturedChord`]) and do nothing else. Only Settings
/// may ask, for a window of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CaptureChordParams {
    pub window: u64,
}

/// Params of `watch_devices` (a streamed request): which keyboards and macro pads
/// are plugged in, then each change, as [`DeviceEvent`]s. While window `window` is on
/// top, a pad's button pressed is told too, and does nothing else. Only Settings may
/// ask, for a window of its own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct WatchDevicesParams {
    pub window: u64,
}

/// A part of the answer to `watch_devices`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DeviceEvent {
    /// Every device there is now.
    Devices { devices: Vec<InputDevice> },
    /// A pad's button was pressed: the kernel's number for it.
    Pressed { device: String, button: u32 },
}

/// A keyboard or macro pad.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputDevice {
    /// Its USB vendor and product, and its serial number or else where it's plugged
    /// in: `feed:6060:0001`, `feed:6060@usb-1.2`. The same each time.
    pub id: String,
    pub name: String,
}

/// Result of `capture_chord`: keys with Mod, Sys or Alt. None if the user pressed
/// Escape or clicked, or went to another window.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CapturedChord {
    /// As keymaps write them: `Mod+Shift+Z`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chord: Option<String>,
}

/// A rectangle on screen, in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// A size, in logical pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectSize {
    pub w: f32,
    pub h: f32,
}

/// An app window, as the inspector lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectWindow {
    pub window: u64,
    /// Who opened it: an app's id, or `conn:N` for a tool's connection (an app
    /// run by hand in development). None for a service's window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub title: String,
    /// Its frame, title bar included.
    pub rect: InspectRect,
    pub workspace: u32,
    /// Whether it's the frontmost window.
    pub active: bool,
    /// What it takes in the compositor (see [`InspectMemory`]).
    #[serde(default)]
    pub memory: InspectMemory,
}

/// What a window takes in the compositor, by the compositor's own count: its
/// nodes, and the bytes of what it holds for the window. The GPU's driver may
/// keep more, and the app's own process is counted elsewhere (sysmond).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectMemory {
    /// Nodes in the window, its frame and title bar included.
    pub nodes: u64,
    /// The window's buffer, when windows are drawn into buffers of their own:
    /// four bytes a pixel, at the display's scale, rounded up to whole steps of
    /// 128 pixels a side. 0 when they aren't, and until it's first drawn.
    pub buffer: u64,
    /// The decoded pixels of the pictures it shows, four bytes a pixel. A
    /// picture in two windows counts in both; the GPU keeps a copy as big.
    pub images: u64,
    /// Its surfaces' frame buffers (a web page's), shared with the service
    /// that draws them.
    pub surfaces: u64,
}

/// Result of `gpu_memory`: the GPU memory the compositor holds, in bytes, by its own
/// count as of the last second or so. No buffer is in two kinds, so they add up to
/// `total`.
///
/// It counts pixels: textures, and the buffers the display shows. The driver's own
/// padding, its copies (V3D copies a shared frame to sample it) and small vertex and
/// uniform buffers aren't in it, so the kernel's figure for the process (sysmond's
/// `gpu_memory`) is larger.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CompositorGpuMemory {
    /// All of the kinds below together.
    pub total: u64,
    /// The buffers windows are drawn into, when they have their own.
    pub windows: u64,
    /// Pictures uploaded to draw from, and those part uploaded.
    pub images: u64,
    /// The glyph atlases, large glyphs' curves, and curves kept as pixels.
    pub text: u64,
    /// Groups and windows with effects, shader nodes and their blurs, and the
    /// desktop's gradient kept as a picture.
    pub effects: u64,
    /// Frames services share with it (web pages, video), and each video's latest
    /// frame converted to RGB. The service that made a frame has the same memory
    /// open, so it counts there too.
    pub surfaces: u64,
    /// The buffers the display shows: the screen's, the cursor's and those on planes
    /// of their own. With no direct scanout, also the picture frames are drawn into
    /// and read back through. 0 in a window on a computer.
    pub display: u64,
    /// The display's buffers imported again in part, to draw only what changed, and
    /// kept for the next frame. They take no memory, and aren't in `total`.
    pub aliases: u32,
    /// What those count for against the GPU driver's limit: V3D's counts each as the
    /// whole of its buffer, and refuses to allocate past half the RAM.
    pub aliases_claim: u64,
}

impl CompositorGpuMemory {
    /// With `total` made the sum of the kinds.
    pub fn summed(mut self) -> CompositorGpuMemory {
        self.total = self.windows + self.images + self.text + self.effects + self.surfaces + self.display;
        self
    }
}

/// Result of `inspect_windows`: every app window, frontmost first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectWindowsResult {
    pub windows: Vec<InspectWindow>,
}

/// Params of `inspect_tree`: window `window`, or app `app`'s newest window (by
/// app id, or `conn:N`), or with neither, the frontmost window.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectTreeParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// A node's computed style: the colours and font it's drawn with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectStyle {
    /// Colours as `#rrggbbaa`.
    pub color: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
    pub font_family: Vec<String>,
    pub font_size: f32,
    pub font_weight: u16,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
}

/// One node of a window, as the inspector shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectNode {
    /// The app's own id for it (1 is the content area), or for a node the
    /// compositor made itself (a window's frame, the top bar), its scene id.
    pub id: NodeId,
    /// The compositor made it, not an app.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub system: bool,
    #[serde(rename = "type")]
    pub kind: NodeKind,
    /// Its props as the app set them, plus the compositor's own (`_scroll`,
    /// `_hover`, ...). Long strings are cut short, and a secret field's text is
    /// left out.
    pub props: Props,
    /// The props `inspect_set` changed, each with the app's own value (null if
    /// the app never set it). `props` holds what's shown: the inspector's value.
    #[serde(default, skip_serializing_if = "Props::is_empty")]
    pub overridden: Props,
    /// Where it's drawn on screen; none if it isn't (it's hidden, or inside
    /// something hidden).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rect: Option<InspectRect>,
    /// What it's clipped to (a scroll view or split pane around it), if anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clip: Option<InspectRect>,
    /// For a drawn node with text (a label, button, checkbox, toggle, select or
    /// menu), the size its text needs at the width it was drawn: a label's text
    /// wrapped there (on one line if it truncates), a control's size with nothing
    /// limiting it. Bigger than `rect`, the text doesn't fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<InspectSize>,
    pub style: InspectStyle,
    /// For an `html` node, the page's accessibility tree: a list of nodes, the
    /// document first, each with its `role`, `name`, `description`, `href`,
    /// `expanded`, `bounds` (in the node's coordinates) and `children`
    /// (indexes in the list). See `simplehtml::a11y`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub a11y: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<InspectNode>,
}

/// Result of `inspect_tree`: the window, and its content area's tree. A tree of
/// more than [`MAX_INSPECT_NODES`] nodes stops there; `omitted` says how many
/// more there were.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectTreeResult {
    pub window: InspectWindow,
    pub root: InspectNode,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub omitted: u64,
    /// Whether the content uses more height when the window is taller: it's laid
    /// out again 100 pixels taller, and this says whether anything inside the top
    /// node grew or moved. False means the extra height would be empty space.
    /// None for a window with nothing in it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows_height: Option<bool>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// Most nodes `inspect_tree` describes, so its answer fits in a bus frame.
pub const MAX_INSPECT_NODES: usize = 4_000;

/// Params of `inspect_source`: the installed source of the app that window
/// `window` belongs to, or of app `app`'s newest window, or of the frontmost
/// window.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectSourceParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// The file whose text to send, one of [`InspectSourceResult::files`]
    /// (`apps/notes/src/main.ts`, as a node's `debug_src` names it). Without it,
    /// only the names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Result of `inspect_source`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectSourceResult {
    /// The app's id.
    pub app: String,
    /// The module it starts at, such as `apps/notes/src/main.ts`: its own files
    /// are those in the same folder of `apps`, the rest are the SDK's.
    pub entry: String,
    /// Every file it was installed with, by path, in order.
    pub files: Vec<String>,
    /// The text of the file asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// The error code of `inspect_source` when there's no source to read: the
/// window is a service's, its app was run by hand, or the app was installed as
/// one JavaScript bundle. The message says which.
pub const NO_SOURCE: &str = "no_source";

/// Longest file `inspect_source` sends, in bytes, so its answer fits in a bus frame.
pub const MAX_SOURCE_FILE_BYTES: usize = 1024 * 1024;

/// Params of `inspect_at`: a point on screen, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectAtParams {
    pub x: f32,
    pub y: f32,
}

/// Result of `inspect_at`: the window under the point, if it's in one, and the
/// nodes there from the outermost to the innermost (without their children).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectAtResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<InspectWindow>,
    pub path: Vec<InspectNode>,
}

/// Params of `inspect_overlay`: the parts of the overlay to turn on or off;
/// those left out stay as they are.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectOverlayParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hover: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outlines: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flash: Option<bool>,
}

/// Result of `inspect_overlay`: which parts of the overlay are on now.
/// `hover` boxes the node under the pointer (its padding, gaps and content) with
/// a label; `outlines` outlines every node of the frontmost window, coloured by
/// depth; `flash` briefly tints each part of the screen that's redrawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectOverlayState {
    pub hover: bool,
    pub outlines: bool,
    pub flash: bool,
}

/// Props `inspect_set` may change: what a node shows and how it's laid out and
/// styled. Not a widget's value (what the user typed or chose), a list's rows, a
/// secret field's `secret` (which would show a password), nor which pty or
/// surface session a node shows: the compositor attaches to those as the app.
/// `name` is an `icon` node's icon, and only those may change it.
pub const INSPECT_EDITABLE: &[&str] = &[
    "text",
    "label",
    "icon",
    "name",
    "class",
    "color",
    "text_color",
    "border_color",
    "border_width",
    "radius",
    "size",
    "weight",
    "align",
    "justify",
    "wrap",
    "truncate",
    "padding",
    "gap",
    "w",
    "h",
    "grow",
    "min_w",
    "min_h",
    "max_w",
    "max_h",
    "hidden",
];

/// Params of `inspect_set`: props to show on node `node` (the app's own id; 1 is
/// the content area) of window `window`, or of app `app`'s newest window, or of
/// the frontmost window. Only [`INSPECT_EDITABLE`] props; null removes one.
///
/// They stay over the app's own values until `inspect_reset`: a new value the
/// app sets for one is kept aside for then, so a prop the app keeps current (a
/// label counting clicks) shows the inspector's value meanwhile. They're gone
/// when the app makes the node again, or closes the window.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectSetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    pub node: NodeId,
    pub props: Props,
}

/// Params of `inspect_reset`: put back the app's own values of props that
/// `inspect_set` changed, on node `node` or, without one, every node of the
/// window (picked as `inspect_set` picks it); only `props`, if any are named.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectResetParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub props: Vec<String>,
}

/// Result of `inspect_reset`: how many props went back to the app's values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectResetResult {
    pub reset: u64,
}

/// The part `inspect_pick` sends when the user clicks a node: its window and
/// the app's own id for it (1 is the content area).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectPicked {
    pub window: u64,
    pub node: NodeId,
}

/// Most events one `inspect_input` request may carry.
pub const MAX_INPUT_EVENTS: usize = 1_000;

/// Params of `inspect_input`: the events, in the order they're handled.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectInputParams {
    pub events: Vec<InputEvent>,
}

/// Result of `inspect_input`: how many events were handled, and what became of
/// each `action` among them, in order.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectInputResult {
    pub applied: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDone>,
}

/// What became of an action `inspect_input` asked for.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ActionDone {
    pub action: String,
    pub by: ActionBy,
    /// For `close-window` and `quit-app`: what the app did about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub close: Option<CloseOutcome>,
}

/// Who did an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ActionBy {
    /// The focused widget.
    Widget,
    /// The app, which was sent it.
    App,
    /// The compositor.
    System,
    /// Nobody: nothing there does it, or not now.
    None,
}

/// How asking an app to close a window, or to quit, ended. Quitting, with several
/// windows asked, is the last of these that any of them came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CloseOutcome {
    /// The app closed it.
    Done,
    /// The app didn't answer in time, so the system closed it.
    Timeout,
    /// The app is seeing to it: asking about unsaved changes, say.
    Holding,
    /// The app kept it open.
    Refuse,
}

/// Result of `inspect_background`: what the desktop background is and what
/// animating it costs. The figures are over the last second, and count only
/// frames drawn because the background moved on: time spent drawing them
/// (waiting for the GPU too, on a device), whatever else changed in them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InspectBackgroundResult {
    /// The kind, as the `desktop.background` setting names it: `theme`, `color`,
    /// `gradient`, `drift`, `snow` or `photo`.
    pub kind: String,
    /// How many times a second it's set to move on, after any pixel budget; none
    /// for a background that doesn't move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<f64>,
    /// Why it isn't moving now, for one that would.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// Frames drawn for it in the last second.
    pub frames: u32,
    /// The average time drawing one of them, in milliseconds.
    pub frame_ms: f64,
    /// The share of the last second spent drawing them, 0 to 1.
    pub share: f64,
    /// Snow settled on windows' tops, while it snows and some has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<SettledSnow>,
}

/// Snow settled on windows' tops, in `InspectBackgroundResult`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SettledSnow {
    /// Windows with some on.
    pub windows: u32,
    /// All of it, square logical pixels.
    pub area: f64,
    /// The deepest anywhere, logical pixels.
    pub deepest: f64,
}

/// A mouse button `inspect_input` presses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum InputButton {
    #[default]
    Primary,
    Secondary,
}

/// Modifier keys held for an `inspect_input` key or click.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputMods {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alt: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shift: bool,
    /// Command on a Mac keyboard, Super elsewhere.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub logo: bool,
}

/// One event of `inspect_input`. Points are on screen, in logical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum InputEvent {
    /// The pointer moves to a point.
    Move { x: f32, y: f32 },
    /// A button goes down where the pointer is.
    Down {
        #[serde(default)]
        button: InputButton,
    },
    /// A button comes up where the pointer is.
    Up {
        #[serde(default)]
        button: InputButton,
    },
    /// The pointer moves to a point and the button is pressed and let go there,
    /// `count` times (2 for a double click).
    Click {
        x: f32,
        y: f32,
        #[serde(default)]
        button: InputButton,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        count: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mods: Option<InputMods>,
    },
    /// A key: one character (`a`, `A`, `!`), or a named one: `enter`, `tab`,
    /// `escape`, `backspace`, `delete`, `left`, `right`, `up`, `down`, `home`,
    /// `end`, `pageup`, `pagedown`, `space`.
    Key {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mods: Option<InputMods>,
    },
    /// Typing: each character a key press.
    Text { text: String },
    /// Scrolling, in pixels, at a point if one's given (else where the pointer
    /// is): positive `dy` moves content up.
    Scroll {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y: Option<f32>,
        dx: f32,
        dy: f32,
    },
    /// An action, by its id (`undo`, `close-window`, `mail.archive`; see
    /// `docs/keymap.md`), done as if its keys had been pressed where the focus is,
    /// whatever they are. With `window`, that window is brought forward first.
    Action {
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window: Option<u64>,
    },
    /// Button `button` of macro pad `device` (as `input.devices/<id>` names it, plugged
    /// in or not): what the pad's map says it does.
    #[serde(rename = "pad_button")]
    PadButton { device: String, button: u32 },
}

/// Most events one `control_input` request may carry.
pub const MAX_CONTROL_EVENTS: usize = 200;

/// Params of `control_input`: what the computer in control did, in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ControlInputParams {
    /// As [`ControlState::control`] said.
    pub control: u64,
    pub events: Vec<ControlEvent>,
}

/// One event of `control_input`. Distances are in logical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ControlEvent {
    /// The pointer goes to a point: where it comes in from the other screen.
    Move { x: f32, y: f32 },
    /// The pointer moves by this much.
    Motion { dx: f32, dy: f32 },
    /// A button goes down or comes up where the pointer is.
    Button { button: InputButton, pressed: bool },
    /// Positive `dy` moves content up.
    Scroll { dx: f32, dy: f32 },
    /// A key goes down (again, for a repeat) or comes up, named as in [`InputEvent::Key`].
    Key { key: String, pressed: bool },
    /// The modifier keys held are these now.
    Mods(InputMods),
}

/// Each part of `control_start`, and the result of `control_input`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ControlState {
    /// What each `control_input` says, so a computer that lost control can't go on.
    /// 0 once control has ended.
    pub control: u64,
    /// Where the pointer is, and the screen's size, in logical pixels.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// A prompt waits for the person at the screen: presses and keys go nowhere.
    pub prompt: bool,
}

/// Params of `screenshot`: the whole screen, or with `app` that app's frontmost
/// window and a little of the desktop around it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScreenshotParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// Draw the desktop again offscreen, rather than read back what the monitor
    /// shows: without the cursor, or colours changed for the monitor.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub drawn: bool,
}

/// Result of `screenshot`: the PNG's size, in pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScreenshotResult {
    pub width: u32,
    pub height: u32,
    /// It's what the monitor showed, the cursor and all, not drawn again offscreen.
    #[serde(default)]
    pub captured: bool,
}

/// The document type that holds edits to a style sheet, which the compositor
/// follows live: `{"target": "system" | "app:<app id>", "css": "..."}`. Its rules
/// come after the built-in system sheet's (for `system`) or the app's own (for an
/// app), so they override them; an empty sheet puts things back. As in a
/// browser, a mistake leaves out only what it's in and the rest applies.
pub const STYLE_SHEET_TYPE: &str = "StyleSheet";

/// Params of `check_style`: a style sheet to check, as the compositor parses them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CheckStyleParams {
    pub css: String,
}

/// Params of `set_style`: a new style sheet for one of the sender's windows, in
/// place of the one it opened with (or none, for the system's alone). The
/// window restyles at once, as if it had opened with it: an app's setting for
/// tight or comfortable spacing, say, sets the length variables its sheet uses.
/// The result is the sheet's mistakes, as `check_style` gives them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SetStyleParams {
    pub window: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

/// Result of `check_style`: what's wrong with the sheet, if anything. Each
/// mistake leaves out only what it's in (a declaration, or a rule with a bad
/// selector); the rest of the sheet still applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CheckStyleResult {
    /// The first of `errors`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<StyleError>,
    /// Every mistake, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<StyleError>,
}

/// A mistake in a style sheet, and where it is (1-based).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct StyleError {
    pub line: u32,
    pub col: u32,
    pub message: String,
}

/// Result of `system_style`: the built-in system style sheet, for reference,
/// and what a sheet may name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SystemStyleResult {
    pub css: String,
    /// The font families installed, by name, for a `font-family`.
    #[serde(default)]
    pub fonts: Vec<String>,
    /// The icons there are, by name in order, for a variable that holds one
    /// (`--disclosure-icon`).
    #[serde(default)]
    pub icons: Vec<String>,
}

/// Result of `screen`: the display, in logical pixels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ScreenInfo {
    pub width: u32,
    pub height: u32,
    pub workspaces: u32,
    /// The workspace showing now, from 1.
    pub workspace: u32,
    /// Screen pixels per logical pixel: 2 on a Retina display.
    #[serde(default = "one")]
    pub scale: f32,
    /// How the compositor drew over the last whole second.
    #[serde(default)]
    pub frames: FrameStats,
    /// The monitor, where the compositor drives it itself and it says what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor: Option<MonitorInfo>,
    /// The display's backlight, as a percentage, where it has one for the
    /// `display.brightness` setting to change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<u8>,
    /// The display has a gamma table for the `display.gamma` setting to change.
    #[serde(default)]
    pub gamma: bool,
    /// The whole machine can sleep, as a laptop does, so the
    /// `power.sleep_after_minutes` setting has something to change.
    #[serde(default)]
    pub sleeps: bool,
}

/// A monitor, as its EDID describes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct MonitorInfo {
    /// Its name, such as `LG HDR WQHD`, or its maker's code and product number.
    pub name: String,
    /// It says its colours are far enough from sRGB's for the
    /// `display.color_correction` setting to change anything.
    pub correctable: bool,
}

fn one() -> f32 {
    1.0
}

/// The compositor's frames over one second, as the top bar's readout shows them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct FrameStats {
    /// Frames drawn (0 while nothing changed).
    pub fps: u32,
    /// The CPU time a frame took, on average and at worst, in ms.
    pub avg_ms: f32,
    pub max_ms: f32,
}

/// Whether screen sharing is on (see the compositor's `share_*` methods).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum ShareState {
    /// This device can't share its screen (no video hardware to code it with).
    Unavailable,
    Off,
    On,
}

/// Someone connected to screen sharing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ShareViewer {
    /// Where it connected from, e.g. `192.168.1.30:51234`.
    pub address: String,
    /// The user let it watch. Until then it waits, and gets nothing.
    pub allowed: bool,
}

/// Result of `share_start` and `share_stop`, and each part of `share_watch`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ShareStatus {
    pub state: ShareState,
    /// The TCP port viewers connect to.
    pub port: u16,
    /// Who is watching, or waiting to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewer: Option<ShareViewer>,
    /// Why sharing stopped or couldn't start, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Params of `prompt`: app `app` (called `name`) asks for these things, each in
/// words (see [`crate::perm::Rule::describe`]), for `reason`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PromptParams {
    pub app: String,
    pub name: String,
    pub asks: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Result of `prompt`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PromptResult {
    pub allow: bool,
}

/// Params of `ask_computer`: the computer called `name` asks to do `permission` here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskComputerParams {
    pub name: String,
    pub permission: crate::computers::Permission,
}

/// Params of `ask_passphrase`: `setup` to choose the vault's first passphrase
/// (typed twice) rather than unlock it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskPassphraseParams {
    #[serde(default)]
    pub setup: bool,
}

/// Result of `ask_passphrase`: whether the vault is open now (false: cancelled).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskPassphraseResult {
    pub unlocked: bool,
}

/// Params of `ask_print`: what's to be printed, and for whom.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskPrintParams {
    /// Who asked, by the name its user knows it by.
    pub name: String,
    /// The document's title, in its own words.
    pub title: String,
    /// How many pages it has, if that's known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<u32>,
    /// How wide and tall its first page is, in hundredths of a millimetre, if its pages
    /// have a size of their own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(u32, u32)>,
    /// Whether it can be saved as a PDF instead: it isn't a document already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub can_save: bool,
    /// The sides it's meant for, which the dialog starts with if the printer can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides: Option<crate::print::PrintSides>,
}

/// Result of `ask_print`: nothing, if the user cancelled; else one or the other.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AskPrintResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen: Option<PrintChoices>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save: Option<SaveChoices>,
}

/// The user chose Save as PDF in the print dialog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SaveChoices {
    /// One of [`crate::print::SAVED_PAPERS`].
    pub paper: String,
}

/// What the user chose in the print dialog. See [`crate::print::PrintParams`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PrintChoices {
    pub printer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pages: Option<(u32, u32)>,
    pub copies: u32,
    pub sides: crate::print::PrintSides,
    pub color: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paper: Option<String>,
}

/// What's on the clipboard: one item, in the forms it was copied in. `text` is
/// always there (empty for an item that has none, such as a picture), so a
/// paste target that takes only text still gets the best it can use; the rest
/// are optional, for targets that understand them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Clipboard {
    pub text: String,
    /// The document it came from, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    /// The same as styled text: an HTML fragment (no scripts run from it; a
    /// target cleans it as it would any HTML it shows).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
    /// A picture, as a blob db holds: by reference, so its bytes never pass
    /// through the compositor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<ClipImage>,
    /// Files, each by the blob db holds it in: copied in Files, pasted into
    /// Mail as attachments. `text` holds their names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ClipFile>,
    /// A secret, such as a password: it's pasted like any other item, but
    /// clipboard history ([`CLIP_TYPE`]) never keeps it. Whatever the Passwords
    /// app copies is taken as one, whether it says so or not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

/// The type of the documents clipboard history keeps in db: one for each item
/// copied, but sensitive ones, made by the compositor as it's copied. Each holds
/// `text`, and may hold `html`, `image` (`{"$blob": hash}` with `mime`, `width`
/// and `height`), `files` (`{name, type, size, blob: {"$blob": hash}}` each), `doc`, `app` (the id of the app it was copied in), and
/// `truncated` (true when text or HTML was cut to [`CLIP_HISTORY_TEXT`]). The
/// Clipboard app shows them; dbd erases deleted ones for good after a week.
pub const CLIP_TYPE: &str = "Clip";

/// How many items clipboard history keeps: the oldest go as new ones come.
pub const CLIP_HISTORY: u32 = 200;

/// Most bytes of an item's text, or of its HTML, that clipboard history keeps.
pub const CLIP_HISTORY_TEXT: usize = 128 << 10;

/// A picture on the clipboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClipImage {
    /// The blob's SHA-256, as in `{"$blob": hash}`.
    pub blob: String,
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub mime: String,
    pub width: u32,
    pub height: u32,
}

/// A file on the clipboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ClipFile {
    /// Its name, without folders.
    pub name: String,
    /// Its type, as `type/subtype`.
    pub mime: String,
    pub size: u64,
    /// The blob's SHA-256, as in `{"$blob": hash}`.
    pub blob: String,
}

/// Most files on the clipboard at once.
pub const MAX_CLIP_FILES: usize = 100;

/// Most bytes of `text` or `html` on the clipboard.
pub const MAX_CLIP_TEXT: usize = 8 << 20;

/// Widest or tallest picture on the clipboard, in pixels.
pub const MAX_CLIP_SIDE: u32 = 32_768;

/// Whether `s` is a SHA-256 in lowercase hex, as blobs are named.
fn is_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Clipboard {
    /// Whether it holds something only an app can paste: a picture or files.
    pub fn has_items(&self) -> bool {
        self.image.is_some() || !self.files.is_empty()
    }

    /// Plain text, with no other forms.
    pub fn text(text: String) -> Clipboard {
        Clipboard { text, ..Clipboard::default() }
    }

    /// Whether it's one the clipboard takes: text and HTML no longer than
    /// [`MAX_CLIP_TEXT`], and a picture with a blob's hash, a picture type and a
    /// size.
    pub fn check(&self) -> Result<(), String> {
        if self.text.len() > MAX_CLIP_TEXT || self.html.as_ref().is_some_and(|h| h.len() > MAX_CLIP_TEXT) {
            return Err(format!("clipboard text is at most {MAX_CLIP_TEXT} bytes"));
        }
        if let Some(i) = &self.image {
            if !is_hash(&i.blob) {
                return Err("an image's blob is a SHA-256 in lowercase hex".into());
            }
            if !matches!(i.mime.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp") {
                return Err(format!("a clipboard image can't be {:?}", i.mime));
            }
            if i.width == 0 || i.height == 0 || i.width > MAX_CLIP_SIDE || i.height > MAX_CLIP_SIDE {
                return Err(format!("a {}x{} image", i.width, i.height));
            }
        }
        if self.files.len() > MAX_CLIP_FILES {
            return Err(format!("at most {MAX_CLIP_FILES} files go on the clipboard"));
        }
        for f in &self.files {
            if !is_hash(&f.blob) {
                return Err("a file's blob is a SHA-256 in lowercase hex".into());
            }
            if f.name.trim().is_empty()
                || f.name.len() > 255
                || f.name.chars().any(|c| c.is_control() || c == '/' || c == '\\')
            {
                return Err(format!("a file can't be called {:?}", f.name));
            }
            let part = |p: &str| {
                !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
            };
            if f.mime.len() > 255 || !f.mime.split_once('/').is_some_and(|(a, b)| part(a) && part(b)) {
                return Err(format!("a file's type can't be {:?}", f.mime));
            }
        }
        Ok(())
    }
}

/// The node id of a window's content area in that window's commits.
pub const CONTENT: NodeId = 1;

/// Most nodes one window may hold, so a runaway app can't exhaust the compositor.
pub const MAX_WINDOW_NODES: usize = 20_000;

/// The most nodes of one window that may have a style sheet of their own (their
/// `style` prop).
pub const MAX_NODE_STYLES: usize = 64;

/// Params of `open_window`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenWindowParams {
    pub title: String,
    /// Size of the content area in logical pixels (default 360 by 240).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// The app's style sheet: CSS-like rules for colours and fonts, applied inside
    /// the window over the system's (see the compositor's `style` module). At most
    /// 64 KiB; a sheet with a mistake fails `open_window`, saying where.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// The app's id, as its app-host says. Used only when the broker gave the
    /// connection no app identity (an app run by hand on a Mac, with no session),
    /// to match the window to edits of that app's style sheet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// A floating window: no title bar, centred near the top of the screen, above
    /// the others, and hidden until it's shown. The assistant's is shown by the
    /// launch key (Command-Space), with its first text field focused. Escape, the
    /// launch key again, or a press anywhere else hides it again. Its app hears
    /// `shown` and `hidden`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub floating: bool,
    /// A desktop widget: no title bar or edges, on the desktop under every other
    /// window and on every workspace, never minimized or maximized, and dragged by
    /// any part that isn't a control. Its app hears `moved` when a drag ends.
    /// It opens at `x`, `y` (kept on the screen), or where the system puts it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub widget: bool,
    /// Kept above every other window (a magnifier, say), under the top bar, menus
    /// and prompts. It's never the active window: keys, and what acts on the active
    /// window, go to the topmost of the others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_top: bool,
    /// Where a widget opens: its top left corner, in logical pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i32>,
}

/// A part of `open_window`'s streamed answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WindowEvent {
    /// The first part: the window's id, for commits, and its content size.
    /// `style_errors` are the mistakes in the app's `style`, each left out as a
    /// browser would leave it out; the rest of the sheet applies.
    Opened {
        window: u64,
        width: u32,
        height: u32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        style_errors: Vec<StyleError>,
    },
    /// Something happened to node `node` (an id from the app's commits): `click`
    /// (a button it listens to), `change` (a widget's new value: a checkbox's or
    /// toggle's boolean, a slider's number, a select's option, a text field's text),
    /// `submit` (Enter in a text field, with its text), `range` (a virtual list's
    /// visible rows, as `[first, last]`), `reorder` (a virtual list's row dragged
    /// and dropped, as `[from, to]`: the row at `from` belongs at index `to`),
    /// `choose` (a menu's chosen option), `cancel` (Escape in a dialog), `copy`,
    /// `cut` and `paste` (to a node that listens for them: the editing shortcuts
    /// where the focus isn't text; `{rows}` from a selectable list, or the
    /// clipboard's `{text, doc}`), `secondary` (to a node that listens for it and
    /// has no `context_menu`: a secondary click, and where on it, as `{x, y, w,
    /// h}`), `hover` (to a node that listens for it: the
    /// pointer came onto it, `true`, or left it, `false`), or `menu`
    /// (on node 1, the content area: the label of the item chosen from the app
    /// menu, which lists the content area's `app_menu` labels after About).
    Event {
        node: NodeId,
        event: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
    },
    /// The window's content area changed size (the user resized or maximized it).
    Resized { width: u32, height: u32 },
    /// The user asked to close the window, or (`quit`) the whole app, all of whose
    /// windows are asked. The app closes it by cancelling the request, or answers
    /// with `answer_close` that it's holding on or won't. If it does neither in time
    /// (the setting `window.close_grace_ms`), the system closes the window, and ends
    /// the app if it was the last one.
    Close {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        quit: bool,
    },
    /// The window was minimized: it's off the screen until it's shown again, so the
    /// app may stop drawing into it.
    Hidden,
    /// The window was restored after being hidden.
    Shown,
    /// A desktop widget was dragged to here: its top left corner, in logical
    /// pixels, as `open_window`'s `x` and `y` take it.
    Moved { x: i32, y: i32 },
    /// The window fills the screen now (`full_screen`), or no longer does. A
    /// `resized` follows.
    FullScreen { on: bool },
    /// While the window fills the screen: the pointer has hidden, having lain still
    /// for a few seconds, or is back. For an app's controls to come and go with it.
    Pointer { shown: bool },
}

/// What an app does about a [`WindowEvent::Close`], other than closing the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum CloseAnswer {
    /// It's seeing to it, and will close the window itself if it's to close: it's
    /// asking the user about unsaved changes, say. It has as long as it likes.
    Holding,
    /// The window stays open.
    Refuse,
}

/// Params of `answer_close`: the answer to a [`WindowEvent::Close`] for window
/// `window`, one of the asking app's own.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AnswerCloseParams {
    pub window: u64,
    pub answer: CloseAnswer,
}

/// Params of a `compositor.commit` request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Commit {
    pub window: u64,
    pub ops: Vec<SceneOp>,
}

/// Result of a `compositor.commit` that gave nodes style sheets with mistakes in
/// them (their `style` prop); null for any other. As in `open_window`'s, each
/// mistake leaves out only what it's in, and the rest of the sheet applies.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CommitResult {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub style_errors: Vec<NodeStyleErrors>,
}

/// The mistakes in the style sheet of one node of a commit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NodeStyleErrors {
    /// The app's id for the node.
    pub node: NodeId,
    pub errors: Vec<StyleError>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::Message;

    #[test]
    fn a_clipboard_item_reads_with_its_forms_and_is_checked() {
        // An old caller's: text alone.
        let c: Clipboard = serde_json::from_value(serde_json::json!({"text": "hi"})).unwrap();
        assert_eq!((c.check(), c), (Ok(()), Clipboard::text("hi".into())));
        let hash = "ab".repeat(32);
        let c: Clipboard = serde_json::from_value(serde_json::json!({
            "text": "", "html": "<b>hi</b>",
            "image": {"blob": hash, "mime": "image/png", "width": 4, "height": 3}
        }))
        .unwrap();
        assert_eq!(c.check(), Ok(()));
        let with = |f: &dyn Fn(&mut ClipImage)| {
            let mut c = c.clone();
            f(c.image.as_mut().unwrap());
            c.check()
        };
        assert!(with(&|i| i.blob = "AB".repeat(32)).is_err(), "lowercase hex");
        assert!(with(&|i| i.blob.truncate(10)).is_err());
        assert!(with(&|i| i.mime = "text/html".into()).is_err());
        assert!(with(&|i| i.width = 0).is_err());
        assert!(Clipboard::text("x".repeat(MAX_CLIP_TEXT + 1)).check().is_err());
    }

    #[test]
    fn input_events_read_as_tools_write_them() {
        let p: InspectInputParams = serde_json::from_str(
            r#"{"events": [
              {"kind": "click", "x": 10, "y": 20},
              {"kind": "down", "button": "secondary"},
              {"kind": "key", "key": "enter", "mods": {"logo": true}},
              {"kind": "text", "text": "hi"},
              {"kind": "scroll", "dx": 0, "dy": -40}
            ]}"#,
        )
        .unwrap();
        assert_eq!(
            p.events[0],
            InputEvent::Click { x: 10.0, y: 20.0, button: InputButton::Primary, count: None, mods: None }
        );
        assert_eq!(p.events[1], InputEvent::Down { button: InputButton::Secondary });
        let back = serde_json::to_value(&p.events[2]).unwrap();
        assert_eq!(back, serde_json::json!({"kind": "key", "key": "enter", "mods": {"logo": true}}));
        assert_eq!(
            serde_json::to_value(&p.events[4]).unwrap(),
            serde_json::json!({"kind": "scroll", "dx": 0.0, "dy": -40.0})
        );
    }

    #[test]
    fn plan_commit_example_parses() {
        let json = r#"{"id": 50, "kind": "request", "to": "compositor", "method": "commit", "params": {"window": 1, "ops": [
          {"op": "create", "id": 10, "type": "vstack", "props": {"gap": 8, "padding": 12}},
          {"op": "create", "id": 11, "type": "label", "props": {"text": "Inbox (3)", "style": "title"}},
          {"op": "create", "id": 12, "type": "button", "props": {"label": "Compose"}},
          {"op": "insert", "parent": 1, "child": 10, "index": 0},
          {"op": "insert", "parent": 10, "child": 11, "index": 0},
          {"op": "insert", "parent": 10, "child": 12, "index": 1},
          {"op": "listen", "id": 12, "events": ["click"]}
        ]}}"#;
        let Message::Request { method, params, .. } = serde_json::from_str(json).unwrap() else {
            panic!("expected a request");
        };
        assert_eq!(method, "commit");
        let commit: Commit = serde_json::from_value(params).unwrap();
        assert_eq!(commit.ops.len(), 7);
        assert!(matches!(commit.ops[0], SceneOp::Create { id: 10, kind: NodeKind::Vstack, .. }));
        assert!(matches!(commit.ops[6], SceneOp::Listen { id: 12, .. }));
    }

    #[test]
    fn set_op_parses() {
        let op: SceneOp =
            serde_json::from_str(r#"{"op": "set", "id": 11, "props": {"text": "Inbox (4)"}}"#).unwrap();
        let SceneOp::Set { id, props } = op else { panic!() };
        assert_eq!(id, 11);
        assert_eq!(props["text"], "Inbox (4)");
    }
}
