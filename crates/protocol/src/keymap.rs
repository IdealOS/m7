//! Named actions, and the keymap that says which keys ask for them
//! (`docs/keymap.md`).
//!
//! An [`Action`] is what someone wants done (`undo`, `next-window`,
//! `mail.archive`), whatever asked for it. A [`Chord`] is keys held together,
//! written with abstract modifiers (`Mod+Shift+Z`): which keys Mod and Sys are is
//! the user's choice ([`ModKeys`]). A [`Keymap`] maps chords to actions, by
//! context.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use serde::de::{self, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// The built-in keymap, as it's written.
pub const DEFAULT_KEYMAP: &str = include_str!("keymap.json");

/// Who acts on an action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionKind {
    /// The compositor: the launcher, the inspector, sound.
    System,
    /// The compositor, on windows and workspaces. (Close and quit ask the app first.)
    Window,
    /// The compositor, moving the focus or what's in view.
    Navigation,
    /// The focused widget if it can, or else the focused app.
    Edit,
    /// The focused app, if it has the action.
    App,
}

impl ActionKind {
    /// Whether apps declare and do these, rather than the system alone.
    pub fn is_apps(self) -> bool {
        matches!(self, ActionKind::Edit | ActionKind::App)
    }
}

macro_rules! actions {
    ($($kind:ident { $($name:ident $id:literal $label:literal,)* })*) => {
        /// An action every app and the system agree on the meaning of.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Standard { $($($name,)*)* }

        impl Standard {
            /// Every standard action.
            pub const ALL: &[Standard] = &[$($(Standard::$name,)*)*];

            /// Its id, as keymaps and apps write it.
            pub const fn id(self) -> &'static str {
                match self { $($(Standard::$name => $id,)*)* }
            }

            /// What menus and Settings call it.
            pub const fn label(self) -> &'static str {
                match self { $($(Standard::$name => $label,)*)* }
            }

            pub const fn kind(self) -> ActionKind {
                match self { $($(Standard::$name => ActionKind::$kind,)*)* }
            }
        }
    };
}

actions! {
    System {
        ShowLauncher "show-launcher" "Open the Launcher",
        ShowShortcuts "show-shortcuts" "Show Keyboard Shortcuts",
        OpenInspector "open-inspector" "Open the Inspector",
        ToggleInspectorHover "toggle-inspector-hover" "Inspector: Outline What's Pointed At",
        ToggleInspectorOutlines "toggle-inspector-outlines" "Inspector: Outline Everything",
        ToggleInspectorFlash "toggle-inspector-flash" "Inspector: Flash Redraws",
        OpenActivityMonitor "open-activity-monitor" "Open Activity Monitor",
        SleepScreen "sleep-screen" "Turn the Screen Off",
        Screenshot "screenshot" "Screenshot of the Whole Screen",
        ScreenshotArea "screenshot-area" "Screenshot of a Window or Area",
        RecordArea "record-area" "Record a Window or Area, or Stop",
        RecordScreen "record-screen" "Record the Whole Screen, or Stop",
        NextKeymap "next-keymap" "Next Keymap",
        MediaPlayPause "media-play-pause" "Play or Pause",
        MediaNext "media-next" "Next Track",
        MediaPrevious "media-previous" "Previous Track",
        VolumeUp "volume-up" "Volume Up",
        VolumeDown "volume-down" "Volume Down",
        VolumeMute "volume-mute" "Mute",
        BrightnessUp "brightness-up" "Brighter Screen",
        BrightnessDown "brightness-down" "Dimmer Screen",
    }
    Window {
        CloseWindow "close-window" "Close Window",
        QuitApp "quit-app" "Quit",
        MinimizeWindow "minimize-window" "Minimize Window",
        RestoreWindow "restore-window" "Restore Last Minimized Window",
        MaximizeWindow "maximize-window" "Maximize Window",
        TileLeft "tile-left" "Tile Window to the Left",
        TileRight "tile-right" "Tile Window to the Right",
        CenterWindow "center-window" "Center Window",
        NextWindow "next-window" "Next Window",
        PreviousWindow "previous-window" "Previous Window",
        NextWindowSameApp "next-window-same-app" "Next Window of This App",
        NextWorkspace "next-workspace" "Next Workspace",
        PreviousWorkspace "previous-workspace" "Previous Workspace",
        SwitchWorkspace1 "switch-workspace-1" "Workspace 1",
        SwitchWorkspace2 "switch-workspace-2" "Workspace 2",
        SwitchWorkspace3 "switch-workspace-3" "Workspace 3",
        SwitchWorkspace4 "switch-workspace-4" "Workspace 4",
        MoveToNextWorkspace "move-to-next-workspace" "Move Window to Next Workspace",
        MoveToPreviousWorkspace "move-to-previous-workspace" "Move Window to Previous Workspace",
        MoveToWorkspace1 "move-to-workspace-1" "Move Window to Workspace 1",
        MoveToWorkspace2 "move-to-workspace-2" "Move Window to Workspace 2",
        MoveToWorkspace3 "move-to-workspace-3" "Move Window to Workspace 3",
        MoveToWorkspace4 "move-to-workspace-4" "Move Window to Workspace 4",
    }
    Navigation {
        NextControl "next-control" "Next Control",
        PreviousControl "previous-control" "Previous Control",
        ActivateControl "activate-control" "Press the Focused Control",
        NextGroup "next-group" "Next Part of the Window",
        PreviousGroup "previous-group" "Previous Part of the Window",
        ScrollUp "scroll-up" "Scroll Up",
        ScrollDown "scroll-down" "Scroll Down",
        Cancel "cancel" "Cancel",
    }
    Edit {
        Undo "undo" "Undo",
        Redo "redo" "Redo",
        Cut "cut" "Cut",
        Copy "copy" "Copy",
        Paste "paste" "Paste",
        SelectAll "select-all" "Select All",
        Speak "speak" "Speak Selection",
        ToggleComment "toggle-comment" "Comment Lines",
        MoveLineUp "move-line-up" "Move Line Up",
        MoveLineDown "move-line-down" "Move Line Down",
        DuplicateLine "duplicate-line" "Duplicate Line",
        ToggleCheckbox "toggle-checkbox" "Check Off",
        GoToBracket "go-to-bracket" "Go to Matching Bracket",
    }
    App {
        NewDocument "new-document" "New",
        NewWindow "new-window" "New Window",
        NewTab "new-tab" "New Tab",
        Open "open" "Open…",
        Save "save" "Save",
        SaveAs "save-as" "Save As…",
        Print "print" "Print…",
        Find "find" "Find…",
        FindNext "find-next" "Find Next",
        FindPrevious "find-previous" "Find Previous",
        AppSettings "app-settings" "Settings…",
        Refresh "refresh" "Refresh",
        ZoomIn "zoom-in" "Zoom In",
        ZoomOut "zoom-out" "Zoom Out",
        ZoomReset "zoom-reset" "Actual Size",
        Back "back" "Back",
        Forward "forward" "Forward",
        GoToLocation "go-to-location" "Go to Location…",
        GetInfo "get-info" "Get Info",
        Submit "submit" "Send",
        Delete "delete" "Delete",
        ShowView1 "show-view-1" "View 1",
        ShowView2 "show-view-2" "View 2",
        ShowView3 "show-view-3" "View 3",
        ShowView4 "show-view-4" "View 4",
        ShowView5 "show-view-5" "View 5",
        ShowView6 "show-view-6" "View 6",
        ShowView7 "show-view-7" "View 7",
        ShowView8 "show-view-8" "View 8",
        ShowView9 "show-view-9" "View 9",
    }
}

