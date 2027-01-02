//! Actions (`undo`, `next-window`; see `docs/keymap.md`): which one a chord asks
//! for, and doing it. Whatever asks (a key, a menu, a script), it comes through
//! [`Desktop::act`].

use protocol::keymap::{Action, ActionKind, Chord, ChordKey, Context, Standard};
use protocol::scene::{ActionBy, ActionDone};
use serde::Deserialize;

use super::*;
use crate::apps::{ACTIONS, AppAction};
use crate::input::chord;

/// The app that shows windows' insides.
const INSPECTOR_APP: &str = "org.moxon-os.inspector";
/// The app that lists what's running, and stops it.
const MONITOR_APP: &str = "org.moxon-os.monitor";

/// Who did an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    /// The focused widget.
    Widget,
    /// The app, which was told.
    App,
    /// The compositor.
    System,
}

impl From<By> for ActionBy {
    fn from(by: By) -> ActionBy {
        match by {
            By::Widget => ActionBy::Widget,
            By::App => ActionBy::App,
            By::System => ActionBy::System,
        }
    }
}

/// What became of an action.
#[derive(Debug, Default)]
pub(super) struct Acted {
    /// None if nothing here does it.
    pub by: Option<By>,
    pub effect: Effect,
    /// The windows whose apps it asked to close them.
    pub closing: Vec<u64>,
}

impl Acted {
    fn by(by: By) -> Acted {
        Acted::if_by(true, by)
    }

    fn if_by(done: bool, by: By) -> Acted {
        Acted { by: done.then_some(by), ..Acted::default() }
    }
}

impl Desktop {
    /// The chord `key` with `mods` is, with the user's Mod and Sys.
    pub(super) fn chord(&self, key: Key, mods: Mods) -> Chord {
        chord(key, mods, self.mod_keys)
    }

    /// Whether Mod or Sys is held: for a click or the wheel, either will do.
    pub(super) fn command_held(&self, mods: Mods) -> bool {
        let c = self.chord(Key::Enter, mods);
        c.mod_key || c.sys
    }

    /// What the modifiers held now ask of a click or a drag.
    pub(super) fn pointer_mods(&self) -> PointerMods {
        self.pointer_keys.held(self.seat.mods().into(), self.mod_keys)
    }

    /// What the focus is, to the keymap.
    pub(super) fn focus_context(&self) -> Option<Context> {
        match self.kind(self.focus?)? {
            NodeKind::TextField | NodeKind::TextArea => Some(Context::Text),
            NodeKind::Terminal => Some(Context::Terminal),
            NodeKind::Surface => Some(Context::Surface),
            _ => None,
        }
    }

    /// What `chord` is bound to, asking each of `contexts` in turn. Unbound
    /// (`null`) in one, the rest aren't asked.
    fn bound(&self, contexts: &[Context], chord: &Chord) -> Option<Option<Action>> {
        contexts.iter().find_map(|c| self.keymap.get(c, chord)).cloned()
    }

    /// The action `chord` asks for anywhere, whatever has the focus.
    pub(super) fn global_action(&self, chord: &Chord) -> Option<Action> {
        self.bound(&[Context::Global], chord).flatten()
    }

    /// The action `chord` (pressed with `mods`) asks for where the focus is. None
    /// if it's typing.
    pub(super) fn action_for(&self, chord: &Chord, mods: Mods) -> Option<Action> {
        let focus = self.focus_context();
        // Ctrl and a letter is the shell's, even where Ctrl is Mod.
        if focus == Some(Context::Terminal) && mods.control_character(chord.key) {
            return None;
        }
        // A text area that types indents (`tabs`) takes Tab and Shift-Tab as
        // typing, and so does a node that hears keys and asks for them (a
        // spreadsheet's cells); the keymap's other keys for `next-control` move
        // the focus.
        if chord.key == ChordKey::Tab
            && !(chord.mod_key || chord.sys || chord.alt)
            && self
                .focus
                .is_some_and(|f| self.tabs(f).is_some() || self.edits_document(f) || self.hears_tab(f))
        {
            return None;
        }
        // A key alone that the app has for one of its actions is the focused
        // widget's first, if it takes the key: see `typed` and `bare_app_action`.
        if chord.is_bare() && focus.is_none() && self.top_app_binds(chord) {
            return None;
        }
        // The top window's app has keys of its own, but never the system's, and a
        // key alone is never an app's where the focus is typing.
        let app = self
            .top_app()
            .filter(|_| !chord.is_bare())
            .filter(|_| self.global_action(chord).is_none_or(|a| a.kind().is_apps()))
            .map(Context::App);
        let contexts: Vec<Context> = focus.clone().into_iter().chain(app).chain([Context::Global]).collect();
        if let Some(found) = self.bound(&contexts, chord) {
            return found;
        }
        // Sys does for Mod where nothing else is meant by it, for what apps and
        // widgets do; but a terminal, and a view drawn by its app, take what's typed.
        let typed_into = match focus {
            Some(Context::Terminal) => true,
            Some(Context::Surface) => !self.focus.is_some_and(|f| self.web_surface(f)),
            _ => false,
        };
        if !chord.sys || chord.mod_key || typed_into {
            return None;
        }
        let with_mod = Chord { mod_key: true, sys: false, ..*chord };
        self.bound(&contexts, &with_mod).flatten().filter(|a| match a.kind() {
            ActionKind::Edit => true,
            ActionKind::App => focus != Some(Context::Surface),
            _ => false,
        })
    }

