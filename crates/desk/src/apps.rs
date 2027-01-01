//! App windows: what `open_window` and `commit` do to the scene.
//!
//! Each app window gets a frame the compositor draws (background, title bar, title,
//! close, maximize and minimize buttons at its left end, and the app menu's button
//! at its right) and a content area, the app's node 1. An app names nodes with its
//! own ids, per window; they're translated to scene ids here, so an app can only
//! reach its own nodes and its content area, never another window or the desktop.
//! A commit is checked whole before any of it is applied, and only the connection
//! that opened a window may commit to it.
//!
//! The frame's border is its background's, under everything else in it, so the
//! title bar and the content area sit [`FRAME_BORDER`] inside it: whatever an app
//! paints, its border shows. An app's sizes are its content area's; the frame is
//! that much bigger ([`frame_size`]).
//!
//! The title bar is as tall as the system sheet's `.titlebar` `height`, or
//! without one, as its title's font size says ([`title_bar_height`], from
//! `.window-title`), so a style sheet sets it.
//!
//! The app menu lists `About` and then the app's own items: the content area's
//! `app_menu` prop, a list of labels and of `{"action": id}`. A chosen label is a
//! `menu` event on node 1.
//!
//! An app says what actions it does in `actions`, a prop of its content area or of
//! a dialog (while that's open, only the dialog's count). Whatever asks for one (a
//! key, a menu), the app hears an `action` event there with its id.
//!
//! Setting `title` on the content area retitles the window. These three are the
//! only props an app may set on node 1.
//!
//! Pointer presses on nodes an app listens to (and on the frame's buttons)
//! become [`WindowEvent`]s for that app; widgets the desktop drives send
//! theirs through [`Apps::event`]. Windows can be resized and maximized, which
//! tells the app its new content size. No I/O here: the bus side feeds requests in
//! and sends the replies out.
//!
//! Text widgets whose app listens for `select` report where their caret and
//! selection are. An app moves them by setting `selection: [anchor, caret]`,
//! focuses a widget by setting `focus: true`, and adds change sets it made to a
//! bound field's undo history with `undo_group: [change sets]`; those are
//! requests, not props kept on the node, handed to the desktop through
//! [`Apps::take_asked`].

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use protocol::keymap::Action;
use protocol::scene::{CONTENT, MAX_NODE_STYLES, MAX_WINDOW_NODES, NodeStyleErrors};
use protocol::{Commit, NodeId, NodeKind, OpenWindowParams, Props, SceneOp, Sender, WindowEvent};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::scene::{ROOT, Scene};
use crate::selection;
use crate::wm::TITLE_BAR_HEIGHT;

/// Scene ids for app windows start here, well above the demo scene's.
const FIRST_NODE: NodeId = 1 << 32;
const DEFAULT_SIZE: (u32, u32) = (360, 240);
/// Space around and between placed windows.
const MARGIN: f32 = 60.0;
const GAP: f32 = 24.0;
pub use crate::draw::FRAME_BORDER;
/// How far the title bar's buttons sit in from the frame's sides.
const EDGE: f32 = 10.0;
/// Between the close, maximize and minimize buttons.
const BUTTON_GAP: f32 = 4.0;
/// Between the title and the buttons either side of it.
const TITLE_GAP: f32 = 12.0;
/// A title bar's height, in the title's font size.
const BAR_PER_FONT: f32 = 2.75;
/// The app menu's prop on the content area: its items' labels.
pub const APP_MENU: &str = "app_menu";
/// The prop on the content area, or on a dialog, that says what actions the app
/// does there (see [`AppAction`]).
pub const ACTIONS: &str = "actions";
/// The prop on the content area that retitles the window.
const TITLE: &str = "title";
/// The most actions, and the most menu items, one node lists.
const MAX_ACTIONS: usize = 128;
const MAX_MENU_ITEMS: usize = 64;

/// An action an app says it does: one of a node's `actions`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppAction {
    pub id: Action,
    /// What menus call it: a standard action's own name without one.
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Done for as long as its keys are down: the app hears it begin and end. Only
    /// keys ask for one. Only an action of the app's own may be.
    #[serde(default)]
    pub held: bool,
}

fn yes() -> bool {
    true
}

impl AppAction {
    pub fn label(&self) -> &str {
        match (&self.label, &self.id) {
            (Some(label), _) => label,
            (None, Action::Standard(a)) => a.label(),
            (None, action) => action.id(),
        }
    }
}

/// An item of an app menu or a context menu.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum MenuItem {
    /// The app hears this label when it's chosen.
    Label(String),
    /// One of the app's actions, shown as it's declared and with its keys.
    Action { action: Action },
}

/// The items listed in a node's menu prop. What isn't an item is left out.
pub fn menu_prop(v: Option<&Value>) -> Vec<MenuItem> {
    let items = v.and_then(Value::as_array).into_iter().flatten();
    items
        .filter_map(|v| MenuItem::deserialize(v).ok())
        .filter(|i| match i {
            // The desktop's own items' values start with this.
            MenuItem::Label(l) => !l.starts_with('\0'),
            MenuItem::Action { action } => action.kind().is_apps(),
        })
        .take(MAX_MENU_ITEMS)
        .collect()
}
/// How far a candy-cane title bar's backing (behind the title, so it reads over
/// the stripes) reaches past the title's text on each side, and above and below.
const BACK_PAD: (f32, f32) = (8.0, 4.0);

/// Something an app asked of one of its widgets in a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// Select from `anchor` to `caret` (character indexes) in a text widget.
    Select(usize, usize),
    /// Take the keyboard focus (a text widget, or a list the keyboard moves).
    Focus,
    /// Change sets the app made to a bound field's document, to undo with the
    /// field's own edits (Command-Z), as one step.
    Undoable(Vec<i64>),
    /// Find `text` in an html page (none if empty), match `at` the current one.
    Find { text: String, at: usize },
    /// Change a text area's document (see [`crate::flow`]).
    Rich(Value),
    /// What's typed next in it looks like this, or with null, as the text there.
    Typing(Value),
    /// Scroll a canvas as little as shows `[x, y, w, h]` of its document.
    Reveal(Value),
}

/// A window event for the app whose request opened the window.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    /// The bus id of the app's `open_window` request.
    pub request: u64,
    pub event: WindowEvent,
}

struct Window {
    owner: Sender,
    request: u64,
    /// The app id `open_window` gave, for a connection the broker gave none.
    app: Option<String>,
    /// The frame (a root child) and the content area, as scene ids.
    frame: NodeId,
    content: NodeId,
    /// The frame's own parts, which resizing moves.
    parts: Parts,
    /// The title bar's height, and the height of a line of its title.
    bar: f32,
    line: f32,
    /// How wide the title's text is, logical pixels, once the desktop has measured
    /// it (`None` until then): the backing fits it.
    title_width: Option<f32>,
    /// The content area's size.
    size: (u32, u32),
    /// Where and how big it was before it was maximized.
    restore: Option<(f32, f32, u32, u32)>,
    /// While tiled: the size it had before.
    untiled: Option<(u32, u32)>,
    /// While it fills the screen: where its frame was, how big its content, and its
    /// `untiled`.
    unfilled: Option<Unfilled>,
    /// The app's node ids to scene ids.
    ids: HashMap<NodeId, NodeId>,
    /// A floating window (`OpenWindowParams::floating`): no title bar, shown and
    /// hidden by the desktop rather than minimized.
    floating: bool,
    /// A desktop widget (`OpenWindowParams::widget`): no title bar or edges,
    /// under every other window, on every workspace, dragged by its body.
    widget: bool,
    /// What the app keeps with it, for after a restart (`keep_window`).
    kept: Option<String>,
}

/// Where a window that fills the screen goes back to.
#[derive(Debug, Clone, Copy)]
struct Unfilled {
    at: (f32, f32),
    size: (u32, u32),
    untiled: Option<(u32, u32)>,
}

impl Window {
    /// Whether it's drawn without a title bar: floating windows and widgets.
    fn chromeless(&self) -> bool {
        self.floating || self.widget
    }

    /// How big its frame is.
    fn frame_size(&self) -> (f32, f32) {
        frame_size(self.bar, (self.size.0 as f32, self.size.1 as f32))
    }
}

/// How far down a frame its content area starts, with a title bar `bar` tall
/// (which covers the top border), or none.
fn content_top(bar: f32) -> f32 {
    bar.max(FRAME_BORDER)
}

/// How big the frame round a content area `size` big is: its title bar, `bar` tall
/// (0 without one), and its border.
fn frame_size(bar: f32, size: (f32, f32)) -> (f32, f32) {
    (size.0 + 2.0 * FRAME_BORDER, size.1 + content_top(bar) + FRAME_BORDER)
}

/// The content area's size in a frame `w` by `h` with a title bar `bar` tall: the
/// other way round from [`frame_size`].
fn content_size(bar: f32, (w, h): (f32, f32)) -> (u32, u32) {
    let (w, h) = (w - 2.0 * FRAME_BORDER, h - content_top(bar) - FRAME_BORDER);
    (w.max(0.0) as u32, h.max(60.0) as u32)
}

/// The scene nodes a window's frame is drawn with.
#[derive(Debug, Clone, Copy)]
struct Parts {
    bg: NodeId,
    /// The title bar.
    bar: NodeId,
    /// The line under the title bar.
    line: NodeId,
    title: NodeId,
    close: NodeId,
    max: NodeId,
    min: NodeId,
    /// The app menu's button.
    menu: NodeId,
    /// The backing behind the title (shown with candy-cane title bars).
    back: NodeId,
}

/// Where a title bar `bar` tall puts its parts, in a frame `fw` wide.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BarLayout {
    /// The buttons' size (they're square) and top.
    button: f32,
    button_y: f32,
    /// The close, maximize and minimize buttons' lefts, and the menu button's.
    close_x: f32,
    max_x: f32,
    min_x: f32,
    menu_x: f32,
    /// The title's box.
    title: (f32, f32, f32, f32),
}

impl BarLayout {
    /// `line` is how tall a line of the title is.
    fn new(bar: f32, line: f32, fw: f32) -> BarLayout {
        let button = (bar * 2.0 / 3.0).round();
        let step = button + BUTTON_GAP;
        let menu_x = fw - EDGE - button;
        let title_x = EDGE + 3.0 * step - BUTTON_GAP + TITLE_GAP;
        BarLayout {
            button,
            button_y: ((bar - button) / 2.0).round(),
            close_x: EDGE,
            max_x: EDGE + step,
            min_x: EDGE + 2.0 * step,
            menu_x,
            title: (title_x, ((bar - line) / 2.0).round(), (menu_x - TITLE_GAP - title_x).max(0.0), line),
        }
    }
}

/// How tall a window's title bar is with its title in a `font_size` font, where
/// the sheet doesn't give `.titlebar` a `height`.
pub fn title_bar_height(font_size: f32) -> f32 {
    (font_size * BAR_PER_FONT).round().clamp(20.0, 120.0)
}

/// How tall a line of a title in a `font_size` font is: 1.3 times it (see
/// `fonts::set_label`).
pub fn title_line(font_size: f32) -> f32 {
    (font_size * 1.3).ceil()
}