impl Standard {
    pub fn from_id(id: &str) -> Option<Standard> {
        Standard::ALL.iter().copied().find(|a| a.id() == id)
    }
}

/// What someone wants done: a [`Standard`] action, or one an app named for
/// itself (`mail.archive`). Written as its id.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Action {
    Standard(Standard),
    /// An app's own: its namespace, a dot and a name, lowercase words joined
    /// with hyphens.
    App(String),
    /// Use the keymap profile named after the colon: `switch-keymap:PC-style`.
    SwitchKeymap(String),
}

/// How [`Action::SwitchKeymap`] starts, before the profile's name.
const SWITCH_KEYMAP: &str = "switch-keymap:";

impl Action {
    pub fn id(&self) -> &str {
        match self {
            Action::Standard(a) => a.id(),
            Action::App(id) | Action::SwitchKeymap(id) => id,
        }
    }

    /// What menus and Settings call it, unless its app says otherwise:
    /// `mail.mark-read` is Mark Read.
    pub fn label(&self) -> String {
        match self {
            Action::Standard(a) => a.label().to_owned(),
            Action::SwitchKeymap(_) => format!("Use the {} Keymap", self.profile().unwrap_or_default()),
            Action::App(id) => {
                let name = id.split_once('.').map_or(id.as_str(), |(_, name)| name);
                let words = name.split('-').map(|w| {
                    let mut letters = w.chars();
                    let first = letters.next().map(|c| c.to_ascii_uppercase());
                    first.into_iter().chain(letters).collect::<String>()
                });
                words.collect::<Vec<_>>().join(" ")
            }
        }
    }

    /// The app namespace of one of an app's own actions: `mail` for `mail.archive`.
    pub fn namespace(&self) -> Option<&str> {
        match self {
            Action::App(id) => id.split_once('.').map(|(space, _)| space),
            _ => None,
        }
    }

    /// The profile a `switch-keymap` asks for.
    pub fn profile(&self) -> Option<&str> {
        match self {
            Action::SwitchKeymap(id) => id.strip_prefix(SWITCH_KEYMAP),
            _ => None,
        }
    }

    pub fn kind(&self) -> ActionKind {
        match self {
            Action::Standard(a) => a.kind(),
            Action::App(_) => ActionKind::App,
            Action::SwitchKeymap(_) => ActionKind::System,
        }
    }
}

impl From<Standard> for Action {
    fn from(a: Standard) -> Action {
        Action::Standard(a)
    }
}

/// Lowercase letters and digits in words joined with single hyphens.
fn is_kebab(s: &str) -> bool {
    s.split('-').all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()))
}

impl FromStr for Action {
    type Err = String;

    fn from_str(id: &str) -> Result<Action, String> {
        if let Some(a) = Standard::from_id(id) {
            return Ok(Action::Standard(a));
        }
        if let Some(name) = id.strip_prefix(SWITCH_KEYMAP) {
            return match profile_name(name) {
                true => Ok(Action::SwitchKeymap(id.to_owned())),
                false => Err(format!("action {id:?}: no keymap has that name")),
            };
        }
        match id.split_once('.') {
            Some((space, name)) if is_kebab(space) && is_kebab(name) => Ok(Action::App(id.to_owned())),
            Some(_) => Err(format!("action {id:?}: an app's action is written app.name-of-action")),
            None => Err(format!("no standard action {id:?} (an app's own is written app.{id})")),
        }
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(self.id())
    }
}

/// A key in a [`Chord`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChordKey {
    Tab,
    Enter,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    PrintScreen,
    /// The key that types this without Shift: never an uppercase letter.
    Char(char),
}

/// The named keys: how keymaps write each, a Mac's sign for it, and a PC's name.
const NAMED: [(ChordKey, &str, &str, &str); 16] = [
    (ChordKey::Tab, "Tab", "⇥", "Tab"),
    (ChordKey::Enter, "Enter", "↩", "Enter"),
    (ChordKey::Escape, "Escape", "⎋", "Esc"),
    (ChordKey::Backspace, "Backspace", "⌫", "Backspace"),
    (ChordKey::Delete, "Delete", "⌦", "Del"),
    (ChordKey::Left, "Left", "←", "Left"),
    (ChordKey::Right, "Right", "→", "Right"),
    (ChordKey::Up, "Up", "↑", "Up"),
    (ChordKey::Down, "Down", "↓", "Down"),
    (ChordKey::Home, "Home", "↖", "Home"),
    (ChordKey::End, "End", "↘", "End"),
    (ChordKey::PageUp, "PageUp", "⇞", "PgUp"),
    (ChordKey::PageDown, "PageDown", "⇟", "PgDn"),
    (ChordKey::PrintScreen, "PrintScreen", "PrtSc", "PrtSc"),
    (ChordKey::Char(' '), "Space", "Space", "Space"),
    // A chord is split at its pluses.
    (ChordKey::Char('+'), "Plus", "+", "+"),
];

/// Keys held together, with abstract modifiers. Written `Mod+Shift+Z`, the
/// modifiers in the order Mod, Sys, Alt, Shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Chord {
    /// The modifier of every app command.
    pub mod_key: bool,
    /// With Mod, the modifier of windows and workspaces.
    pub sys: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: ChordKey,
}

/// What Shift types on a US keyboard's keys that aren't letters, and the key.
const SHIFTED: [(char, char); 21] = [
    ('!', '1'),
    ('@', '2'),
    ('#', '3'),
    ('$', '4'),
    ('%', '5'),
    ('^', '6'),
    ('&', '7'),
    ('*', '8'),
    ('(', '9'),
    (')', '0'),
    ('_', '-'),
    ('+', '='),
    ('{', '['),
    ('}', ']'),
    ('|', '\\'),
    (':', ';'),
    ('"', '\''),
    ('<', ','),
    ('>', '.'),
    ('?', '/'),
    ('~', '`'),
];

