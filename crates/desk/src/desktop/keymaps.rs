//! Keymap profiles: the one in use, switching to another, and what Settings asks
//! to show and change them.

use std::collections::{BTreeMap, BTreeSet};

use protocol::keymap::{
    Action, ActionKind, Bindings, Chord, Context, KeyStyle, Keymap, ModKey, ModKeys, Profile, Standard,
};
use protocol::scene::{
    CaptureChordParams, CapturedChord, DescribeKeymapParams, KeymapAction, KeymapDescription, KeymapKeys,
    KeymapKind, KeysFrom,
};

use super::*;

/// The setting that names the profile in use.
pub const CHOSEN_KEY: &str = "input.keymap";
/// What a setting that holds one of the user's own profiles starts with, before
/// its name.
pub const PROFILE_PREFIX: &str = "input.keymaps/";

/// The profiles there are, the one in use, and the keys apps came with.
pub(super) struct Keymaps {
    /// The shipped ones, then the user's by name.
    profiles: Vec<Profile>,
    /// The name of the one in use.
    chosen: String,
    /// The `input.keymap` setting's document, once there is one.
    doc: Option<String>,
    apps: Vec<(String, Bindings)>,
    /// A `capture_chord` waiting for its keys.
    capturing: Option<Capturing>,
}

struct Capturing {
    /// The request.
    id: u64,
    /// The window the keys are for.
    window: u64,
}

impl Keymaps {
    pub fn new() -> Keymaps {
        let profiles = Profile::shipped();
        Keymaps { chosen: profiles[0].name.clone(), profiles, doc: None, apps: Vec::new(), capturing: None }
    }

    /// The profile in use: `own`, a keyboard's, if there is one, or else the one
    /// chosen; the first if that's gone.
    fn current(&self, own: Option<&str>) -> &Profile {
        let own = own.and_then(|name| self.named(name));
        own.or_else(|| self.named(&self.chosen)).unwrap_or(&self.profiles[0])
    }

    fn named(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }
}

/// How keys are written with `mods`: as a Mac does where Mod is Command, and
/// otherwise as a PC does.
pub(super) fn style(mods: ModKeys) -> KeyStyle {
    if mods.mod_key() == ModKey::Command { KeyStyle::Mac } else { KeyStyle::Pc }
}

impl Desktop {
    /// Take the user's profiles, and which one is in use, in place of those before.
    pub(super) fn take_keymaps(&mut self, chosen: Option<String>, doc: Option<String>, own: Vec<Profile>) {
        let mut profiles = Profile::shipped();
        for p in own {
            if !profiles.iter().any(|s| s.name == p.name) {
                profiles.push(p);
            }
        }
        self.keymaps.chosen = chosen.unwrap_or_else(|| profiles[0].name.clone());
        self.keymaps.profiles = profiles;
        self.keymaps.doc = doc;
        self.apply_keymap();
    }

    /// Take the keys apps' packages give their actions, in place of those before.
    pub(super) fn take_app_keymaps(&mut self, keymaps: Vec<(String, Bindings)>) {
        self.keymaps.apps = keymaps;
        self.apply_keymap();
    }

    pub(super) fn apply_keymap(&mut self) {
        let profile = self.keymaps.current(self.devices.profile());
        log::info!(
            "desktop: the {} keymap: Mod is {:?}, Sys is {:?}",
            profile.name,
            profile.mods.mod_key(),
            profile.mods.sys()
        );
        self.mod_keys = profile.mods;
        self.pointer_keys = profile.pointer;
        let mut keymap = Keymap::layered(&self.keymaps.apps, &profile.keys);
        // The keys that switch keymaps in any of them, where this one has no use
        // for them (or turns them off).
        let everywhere = keymap.0.entry(Context::Global).or_default();
        for (chord, action) in self.keymaps.profiles.iter().flat_map(|p| p.switching(profile.mods)) {
            everywhere.0.entry(chord).or_insert(Some(action));
        }
        self.keymap = keymap;
    }