/// What a listened-to scene node belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Target {
    /// An app node: the window and the app's id for it.
    Node(u64, NodeId),
    /// A window's close button.
    Close(u64),
    /// A window's maximize button.
    Max(u64),
    /// A window's minimize button.
    Min(u64),
    /// A window's app menu button.
    Menu(u64),
}

/// The clipboard events an app hears only if it listens for them: the
/// editing shortcuts (Command or Ctrl with X, C and V) where the focus isn't
/// text.
pub const CLIP_EVENTS: [&str; 3] = ["copy", "cut", "paste"];

#[derive(Default)]
pub struct Apps {
    windows: HashMap<u64, Window>,
    by_request: HashMap<u64, u64>,
    /// Scene nodes that turn presses into events.
    targets: HashMap<NodeId, Target>,
    next_window: u64,
    next_node: NodeId,
    /// The node the pointer went down on, until it comes up.
    pressed: Option<NodeId>,
    /// Where the next window goes, and the bottom of the current row of windows.
    next_spot: (f32, f32),
    row_bottom: f32,
    /// Each app node's window and app id, by scene id, for widget events.
    owners: HashMap<NodeId, (u64, NodeId)>,
    /// The area maximized windows fill: below the top bar.
    work: (f32, f32, f32, f32),
    /// The workspace new windows open on.
    pub workspace: u32,
    /// What each widget reported to its app that the app hasn't sent back yet,
    /// oldest first: a text widget's text (`change` events), a list's selection
    /// (`selection` events), each with when. See [`Apps::reported`].
    reported: HashMap<NodeId, std::collections::VecDeque<(Instant, Value)>>,
    /// Text widgets whose app listens for `select`.
    selects: HashSet<NodeId>,
    /// Nodes whose apps listen for their `key` events (see `Desktop::key_to_listener`).
    keys: HashSet<NodeId>,
    /// Image nodes whose apps listen for their `state` events (shown, failed).
    states: HashSet<NodeId>,
    /// Nodes that listen for `track`: a press on one, and where it's dragged.
    tracks: HashSet<NodeId>,
    /// Nodes that listen for `secondary`: a secondary click, and where.
    secondaries: HashSet<NodeId>,
    /// Nodes whose apps listen for `hover`.
    hovers: HashSet<NodeId>,
    /// Which of the clipboard events (`copy`, `cut`, `paste`) each node's app
    /// listens for (see `Desktop::clip_key`).
    clips: HashMap<NodeId, Vec<String>>,
    /// What apps asked of their widgets in commits, not yet done.
    asked: Vec<(NodeId, Asked)>,
    /// A window whose close button was clicked, for the desktop to ask its app.
    close: Option<u64>,
    /// A window whose minimize button was clicked, for the desktop to minimize.
    minimize: Option<u64>,
    /// A window whose maximize button was clicked, for the desktop to maximize
    /// or put back (animating it).
    maximize: Option<u64>,
    /// Title bars are candy canes (the `appearance.candy_cane_title_bars`
    /// setting): see [`titlebar_class`].
    pub candy_cane: bool,
    /// A window whose app menu button was clicked, for the desktop to open the menu.
    app_menu: Option<u64>,
    /// A window was retitled, so lists of windows by title are out of date.
    retitled: bool,
    /// How tall title bars are (see [`Apps::set_title_bar`]).
    title_bar: f32,
    /// How tall a line of a title is.
    title_line: f32,
}

/// How wide the backing behind a title `title` wide is, with `room` for it: the
/// title's text as far as it's shown, and a margin each side. None before it's
/// measured.
fn back_width(title: f32, room: f32) -> f32 {
    let shown = title.min(room);
    if shown > 0.0 { shown + 2.0 * BACK_PAD.0 } else { 0.0 }
}

/// The class of a window's title bar: `.titlebar`, and `.candy-titlebar` too
/// while title bars are candy canes.
pub fn titlebar_class(candy_cane: bool) -> &'static str {
    if candy_cane { "titlebar candy-titlebar" } else { "titlebar" }
}

/// How many unanswered reports a text widget remembers.
const MAX_REPORTED: usize = 64;
/// How long after a list told its app of a selection the app choosing the same
/// one is taken as an echo.
const SELECTION_ECHO: Duration = Duration::from_secs(1);

/// Where [`Apps::tile`] puts a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Left,
    Right,
    Center,
}

/// `sender` as [`Apps::owner_of`] names it.
pub fn owner_name(sender: &Sender) -> Option<String> {
    match sender {
        Sender::App { app, .. } => Some(app.clone()),
        Sender::Conn(n) => Some(format!("conn:{n}")),
        Sender::Service(_) => None,
    }
}

impl Apps {
    pub fn new() -> Apps {
        Apps {
            next_window: 1,
            next_node: FIRST_NODE,
            next_spot: (MARGIN, MARGIN),
            work: (0.0, 30.0, 1280.0, 770.0),
            workspace: 1,
            title_bar: TITLE_BAR_HEIGHT,
            title_line: title_line(TITLE_BAR_HEIGHT / BAR_PER_FONT),
            ..Apps::default()
        }
    }

    /// The area maximized windows fill.
    pub fn set_work_area(&mut self, x: f32, y: f32, w: f32, h: f32) {
        self.work = (x, y, w, h);
    }

    /// The app window whose frame is scene node `frame`.
    pub fn window_of(&self, frame: NodeId) -> Option<u64> {
        self.windows.iter().find(|(_, w)| w.frame == frame).map(|(&id, _)| id)
    }

    /// Window `window`'s frame (a root child).
    pub fn frame_of(&self, window: u64) -> Option<NodeId> {
        self.windows.get(&window).map(|w| w.frame)
    }

    /// The frame of app `app`'s floating window (its newest, if it has several).
    pub fn floating_frame_of_app(&self, app: &str) -> Option<NodeId> {
        self.windows
            .iter()
            .filter(|(_, w)| w.floating && matches!(&w.owner, Sender::App { app: a, .. } if a == app))
            .max_by_key(|(id, _)| **id)
            .map(|(_, w)| w.frame)
    }

    /// Whether `frame` is a desktop widget's.
    pub fn is_widget(&self, frame: NodeId) -> bool {
        self.windows.values().any(|w| w.widget && w.frame == frame)
    }

    /// Desktop widget `frame` was dragged: tell its app where it is now.
    pub fn widget_moved(&self, scene: &Scene, frame: NodeId) -> Option<Reply> {
        let w = self.windows.values().find(|w| w.widget && w.frame == frame)?;
        let r = scene.local_rect(frame)?;
        Some(Reply {
            request: w.request,
            event: WindowEvent::Moved { x: r.x.round() as i32, y: r.y.round() as i32 },
        })
    }

    /// Every floating window's frame.
    pub fn floating_frames(&self) -> Vec<NodeId> {
        self.windows.values().filter(|w| w.floating).map(|w| w.frame).collect()
    }

    /// Whether `frame` is a floating window's.
    pub fn is_floating(&self, frame: NodeId) -> bool {
        self.windows.values().any(|w| w.floating && w.frame == frame)
    }

    /// Where floating window `frame` goes on a screen this size: centred, a
    /// fifth of the way down. None if it isn't one.
    pub fn floating_spot(&self, frame: NodeId, screen: (f32, f32)) -> Option<(f32, f32)> {
        let w = self.windows.values().find(|w| w.floating && w.frame == frame)?;
        Some(floating_spot(w.frame_size().0, screen))
    }

    /// The frame of a window of app `app` (its newest, if it has several).
    pub fn frame_of_app(&self, app: &str) -> Option<NodeId> {
        self.windows
            .iter()
            .filter(|(_, w)| matches!(&w.owner, Sender::App { app: a, .. } if a == app))
            .max_by_key(|(id, _)| **id)
            .map(|(_, w)| w.frame)
    }

    /// Who owns scene node `node` (by its window), as a session-owning service
    /// names them: the app's id, or `conn:N` for a tool's connection (an app run
    /// with `app-host --bundle` in development). None for a service's window.
    pub fn owner_of(&self, node: NodeId) -> Option<String> {
        let &(window, _) = self.owners.get(&node)?;
        self.window_owner(window)
    }

    /// Who opened window `window`, named as [`Apps::owner_of`] names them.
    pub fn window_owner(&self, window: u64) -> Option<String> {
        owner_name(&self.windows.get(&window)?.owner)
    }

    /// The app that owns scene node `node` (by its window), if an app does: who the
    /// compositor acts for when it reads or writes documents for that node.
    pub fn app_of(&self, node: NodeId) -> Option<&str> {
        let &(window, _) = self.owners.get(&node)?;
        match &self.windows.get(&window)?.owner {
            Sender::App { app, .. } => Some(app),
            _ => None,
        }
    }

    /// An event for the app that owns scene node `node`, if an app does.
    pub fn event(&self, node: NodeId, event: &str, value: Option<Value>) -> Option<Reply> {
        let &(window, app_id) = self.owners.get(&node)?;
        let w = self.windows.get(&window)?;
        Some(Reply {
            request: w.request,
            event: WindowEvent::Event { node: app_id, event: event.into(), value },
        })
    }

    /// Widget `node` told its app its value is now `value`: a text widget its
    /// text, a list its selected rows.
    ///
    /// Apps often set a field's `value` from its `change` events (and a list's
    /// `selected` from its `selection` events). Those echoes arrive late when
    /// someone types (or moves through a list) quickly; applied, each would put
    /// the widget back to an older state, losing what happened since. So an app
    /// setting a value it was told is taken as an echo and leaves the widget
    /// alone; any other value replaces it.
    pub fn reported(&mut self, node: NodeId, value: Value) {
        let q = self.reported.entry(node).or_default();
        if q.len() == MAX_REPORTED {
            q.pop_front();
        }
        q.push_back((Instant::now(), value));
    }

    /// Forget the selections list `node` told its app of more than a moment
    /// ago. The SDK doesn't send back a selection it was told, so they'd stay
    /// here, and an app that later chose one of those rows (what was selected
    /// moved there when the list was sorted) would be ignored.
    fn forget_old_selections(&mut self, node: NodeId) {
        if let Some(q) = self.reported.get_mut(&node) {
            q.retain(|(at, _)| at.elapsed() < SELECTION_ECHO);
        }
    }

    /// Make every report older by `by`, as if that long had passed.
    #[cfg(test)]
    pub fn age_reports(&mut self, by: Duration) {
        for (at, _) in self.reported.values_mut().flatten() {
            *at -= by;
        }
    }

    /// Whether the app setting widget `node` to `value` is an echo of something
    /// it was told (forgetting that report and older ones), rather than new.
    fn is_echo(&mut self, node: NodeId, value: &Value) -> bool {
        let Some(q) = self.reported.get_mut(&node) else { return false };
        match q.iter().position(|(_, r)| r == value) {
            Some(i) => {
                q.drain(..=i);
                true
            }
            None => {
                q.clear();
                false
            }
        }
    }