/// What Option types on a US Mac keyboard: the keys, what each types with
/// Option, and with Option and Shift. A space stands for a key that types
/// nothing of its own, such as an accent's.
const OPTION: [(&str, &str, &str); 4] = [
    ("1234567890-=", "¡™£¢∞§¶•ªº–≠", "⁄€‹›ﬁﬂ‡°·‚—±"),
    ("qwertyuiop[]\\", "œ∑´®†¥¨ˆøπ“‘«", "Œ„´‰ˇÁ¨ˆØ∏”’»"),
    ("asdfghjkl;'", "åß∂ƒ©˙∆˚¬…æ", "ÅÍÎÏ˝ÓÔ\u{f8ff}ÒÚÆ"),
    ("zxcvbnm,./`", "Ω≈ç√∫˜µ≤≥÷`", "¸˛Ç◊ı˜Â¯˘¿`"),
];

/// The key that types `c`: without Shift if it's held, and without Option if
/// `option` (a Mac's) is.
fn unshifted(c: char, shift: bool, option: bool) -> char {
    let c = if option {
        OPTION
            .iter()
            .find_map(|(keys, plain, shifted)| {
                let at = plain.chars().position(|o| o == c).or_else(|| shifted.chars().position(|o| o == c));
                keys.chars().nth(at?)
            })
            .unwrap_or(c)
    } else {
        c
    };
    if shift && let Some((_, key)) = SHIFTED.iter().find(|(s, _)| *s == c) {
        return *key;
    }
    let mut lower = c.to_lowercase();
    match (lower.next(), lower.next()) {
        (Some(l), None) => l,
        _ => c,
    }
}

impl Chord {
    /// `key` alone.
    pub fn plain(key: ChordKey) -> Chord {
        Chord { mod_key: false, sys: false, alt: false, shift: false, key }
    }

    /// The chord pressed: `key` (as it was typed: `Z`, `!`, `π`) with `held`
    /// down, under the user's choice of modifiers. A letter's case, a shifted
    /// digit or sign and a Mac's Option characters all come back to the key.
    pub fn pressed(key: ChordKey, held: Held, keys: ModKeys) -> Chord {
        let key = match key {
            ChordKey::Char(c) => ChordKey::Char(unshifted(c, held.shift, held.alt)),
            k => k,
        };
        Chord {
            mod_key: held.has(keys.mod_key()),
            sys: held.has(keys.sys()),
            alt: held.has(keys.alt()),
            shift: held.shift,
            key,
        }
    }

    /// Whether it's a key alone, or with Shift: what's typed, where the focus
    /// takes typing.
    pub fn is_bare(&self) -> bool {
        !(self.mod_key || self.sys || self.alt)
    }

    /// Whether typing it holds `key` down.
    pub fn holds(&self, key: ModKey, keys: ModKeys) -> bool {
        (self.mod_key && key == keys.mod_key())
            || (self.sys && key == keys.sys())
            || (self.alt && key == keys.alt())
    }

    /// How the chord is shown to someone: `⇧⌘Z`, or `Ctrl+Shift+Z`, naming the
    /// keys they press.
    pub fn label(&self, keys: ModKeys, style: KeyStyle) -> String {
        let held = |k: ModKey| self.holds(k, keys);
        let named = NAMED.iter().find(|n| n.0 == self.key);
        match style {
            KeyStyle::Mac => {
                let mut s = String::new();
                for (on, sign) in [
                    (held(ModKey::Ctrl), "⌃"),
                    (held(ModKey::Alt), "⌥"),
                    (self.shift, "⇧"),
                    (held(ModKey::Command), "⌘"),
                ] {
                    if on {
                        s.push_str(sign);
                    }
                }
                s + &named.map_or_else(|| self.key_char(), |n| n.2.to_owned())
            }
            KeyStyle::Pc => {
                let mut parts: Vec<String> = [
                    (held(ModKey::Ctrl), "Ctrl"),
                    (held(ModKey::Command), "Super"),
                    (held(ModKey::Alt), "Alt"),
                    (self.shift, "Shift"),
                ]
                .into_iter()
                .filter(|(on, _)| *on)
                .map(|(_, name)| name.to_owned())
                .collect();
                parts.push(named.map_or_else(|| self.key_char(), |n| n.3.to_owned()));
                parts.join("+")
            }
        }
    }

    /// The key's character as it's printed on the key.
    fn key_char(&self) -> String {
        match self.key {
            ChordKey::Char(c) => c.to_uppercase().collect(),
            _ => String::new(),
        }
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (on, name) in
            [(self.mod_key, "Mod+"), (self.sys, "Sys+"), (self.alt, "Alt+"), (self.shift, "Shift+")]
        {
            if on {
                f.write_str(name)?;
            }
        }
        match NAMED.iter().find(|n| n.0 == self.key) {
            Some(n) => f.write_str(n.1),
            None => f.write_str(&self.key_char()),
        }
    }
}

impl FromStr for Chord {
    type Err = String;

    /// Reads `Mod+Shift+Z`, in any case and with the modifiers in any order.
    /// `Mod+Shift+?` is `Mod+Shift+/`.
    fn from_str(s: &str) -> Result<Chord, String> {
        let mut parts: Vec<&str> = s.split('+').map(str::trim).collect();
        let last = parts.pop().unwrap_or_default();
        let mut chord = Chord::plain(ChordKey::Char(' '));
        for m in parts {
            let held = match m.to_ascii_lowercase().as_str() {
                "mod" => &mut chord.mod_key,
                "sys" => &mut chord.sys,
                "alt" => &mut chord.alt,
                "shift" => &mut chord.shift,
                _ => return Err(format!("chord {s:?}: {m:?} is not Mod, Sys, Alt or Shift")),
            };
            if std::mem::replace(held, true) {
                return Err(format!("chord {s:?}: {m} twice"));
            }
        }
        let mut chars = last.chars();
        chord.key = if let Some(n) = NAMED.iter().find(|n| n.1.eq_ignore_ascii_case(last)) {
            n.0
        } else if let (Some(c), None) = (chars.next(), chars.next())
            && !c.is_control()
        {
            ChordKey::Char(unshifted(c, chord.shift, false))
        } else {
            return Err(format!("chord {s:?}: no key {last:?}"));
        };
        Ok(chord)
    }
}

/// A modifier key on a keyboard, other than Shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModKey {
    /// Command, or Super (the Windows key).
    Command,
    Ctrl,
    /// Alt, or Option.
    Alt,
}

impl ModKey {
    /// Its name in settings.
    pub fn name(self) -> &'static str {
        match self {
            ModKey::Command => "command",
            ModKey::Ctrl => "ctrl",
            ModKey::Alt => "alt",
        }
    }

    pub fn from_name(name: &str) -> Option<ModKey> {
        [ModKey::Command, ModKey::Ctrl, ModKey::Alt].into_iter().find(|k| k.name() == name)
    }
}