    /// Use the profile after the one in use (but on a keyboard with its own).
    pub(super) fn next_keymap(&mut self) {
        let k = &self.keymaps;
        let at = k.profiles.iter().position(|p| p.name == k.current(None).name).unwrap_or(0);
        let next = k.profiles[(at + 1) % k.profiles.len()].name.clone();
        self.switch_keymap(&next);
    }

    /// Use profile `name`, say so on screen, and keep it as the setting. False if
    /// there's none by that name.
    pub(super) fn switch_keymap(&mut self, name: &str) -> bool {
        if self.keymaps.named(name).is_none() {
            log::warn!("desktop: no keymap {name:?}");
            return false;
        }
        self.keymaps.chosen = name.to_owned();
        self.apply_keymap();
        let (method, params) = match &self.keymaps.doc {
            Some(doc) => ("update", json!({"id": doc, "patch": {"value": name}})),
            None => ("create", json!({"type": "Setting", "data": {"key": CHOSEN_KEY, "value": name}})),
        };
        self.request(None, protocol::db::SERVICE, method, params);
        self.show_note(&format!("{name} Keymap"));
        true
    }

    /// `describe_keymap`, from Settings.
    pub(super) fn describe_keymap(&self, p: &DescribeKeymapParams) -> KeymapDescription {
        let shipped = Profile::shipped();
        let profile = shipped
            .iter()
            .find(|s| s.name == p.name)
            .cloned()
            .unwrap_or_else(|| Profile::read(&p.name, p.value.as_ref().unwrap_or(&Value::Null)).0);
        let now = Keymap::layered(&self.keymaps.apps, &profile.keys);
        let before = Keymap::layered(&self.keymaps.apps, &Keymap::default());
        let keys = |all: &Keymap, action: &Action, app: Option<&str>| {
            let mut found: Vec<(Chord, KeymapKeys)> = Vec::new();
            for (context, bindings) in &all.0 {
                let here = match context {
                    Context::App(a) => app == Some(a),
                    _ => app.is_none(),
                };
                if !here {
                    continue;
                }
                for (chord, _) in bindings.0.iter().filter(|(_, a)| a.as_ref() == Some(action)) {
                    let from = if before.get(context, chord) != Some(&Some(action.clone())) {
                        KeysFrom::Profile
                    } else if app.is_some() {
                        KeysFrom::App
                    } else {
                        KeysFrom::Default
                    };
                    let keys = KeymapKeys {
                        chord: chord.to_string(),
                        label: chord.label(profile.mods, style(profile.mods)),
                        context: context.to_string(),
                        from,
                    };
                    found.push((*chord, keys));
                }
            }
            // The simplest first, as menus show.
            found.sort_by_key(|(k, _)| (!k.mod_key, k.sys, k.alt, k.shift, *k));
            found.into_iter().map(|(_, k)| k).collect::<Vec<_>>()
        };
        let describe = |action: &Action, label: String, app: Option<&str>| KeymapAction {
            action: action.to_string(),
            label,
            kind: match action.kind() {
                ActionKind::System => KeymapKind::System,
                ActionKind::Window => KeymapKind::Window,
                ActionKind::Navigation => KeymapKind::Navigation,
                ActionKind::Edit => KeymapKind::Edit,
                ActionKind::App => KeymapKind::App,
            },
            app: app.map(str::to_owned),
            keys: keys(&now, action, app),
            defaults: keys(&before, action, app),
        };
        let mut actions: Vec<KeymapAction> = Standard::ALL
            .iter()
            .map(|&a| describe(&a.into(), a.label().to_owned(), None))
            .chain(self.keymaps.profiles.iter().filter_map(|p| {
                let action: Action = format!("switch-keymap:{}", p.name).parse().ok()?;
                Some(describe(&action, action.label(), None))
            }))
            .collect();
        for (app, own) in self.app_actions(&before, &now) {
            actions.extend(own.iter().map(|(a, label)| describe(a, label.clone(), Some(&app))));
        }
        KeymapDescription {
            mod_key: profile.mods.mod_key().name().to_owned(),
            sys_key: profile.mods.sys().name().to_owned(),
            shipped: shipped.into_iter().map(|p| p.name).collect(),
            actions,
        }
    }