    /// Whether the top window's app binds `chord` to an action of its own.
    fn top_app_binds(&self, chord: &Chord) -> bool {
        self.top_app().is_some_and(|app| matches!(self.keymap.get(&Context::App(app), chord), Some(Some(_))))
    }

    /// The action of its own the top window's app has for `chord`, a key alone
    /// (or with Shift), where the focus isn't somewhere typing goes: a text field
    /// or area, a terminal or a view the app draws itself. Asked once the focused
    /// widget has passed the key on (a button takes Space; a slider, Home).
    pub(super) fn bare_app_action(&self, chord: &Chord) -> Option<Action> {
        if !chord.is_bare() || self.focus_context().is_some() {
            return None;
        }
        if self.global_action(chord).is_some_and(|a| !a.kind().is_apps()) {
            return None;
        }
        let action = self.keymap.get(&Context::App(self.top_app()?), chord)?.clone()?;
        matches!(action, Action::App(_)).then_some(action)
    }

    /// Do `action`. What nothing here does says so (`by` is None), and a key that
    /// asked for it goes on as typing.
    pub(super) fn act(&mut self, action: &Action) -> Acted {
        if let Some(name) = action.profile() {
            return Acted::if_by(self.switch_keymap(name), By::System);
        }
        let Action::Standard(action) = action else {
            return Acted { by: self.app_action(action), ..Acted::default() };
        };
        match action.kind() {
            ActionKind::System => Acted::if_by(self.system_action(*action), By::System),
            ActionKind::Window => self.window_action(*action),
            ActionKind::Navigation => Acted::if_by(self.navigate(*action), By::System),
            ActionKind::Edit => match EditCmd::of(*action) {
                Some(cmd) => Acted { by: self.edit_action(cmd), ..Acted::default() },
                None => Acted { by: self.code_action(*action), ..Acted::default() },
            },
            ActionKind::App => Acted { by: self.app_action(&(*action).into()), ..Acted::default() },
        }
    }

    /// Do `action` as a script asks for it, in window `window` if it names one: what
    /// became of it, the windows it asked apps to close, and what to send.
    pub fn do_action(&mut self, action: &Action, window: Option<u64>) -> (ActionDone, Vec<u64>, Vec<Out>) {
        self.relayout();
        let there = match window {
            Some(w) => self.apps.frame_of(w).map(|f| self.bring_forward(f)).is_some(),
            None => true,
        };
        let acted = if there { self.act(action) } else { Acted::default() };
        let by = acted.by.map_or(ActionBy::None, ActionBy::from);
        (ActionDone { action: action.to_string(), by, close: None }, acted.closing, self.drain())
    }

    /// The id of the app whose window is on top.
    pub(super) fn top_app(&self) -> Option<String> {
        self.apps.app_of_window(self.apps.window_of(self.top_window()?)?)
    }

    /// `action` as the top window's app declares it, and the node that does: the
    /// window's open dialog if it has one, which keeps actions from what's behind
    /// it, or else its content area.
    pub(super) fn declared(&self, action: &Action) -> Option<(NodeId, AppAction)> {
        let frame = self.top_window()?;
        let node = match self.dialog_in(frame) {
            Some(dialog) => dialog,
            None => self.apps.content_of(self.apps.window_of(frame)?)?,
        };
        Some((node, self.declared_on(node, action)?))
    }

    /// `action` as node `node` declares it.
    pub(super) fn declared_on(&self, node: NodeId, action: &Action) -> Option<AppAction> {
        let all = self.prop(node, ACTIONS)?.as_array()?;
        all.iter().filter_map(|v| AppAction::deserialize(v).ok()).find(|a| a.id == *action)
    }