/// The modifier keys down during a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Held {
    pub command: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Held {
    fn has(&self, key: ModKey) -> bool {
        match key {
            ModKey::Command => self.command,
            ModKey::Ctrl => self.ctrl,
            ModKey::Alt => self.alt,
        }
    }
}

/// Which keys Mod and Sys are. They always differ, and the key neither uses is
/// `Alt` in chords, so every chord can be typed whatever the choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModKeys {
    mod_key: ModKey,
    sys: ModKey,
}

impl ModKeys {
    /// Mac-style: Mod is Command and Sys is Ctrl.
    pub const MAC: ModKeys = ModKeys { mod_key: ModKey::Command, sys: ModKey::Ctrl };
    /// PC-style: Mod is Ctrl and Sys is Super.
    pub const PC: ModKeys = ModKeys { mod_key: ModKey::Ctrl, sys: ModKey::Command };

    /// None if they're the same key.
    pub fn new(mod_key: ModKey, sys: ModKey) -> Option<ModKeys> {
        (mod_key != sys).then_some(ModKeys { mod_key, sys })
    }

    /// What a profile's `mod_key` and `sys_key` ask for: Mac-style
    /// without them. A Sys that's missing, or the same as Mod, is the usual one
    /// beside that Mod.
    pub fn from_settings(mod_key: Option<ModKey>, sys: Option<ModKey>) -> ModKeys {
        let mod_key = mod_key.unwrap_or(ModKey::Command);
        let usual = if mod_key == ModKey::Ctrl { ModKey::Command } else { ModKey::Ctrl };
        ModKeys { mod_key, sys: sys.filter(|s| *s != mod_key).unwrap_or(usual) }
    }

    pub fn mod_key(&self) -> ModKey {
        self.mod_key
    }

    pub fn sys(&self) -> ModKey {
        self.sys
    }

    /// The key chords' `Alt` is: the one that's neither Mod nor Sys.
    pub fn alt(&self) -> ModKey {
        [ModKey::Alt, ModKey::Command, ModKey::Ctrl]
            .into_iter()
            .find(|k| *k != self.mod_key && *k != self.sys)
            .expect("three keys, two taken")
    }
}

/// A modifier, as keymaps write it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Modifier {
    Mod,
    Sys,
    Alt,
    Shift,
}

impl Modifier {
    const ALL: [(Modifier, &str); 4] =
        [(Modifier::Mod, "Mod"), (Modifier::Sys, "Sys"), (Modifier::Alt, "Alt"), (Modifier::Shift, "Shift")];

    /// Whether it's down, with `held` down and the user's choice of `keys`.
    pub fn is_held(self, held: Held, keys: ModKeys) -> bool {
        match self {
            Modifier::Mod => held.has(keys.mod_key()),
            Modifier::Sys => held.has(keys.sys()),
            Modifier::Alt => held.has(keys.alt()),
            Modifier::Shift => held.shift,
        }
    }
}

impl FromStr for Modifier {
    type Err = String;

    /// Reads `Shift`, in any case.
    fn from_str(s: &str) -> Result<Modifier, String> {
        let found = Modifier::ALL.iter().find(|(_, name)| name.eq_ignore_ascii_case(s));
        found.map(|(m, _)| *m).ok_or_else(|| format!("{s:?} is not Mod, Sys, Alt or Shift"))
    }
}

/// Which modifier, held as the pointer clicks and drags, asks for what. `None` is
/// no key. One modifier may ask for several.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PointerKeys {
    /// `constrain`: a drag keeps to one way, a shape or steps of a turn.
    pub constrain: Option<Modifier>,
    /// `add-to-selection`: a click adds to what's selected, or takes away from it.
    pub add_to_selection: Option<Modifier>,
    /// `duplicate`: a drag moves a copy.
    pub duplicate: Option<Modifier>,
}

impl Default for PointerKeys {
    fn default() -> PointerKeys {
        PointerKeys {
            constrain: Some(Modifier::Shift),
            add_to_selection: Some(Modifier::Shift),
            duplicate: Some(Modifier::Alt),
        }
    }
}

impl PointerKeys {
    /// What `held` asks of the pointer.
    pub fn held(&self, held: Held, keys: ModKeys) -> PointerMods {
        let on = |m: Option<Modifier>| m.is_some_and(|m| m.is_held(held, keys));
        PointerMods {
            constrain: on(self.constrain),
            add_to_selection: on(self.add_to_selection),
            duplicate: on(self.duplicate),
        }
    }

    /// A profile's `pointer`, over the defaults: `{"constrain": "Alt"}`, with
    /// `false` for no key. What it can't mean is left out, and said in `problems`.
    fn read(value: Option<&serde_json::Value>, problems: &mut Vec<String>) -> PointerKeys {
        let mut all = PointerKeys::default();
        for (name, key) in value.and_then(serde_json::Value::as_object).into_iter().flatten() {
            let slot = match name.as_str() {
                "constrain" => &mut all.constrain,
                "add-to-selection" => &mut all.add_to_selection,
                "duplicate" => &mut all.duplicate,
                _ => {
                    problems.push(format!("no pointer modifier {name:?}"));
                    continue;
                }
            };
            match key {
                serde_json::Value::Bool(false) => *slot = None,
                serde_json::Value::String(key) => match key.parse() {
                    Ok(m) => *slot = Some(m),
                    Err(e) => problems.push(format!("{name}: {e}")),
                },
                other => problems.push(format!("{name}: {other} is not a modifier")),
            }
        }
        all
    }
}

/// What the modifiers held ask of a click or a drag, whichever keys they are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PointerMods {
    pub constrain: bool,
    pub add_to_selection: bool,
    pub duplicate: bool,
}

impl PointerMods {
    /// Those held, as events name them.
    pub fn names(self) -> impl Iterator<Item = &'static str> {
        [
            ("constrain", self.constrain),
            ("add_to_selection", self.add_to_selection),
            ("duplicate", self.duplicate),
        ]
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| name)
    }
}

/// How [`Chord::label`] names keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyStyle {
    /// `⇧⌘Z`
    Mac,
    /// `Ctrl+Shift+Z`
    Pc,
}

/// Where a binding holds.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Context {
    /// Everywhere, unless the focus's own context says otherwise.
    Global,
    /// A text field or area has the focus.
    Text,
    /// A terminal has the focus.
    Terminal,
    /// A view an app or web page draws itself has the focus.
    Surface,
    /// This app's window is on top.
    App(String),
}

impl Context {
    /// Whether both can hold at once, so that a chord may mean only one thing
    /// in the two of them. The focus is in one place, and one app is on top.
    pub fn overlaps(&self, other: &Context) -> bool {
        use Context::*;
        match (self, other) {
            (Global, _) | (_, Global) => true,
            (App(a), App(b)) => a == b,
            (App(_), _) | (_, App(_)) => true,
            (a, b) => a == b,
        }
    }
}

