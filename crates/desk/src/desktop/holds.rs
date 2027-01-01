//! Held actions (`"held": true` in an app's `actions`): begun as their keys go
//! down, and ended as they come up, or as soon as the action couldn't begin any
//! more, whatever the reason. Each `begin` an app hears has its `end`.

use protocol::keymap::Action;

use super::*;

/// An action whose key is down.
pub(super) struct Hold {
    key: Key,
    /// The modifiers held as it was pressed: letting go of one ends it too.
    mods: Mods,
    action: Action,
    /// The node that declared it, which hears.
    node: NodeId,
    /// Not ended yet. An ended one stays until its key comes up, so the key's
    /// repeats do nothing.
    on: bool,
}

impl Desktop {
    /// Begin `action`, asked for by `key` with `mods`, if it's one the top window's
    /// app holds and can do now. Whether it is.
    pub(super) fn begin_hold(&mut self, action: &Action, key: Key, mods: Mods) -> bool {
        let Some((node, _)) = self.declared(action).filter(|(_, a)| a.enabled && a.held) else {
            return false;
        };
        // Another key for it may be down already.
        if !self.is_held(node, action) {
            let reply = self.apps.action_event(node, action, Some("begin"));
            self.send(reply);
        }
        self.holds.push(Hold { key, mods, action: action.clone(), node, on: true });
        true
    }

    /// Whether `key` is down for a held action, or was for one that ended: its
    /// repeats are nothing to anyone, so a backend needn't send them.
    pub fn holds(&self, key: Key) -> bool {
        self.holds.iter().any(|h| h.key == key)
    }

    /// `key` was let go.
    pub(super) fn key_up(&mut self, key: Key) {
        self.end_holds(|_, h| h.key == key);
        self.holds.retain(|h| h.key != key);
        self.release_surface_keys(|_, k| k == key);
    }

    /// The keyboard went elsewhere: no key is down here any more.
    pub(super) fn keys_up(&mut self) {
        self.end_holds(|_, _| true);
        self.holds.clear();
        self.release_surface_keys(|_, _| true);
    }

    /// End what's held with a modifier that isn't held now.
    pub(super) fn end_holds_without_mods(&mut self) {
        let now = self.seat.mods();
        self.end_holds(|_, h| {
            let m = h.mods;
            (m.ctrl && !now.ctrl) || (m.alt && !now.alt) || (m.shift && !now.shift) || (m.logo && !now.logo)
        });
    }

    /// End what couldn't begin any more: another window is on top, a dialog, menu
    /// or prompt has the keyboard, or the app doesn't do it now.
    pub(super) fn end_lapsed_holds(&mut self) {
        if self.holds.iter().any(|h| h.on) {
            self.end_holds(Desktop::lapsed);
        }
    }

    fn lapsed(&self, h: &Hold) -> bool {
        self.menu.is_some()
            || !self.prompts.is_empty()
            || self.asleep()
            // A key alone is typing again.
            || (self.chord(h.key, h.mods).is_bare() && self.focus_context().is_some())
            || !self.declared(&h.action).is_some_and(|(n, a)| n == h.node && a.enabled && a.held)
    }

    fn is_held(&self, node: NodeId, action: &Action) -> bool {
        self.holds.iter().any(|h| h.on && h.node == node && h.action == *action)
    }

    fn end_holds(&mut self, over: impl Fn(&Desktop, &Hold) -> bool) {
        let over: Vec<bool> = self.holds.iter().map(|h| h.on && over(self, h)).collect();
        let mut ended: Vec<(NodeId, Action)> = Vec::new();
        for (h, _) in self.holds.iter_mut().zip(over).filter(|(_, over)| *over) {
            h.on = false;
            let what = (h.node, h.action.clone());
            if !ended.contains(&what) {
                ended.push(what);
            }
        }
        for (node, action) in ended {
            // Another key may still hold it.
            if !self.is_held(node, &action) {
                let reply = self.apps.action_event(node, &action, Some("end"));
                self.send(reply);
            }
        }
    }
}