    /// Have the top window's app do `action`, if it says it can now. One that's held
    /// isn't done here: only a key can hold it (see [`Desktop::hold`]).
    pub(super) fn app_action(&mut self, action: &Action) -> Option<By> {
        let (node, _) = self.declared(action).filter(|(_, a)| a.enabled && !a.held)?;
        let reply = self.apps.action_event(node, action, None)?;
        self.send(Some(reply));
        Some(By::App)
    }

    /// The keys that ask for `action` where the focus is now, the simplest of
    /// them if there are several.
    pub(super) fn chord_of(&self, action: &Action) -> Option<Chord> {
        let contexts = self.focus_context().into_iter().chain(self.top_app().map(Context::App));
        contexts
            .chain([Context::Global])
            .filter_map(|c| self.keymap.0.get(&c))
            .flat_map(|b| b.0.iter().filter(|(_, a)| a.as_ref() == Some(action)).map(|(k, _)| *k))
            .filter(|k| {
                self.action_for(k, Mods::of(k, self.mod_keys)).as_ref() == Some(action)
                    || self.bare_app_action(k).as_ref() == Some(action)
            })
            .min_by_key(|k| (!k.mod_key, k.sys, k.alt, k.shift, *k))
    }

    /// How [`Desktop::chord_of`] `action` is shown.
    pub(super) fn keys_of(&self, action: &Action) -> Option<String> {
        Some(self.chord_of(action)?.label(self.mod_keys, keymaps::style(self.mod_keys)))
    }

    fn system_action(&mut self, action: Standard) -> bool {
        use crate::input::MediaKey;
        use protocol::scene::InspectOverlayParams as Overlay;
        let on = self.inspector.state;
        match action {
            Standard::ShowLauncher => self.launch_key(),
            Standard::ShowShortcuts => self.toggle_shortcuts(),
            Standard::OpenInspector => self.open_app(INSPECTOR_APP),
            Standard::OpenActivityMonitor => self.open_app(MONITOR_APP),
            Standard::ToggleInspectorHover => {
                self.set_inspector(Overlay { hover: Some(!on.hover), ..Default::default() });
            }
            Standard::ToggleInspectorOutlines => {
                self.set_inspector(Overlay { outlines: Some(!on.outlines), ..Default::default() });
            }
            Standard::ToggleInspectorFlash => {
                self.set_inspector(Overlay { flash: Some(!on.flash), ..Default::default() });
            }
            Standard::SleepScreen => self.sleep(),
            Standard::Screenshot => self.take_whole_screen(),
            Standard::ScreenshotArea => self.choose_shot(),
            Standard::RecordArea => self.choose_recording(),
            Standard::RecordScreen => self.toggle_recording(),
            Standard::NextKeymap => self.next_keymap(),
            Standard::MediaPlayPause => self.media_key(MediaKey::PlayPause),
            Standard::MediaNext => self.media_key(MediaKey::Next),
            Standard::MediaPrevious => self.media_key(MediaKey::Previous),
            Standard::VolumeUp => self.media_key(MediaKey::VolumeUp),
            Standard::VolumeDown => self.media_key(MediaKey::VolumeDown),
            Standard::VolumeMute => self.media_key(MediaKey::Mute),
            Standard::BrightnessUp => self.media_key(MediaKey::BrightnessUp),
            Standard::BrightnessDown => self.media_key(MediaKey::BrightnessDown),
            _ => return false,
        }
        true
    }

    fn window_action(&mut self, action: Standard) -> Acted {
        use Standard::*;
        let next = self.workspace % WORKSPACES + 1;
        let previous = if self.workspace > 1 { self.workspace - 1 } else { WORKSPACES };
        // A window that fills the screen goes back first; that's all maximizing it does.
        let places = matches!(action, MaximizeWindow | MinimizeWindow | TileLeft | TileRight | CenterWindow);
        if places && self.leave_full_screen() && action == MaximizeWindow {
            return Acted::by(By::System);
        }
        match action {
            NextWindow => return self.cycle_windows(WindowManager::raise_next),
            PreviousWindow => return self.cycle_windows(WindowManager::raise_previous),
            NextWindowSameApp => self.raise_next_of_app(),
            CloseWindow => return self.close_top(false),
            QuitApp => return self.close_top(true),
            MinimizeWindow => self.minimize_top(),
            RestoreWindow => self.restore_last(),
            MaximizeWindow => self.maximize_top(),
            TileLeft => self.place_top(crate::apps::Place::Left),
            TileRight => self.place_top(crate::apps::Place::Right),
            CenterWindow => self.place_top(crate::apps::Place::Center),
            NextWorkspace => self.switch_workspace(next),
            PreviousWorkspace => self.switch_workspace(previous),
            SwitchWorkspace1 => self.switch_workspace(1),
            SwitchWorkspace2 => self.switch_workspace(2),
            SwitchWorkspace3 => self.switch_workspace(3),
            SwitchWorkspace4 => self.switch_workspace(4),
            MoveToNextWorkspace => self.move_top_window(next),
            MoveToPreviousWorkspace => self.move_top_window(previous),
            MoveToWorkspace1 => self.move_top_window(1),
            MoveToWorkspace2 => self.move_top_window(2),
            MoveToWorkspace3 => self.move_top_window(3),
            MoveToWorkspace4 => self.move_top_window(4),
            _ => return Acted::default(),
        }
        Acted::by(By::System)
    }