impl fmt::Display for Context {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Context::Global => f.write_str("global"),
            Context::Text => f.write_str("text"),
            Context::Terminal => f.write_str("terminal"),
            Context::Surface => f.write_str("surface"),
            Context::App(id) => write!(f, "app:{id}"),
        }
    }
}

impl FromStr for Context {
    type Err = String;

    fn from_str(s: &str) -> Result<Context, String> {
        Ok(match s {
            "global" => Context::Global,
            "text" => Context::Text,
            "terminal" => Context::Terminal,
            "surface" => Context::Surface,
            _ => match s.strip_prefix("app:") {
                Some(id) if !id.is_empty() => Context::App(id.to_owned()),
                _ => return Err(format!("no keymap context {s:?}")),
            },
        })
    }
}

/// Serialized as the string it's written as.
macro_rules! as_string {
    ($($t:ty)*) => {$(
        impl Serialize for $t {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $t {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<$t, D::Error> {
                String::deserialize(d)?.parse().map_err(de::Error::custom)
            }
        }
    )*};
}
as_string!(Action Chord Context);

/// Chords and what they ask for. `None` (`null`) unbinds a chord: in that
/// context it's typing, whatever the contexts and keymaps under it say.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct Bindings(pub BTreeMap<Chord, Option<Action>>);

/// A map that holds no key twice. (JSON allows it, and keeps the last.)
fn unique<'de, D, K, V>(d: D) -> Result<BTreeMap<K, V>, D::Error>
where
    D: Deserializer<'de>,
    K: Deserialize<'de> + Ord + fmt::Display,
    V: Deserialize<'de>,
{
    struct Unique<K, V>(std::marker::PhantomData<(K, V)>);
    impl<'de, K: Deserialize<'de> + Ord + fmt::Display, V: Deserialize<'de>> Visitor<'de> for Unique<K, V> {
        type Value = BTreeMap<K, V>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an object")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((k, v)) = map.next_entry::<K, V>()? {
                if out.contains_key(&k) {
                    return Err(de::Error::custom(format!("{k} is there twice")));
                }
                out.insert(k, v);
            }
            Ok(out)
        }
    }
    d.deserialize_map(Unique(std::marker::PhantomData))
}

impl<'de> Deserialize<'de> for Bindings {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Bindings, D::Error> {
        unique(d).map(Bindings)
    }
}

impl Bindings {
    /// Whether app `app` (its reverse-DNS id) may ship these (its package's
    /// `keymap.json`): keys for its own actions and for the standard editing and
    /// app ones, none of them the system's own. A chord with Mod, Sys or Alt may
    /// ask for any of those; a key alone (or with Shift) only for one of the app's
    /// own actions, named after the last part of its id (`videos.play-pause` for
    /// `org.moxon-os.videos`), and it acts only where the focus isn't typing.
    pub fn check_app(&self, app: &str) -> Result<(), String> {
        let system = Keymap::system();
        let space = app.rsplit('.').next().unwrap_or(app);
        for (chord, action) in &self.0 {
            // (`null` would be lost in db, where it removes a field.)
            let Some(a) = action else { return Err(format!("{chord}: an app can't unbind a key")) };
            if !a.kind().is_apps() {
                return Err(format!("{chord}: {a} is the system's, not an app's to bind"));
            }
            if let Some(Some(taken)) = system.get(&Context::Global, chord)
                && !taken.kind().is_apps()
            {
                return Err(format!("{chord} is the system's, for {taken}"));
            }
            if chord.is_bare() && a.namespace() != Some(space) {
                return Err(format!(
                    "{chord}: a key without Mod, Sys or Alt can only ask for one of the app's own actions ({space}.*)"
                ));
            }
        }
        Ok(())
    }
}

/// Bindings by context, as a keymap file holds them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(transparent)]
pub struct Keymap(pub BTreeMap<Context, Bindings>);

impl<'de> Deserialize<'de> for Keymap {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Keymap, D::Error> {
        unique(d).map(Keymap)
    }
}

/// Whether a profile may have this name: some text, not too long, on one line.
pub fn profile_name(name: &str) -> bool {
    !name.is_empty() && name.chars().count() <= 40 && name.trim() == name && !name.contains(char::is_control)
}

/// A keymap the user can choose: which keys Mod and Sys are, and what it changes
/// in the keys the system and apps come with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub mods: ModKeys,
    /// Its own bindings. `None` unbinds a chord.
    pub keys: Keymap,
    pub pointer: PointerKeys,
}

impl Profile {
    /// The profiles every device has, the first in use until another is chosen.
    /// They can't be changed, only copied.
    pub fn shipped() -> Vec<Profile> {
        [("Default", ModKeys::MAC), ("PC-style", ModKeys::PC)]
            .map(|(name, mods)| Profile {
                name: name.to_owned(),
                mods,
                keys: Keymap::default(),
                pointer: PointerKeys::default(),
            })
            .into()
    }

    /// The profile stored as `value`: `{mod_key, sys_key, keys: {context: {chord:
    /// action}}, pointer: {name: modifier}}`, with `false` for a chord it unbinds, or
    /// a pointer modifier it turns off (db drops a `null`). What it
    /// can't mean is left out, and said in the second part, so one bad line doesn't
    /// take the user's other keys away.
    pub fn read(name: &str, value: &serde_json::Value) -> (Profile, Vec<String>) {
        use serde_json::Value;
        let mut problems = Vec::new();
        let mod_key = |key: &str| value.get(key).and_then(Value::as_str).and_then(ModKey::from_name);
        let mut keys = Keymap::default();
        for (context, bindings) in value.get("keys").and_then(Value::as_object).into_iter().flatten() {
            let context: Context = match context.parse() {
                Ok(c) => c,
                Err(e) => {
                    problems.push(e);
                    continue;
                }
            };
            for (chord, action) in bindings.as_object().into_iter().flatten() {
                match binding(chord, action) {
                    Ok((chord, action)) => {
                        keys.0.entry(context.clone()).or_default().0.insert(chord, action);
                    }
                    Err(e) => problems.push(e),
                }
            }
        }
        let mods = ModKeys::from_settings(mod_key("mod_key"), mod_key("sys_key"));
        let pointer = PointerKeys::read(value.get("pointer"), &mut problems);
        (Profile { name: name.to_owned(), mods, keys, pointer }, problems)
    }
}

/// One of a stored profile's bindings.
fn binding(chord: &str, action: &serde_json::Value) -> Result<(Chord, Option<Action>), String> {
    let c: Chord = chord.parse()?;
    if matches!(c.key, ChordKey::Char(_)) && !(c.mod_key || c.sys || c.alt) {
        return Err(format!("{chord} is typing"));
    }
    match action {
        serde_json::Value::Bool(false) => Ok((c, None)),
        serde_json::Value::String(a) => Ok((c, Some(a.parse()?))),
        other => Err(format!("{chord}: {other} is not an action")),
    }
}