    /// Resize window `window`'s content area to `w` by `h` (kept to sensible
    /// limits). Returns the event telling the app, if the size changed.
    pub fn resize(&mut self, scene: &mut Scene, window: u64, w: u32, h: u32) -> Option<Reply> {
        let win = self.windows.get(&window)?;
        // One that fills the screen goes over the top menu's place too.
        let h = if win.unfilled.is_some() { h } else { h.min(content_size(win.bar, (0.0, self.work.3)).1) };
        self.resize_past_screen(scene, window, w, h)
    }

    /// `resize`, to any height, for a picture of all a window holds.
    pub fn resize_past_screen(&mut self, scene: &mut Scene, window: u64, w: u32, h: u32) -> Option<Reply> {
        let win = self.windows.get_mut(&window)?;
        let (w, h) = (w.clamp(120, 4096), h.clamp(60, 4096));
        if (w, h) == win.size {
            return None;
        }
        win.size = (w, h);
        win.untiled = None;
        scene.apply_all(frame_ops(win));
        Some(Reply { request: win.request, event: WindowEvent::Resized { width: w, height: h } })
    }

    /// Make the windows that are taller than the work area as tall as it: the screen
    /// is smaller now, or title bars are taller. Returns the events telling their apps.
    pub fn fit_heights(&mut self, scene: &mut Scene) -> Vec<Reply> {
        let sizes: Vec<_> = self.windows.iter().map(|(&id, w)| (id, w.size)).collect();
        let mut replies = Vec::new();
        for (id, (w, h)) in sizes {
            // A tiled one stays tiled.
            let untiled = self.windows[&id].untiled;
            replies.extend(self.resize(scene, id, w, h));
            self.windows.get_mut(&id).expect("listed").untiled = untiled;
        }
        replies
    }

    /// Maximize window `window` to the work area, or put it back.
    pub fn toggle_maximize(&mut self, scene: &mut Scene, window: u64) -> Option<Reply> {
        let win = self.windows.get_mut(&window)?;
        let frame = win.frame;
        let (x, y, w, h) = match win.restore.take() {
            Some(r) => r,
            None => {
                let at = scene.local_rect(frame)?;
                win.restore = Some((at.x, at.y, win.size.0, win.size.1));
                let (wx, wy, ww, wh) = self.work;
                let (w, h) = content_size(win.bar, (ww, wh));
                (wx, wy, w, h)
            }
        };
        // The scene draws no shadow under a maximized window (see
        // `Scene::cast_shadow`). Apps can't set `_` props, so only this can.
        let maximized = win.restore.is_some();
        scene.apply(set(frame, json!({"x": x, "y": y, "_maximized": maximized})));
        self.resize(scene, window, w, h)
    }

    /// Have window `window`'s content fill a screen this big, its title bar and edges
    /// just off it, over the top bar's place too.
    pub fn fill_screen(&mut self, scene: &mut Scene, window: u64, (w, h): (f32, f32)) -> Option<Reply> {
        let win = self.windows.get_mut(&window)?;
        if win.unfilled.is_none() {
            let at = scene.local_rect(win.frame)?;
            win.unfilled = Some(Unfilled { at: (at.x, at.y), size: win.size, untiled: win.untiled });
        }
        // No shadow, as when it's maximized.
        let props = json!({"x": -FRAME_BORDER, "y": -content_top(win.bar), "_maximized": true});
        scene.apply(set(win.frame, props));
        self.resize(scene, window, w.round() as u32, h.round() as u32)
    }

    /// Put window `window` back where it was before it filled the screen.
    pub fn unfill_screen(&mut self, scene: &mut Scene, window: u64) -> Option<Reply> {
        let win = self.windows.get_mut(&window)?;
        let was = win.unfilled.take()?;
        let maximized = win.restore.is_some();
        scene.apply(set(win.frame, json!({"x": was.at.0, "y": was.at.1, "_maximized": maximized})));
        let reply = self.resize(scene, window, was.size.0, was.size.1);
        self.windows.get_mut(&window)?.untiled = was.untiled;
        reply
    }

    /// Whether window `window` fills the screen.
    pub fn fills_screen(&self, window: u64) -> bool {
        self.windows.get(&window).is_some_and(|w| w.unfilled.is_some())
    }

    /// The screen is this big now: a window that fills it still does.
    pub fn refill_screen(&mut self, scene: &mut Scene, screen: (f32, f32)) -> Vec<Reply> {
        let full: Vec<u64> = self.windows().filter(|&w| self.fills_screen(w)).collect();
        full.into_iter().filter_map(|w| self.fill_screen(scene, w, screen)).collect()
    }

    /// Put window `window` in a half of the work area, or in its middle at the
    /// size it had before it was tiled or maximized.
    pub fn tile(&mut self, scene: &mut Scene, window: u64, place: Place) -> Option<Reply> {
        let (wx, wy, ww, wh) = self.work;
        let win = self.windows.get_mut(&window)?;
        let (frame, bar) = (win.frame, win.bar);
        let before = win.restore.take().map(|(.., w, h)| (w, h)).or(win.untiled).unwrap_or(win.size);
        let half = (ww / 2.0).floor();
        let (x, y, (w, h)) = match place {
            Place::Left => (wx, wy, content_size(bar, (half, wh))),
            Place::Right => (wx + half, wy, content_size(bar, (ww - half, wh))),
            Place::Center => {
                let (fw, fh) = frame_size(bar, (before.0 as f32, before.1 as f32));
                let x = wx + ((ww - fw) / 2.0).max(0.0);
                let y = wy + ((wh - fh) / 2.0).max(0.0);
                (x.round(), y.round(), before)
            }
        };
        scene.apply(set(frame, json!({"x": x, "y": y, "_maximized": false})));
        let reply = self.resize(scene, window, w, h);
        self.windows.get_mut(&window)?.untiled = (place != Place::Center).then_some(before);
        reply
    }

    /// Where window `window`'s frame is and how big its content is: for a window that's
    /// maximized or fills the screen, what it goes back to.
    pub fn unmaximized(&self, scene: &Scene, window: u64) -> Option<(f32, f32, u32, u32)> {
        let win = self.windows.get(&window)?;
        let before = win.unfilled.map(|u| (u.at.0, u.at.1, u.size.0, u.size.1));
        win.restore.or(before).or_else(|| {
            let at = scene.local_rect(win.frame)?;
            Some((at.x, at.y, win.size.0, win.size.1))
        })
    }

    /// Whether window `window` is maximized.
    pub fn is_maximized(&self, window: u64) -> bool {
        self.windows.get(&window).is_some_and(|w| w.restore.is_some())
    }

    /// The windows whose titles haven't been measured yet (see
    /// [`Apps::set_title_width`]).
    pub fn unmeasured_titles(&self) -> Vec<u64> {
        self.windows.iter().filter(|(_, w)| w.title_width.is_none()).map(|(&id, _)| id).collect()
    }

    /// The backing behind window `window`'s title (see [`Apps::set_title_width`]).
    pub fn title_back(&self, window: u64) -> Option<NodeId> {
        self.windows.get(&window).map(|w| w.parts.back)
    }

    /// Window `window`'s title text, as the desktop measured it, is `width` wide:
    /// fit the backing behind it.
    pub fn set_title_width(&mut self, scene: &mut Scene, window: u64, width: f32) {
        let Some(win) = self.windows.get_mut(&window) else { return };
        win.title_width = Some(width.max(0.0));
        let room = BarLayout::new(win.bar, win.line, win.frame_size().0).title.2;
        scene.apply_all([set(win.parts.back, json!({"w": back_width(width.max(0.0), room)}))]);
    }

    /// Title bars are `height` tall from now on: new windows', and every open
    /// window's, whose frames grow or shrink to fit, keeping their content's
    /// size (a maximized window keeps filling the work area instead). Returns
    /// the events telling apps their content changed size.
    pub fn set_title_bar(&mut self, scene: &mut Scene, height: f32, line: f32) -> Vec<Reply> {
        if (height, line) == (self.title_bar, self.title_line) {
            return Vec::new();
        }
        self.title_bar = height;
        self.title_line = line;
        let work_h = self.work.3;
        let mut replies = Vec::new();
        let ids: Vec<u64> = self.windows.keys().copied().collect();
        for id in ids {
            let win = self.windows.get_mut(&id).expect("listed");
            // A window without a title bar keeps having none.
            if win.chromeless() {
                continue;
            }
            win.bar = height;
            win.line = line;
            if win.unfilled.is_some() {
                // Its title bar stays off the screen, whose size hasn't changed.
                let up = -content_top(height);
                scene.apply(set(win.frame, json!({"y": up})));
                scene.apply_all(frame_ops(win));
                continue;
            }
            if win.restore.is_some() {
                let (w, h) = (win.size.0, content_size(height, (0.0, work_h)).1);
                if let Some(r) = self.resize(scene, id, w, h) {
                    replies.push(r);
                    continue;
                }
            }
            let win = &self.windows[&id];
            scene.apply_all(frame_ops(win));
        }
        replies.extend(self.fit_heights(scene));
        replies
    }

    /// How tall title bars are now.
    pub fn title_bar(&self) -> f32 {
        self.title_bar
    }

    /// How tall a line of a title is now.
    pub fn title_line(&self) -> f32 {
        self.title_line
    }

    /// Window `window`'s title bar parts, which take its hover, pressed and active
    /// states: the bar and the title.
    pub fn title_parts(&self, window: u64) -> Option<[NodeId; 2]> {
        self.windows.get(&window).map(|w| [w.parts.bar, w.parts.title])
    }

    /// Window `window`'s surface: its frame's background (`.window`), whose
    /// `box-shadow` the frame casts, `:focus` while it's the active window.
    pub fn surface(&self, window: u64) -> Option<NodeId> {
        self.windows.get(&window).map(|w| w.parts.bg)
    }

    /// Window `window`'s app menu button.
    pub fn menu_button(&self, window: u64) -> Option<NodeId> {
        self.windows.get(&window).map(|w| w.parts.menu)
    }

    /// The id of the app that opened window `window`, if it has one.
    pub fn app_of_window(&self, window: u64) -> Option<String> {
        let w = self.windows.get(&window)?;
        match &w.owner {
            Sender::App { app, .. } => Some(app.clone()),
            _ => w.app.clone(),
        }
    }

    /// The items window `window`'s app put in its app menu (its content area's
    /// `app_menu`).
    pub fn menu_items(&self, scene: &Scene, window: u64) -> Vec<MenuItem> {
        let Some(w) = self.windows.get(&window) else { return Vec::new() };
        menu_prop(scene.node(w.content).and_then(|n| n.props.get(APP_MENU)))
    }

    /// The event telling window `window`'s app that `item` was chosen from its
    /// app menu.
    pub fn menu_chosen(&self, window: u64, item: &str) -> Option<Reply> {
        self.content_event(window, "menu", json!(item))
    }

    /// An event on window `window`'s content area.
    fn content_event(&self, window: u64, event: &str, value: Value) -> Option<Reply> {
        let w = self.windows.get(&window)?;
        let event = WindowEvent::Event { node: CONTENT, event: event.into(), value: Some(value) };
        Some(Reply { request: w.request, event })
    }