    /// Show another window, as `raise` picks it, and the switcher.
    fn cycle_windows(&mut self, raise: fn(&mut WindowManager, &mut Scene) -> Option<NodeId>) -> Acted {
        let raised = raise(&mut self.wm, &mut self.scene);
        if let Some(raised) = raised.filter(|&r| self.wm.is_minimized(r)) {
            self.restore(raised);
        }
        self.restack();
        self.show_switcher(raised);
        Acted { by: Some(By::System), effect: Effect { raised, ..Effect::default() }, ..Acted::default() }
    }

    /// Move the focus, or what's in view. False if there's nothing to do it to.
    fn navigate(&mut self, action: Standard) -> bool {
        if self.menu.is_some() {
            self.menu_key(match action {
                Standard::NextControl => Key::Down,
                Standard::PreviousControl => Key::Up,
                Standard::ActivateControl => Key::Enter,
                Standard::Cancel => Key::Escape,
                _ => return false,
            });
            return true;
        }
        match action {
            Standard::NextControl => self.move_focus(false),
            Standard::PreviousControl => self.move_focus(true),
            Standard::NextGroup => return self.move_group(false),
            Standard::PreviousGroup => return self.move_group(true),
            Standard::ActivateControl => {
                if self.focus.is_none() {
                    return false;
                }
                self.typed(Key::Enter, Mods::default());
            }
            Standard::ScrollUp => return self.scroll_page(true),
            Standard::ScrollDown => return self.scroll_page(false),
            Standard::Cancel => return self.cancel_pending() || self.cancel_dialog(),
            _ => return false,
        }
        true
    }

    /// Put the shortcut sheet away, or put back what's half done with the pointer
    /// (an inspector's pick, a drag), or else clear the search field with the
    /// focus, or hide the floating window. Whether there was any.
    pub(super) fn cancel_pending(&mut self) -> bool {
        if self.hide_shortcuts() || self.stop_choosing() {
            return true;
        }
        if self.picking.is_some() {
            self.end_pick(None, true);
            return true;
        }
        match &self.drag {
            // A dragged row goes back where it was.
            Some(Drag::Reorder(_)) => self.cancel_reorder(),
            Some(Drag::TableEdge { node, edge, .. }) => {
                let (node, edge) = (*node, edge.clone());
                self.drag = None;
                self.move_table_edge(node, &edge, None);
            }
            // So do dragged nodes: they slide back.
            Some(Drag::Nodes(d)) if d.active() => self.cancel_node_drag(),
            Some(Drag::Canvas(d)) if d.active => self.cancel_canvas_drag(),
            // What's tracked is let go, and its app puts back what it changed.
            &Some(Drag::Track { node, .. }) => {
                self.track(node, "cancel", None);
                self.drag = None;
            }
            // And a dragged number: it's what it was.
            Some(Drag::Scrub(s)) if s.active => {
                if let Some(Drag::Scrub(s)) = self.drag.take() {
                    self.scrub_to(s.node, &s.text);
                }
            }
            _ => {
                if self.menu.is_some() {
                    return false;
                }
                if self.clear_search() {
                    return true;
                }
                let Some(frame) = self.shown_floating() else { return false };
                self.hide_floating(frame);
            }
        }
        true
    }

    /// Empty the text field with the focus, if it's a `search` one with text in it.
    fn clear_search(&mut self) -> bool {
        let Some(field) = self.focus.filter(|&n| {
            self.kind(n) == Some(NodeKind::TextField)
                && self.prop(n, "search").and_then(Value::as_bool) == Some(true)
        }) else {
            return false;
        };
        if self.read_only(field) || self.text_value(field).is_empty() {
            return false;
        }
        self.edit(field, |e| {
            e.select_range(0, usize::MAX);
            e.delete()
        });
        true
    }

    /// Tell the top window's open dialog, if it has one, that it's cancelled.
    fn cancel_dialog(&mut self) -> bool {
        let Some(dialog) = self.top_window().and_then(|w| self.dialog_in(w)) else { return false };
        let reply = self.apps.event(dialog, "cancel", None);
        self.send(reply);
        true
    }
}