/// A chord that asks for two things at once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    pub chord: Chord,
    pub first: (Context, Action),
    pub second: (Context, Action),
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let ((c1, a1), (c2, a2)) = (&self.first, &self.second);
        write!(f, "{} is {a1} ({c1}) and {a2} ({c2})", self.chord)
    }
}

impl Profile {
    /// Its chords that change which keymap is in use, as the keys pressed for them
    /// are written with another profile's `mods`. They work in every profile, so
    /// the keys that leave one come back to it.
    pub fn switching(&self, mods: ModKeys) -> Vec<(Chord, Action)> {
        let everywhere = self.keys.0.get(&Context::Global).into_iter().flat_map(|b| &b.0);
        everywhere
            .filter_map(|(chord, action)| {
                let action = action.as_ref()?;
                let switches =
                    matches!(action, Action::SwitchKeymap(_) | Action::Standard(Standard::NextKeymap));
                let holds = |key| chord.holds(key, self.mods);
                let held = Held {
                    command: holds(ModKey::Command),
                    ctrl: holds(ModKey::Ctrl),
                    alt: holds(ModKey::Alt),
                    shift: chord.shift,
                };
                switches.then(|| (Chord::pressed(chord.key, held, mods), action.clone()))
            })
            .collect()
    }
}

impl Keymap {
    /// The built-in keymap.
    pub fn system() -> Keymap {
        serde_json::from_str(DEFAULT_KEYMAP).expect("keymap.json is tested")
    }

    /// The built-in keymap with `apps`' own keys, and over them `profile`'s. A chord
    /// the profile binds everywhere means that in every app and text field too,
    /// whatever they had it for; what's typed into a terminal or a view an app
    /// draws itself stays theirs.
    pub fn layered(apps: &[(String, Bindings)], profile: &Keymap) -> Keymap {
        let mut all = Keymap::system();
        all.0.extend(apps.iter().map(|(app, b)| (Context::App(app.clone()), b.clone())));
        let everywhere = profile.0.get(&Context::Global).into_iter().flat_map(|b| &b.0);
        for (chord, _) in everywhere.filter(|(_, a)| a.is_some()) {
            for (context, b) in &mut all.0 {
                if matches!(context, Context::App(_) | Context::Text) {
                    b.0.remove(chord);
                }
            }
        }
        for (context, b) in &profile.0 {
            let under = all.0.entry(context.clone()).or_default();
            under.0.extend(b.0.iter().map(|(chord, action)| (*chord, action.clone())));
        }
        all
    }

    /// What `chord` is bound to in `context` alone: `Some(None)` if it's unbound there.
    pub fn get(&self, context: &Context, chord: &Chord) -> Option<&Option<Action>> {
        self.0.get(context)?.0.get(chord)
    }