    /// The event telling an app to do `action`, which `node` (a content area, or
    /// a dialog) declares; for a held one, that it's to `begin` or `end` (`phase`).
    pub fn action_event(&self, node: NodeId, action: &Action, phase: Option<&str>) -> Option<Reply> {
        let mut value = json!({"id": action});
        if let Some(phase) = phase {
            value["phase"] = json!(phase);
        }
        match self.windows.iter().find(|(_, w)| w.content == node) {
            Some((&window, _)) => self.content_event(window, "action", value),
            None => self.event(node, "action", Some(value)),
        }
    }

    /// The window whose app menu button was just clicked, for the desktop to open
    /// the menu under it.
    pub fn take_app_menu(&mut self) -> Option<u64> {
        self.app_menu.take()
    }

    /// The scene id of the node window `window`'s app knows as `own` (1 is the
    /// content area).
    pub fn scene_node(&self, window: u64, own: NodeId) -> Option<NodeId> {
        let w = self.windows.get(&window)?;
        if own == CONTENT { Some(w.content) } else { w.ids.get(&own).copied() }
    }

    /// Window `window`'s content area, as a scene id.
    pub fn content_of(&self, window: u64) -> Option<NodeId> {
        self.windows.get(&window).map(|w| w.content)
    }

    /// The content area of window `window`, if `from` opened it.
    pub fn content_for(&self, window: u64, from: &Sender) -> Result<NodeId, String> {
        match self.windows.get(&window) {
            None => Err(format!("no window {window}")),
            Some(w) if &w.owner != from => Err(format!("window {window} belongs to another connection")),
            Some(w) => Ok(w.content),
        }
    }

    /// The content size of window `window`.
    pub fn size_of(&self, window: u64) -> Option<(u32, u32)> {
        self.windows.get(&window).map(|w| w.size)
    }

    /// Where to put a new `w` by `h` window: beside the last one, then on a new row
    /// below, and once the screen is full, cascading from the top left again. A real
    /// placement policy comes with the window manager in M5.
    fn place(&mut self, w: f32, h: f32, screen: (f32, f32)) -> (f32, f32) {
        let (mut x, mut y) = self.next_spot;
        // As far up as the top menu, if it would reach past the bottom.
        let highest = self.work.1;
        if x + w > screen.0 - MARGIN && x > MARGIN {
            (x, y) = (MARGIN, self.row_bottom + GAP);
        }
        if y + h > screen.1 - MARGIN && y > MARGIN {
            // Full: cascade, and start the rows over.
            let step = 32.0 * (self.next_window % 8) as f32;
            self.row_bottom = 0.0;
            self.next_spot = (MARGIN, MARGIN);
            return (
                (MARGIN + step).min((screen.0 - w).max(0.0)),
                (MARGIN + step).min((screen.1 - h).max(highest)),
            );
        }
        self.next_spot = (x + w + GAP, y);
        self.row_bottom = self.row_bottom.max(y + h);
        (x, y.min((screen.1 - h).max(highest)))
    }

    pub fn len(&self) -> usize {
        self.windows.len()
    }