    /// Each app's own actions: those with keys in `before` or `now`, and those its
    /// open windows declare, which say what they're called.
    fn app_actions(&self, before: &Keymap, now: &Keymap) -> BTreeMap<String, BTreeMap<Action, String>> {
        let mut apps: BTreeMap<String, BTreeMap<Action, String>> = BTreeMap::new();
        for (context, bindings) in before.0.iter().chain(&now.0) {
            let Context::App(app) = context else { continue };
            let bound: BTreeSet<&Action> = bindings.0.values().flatten().collect();
            for a in bound {
                apps.entry(app.clone()).or_default().insert(a.clone(), a.label());
            }
        }
        let windows = self.scene.top_level().iter().copied().filter(|&f| wm::is_window(&self.scene, f));
        for frame in windows {
            let Some(app) = self.apps.window_of(frame).and_then(|w| self.apps.app_of_window(w)) else {
                continue;
            };
            for a in self.window_actions(frame) {
                let Ok(action) = a.action.parse::<Action>() else { continue };
                let own = apps.entry(app.clone()).or_default();
                // A standard one without keys of the app's own is listed once, for every app.
                if matches!(action, Action::App(_)) || own.contains_key(&action) {
                    own.insert(action, a.label);
                }
            }
        }
        apps.retain(|_, own| !own.is_empty());
        apps
    }

    /// Whether `window` is the app's that asks.
    pub(super) fn is_window_of(&self, from: &Sender, window: u64) -> bool {
        let theirs = self.apps.app_of_window(window);
        matches!(from, Sender::App { app, .. } if theirs.as_ref() == Some(app))
    }

    /// `capture_chord`, from Settings: request `id` is answered by the next keys.
    pub(super) fn capture_chord(
        &mut self,
        id: u64,
        from: &Sender,
        p: &CaptureChordParams,
    ) -> Result<(), String> {
        if !self.is_window_of(from, p.window) {
            return Err(format!("no window {} of yours", p.window));
        }
        self.end_capture(None);
        self.keymaps.capturing = Some(Capturing { id, window: p.window });
        Ok(())
    }

    /// Whether `chord` was pressed for Settings, which hears of it rather than it
    /// doing anything.
    pub(super) fn captured(&mut self, chord: &Chord) -> bool {
        let Some(c) = &self.keymaps.capturing else { return false };
        let on_top = self.top_window().and_then(|f| self.apps.window_of(f));
        if on_top != Some(c.window) {
            self.end_capture(None);
            return false;
        }
        if chord.mod_key || chord.sys || chord.alt {
            self.end_capture(Some(chord));
        } else if chord.key == protocol::keymap::ChordKey::Escape {
            self.end_capture(None);
        }
        // Any other key alone is typing, which no action may have: it goes on waiting.
        true
    }

    /// Answer the waiting `capture_chord`, if there is one, with `chord`.
    pub(super) fn end_capture(&mut self, chord: Option<&Chord>) {
        if let Some(c) = self.keymaps.capturing.take() {
            let result = Ok(json!(CapturedChord { chord: chord.map(Chord::to_string) }));
            self.outbox.push(Out::Respond { id: c.id, result });
        }
    }

    /// Settings stopped waiting for request `id`. Whether that was a capture.
    pub(super) fn cancel_capture(&mut self, id: u64) -> bool {
        self.keymaps.capturing.take_if(|c| c.id == id).is_some()
    }
}