    /// Every chord that has two actions in contexts that can hold at once.
    /// Unbinding one isn't a second meaning.
    pub fn conflicts(&self) -> Vec<Conflict> {
        let all: Vec<(&Context, &Chord, &Action)> = self
            .0
            .iter()
            .flat_map(|(c, b)| b.0.iter().filter_map(move |(k, a)| Some((c, k, a.as_ref()?))))
            .collect();
        let mut found = Vec::new();
        for (i, (c1, k1, a1)) in all.iter().enumerate() {
            for (c2, k2, a2) in &all[i + 1..] {
                if k1 == k2 && a1 != a2 && c1.overlaps(c2) {
                    found.push(Conflict {
                        chord: **k1,
                        first: ((*c1).clone(), (*a1).clone()),
                        second: ((*c2).clone(), (*a2).clone()),
                    });
                }
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chord(s: &str) -> Chord {
        s.parse().unwrap()
    }

    #[test]
    fn a_profile_goes_over_apps_keys_and_the_systems() {
        let bindings = |v: serde_json::Value| serde_json::from_value::<Bindings>(v).unwrap();
        let mail =
            ("mail".to_owned(), bindings(serde_json::json!({"Mod+R": "mail.reply", "Mod+J": "mail.junk"})));
        let (profile, problems) = Profile::read(
            "Mine",
            &serde_json::json!({
                "mod_key": "ctrl",
                "keys": {
                    "global": {"Mod+J": "next-window", "Mod+Up": "open", "Mod+W": false, "Sys+9": "switch-keymap:Default"},
                    "app:mail": {"Mod+W": "mail.archive"},
                },
            }),
        );
        assert_eq!(problems, [] as [String; 0]);
        assert_eq!(profile.mods, ModKeys::PC);
        let all = Keymap::layered(&[mail], &profile.keys);
        let at = |context: &str, c: &str| all.get(&context.parse().unwrap(), &chord(c)).cloned();
        let action = |id: &str| Some(Some(id.parse::<Action>().unwrap()));
        assert_eq!(at("app:mail", "Mod+R"), action("mail.reply"), "an app's own stay");
        assert_eq!(at("global", "Mod+Q"), action("quit-app"), "as do the system's");
        assert_eq!(at("global", "Mod+J"), action("next-window"));
        assert_eq!(at("app:mail", "Mod+J"), None, "what's bound everywhere is, in apps too");
        assert_eq!(at("text", "Mod+Up"), None, "and in text");
        assert_eq!(at("global", "Mod+W"), Some(None), "unbound");
        assert_eq!(at("app:mail", "Mod+W"), action("mail.archive"), "and free for an app");
        assert_eq!(Keymap::layered(&[], &Keymap::default()), Keymap::system());
    }

    #[test]
    fn a_profiles_bad_lines_are_left_out() {
        let value = serde_json::json!({
            "mod_key": "hyper",
            "keys": {"global": {"Mod+K": "undo", "K": "undo", "Mod+KK": "undo", "Mod+L": "nope", "Mod+M": 3}, "moon": {}},
        });
        let (profile, problems) = Profile::read("Mine", &value);
        assert_eq!(profile.mods, ModKeys::MAC);
        assert_eq!(profile.keys.0[&Context::Global].0.len(), 1);
        assert_eq!(problems.len(), 5, "{problems:?}");
        assert_eq!(Profile::read("Mine", &serde_json::json!("x")).0.keys, Keymap::default());
    }

    #[test]
    fn a_profile_says_what_modifiers_ask_of_the_pointer() {
        let read = |v: serde_json::Value| Profile::read("Mine", &serde_json::json!({"pointer": v}));
        let held = |p: &Profile, held: Held| p.pointer.held(held, p.mods).names().collect::<Vec<_>>();
        let shift = Held { shift: true, ..Held::default() };
        let alt = Held { alt: true, ..Held::default() };
        let command = Held { command: true, ..Held::default() };
        let (usual, problems) = Profile::read("Mine", &serde_json::json!({}));
        assert!(problems.is_empty());
        assert_eq!(held(&usual, shift), ["constrain", "add_to_selection"]);
        assert_eq!(held(&usual, alt), ["duplicate"]);
        assert!(held(&usual, command).is_empty());
        let (own, problems) = read(serde_json::json!({"constrain": "mod", "duplicate": false}));
        assert!(problems.is_empty());
        assert_eq!(held(&own, command), ["constrain"]);
        assert_eq!(held(&own, shift), ["add_to_selection"], "what it doesn't say stays");
        assert!(held(&own, alt).is_empty());
        // Whichever key Mod is.
        assert_eq!(own.pointer.held(Held { ctrl: true, ..Held::default() }, ModKeys::PC).names().count(), 1);
        let (bad, problems) = read(serde_json::json!({"constrain": "Hyper", "duplicate": 3, "spin": "Alt"}));
        assert_eq!((bad.pointer, problems.len()), (PointerKeys::default(), 3), "{problems:?}");
    }

    #[test]
    fn switching_names_its_profile() {
        let a: Action = "switch-keymap:PC-style".parse().unwrap();
        assert_eq!(
            (a.profile(), a.kind(), a.id()),
            (Some("PC-style"), ActionKind::System, "switch-keymap:PC-style")
        );
        assert_eq!(a.label(), "Use the PC-style Keymap");
        assert_eq!("mail.mark-read".parse::<Action>().unwrap().label(), "Mark Read");
        for bad in ["switch-keymap:", "switch-keymap", "switch-keymap: x"] {
            assert!(bad.parse::<Action>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn chords_read_and_write_the_same() {
        for s in [
            "Mod+Shift+Z",
            "Mod+Sys+Alt+Shift+Left",
            "Mod+Space",
            "Mod+/",
            "Mod+-",
            "Mod+=",
            "Mod+Plus",
            "Mod+,",
            "Mod+1",
            "Escape",
            "PageDown",
            "Shift+PrintScreen",
            "Mod+`",
            "É",
        ] {
            assert_eq!(chord(s).to_string(), s);
        }
        // Any case and order; a shifted sign is its key.
        assert_eq!(chord("shift+mod+z"), chord("Mod+Shift+Z"));
        assert_eq!(chord("Mod+Shift+?"), chord("Mod+Shift+/"));
        assert_eq!(chord("Mod + pageup"), chord("Mod+PageUp"));
        for bad in ["", "Mod", "Mod+", "Cmd+N", "Ctrl+N", "Mod+Mod+N", "Mod+NN", "Mod++"] {
            assert!(bad.parse::<Chord>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_press_is_the_chord_whatever_character_it_types() {
        let press = |c, held| Chord::pressed(ChordKey::Char(c), held, ModKeys::MAC).to_string();
        let command = Held { command: true, ..Held::default() };
        let shift = Held { shift: true, ..Held::default() };
        let ctrl_option = Held { ctrl: true, alt: true, ..Held::default() };
        assert_eq!(press('z', command), "Mod+Z");
        // Caps Lock types a capital without Shift.
        assert_eq!(press('Z', command), "Mod+Z");
        assert_eq!(press('Z', Held { shift: true, ..command }), "Mod+Shift+Z");
        assert_eq!(press('!', Held { shift: true, ..ctrl_option }), "Sys+Alt+Shift+1");
        assert_eq!(press('1', ctrl_option), "Sys+Alt+1");
        assert_eq!(press('?', shift), "Shift+/");
        // Option characters, with and without Shift.
        assert_eq!(press('ˆ', ctrl_option), "Sys+Alt+I");
        assert_eq!(press('ø', ctrl_option), "Sys+Alt+O");
        assert_eq!(press('Ø', Held { shift: true, ..ctrl_option }), "Sys+Alt+Shift+O");
        assert_eq!(press('∏', Held { shift: true, ..ctrl_option }), "Sys+Alt+Shift+P");
        assert_eq!(press('⁄', Held { shift: true, ..ctrl_option }), "Sys+Alt+Shift+1");
        // Without Option, they're themselves.
        assert_eq!(press('ø', command), "Mod+Ø");
    }

    #[test]
    fn the_option_characters_line_up_with_their_keys() {
        for (keys, plain, shifted) in OPTION {
            let n = keys.chars().count();
            assert_eq!((plain.chars().count(), shifted.chars().count()), (n, n), "{keys}");
        }
    }

    #[test]
    fn mod_and_sys_are_the_users_choice() {
        let ctrl = Held { ctrl: true, ..Held::default() };
        let press = |held, keys| Chord::pressed(ChordKey::Char('n'), held, keys).to_string();
        assert_eq!(press(ctrl, ModKeys::MAC), "Sys+N");
        assert_eq!(press(ctrl, ModKeys::PC), "Mod+N");
        assert_eq!(ModKeys::new(ModKey::Ctrl, ModKey::Ctrl), None);
        // With Alt taken, the key left over is Alt, so every chord can be typed.
        let alt = ModKeys::new(ModKey::Alt, ModKey::Ctrl).unwrap();
        assert_eq!(press(Held { command: true, ..Held::default() }, alt), "Alt+N");
        assert_eq!(press(Held { alt: true, ..Held::default() }, alt), "Mod+N");
        // From settings, whatever they hold.
        let set = ModKeys::from_settings;
        assert_eq!(set(None, None), ModKeys::MAC);
        assert_eq!(set(Some(ModKey::Ctrl), None), ModKeys::PC);
        assert_eq!(set(Some(ModKey::Ctrl), Some(ModKey::Ctrl)), ModKeys::PC);
        assert_eq!(set(None, Some(ModKey::Alt)).sys(), ModKey::Alt);
        assert_eq!(ModKey::from_name("alt"), Some(ModKey::Alt));
        assert_eq!(ModKey::from_name("super"), None);
    }

    #[test]
    fn labels_name_the_keys_pressed() {
        let z = chord("Mod+Shift+Z");
        assert_eq!(z.label(ModKeys::MAC, KeyStyle::Mac), "⇧⌘Z");
        assert_eq!(z.label(ModKeys::PC, KeyStyle::Pc), "Ctrl+Shift+Z");
        assert_eq!(z.label(ModKeys::MAC, KeyStyle::Pc), "Super+Shift+Z");
        let left = chord("Mod+Sys+Left");
        assert_eq!(left.label(ModKeys::MAC, KeyStyle::Mac), "⌃⌘←");
        assert_eq!(left.label(ModKeys::PC, KeyStyle::Pc), "Ctrl+Super+Left");
        assert_eq!(chord("Mod+Space").label(ModKeys::MAC, KeyStyle::Mac), "⌘Space");
        assert_eq!(chord("Escape").label(ModKeys::PC, KeyStyle::Pc), "Esc");
    }

    #[test]
    fn actions_are_standard_or_an_apps_own() {
        assert_eq!("undo".parse(), Ok(Action::Standard(Standard::Undo)));
        assert_eq!("mail.archive".parse(), Ok(Action::App("mail.archive".into())));
        for bad in ["archive", "", "Mail.archive", "mail.", ".archive", "mail.a.b", "mail.mark--done"] {
            assert!(bad.parse::<Action>().is_err(), "{bad:?}");
        }
        let mut ids: Vec<&str> = Standard::ALL.iter().map(|a| a.id()).collect();
        assert!(ids.iter().all(|id| is_kebab(id)), "{ids:?}");
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), Standard::ALL.len(), "an id is there twice");
    }

    #[test]
    fn no_chord_in_the_default_keymap_has_two_actions() {
        let keymap: Keymap = serde_json::from_str(DEFAULT_KEYMAP).unwrap();
        let conflicts: Vec<String> = keymap.conflicts().iter().map(Conflict::to_string).collect();
        assert!(conflicts.is_empty(), "{conflicts:#?}");
        assert!(keymap.0.keys().all(|c| !matches!(c, Context::App(_))), "apps bring their own");
    }

    #[test]
    fn conflicts_are_found_where_contexts_overlap() {
        let found = |s: &str| serde_json::from_str::<Keymap>(s).unwrap().conflicts().len();
        assert_eq!(found(r#"{"global": {"Mod+N": "new-document"}, "text": {"Mod+N": "open"}}"#), 1);
        assert_eq!(found(r#"{"text": {"Mod+N": "open"}, "app:a": {"Mod+N": "a.new"}}"#), 1);
        // The same thing twice, unbinding, and places that are never both on.
        assert_eq!(found(r#"{"global": {"Mod+N": "open"}, "text": {"Mod+N": "open"}}"#), 0);
        assert_eq!(found(r#"{"global": {"Mod+N": "open"}, "text": {"Mod+N": null}}"#), 0);
        assert_eq!(found(r#"{"terminal": {"Mod+N": "open"}, "text": {"Mod+N": "save"}}"#), 0);
        assert_eq!(found(r#"{"app:b": {"Mod+N": "b.new"}, "app:a": {"Mod+N": "a.new"}}"#), 0);
    }

    #[test]
    fn a_chord_written_twice_is_refused() {
        let read = |s: &str| serde_json::from_str::<Keymap>(s);
        let err = read(r#"{"global": {"Mod+Shift+/": "open", "Mod+Shift+?": "save"}}"#).unwrap_err();
        assert!(err.to_string().contains("Mod+Shift+/ is there twice"), "{err}");
        assert!(read(r#"{"global": {"Mod+N": "no-such-action"}}"#).is_err());
        assert!(read(r#"{"dialog": {}}"#).is_err());
    }

    /// The reference lists every standard action, and every key of the keymap.
    #[test]
    fn the_docs_list_every_action_and_chord() {
        let docs = include_str!("../../../docs/keymap.md");
        for a in Standard::ALL {
            assert!(docs.contains(&format!("`{}`", a.id())), "docs/keymap.md doesn't list `{}`", a.id());
        }
        for (context, bindings) in Keymap::system().0 {
            for (chord, action) in bindings.0 {
                let Some(action) = action else { continue };
                let row = docs.lines().find(|l| {
                    l.starts_with('|')
                        && l.contains(&format!("`{action}`"))
                        && l.contains(&format!("`{chord}`"))
                });
                assert!(row.is_some(), "docs/keymap.md: no row with `{action}` and `{chord}` ({context})");
            }
        }
    }

    #[test]
    fn an_app_binds_only_its_own_and_the_standard_app_actions() {
        let check =
            |json: &str| serde_json::from_str::<Bindings>(json).unwrap().check_app("org.moxon-os.mail");
        assert_eq!(
            check(r#"{"Mod+Shift+A": "mail.archive", "Mod+R": "mail.reply", "Mod+Y": "redo"}"#),
            Ok(())
        );
        for (bad, why) in [
            (r#"{"Mod+Shift+A": "quit-app"}"#, "not an app's to bind"),
            (r#"{"Mod+Q": "mail.archive"}"#, "for quit-app"),
            (r#"{"Mod+Tab": "mail.archive"}"#, "for next-window"),
            (r#"{"Mod+N": null}"#, "can't unbind"),
        ] {
            assert!(check(bad).unwrap_err().contains(why), "{bad}");
        }
    }

    #[test]
    fn every_apps_keymap_can_be_installed() {
        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).ok();
        let mut found = 0;
        for dir in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps")).unwrap() {
            let dir = dir.unwrap().path();
            let Some(keys) = read(dir.join("keymap.json")) else { continue };
            let package: serde_json::Value =
                serde_json::from_str(&read(dir.join("package.json")).unwrap()).unwrap();
            let id = package.pointer("/moxon/id").and_then(|v| v.as_str()).unwrap();
            let checked = serde_json::from_str::<Bindings>(&keys)
                .map_err(|e| e.to_string())
                .and_then(|b| b.check_app(id));
            assert_eq!(checked, Ok(()), "{}", dir.display());
            found += 1;
        }
        assert!(found > 5, "{found} keymaps");
    }

    #[test]
    fn an_app_binds_a_key_alone_only_to_its_own_action() {
        let check = |app: &str, json: &str| serde_json::from_str::<Bindings>(json).unwrap().check_app(app);
        assert_eq!(
            check(
                "org.moxon-os.videos",
                r#"{"Space": "videos.play-pause", "K": "videos.play-pause", "Shift+J": "videos.skip-back", "0": "videos.to-start", "Home": "videos.to-start"}"#
            ),
            Ok(())
        );
        assert_eq!(check("org.moxon-os.shader-lab", r#"{"Space": "shader-lab.flip"}"#), Ok(()));
        for (bad, why) in [
            (r#"{"A": "mail.archive"}"#, "the app's own actions (videos.*)"),
            (r#"{"A": "redo"}"#, "the app's own actions"),
            (r#"{"Delete": "delete"}"#, "the app's own actions"),
            (r#"{"Tab": "videos.next"}"#, "for next-control"),
            (r#"{"Escape": "videos.stop"}"#, "for cancel"),
        ] {
            assert!(check("org.moxon-os.videos", bad).unwrap_err().contains(why), "{bad}");
        }
    }

    #[test]
    fn a_bare_key_is_one_without_mod_sys_or_alt() {
        assert!(chord("K").is_bare());
        assert!(chord("Shift+K").is_bare());
        assert!(chord("Space").is_bare());
        for c in ["Mod+K", "Sys+K", "Alt+K", "Mod+Shift+K"] {
            assert!(!chord(c).is_bare(), "{c}");
        }
        assert_eq!("videos.play-pause".parse::<Action>().unwrap().namespace(), Some("videos"));
        assert_eq!(Action::from(Standard::Undo).namespace(), None);
    }
}