    /// The open windows' ids, in no particular order.
    pub fn windows(&self) -> impl Iterator<Item = u64> + '_ {
        self.windows.keys().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.windows.is_empty()
    }

    /// Open a window for `owner`'s streamed request `request`, on a `screen`-sized
    /// desktop. Returns the first part of the answer.
    pub fn open(
        &mut self,
        scene: &mut Scene,
        owner: Sender,
        request: u64,
        params: &OpenWindowParams,
        screen: (f32, f32),
    ) -> Reply {
        let window = self.next_window;
        self.next_window += 1;
        let w = params.width.unwrap_or(DEFAULT_SIZE.0).clamp(80, 4096);
        let h = params.height.unwrap_or(DEFAULT_SIZE.1).clamp(40, 4096);
        let widget = params.widget && !params.floating;
        // Neither has a title bar; the parts are made, hidden, all the same.
        let floating = params.floating || widget;
        let (bar, title_line) =
            if floating { (0.0, self.title_line) } else { (self.title_bar, self.title_line) };
        // No taller than the screen under the top menu.
        let h = h.min(content_size(bar, (0.0, self.work.3)).1);
        // Where it goes is for its whole frame.
        let size = frame_size(bar, (w as f32, h as f32));
        let (x, y) = if widget {
            match (params.x, params.y) {
                (None, None) => {
                    // New ones step down and left from the last, so none hides another.
                    let n = 24 * (self.windows.values().filter(|w| w.widget).count() % 8) as i32;
                    let (x, y) = widget_spot(None, None, size, screen, self.work.1);
                    widget_spot(Some(x as i32 - n), Some(y as i32 + n), size, screen, self.work.1)
                }
                (x, y) => widget_spot(x, y, size, screen, self.work.1),
            }
        } else if floating {
            floating_spot(size.0, screen)
        } else {
            self.place(size.0, size.1, screen)
        };
        let [frame, bg, title_bar, line, title, close, max, min, menu, content, back] =
            std::array::from_fn(|_| self.alloc());
        let parts = Parts { bg, bar: title_bar, line, title, close, max, min, menu, back };
        let titlebar = titlebar_class(self.candy_cane);
        // Where each part goes and how big it is comes after, from `frame_ops`.
        let ops = [
            create(
                frame,
                NodeKind::Group,
                json!({"window": true, "x": x, "y": y, "clip": true, "title": params.title, "workspace": self.workspace,
                       "floating": (floating && !widget).then_some(true), "desktop_widget": widget.then_some(true),
                       "on_top": (params.on_top && !floating).then_some(true)}),
            ),
            // The frame's border, corners and shadows come from the system sheet
            // (`.window`, and `.window:focus` while it's the active window).
            create(
                bg,
                NodeKind::Rect,
                json!({"color": "$surface", "border_color": "$border", "class": "window"}),
            ),
            // The title bar, styled by the system sheet (`.titlebar`, with :hover,
            // :pressed, and :focus while it's the active window), whose radius
            // rounds its top corners only, and a line under it.
            create(
                title_bar,
                NodeKind::Rect,
                json!({"x": FRAME_BORDER, "y": FRAME_BORDER, "class": titlebar, "_square_bottom": true, "hidden": floating}),
            ),
            create(
                line,
                NodeKind::Rect,
                json!({"x": FRAME_BORDER, "h": 1, "class": "titlebar-line", "hidden": floating}),
            ),
            // Behind the title: a backing that keeps it readable over candy-cane
            // stripes, hidden otherwise, and sized to the title once it's measured.
            create(
                back,
                NodeKind::Rect,
                json!({"class": "candy-title-back", "hidden": floating || !self.candy_cane}),
            ),
            // Its font, and so the title bar's height, from the sheet (`.window-title`).
            create(
                title,
                NodeKind::Text,
                json!({"text": params.title, "class": "window-title", "hidden": floating}),
            ),
            // Its buttons: all `.titlebar-button`, and each its own class as well.
            create(
                close,
                NodeKind::Button,
                json!({"icon": "x", "class": "titlebar-button close-button", "hidden": floating}),
            ),
            create(
                max,
                NodeKind::Button,
                json!({"icon": "square", "class": "titlebar-button max-button", "hidden": floating}),
            ),
            create(
                min,
                NodeKind::Button,
                json!({"icon": "minus", "class": "titlebar-button min-button", "hidden": floating}),
            ),
            create(
                menu,
                NodeKind::Button,
                json!({"icon": "menu", "class": "titlebar-button menu-button", "hidden": floating}),
            ),
            create(content, NodeKind::Group, json!({"clip": true})),
            insert(frame, bg),
            insert(frame, title_bar),
            insert(frame, line),
            insert(frame, back),
            insert(frame, title),
            insert(frame, close),
            insert(frame, max),
            insert(frame, min),
            insert(frame, menu),
            insert(frame, content),
            insert(ROOT, frame),
        ];
        scene.apply_all(ops);
        self.targets.insert(close, Target::Close(window));
        self.targets.insert(max, Target::Max(window));
        self.targets.insert(min, Target::Min(window));
        self.targets.insert(menu, Target::Menu(window));
        let win = Window {
            owner,
            request,
            app: params.app.clone(),
            frame,
            content,
            parts,
            bar,
            line: title_line,
            title_width: None,
            size: (w, h),
            restore: None,
            untiled: None,
            unfilled: None,
            ids: HashMap::new(),
            floating: floating && !widget,
            widget,
            kept: None,
        };
        scene.apply_all(frame_ops(&win));
        self.windows.insert(window, win);
        self.by_request.insert(request, window);
        Reply {
            request,
            event: WindowEvent::Opened { window, width: w, height: h, style_errors: Vec::new() },
        }
    }

    /// Apply `commit` from `from`. Nothing is applied unless every op is valid.
    /// Returns the scene ids of the nodes to load: those it created, and images
    /// given another blob (a card turned face up), whose new picture is fetched;
    /// and the mistakes in the sheets it gave nodes, each left out as in a browser.
    pub fn commit(
        &mut self,
        scene: &mut Scene,
        from: &Sender,
        commit: Commit,
    ) -> Result<(Vec<NodeId>, Vec<NodeStyleErrors>), String> {
        let Some(w) = self.windows.get(&commit.window) else {
            return Err(format!("no window {}", commit.window));
        };
        if &w.owner != from {
            return Err(format!("window {} belongs to another connection", commit.window));
        }
        let content = w.content;
        let mut title = None;
        let mut ops = Vec::with_capacity(commit.ops.len());
        let mut listens = Vec::new();
        let mut asked = Vec::new();
        let mut result = Ok(());
        let mut created = Vec::new();
        let mut styled: Vec<(NodeId, Option<String>)> = Vec::new();
        for op in commit.ops {
            match self.translate(commit.window, op) {
                Ok(Translated::Op(mut op)) => {
                    // The window's title is its frame's, not the content area's.
                    if let SceneOp::Set { id, props } = &mut op
                        && *id == content
                    {
                        title = props.remove(TITLE).or(title);
                    }
                    // Path data is parsed now, so bad data is refused with why.
                    let path_data = match &op {
                        SceneOp::Create { kind: NodeKind::Path, props, .. } => props.get("d"),
                        SceneOp::Set { id, props }
                            if scene.node(*id).map(|n| n.kind) == Some(NodeKind::Path) =>
                        {
                            props.get("d")
                        }
                        _ => None,
                    };
                    if let Some(d) = path_data.filter(|d| !d.is_null()) {
                        let checked = d
                            .as_str()
                            .ok_or_else(|| "a path's d is a string of SVG path data".to_owned())
                            .and_then(|d| crate::paths::inline(d).map(|_| ()));
                        if let Err(e) = checked {
                            result = Err(format!("path: {e}"));
                            break;
                        }
                    }
                    // And a gradient it's filled or stroked with.
                    let paints = match &op {
                        SceneOp::Create { kind: NodeKind::Path, props, .. } => Some(props),
                        SceneOp::Set { id, props }
                            if scene.node(*id).map(|n| n.kind) == Some(NodeKind::Path) =>
                        {
                            Some(props)
                        }
                        _ => None,
                    };
                    let bad = ["fill", "stroke"].into_iter().find_map(|k| {
                        let e = crate::css_gradient::prop(paints?.get(k)?.as_str()?).err()?;
                        Some(format!("path: {k}: {e}"))
                    });
                    if let Some(e) = bad {
                        result = Err(e);
                        break;
                    }
                    // And a group's effects.
                    let effects = match &op {
                        SceneOp::Create { kind: NodeKind::Group, props, .. } => Some(props),
                        SceneOp::Set { id, props }
                            if scene.node(*id).map(|n| n.kind) == Some(NodeKind::Group) =>
                        {
                            Some(props)
                        }
                        _ => None,
                    };
                    if let Some(Err(e)) = effects.map(crate::groups::check) {
                        result = Err(e);
                        break;
                    }
                    // A text area's document is the desktop's to keep, and changed a
                    // part at a time.
                    if let SceneOp::Create { id, props, .. } | SceneOp::Set { id, props } = &mut op {
                        if let Some(v) = props.remove("rich").filter(|v| !v.is_null()) {
                            asked.push((*id, Asked::Rich(v)));
                        }
                        if let Some(v) = props.remove("typing") {
                            asked.push((*id, Asked::Typing(v)));
                        }
                    }
                    // A node's own sheet is kept with the scene's, not in its props.
                    if let SceneOp::Create { id, props, .. } | SceneOp::Set { id, props } = &mut op
                        && let Some(v) = props.remove("style")
                    {
                        match v {
                            Value::String(css) => styled.push((*id, Some(css))),
                            Value::Null => styled.push((*id, None)),
                            _ => {
                                result = Err("a node's style is a style sheet's text".to_owned());
                                break;
                            }
                        }
                    }
                    match &mut op {
                        SceneOp::Create { id, kind, props } => {
                            created.push(*id);
                            if *kind == NodeKind::Html
                                && let Some(v) = props.remove("find")
                            {
                                asked.push((*id, find_asked(&v)));
                            }
                        }
                        SceneOp::Set { id, props } => {
                            let kind = scene.node(*id).map(|n| n.kind);
                            let fetches = match kind {
                                Some(NodeKind::Image | NodeKind::Path) => props.contains_key("blob"),
                                Some(NodeKind::Shader) => {
                                    props.contains_key("blob") || props.contains_key("backdrop")
                                }
                                Some(NodeKind::Html) => {
                                    props.contains_key("images") || props.contains_key("docFrom")
                                }
                                _ => false,
                            };
                            if fetches && !created.contains(id) {
                                created.push(*id);
                            }
                            if props.contains_key("_selected") {
                                self.forget_old_selections(*id);
                            }
                            for held in ["_value", "_selected", "_view", "_points"] {
                                if let Some(v) = props.get(held).cloned()
                                    && self.is_echo(*id, &v)
                                {
                                    props.remove(held);
                                }
                            }
                            // A password the app put in a field, or cleared, is hidden:
                            // the button showed the one typed there before.
                            if props.contains_key("_value") {
                                props.insert("_shown".into(), Value::Null);
                            }
                            // A selection the app chose puts the keyboard on its
                            // first row, so the arrows go on from there (a tree
                            // moving to a row's parent on Left, say).
                            // It's also scrolled into view, once laid out, unless the
                            // app asked for a row to scroll to itself.
                            if let Some(v) = props.get("_selected") {
                                let first = selection::ranges_from(Some(v)).first().map(|r| r.0);
                                props.insert("_cursor_row".into(), json!(first));
                                props.insert("_anchor_row".into(), json!(first));
                                if let Some(row) = first
                                    && !props.contains_key("_scroll_row")
                                {
                                    props.insert("_reveal_row".into(), json!(row));
                                }
                            }
                            if let Some(v) = props.remove("selection") {
                                let at = |i: usize| v.get(i).and_then(Value::as_u64).map(|n| n as usize);
                                match (at(0), at(1)) {
                                    (Some(a), Some(c)) => asked.push((*id, Asked::Select(a, c))),
                                    _ => {
                                        result = Err("selection is [anchor, caret]".to_owned());
                                        break;
                                    }
                                }
                            }
                            if kind == Some(NodeKind::Html)
                                && let Some(v) = props.remove("find")
                            {
                                asked.push((*id, find_asked(&v)));
                            }
                            if kind == Some(NodeKind::Canvas)
                                && let Some(v) = props.remove("reveal")
                            {
                                asked.push((*id, Asked::Reveal(v)));
                            }
                            if props.remove("focus") == Some(Value::Bool(true)) {
                                asked.push((*id, Asked::Focus));
                            }
                            if let Some(v) = props.remove("undo_group") {
                                let sets: Option<Vec<i64>> =
                                    v.as_array().and_then(|a| a.iter().map(Value::as_i64).collect());
                                match sets {
                                    Some(sets) => asked.push((*id, Asked::Undoable(sets))),
                                    None => {
                                        result = Err("undo_group is a list of change sets".to_owned());
                                        break;
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                    ops.push(op)
                }
                Ok(Translated::Listen(global, app_id, events)) => listens.push((global, app_id, events)),
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if result.is_ok() && styled.iter().any(|(_, css)| css.is_some()) {
            result = self.room_for_styles(scene, commit.window, &styled);
        }
        let mut mistakes = Vec::new();
        if result.is_ok() {
            scene.apply_all(ops);
            if let Some(title) = title {
                self.retitle(scene, commit.window, title);
            }
            mistakes = self.style_nodes(scene, commit.window, styled);
            let w = &self.windows[&commit.window];
            for (&app_id, &global) in &w.ids {
                self.owners.insert(global, (commit.window, app_id));
            }
            for (global, app_id, events) in listens {
                if events.iter().any(|e| e == "click") {
                    self.targets.insert(global, Target::Node(commit.window, app_id));
                } else {
                    self.targets.remove(&global);
                }
                if events.iter().any(|e| e == "select") {
                    self.selects.insert(global);
                } else {
                    self.selects.remove(&global);
                }
                if events.iter().any(|e| e == "key") {
                    self.keys.insert(global);
                } else {
                    self.keys.remove(&global);
                }
                if events.iter().any(|e| e == "state") {
                    self.states.insert(global);
                } else {
                    self.states.remove(&global);
                }
                if events.iter().any(|e| e == "track") {
                    self.tracks.insert(global);
                } else {
                    self.tracks.remove(&global);
                }
                if events.iter().any(|e| e == "secondary") {
                    self.secondaries.insert(global);
                } else {
                    self.secondaries.remove(&global);
                }
                if events.iter().any(|e| e == "hover") {
                    self.hovers.insert(global);
                } else {
                    self.hovers.remove(&global);
                }
                let clips: Vec<String> =
                    events.iter().filter(|e| CLIP_EVENTS.contains(&e.as_str())).cloned().collect();
                if clips.is_empty() {
                    self.clips.remove(&global);
                } else {
                    self.clips.insert(global, clips);
                }
            }
            self.asked.extend(asked);
        }
        // Forget ids whose nodes are gone: destroyed, or allocated by a commit that
        // was refused.
        self.prune(scene, commit.window);
        result.map(|()| (created, mistakes))
    }

    /// Call window `window` `title` from now on: in its title bar, and wherever
    /// windows are listed.
    fn retitle(&mut self, scene: &mut Scene, window: u64, title: Value) {
        let Some(win) = self.windows.get_mut(&window) else { return };
        // Measured again when it's next drawn, for its backing.
        win.title_width = None;
        self.retitled = true;
        scene.apply_all([
            set(win.frame, json!({ "title": title })),
            set(win.parts.title, json!({ "text": title })),
        ]);
    }

    /// Whether a window was retitled since this was last asked.
    pub fn take_retitled(&mut self) -> bool {
        std::mem::take(&mut self.retitled)
    }

    /// Refuse a commit giving nodes sheets if that would leave window `window` with
    /// more than [`MAX_NODE_STYLES`].
    fn room_for_styles(
        &self,
        scene: &Scene,
        window: u64,
        styled: &[(NodeId, Option<String>)],
    ) -> Result<(), String> {
        let mut with: HashSet<NodeId> =
            self.windows[&window].ids.values().copied().filter(|&id| scene.has_node_style(id)).collect();
        for (id, css) in styled {
            match css {
                Some(_) => with.insert(*id),
                None => with.remove(id),
            };
        }
        if with.len() > MAX_NODE_STYLES {
            return Err(format!("a window holds at most {MAX_NODE_STYLES} nodes with a style of their own"));
        }
        Ok(())
    }

    /// Give nodes of window `window` their own sheets (or take them away), and
    /// return the mistakes in each, by the app's id for the node.
    fn style_nodes(
        &self,
        scene: &mut Scene,
        window: u64,
        styled: Vec<(NodeId, Option<String>)>,
    ) -> Vec<NodeStyleErrors> {
        let mut out = Vec::new();
        for (id, css) in styled {
            // Destroyed by a later op of the same commit.
            if scene.node(id).is_none() {
                continue;
            }
            let Some(css) = css else {
                scene.set_node_style(id, None);
                continue;
            };
            let parsed = crate::style::Sheet::parse(&css);
            let app_id = self.windows[&window].ids.iter().find(|(_, g)| **g == id).map(|(a, _)| *a);
            if let Some(node) = app_id
                && !parsed.errors.is_empty()
            {
                out.push(NodeStyleErrors { node, errors: parsed.errors.iter().map(Into::into).collect() });
            }
            scene.set_node_style(id, Some(std::sync::Arc::new(parsed.sheet)));
        }
        out
    }

    fn translate(&mut self, window: u64, op: SceneOp) -> Result<Translated, String> {
        let next = &mut self.next_node;
        let w = self.windows.get_mut(&window).expect("caller checked");
        let lookup = |w: &Window, id: NodeId| -> Result<NodeId, String> {
            match id {
                CONTENT => Ok(w.content),
                _ => w.ids.get(&id).copied().ok_or_else(|| format!("no node {id} in this window")),
            }
        };
        // Only `insert` and `remove` may name the content area, as the parent, and
        // `set` its title, app menu and actions (see `content_props`).
        let own = |w: &Window, id: NodeId| -> Result<NodeId, String> {
            if id <= CONTENT {
                return Err(format!("node {id} is the window's; use ids above {CONTENT}"));
            }
            lookup(w, id)
        };
        Ok(Translated::Op(match op {
            SceneOp::Create { id, kind, props } => {
                if id <= CONTENT {
                    return Err(format!("node {id} is the window's; create ids above {CONTENT}"));
                }
                let global = match w.ids.get(&id) {
                    Some(&g) => g,
                    None => {
                        if w.ids.len() >= MAX_WINDOW_NODES {
                            return Err(format!("a window holds at most {MAX_WINDOW_NODES} nodes"));
                        }
                        let g = *next;
                        *next += 1;
                        w.ids.insert(id, g);
                        g
                    }
                };
                check_actions(&props)?;
                SceneOp::Create { id: global, kind, props: app_props(props) }
            }
            SceneOp::Set { id: CONTENT, props } => {
                SceneOp::Set { id: w.content, props: content_props(props)? }
            }
            SceneOp::Set { id, props } => {
                check_actions(&props)?;
                // An app setting a widget's value replaces what the user typed there.
                let mut p = app_props(props);
                if let Some(v) = p.get("value").cloned() {
                    p.insert("_value".into(), v);
                }
                // So does setting a list's selected rows, or a canvas's selected
                // objects, replace the user's selection, and new columns any widths dragged since.
                if let Some(v) = p.get("selected").cloned() {
                    p.insert("_selected".into(), v);
                }
                // And what a canvas shows the points of.
                if let Some(v) = p.get("points").cloned() {
                    p.insert("_points".into(), v);
                }
                // And its view the pan and zoom since.
                if let Some(v) = p.get("view").cloned() {
                    p.insert("_view".into(), v);
                }
                // A list scrolled to a row, once each time it's asked (so not a
                // prop that stays): done at the next layout, when the list has
                // its size.
                if let Some(v) = p.remove("scroll_to_row") {
                    p.insert("_scroll_row".into(), v);
                }
                // The same for a scroll view, to a point down its content.
                if let Some(v) = p.remove("scroll_to_y") {
                    p.insert("_scroll_y".into(), v);
                }
                // And to stay on what shows as content is added above it.
                if let Some(v) = p.remove("scroll_hold") {
                    p.insert("_scroll_hold".into(), v);
                }
                if p.contains_key("columns") {
                    p.insert("_widths".into(), Value::Null);
                }
                SceneOp::Set { id: own(w, id)?, props: p }
            }
            SceneOp::Insert { parent, child, index } => {
                SceneOp::Insert { parent: lookup(w, parent)?, child: own(w, child)?, index }
            }
            SceneOp::Remove { parent, child } => {
                SceneOp::Remove { parent: lookup(w, parent)?, child: own(w, child)? }
            }
            SceneOp::Destroy { id } => SceneOp::Destroy { id: own(w, id)? },
            SceneOp::Listen { id, events } => return Ok(Translated::Listen(own(w, id)?, id, events)),
        }))
    }

    fn prune(&mut self, scene: &Scene, window: u64) {
        let Some(w) = self.windows.get_mut(&window) else { return };
        w.ids.retain(|_, g| scene.node(*g).is_some());
        self.targets.retain(|g, _| scene.node(*g).is_some());
        self.owners.retain(|g, _| scene.node(*g).is_some());
        self.reported.retain(|g, _| scene.node(*g).is_some());
        self.selects.retain(|g| scene.node(*g).is_some());
        self.keys.retain(|g| scene.node(*g).is_some());
        self.states.retain(|g| scene.node(*g).is_some());
        self.tracks.retain(|g| scene.node(*g).is_some());
        self.secondaries.retain(|g| scene.node(*g).is_some());
        self.hovers.retain(|g| scene.node(*g).is_some());
        self.clips.retain(|g, _| scene.node(*g).is_some());
    }

    /// Whether `node`'s app listens for its `key` events.
    pub fn listens_for_key(&self, node: NodeId) -> bool {
        self.keys.contains(&node)
    }

    /// Whether `node`'s app listens for its clicks.
    pub fn listens_for_click(&self, node: NodeId) -> bool {
        matches!(self.targets.get(&node), Some(Target::Node(..)))
    }

    /// Whether `node`'s app listens for its `select` events.
    pub fn listens_for_select(&self, node: NodeId) -> bool {
        self.selects.contains(&node)
    }

    /// Whether `node`'s app listens for clipboard event `event` (`copy`, `cut`
    /// or `paste`) on it.
    pub fn listens_for_clip(&self, node: NodeId, event: &str) -> bool {
        self.clips.get(&node).is_some_and(|e| e.iter().any(|e| e == event))
    }

    /// Whether `node`'s app listens for its `state` events (an image's).
    pub fn listens_for_state(&self, node: NodeId) -> bool {
        self.states.contains(&node)
    }

    /// Whether `node`'s app listens for its `secondary` events.
    pub fn listens_for_secondary(&self, node: NodeId) -> bool {
        self.secondaries.contains(&node)
    }

    /// Whether `node`'s app listens for its `hover` events.
    pub fn listens_for_hover(&self, node: NodeId) -> bool {
        self.hovers.contains(&node)
    }

    /// What apps asked of their widgets since this was last called, in order.
    pub fn take_asked(&mut self) -> Vec<(NodeId, Asked)> {
        std::mem::take(&mut self.asked)
    }

    /// The app's request `request` ended (cancelled, answered, or its connection
    /// closed): remove its window. Returns whether there was one.
    pub fn close_request(&mut self, scene: &mut Scene, request: u64) -> bool {
        let Some(window) = self.by_request.remove(&request) else { return false };
        let w = self.windows.remove(&window).expect("indexes agree");
        scene.apply(SceneOp::Destroy { id: w.frame });
        self.targets.retain(|g, _| scene.node(*g).is_some());
        self.owners.retain(|g, _| scene.node(*g).is_some());
        self.selects.retain(|g| scene.node(*g).is_some());
        self.keys.retain(|g| scene.node(*g).is_some());
        self.states.retain(|g| scene.node(*g).is_some());
        self.tracks.retain(|g| scene.node(*g).is_some());
        self.secondaries.retain(|g| scene.node(*g).is_some());
        self.hovers.retain(|g| scene.node(*g).is_some());
        self.clips.retain(|g, _| scene.node(*g).is_some());
        if self.pressed.is_some_and(|p| scene.node(p).is_none()) {
            self.pressed = None;
        }
        true
    }

    /// The pointer went down at (`x`, `y`) in root child `window` (the topmost
    /// window there). Returns true if it landed on a node that takes presses, which
    /// is then shown pressed until the pointer comes up.
    pub fn press(&mut self, scene: &mut Scene, window: NodeId, x: f32, y: f32) -> bool {
        self.press_where(scene, window, x, y, |_| true)
    }

    /// Like [`Apps::press`], but only on nodes `allow` accepts (an open dialog
    /// blocks the rest of its window).
    pub fn press_where(
        &mut self,
        scene: &mut Scene,
        window: NodeId,
        x: f32,
        y: f32,
        allow: impl Fn(NodeId) -> bool,
    ) -> bool {
        let Some(node) = scene.hit(window, x, y, |id| self.targets.contains_key(&id) && allow(id)) else {
            return false;
        };
        self.pressed = Some(node);
        scene.apply(SceneOp::Set { id: node, props: props(json!({"pressed": true})) });
        true
    }

    /// The node that hears a press at (`x`, `y`) in `window` as a `track`: the
    /// topmost that listens for those, unless one that clicks is over it.
    pub fn track_at(
        &self,
        scene: &Scene,
        window: NodeId,
        x: f32,
        y: f32,
        allow: impl Fn(NodeId) -> bool,
    ) -> Option<NodeId> {
        scene
            .hit(window, x, y, |id| {
                let typed_in = || {
                    scene.node(id).is_some_and(|n| matches!(n.kind, NodeKind::TextField | NodeKind::TextArea))
                };
                (self.tracks.contains(&id) || self.targets.contains_key(&id) || typed_in()) && allow(id)
            })
            .filter(|n| self.tracks.contains(n))
    }

    /// Whether scene node `node` is one of an app's own.
    pub fn owns(&self, node: NodeId) -> bool {
        self.owners.contains_key(&node)
    }

    /// The window scene node `node` is in and the app's own id for it.
    pub fn app_node(&self, node: NodeId) -> Option<(u64, NodeId)> {
        self.owners.get(&node).copied()
    }

    /// The window whose minimize button was just clicked, for the desktop to
    /// minimize.
    pub fn take_minimize(&mut self) -> Option<u64> {
        self.minimize.take()
    }

    /// The window whose maximize button was just clicked, for the desktop to
    /// maximize or put back.
    pub fn take_maximize(&mut self) -> Option<u64> {
        self.maximize.take()
    }

    /// The frame of the window app request `request` opened, if it's open.
    pub fn frame_of_request(&self, request: u64) -> Option<NodeId> {
        self.by_request.get(&request).and_then(|w| self.windows.get(w)).map(|w| w.frame)
    }

    /// The window whose close button was just clicked, for the desktop to ask its app.
    pub fn take_close(&mut self) -> Option<u64> {
        self.close.take()
    }

    /// Ask window `window`'s app to close it, or to quit.
    pub fn close_event(&self, window: u64, quit: bool) -> Option<Reply> {
        let w = self.windows.get(&window)?;
        Some(Reply { request: w.request, event: WindowEvent::Close { quit } })
    }

    /// The request that opened window `window`.
    pub fn request_of(&self, window: u64) -> Option<u64> {
        self.windows.get(&window).map(|w| w.request)
    }

    /// Whether `from` opened window `window`.
    pub fn owned_by(&self, window: u64, from: &Sender) -> bool {
        self.windows.get(&window).is_some_and(|w| &w.owner == from)
    }

    /// What window `window` keeps.
    pub fn kept(&self, window: u64) -> Option<String> {
        self.windows.get(&window)?.kept.clone()
    }

    /// Keep `state` with `window`, for after a restart.
    pub fn keep(&mut self, window: u64, state: Option<String>) {
        if let Some(w) = self.windows.get_mut(&window) {
            w.kept = state;
        }
    }

    /// The app session runs that opened window `window`: None for a tool's, or
    /// an app's run by hand, whatever it says it is.
    pub fn session_app(&self, window: u64) -> Option<String> {
        match &self.windows.get(&window)?.owner {
            Sender::App { app, .. } => Some(app.clone()),
            _ => None,
        }
    }

    /// Every window of the app that opened `window`, that one included.
    pub fn windows_with(&self, window: u64) -> Vec<u64> {
        let Some(of) = self.windows.get(&window).map(|w| &w.owner) else { return Vec::new() };
        self.windows.iter().filter(|(_, w)| &w.owner == of).map(|(id, _)| *id).collect()
    }

    /// Tell window `window`'s app it's hidden (minimized) or shown again.
    pub fn visibility(&self, window: u64, shown: bool) -> Option<Reply> {
        let w = self.windows.get(&window)?;
        let event = if shown { WindowEvent::Shown } else { WindowEvent::Hidden };
        Some(Reply { request: w.request, event })
    }

    /// Window `window`'s close, maximize, minimize and app menu buttons.
    pub fn frame_buttons(&self, window: u64) -> Vec<NodeId> {
        self.windows
            .get(&window)
            .map(|w| vec![w.parts.close, w.parts.max, w.parts.min, w.parts.menu])
            .unwrap_or_default()
    }

    /// Whether `node` is one of a window's frame buttons.
    pub fn is_frame_button(&self, node: NodeId) -> bool {
        matches!(
            self.targets.get(&node),
            Some(Target::Close(_) | Target::Max(_) | Target::Min(_) | Target::Menu(_))
        )
    }

    /// A click on `node` from the keyboard: the app's event if it listens for clicks.
    pub fn click(&self, node: NodeId) -> Option<Reply> {
        match self.targets.get(&node)? {
            Target::Node(..) => self.event(node, "click", None),
            _ => None,
        }
    }

    /// Let go of a held press without a click: something else took the pointer
    /// (dragging the row the button is in).
    pub fn cancel_press(&mut self, scene: &mut Scene) {
        if let Some(node) = self.pressed.take()
            && scene.node(node).is_some()
        {
            scene.apply(SceneOp::Set { id: node, props: props(json!({"pressed": false})) });
        }
    }

    /// Whether a press is being held on one of the windows' nodes.
    pub fn pressing(&self) -> bool {
        self.pressed.is_some()
    }

    /// The pointer came up at (`x`, `y`). If it's still over the node it went down
    /// on, that's a click: returns the event for the app. The event's value says
    /// which of `held` were (`{mod: true}`), so a click can do more (open a
    /// document in a new window): `mod` is Mod or Sys, and the others are
    /// [`protocol::keymap::PointerMods`].
    pub fn release(&mut self, scene: &mut Scene, x: f32, y: f32, held: &[&str]) -> Option<Reply> {
        let node = self.pressed.take()?;
        scene.apply(SceneOp::Set { id: node, props: props(json!({"pressed": false})) });
        let target = *self.targets.get(&node)?;
        let window = match target {
            Target::Node(w, _) | Target::Close(w) | Target::Max(w) | Target::Min(w) | Target::Menu(w) => w,
        };
        let w = self.windows.get(&window)?;
        // Dragged off before letting go: no click.
        scene.hit(w.frame, x, y, |id| id == node)?;
        let event = match target {
            Target::Node(_, app_id) => {
                let held = held.iter().map(|&name| (name.to_owned(), Value::Bool(true)));
                let value = Some(held.collect::<Props>()).filter(|v| !v.is_empty()).map(Value::Object);
                WindowEvent::Event { node: app_id, event: "click".into(), value }
            }
            Target::Close(window) => {
                self.close = Some(window);
                return None;
            }
            Target::Max(window) => {
                self.maximize = Some(window);
                return None;
            }
            Target::Min(window) => {
                self.minimize = Some(window);
                return None;
            }
            Target::Menu(window) => {
                self.app_menu = Some(window);
                return None;
            }
        };
        Some(Reply { request: w.request, event })
    }

    /// A new scene node for a picture of node `of`, seen as the same app's (so it
    /// may show what that one does). The app never hears of it.
    pub fn stand_in(&mut self, of: NodeId) -> NodeId {
        let id = self.alloc();
        if let Some(&owner) = self.owners.get(&of) {
            self.owners.insert(id, owner);
        }
        id
    }

    fn alloc(&mut self) -> NodeId {
        let id = self.next_node;
        self.next_node += 1;
        id
    }
}

enum Translated {
    Op(SceneOp),
    /// A scene node, the app's id for it, and the events it listens for.
    Listen(NodeId, NodeId, Vec<String>),
}

/// An app's props, minus the ones only the compositor may set: `window`,
/// `workspace`, `pressed`, and everything starting with `_` (widget state).
fn app_props(mut p: Props) -> Props {
    p.retain(|k, _| !matches!(k.as_str(), "window" | "workspace" | "pressed") && !k.starts_with('_'));
    p
}

/// The ops that put window `win`'s frame parts where its size and title bar
/// height say, and size its frame and content area.
fn frame_ops(win: &Window) -> Vec<SceneOp> {
    let (w, h) = (win.size.0 as f32, win.size.1 as f32);
    let (fw, fh) = win.frame_size();
    let bar = win.bar;
    let content = json!({"x": FRAME_BORDER, "y": content_top(bar), "w": w, "h": h});
    if win.chromeless() {
        // No title bar: the frame is its border around the content.
        return vec![
            set(win.frame, json!({"w": fw, "h": fh, "title_height": 0})),
            set(win.parts.bg, json!({"w": fw, "h": fh})),
            set(win.content, content),
        ];
    }
    let l = BarLayout::new(bar, win.line, fw);
    let p = &win.parts;
    let (tx, ty, tw, th) = l.title;
    let b = l.button;
    // Each button's icon, sized to the button (13 in a 24px one; the square, 11).
    let button = |x: f32, icon_size: f32| json!({"x": x, "y": l.button_y, "w": b, "h": b, "size": (b * icon_size / 24.0).round()});
    vec![
        set(win.frame, json!({"w": fw, "h": fh, "title_height": bar})),
        // Its corners no rounder than the title bar is tall: the app's content, under
        // it, isn't rounded.
        set(p.bg, json!({"w": fw, "h": fh, "_max_radius": bar})),
        set(p.bar, json!({"w": w, "h": bar - FRAME_BORDER})),
        set(p.line, json!({"y": bar - 1.0, "w": w})),
        set(
            p.back,
            json!({"x": tx - BACK_PAD.0, "y": ty - BACK_PAD.1, "w": back_width(win.title_width.unwrap_or(0.0), tw),
                   "h": th + 2.0 * BACK_PAD.1}),
        ),
        set(p.title, json!({"x": tx, "y": ty, "w": tw, "h": th})),
        set(p.close, button(l.close_x, 13.0)),
        set(p.max, button(l.max_x, 11.0)),
        set(p.min, button(l.min_x, 13.0)),
        set(p.menu, button(l.menu_x, 13.0)),
        set(win.content, content),
    ]
}

/// The props an app sets on its content area: only its app menu, a list of
/// labels and actions, and the actions it does (or null for none).
fn content_props(p: Props) -> Result<Props, String> {
    for (k, v) in &p {
        match k.as_str() {
            ACTIONS => {}
            TITLE if v.is_string() => {}
            TITLE => return Err(format!("{TITLE} is a string")),
            APP_MENU => {
                let items = v.as_array().is_some_and(|a| {
                    a.len() <= MAX_MENU_ITEMS && a.iter().all(|i| MenuItem::deserialize(i).is_ok())
                });
                if !(v.is_null() || items) {
                    return Err(format!(
                        "{APP_MENU} is a list of at most {MAX_MENU_ITEMS} labels and {{\"action\": id}} items"
                    ));
                }
            }
            _ => {
                return Err(format!(
                    "node {CONTENT} is the window's; only {TITLE}, {APP_MENU} and {ACTIONS} can be set on it"
                ));
            }
        }
    }
    check_actions(&p)?;
    Ok(p)
}

/// Whether a node's `actions`, if it has any, are ones an app may do.
fn check_actions(p: &Props) -> Result<(), String> {
    let Some(v) = p.get(ACTIONS).filter(|v| !v.is_null()) else { return Ok(()) };
    let actions = Vec::<AppAction>::deserialize(v).map_err(|e| format!("{ACTIONS}: {e}"))?;
    if actions.len() > MAX_ACTIONS {
        return Err(format!("{ACTIONS} is a list of at most {MAX_ACTIONS}"));
    }
    if let Some(a) = actions.iter().find(|a| a.held && !matches!(a.id, Action::App(_))) {
        return Err(format!("{ACTIONS}: {} can't be held: only an app's own actions can", a.id));
    }
    match actions.iter().find(|a| !a.id.kind().is_apps()) {
        Some(a) => Err(format!("{ACTIONS}: {} is the system's, not an app's to do", a.id)),
        None => Ok(()),
    }
}

/// Where a desktop widget `size` big goes: at (`x`, `y`) if given, kept on a
/// `screen`-sized desktop below `top` (the top bar), so one placed on a larger
/// display comes back where it can be seen; or else near the top right.
fn widget_spot(x: Option<i32>, y: Option<i32>, size: (f32, f32), screen: (f32, f32), top: f32) -> (f32, f32) {
    let x = x.map_or(screen.0 - size.0 - MARGIN, |x| x as f32);
    let y = y.map_or(top + MARGIN / 2.0, |y| y as f32);
    (x.min(screen.0 - size.0).max(0.0).round(), y.min(screen.1 - size.1).max(top).round())
}

/// A floating window `w` wide: centred across the screen, a fifth of the way down.
fn floating_spot(w: f32, screen: (f32, f32)) -> (f32, f32) {
    (((screen.0 - w) / 2.0).max(0.0).round(), (screen.1 / 5.0).round())
}

fn set(id: NodeId, v: Value) -> SceneOp {
    SceneOp::Set { id, props: props(v) }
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

/// What an html node's `find` asks: `{"text": ..., "at": n}`, or `null` to stop.
fn find_asked(v: &Value) -> Asked {
    let text = v.get("text").and_then(Value::as_str).unwrap_or("");
    // Long enough for any phrase; past that it's not a search.
    let text: String = text.chars().take(200).collect();
    let at = v.get("at").and_then(Value::as_u64).unwrap_or(0) as usize;
    Asked::Find { text, at }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(conn: u64) -> Sender {
        Sender::App { app: "org.example.counter".into(), conn }
    }

    fn open(apps: &mut Apps, scene: &mut Scene, owner: Sender, request: u64) -> u64 {
        let params = OpenWindowParams {
            title: "Counter".into(),
            width: Some(300),
            height: Some(200),
            style: None,
            app: None,
            floating: false,
            widget: false,
            on_top: false,
            x: None,
            y: None,
        };
        match apps.open(scene, owner, request, &params, (1280.0, 800.0)).event {
            WindowEvent::Opened { window, width, height, .. } => {
                assert_eq!((width, height), (300, 200));
                window
            }
            other => panic!("{other:?}"),
        }
    }

    fn ops(v: Value) -> Vec<SceneOp> {
        serde_json::from_value(v).unwrap()
    }

    /// The counter app's first commit: a column with a label and a button.
    fn counter_ui() -> Vec<SceneOp> {
        ops(json!([
            {"op": "create", "id": 2, "type": "vstack", "props": {"padding": 16, "gap": 12}},
            {"op": "create", "id": 3, "type": "label", "props": {"text": "Count: 0", "size": 20}},
            {"op": "create", "id": 4, "type": "button", "props": {"label": "Add one"}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0},
            {"op": "insert", "parent": 2, "child": 3, "index": 0},
            {"op": "insert", "parent": 2, "child": 4, "index": 1},
            {"op": "listen", "id": 4, "events": ["click"]}
        ]))
    }

    /// Lay out the scene, as the desktop does before drawing or hit-testing.
    fn lay(scene: &mut Scene) {
        crate::layout::Layout::new(crate::fonts::ui_only()).run(scene);
    }

    fn text_of(scene: &Scene, apps: &Apps, window: u64, id: NodeId) -> String {
        let g = apps.windows[&window].ids[&id];
        scene.node(g).unwrap().props["text"].as_str().unwrap().to_owned()
    }

    /// Where a node is drawn, from the draw list's text items.
    fn find_button(scene: &Scene, apps: &Apps, window: u64, id: NodeId) -> (f32, f32) {
        let g = apps.windows[&window].ids[&id];
        let list = scene.draw_list();
        let t = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node == g).unwrap();
        (t.rect.x + t.rect.w / 2.0, t.rect.y + t.rect.h / 2.0)
    }

    #[test]
    fn an_app_builds_its_window_and_hears_clicks() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let w = open(&mut apps, &mut scene, app(5), 77);
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: counter_ui() }).unwrap();
        assert_eq!(text_of(&scene, &apps, w, 3), "Count: 0");
        lay(&mut scene);

        // The stack laid the button out below the label, inside the content area.
        let (bx, by) = find_button(&scene, &apps, w, 4);
        let frame = apps.windows[&w].frame;
        assert!(apps.press(&mut scene, frame, bx, by));
        let pressed = apps.windows[&w].ids[&4];
        assert_eq!(scene.node(pressed).unwrap().props["pressed"], true);
        let reply = apps.release(&mut scene, bx, by, &[]).unwrap();
        assert_eq!(
            reply,
            Reply { request: 77, event: WindowEvent::Event { node: 4, event: "click".into(), value: None } }
        );
        assert_eq!(scene.node(pressed).unwrap().props["pressed"], false);

        // The app answers by changing the label.
        let set = ops(json!([{"op": "set", "id": 3, "props": {"text": "Count: 1"}}]));
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: set }).unwrap();
        assert_eq!(text_of(&scene, &apps, w, 3), "Count: 1");

        // A press dragged off the button before release is no click.
        assert!(apps.press(&mut scene, frame, bx, by));
        assert_eq!(apps.release(&mut scene, 1.0, 1.0, &[]), None);
        // Pressing the label (which doesn't listen) is no press at all.
        let label = apps.windows[&w].ids[&3];
        let list = scene.draw_list();
        let t = list.layers.iter().flat_map(|l| &l.texts).find(|t| t.node == label).unwrap();
        assert!(!apps.press(&mut scene, frame, t.rect.x + 2.0, t.rect.y + 2.0));
    }

    #[test]
    fn the_close_button_asks_the_app_and_ending_the_request_removes_the_window() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let w = open(&mut apps, &mut scene, app(5), 9);
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: counter_ui() }).unwrap();
        lay(&mut scene);
        let frame = apps.windows[&w].frame;
        let r = scene.local_rect(frame).unwrap();
        // The close button is at the title bar's left end.
        let (cx, cy) = (r.x + 22.0, r.y + 18.0);
        assert!(apps.press(&mut scene, frame, cx, cy));
        assert_eq!(apps.release(&mut scene, cx, cy, &[]), None);
        assert!(apps.take_close().is_some());
        assert!(scene.node(frame).is_some(), "the app decides");

        let before = scene.len();
        assert!(apps.close_request(&mut scene, 9));
        assert!(scene.node(frame).is_none());
        assert_eq!(before - scene.len(), 11 + 3, "the frame's eleven nodes and the app's three");
        assert!(apps.is_empty() && apps.targets.is_empty() && apps.owners.is_empty());
        assert!(!apps.close_request(&mut scene, 9));
    }

    #[test]
    fn apps_reach_only_their_own_nodes() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let mine = open(&mut apps, &mut scene, app(5), 1);
        let theirs = open(&mut apps, &mut scene, app(6), 2);
        apps.commit(&mut scene, &app(6), Commit { window: theirs, ops: counter_ui() }).unwrap();

        let refused = |apps: &mut Apps, scene: &mut Scene, from: Sender, window: u64, v: Value| {
            let n = scene.len();
            let r = apps.commit(scene, &from, Commit { window, ops: ops(v) });
            assert!(r.is_err(), "{r:?}");
            assert_eq!(scene.len(), n, "nothing applied");
        };
        // Another connection can't commit to the window, even with the same app id.
        refused(
            &mut apps,
            &mut scene,
            app(5),
            theirs,
            json!([{"op": "set", "id": 3, "props": {"text": "pwned"}}]),
        );
        // Ids are per window: node 3 isn't in this window, and 0 and 1 aren't the app's.
        refused(&mut apps, &mut scene, app(5), mine, json!([{"op": "set", "id": 3, "props": {}}]));
        refused(&mut apps, &mut scene, app(5), mine, json!([{"op": "destroy", "id": 1}]));
        refused(&mut apps, &mut scene, app(5), mine, json!([{"op": "create", "id": 0, "type": "rect"}]));
        refused(&mut apps, &mut scene, app(5), mine, json!([{"op": "create", "id": 1, "type": "rect"}]));
        refused(&mut apps, &mut scene, app(5), 99, json!([]));
        // A bad op anywhere in a commit refuses all of it, including creates before it.
        refused(
            &mut apps,
            &mut scene,
            app(5),
            mine,
            json!([{"op": "create", "id": 2, "type": "rect"}, {"op": "insert", "parent": 0, "child": 2, "index": 0}]),
        );
        assert!(apps.windows[&mine].ids.is_empty(), "refused creates leave no ids behind");
        assert_eq!(text_of(&scene, &apps, theirs, 3), "Count: 0");

        // An app can't make its nodes look like windows or pressed buttons.
        let sneaky = ops(json!([
            {"op": "create", "id": 2, "type": "group", "props": {"window": true, "pressed": true}},
            {"op": "insert", "parent": 1, "child": 2, "index": 0}
        ]));
        apps.commit(&mut scene, &app(5), Commit { window: mine, ops: sneaky }).unwrap();
        let g = apps.windows[&mine].ids[&2];
        assert!(scene.node(g).unwrap().props.get("window").is_none());
        assert!(scene.node(g).unwrap().props.get("pressed").is_none());
    }

    #[test]
    fn destroying_nodes_forgets_their_ids_and_listeners() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let w = open(&mut apps, &mut scene, app(5), 1);
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: counter_ui() }).unwrap();
        assert_eq!(apps.windows[&w].ids.len(), 3);
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: ops(json!([{"op": "destroy", "id": 2}])) })
            .unwrap();
        assert!(apps.windows[&w].ids.is_empty(), "the stack and its children");
        assert_eq!(apps.targets.len(), 4, "only the close, maximize, minimize and menu buttons");
        // The id can be used again.
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: counter_ui() }).unwrap();
        assert_eq!(text_of(&scene, &apps, w, 3), "Count: 0");
    }

    #[test]
    fn new_windows_go_side_by_side_then_in_rows_then_cascade() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let spot = |apps: &mut Apps, scene: &mut Scene, n: u64| {
            let p = OpenWindowParams {
                title: "w".into(),
                width: Some(300),
                height: Some(200),
                style: None,
                app: None,
                floating: false,
                widget: false,
                on_top: false,
                x: None,
                y: None,
            };
            apps.open(scene, app(n), n, &p, (1000.0, 700.0));
            let w = apps.windows.values().max_by_key(|w| w.frame).unwrap();
            let r = scene.local_rect(w.frame).unwrap();
            (r.x, r.y)
        };
        assert_eq!(spot(&mut apps, &mut scene, 1), (60.0, 60.0));
        assert_eq!(spot(&mut apps, &mut scene, 2), (386.0, 60.0), "beside the first, its border too");
        assert_eq!(spot(&mut apps, &mut scene, 3), (60.0, 321.0), "a new row: 60 + 237 tall + 24");
        assert_eq!(spot(&mut apps, &mut scene, 4), (386.0, 321.0));
        let (x, y) = spot(&mut apps, &mut scene, 5);
        assert!(
            x >= 0.0 && y >= 0.0 && x + 302.0 <= 1000.0 && y + 237.0 <= 700.0,
            "full: cascaded on screen ({x}, {y})"
        );
    }

    #[test]
    fn a_window_opens_no_taller_than_the_screen_and_under_the_top_menu() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        apps.set_work_area(0.0, 30.0, 1000.0, 670.0);
        let mut opened = |n: u64, height: u32| {
            let p: OpenWindowParams =
                serde_json::from_value(json!({"title": "w", "width": 300, "height": height})).unwrap();
            apps.open(&mut scene, app(n), n, &p, (1000.0, 700.0));
            let w = apps.windows.values().max_by_key(|w| w.frame).unwrap();
            let r = scene.local_rect(w.frame).unwrap();
            (r.y, r.h)
        };
        for n in 1..5 {
            assert_eq!(opened(n, 2000), (30.0, 670.0), "window {n}");
        }
        let (y, h) = opened(5, 620);
        assert!(y >= 30.0 && y + h <= 700.0, "on screen: {y}, {h}");
    }

    #[test]
    fn windows_resize_and_maximize_and_tell_the_app() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let w = open(&mut apps, &mut scene, app(5), 3);
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: counter_ui() }).unwrap();
        let reply = apps.resize(&mut scene, w, 500, 320).unwrap();
        assert_eq!(reply, Reply { request: 3, event: WindowEvent::Resized { width: 500, height: 320 } });
        assert!(apps.resize(&mut scene, w, 500, 320).is_none(), "no change, no event");
        let frame = apps.windows[&w].frame;
        assert_eq!(scene.local_rect(frame).unwrap().w, 502.0, "and its border each side");
        // The content reflows: the app's stack fills the new size.
        lay(&mut scene);
        let stack = apps.windows[&w].ids[&2];
        assert_eq!(scene.layout_rect(stack).unwrap().w, 500.0);

        apps.set_work_area(0.0, 30.0, 1280.0, 770.0);
        let before = scene.local_rect(frame).unwrap();
        let max = apps.toggle_maximize(&mut scene, w).unwrap();
        assert_eq!(max.event, WindowEvent::Resized { width: 1278, height: 770 - 36 - 1 });
        assert_eq!((scene.local_rect(frame).unwrap().x, scene.local_rect(frame).unwrap().y), (0.0, 30.0));
        apps.toggle_maximize(&mut scene, w).unwrap();
        assert_eq!(scene.local_rect(frame).unwrap(), before, "put back where it was");
    }

    #[test]
    fn widget_events_go_to_the_owning_app_with_its_id() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let w = open(&mut apps, &mut scene, app(5), 8);
        let (created, _) = apps.commit(&mut scene, &app(5), Commit { window: w, ops: counter_ui() }).unwrap();
        assert_eq!(created.len(), 3);
        let label = apps.windows[&w].ids[&3];
        let reply = apps.event(label, "change", Some(json!(true))).unwrap();
        assert_eq!(
            reply,
            Reply {
                request: 8,
                event: WindowEvent::Event { node: 3, event: "change".into(), value: Some(json!(true)) }
            }
        );
        assert!(apps.event(apps.windows[&w].frame, "change", None).is_none(), "frame parts aren't the app's");
        // Apps can't set the compositor's widget state.
        let sneaky =
            ops(json!([{"op": "set", "id": 3, "props": {"_value": "x", "_focus": true, "workspace": 3}}]));
        apps.commit(&mut scene, &app(5), Commit { window: w, ops: sneaky }).unwrap();
        let p = &scene.node(label).unwrap().props;
        assert!(p.get("_value").is_none() && p.get("_focus").is_none() && p.get("workspace").is_none());
    }

    #[test]
    fn windows_hold_a_bounded_number_of_nodes() {
        let mut scene = Scene::new();
        let mut apps = Apps::new();
        let w = open(&mut apps, &mut scene, app(5), 1);
        let many: Vec<SceneOp> = (2..MAX_WINDOW_NODES as u64 + 3)
            .map(|id| SceneOp::Create { id, kind: NodeKind::Rect, props: Props::new() })
            .collect();
        assert!(apps.commit(&mut scene, &app(5), Commit { window: w, ops: many }).is_err());
        assert!(apps.windows[&w].ids.is_empty());
    }
}
