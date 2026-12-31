//! The apps that were open, kept across restarts.
//!
//! The compositor reports its windows as they change (`windows`, see
//! `protocol::session`). [`Keeper`] keeps the last report in a file, and once a
//! compositor has started and asked for it (`saved_windows`), says which apps to
//! start again: after session restarts (a new build, a reboot) and after the
//! compositor alone does, as apps' windows end with it.
//!
//! A report is written only once it's [`SETTLED`]: when the whole device stops,
//! apps may go before session hears of it, and their windows closing then isn't
//! the user quitting them.
//!
//! What an app keeps with its windows (`keep_window`, the document each shows) is
//! in the report too, and waits for the app to ask for it (`kept`) once it has been
//! started again. Started any other way, it's told of nothing.
//!
//! An app that takes the desktop down with it mustn't do so at every start. So the
//! file says while apps are being tried ([`TRIAL`]), and if session or the
//! compositor dies in that time, they're not started again.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use protocol::session::WindowLayout;
use serde::{Deserialize, Serialize};

/// How old a report is before it's written.
const SETTLED: Duration = Duration::from_secs(1);
/// How long the desktop has to last with the apps started again.
const TRIAL: Duration = Duration::from_secs(60);
/// How long a compositor that never asks for the windows (an older one) has to be
/// up before apps start anyway.
const SILENT: Duration = Duration::from_secs(20);
/// Most windows kept.
const MAX_WINDOWS: usize = 200;

/// What the file holds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Saved {
    /// The apps were started again, and the desktop hasn't yet lasted [`TRIAL`].
    trying: bool,
    layout: WindowLayout,
}

#[derive(Debug, Default)]
pub struct Keeper {
    /// Where to keep them; `None` keeps them only while session runs.
    file: Option<PathBuf>,
    now: Saved,
    written: Saved,
    /// When the newest report came, while it isn't written.
    changed: Option<Instant>,
    /// There are apps to start again, once they can be.
    pending: bool,
    /// When they were, while they're on trial.
    tried: Option<Instant>,
    /// The compositor running now has asked for the windows.
    asked: bool,
    /// What the windows of the apps started again kept, until each app asks.
    kept: HashMap<String, Vec<Option<String>>>,
}

impl Keeper {
    /// Read the windows kept in `file`.
    pub fn load(file: Option<PathBuf>) -> Keeper {
        let saved = file.as_ref().and_then(|f| {
            let text = std::fs::read(f).ok()?;
            serde_json::from_slice::<Saved>(&text)
                .inspect_err(|e| say!("{}: {e}; no apps to open again", f.display()))
                .ok()
        });
        let written = saved.unwrap_or_default();
        let mut now = written.clone();
        // The system's apps by the ids they have now.
        now.layout.rename_apps();
        if now.trying {
            say!("the desktop didn't last with the apps that were open, so they stay closed");
            now = Saved::default();
        }
        let pending = !now.layout.windows.is_empty();
        Keeper { file, now, written, pending, ..Keeper::default() }
    }

    /// The compositor's report.
    pub fn report(&mut self, mut layout: WindowLayout, now: Instant) {
        layout.windows.retain(|w| super::valid_app_id(&w.app));
        layout.windows.truncate(MAX_WINDOWS);
        self.now.layout = layout;
        self.changed = Some(now);
    }

    /// The compositor is up and asks what was open.
    pub fn asked(&mut self) -> &WindowLayout {
        self.asked = true;
        &self.now.layout
    }

    /// Whether apps can open windows, with the compositor up for `up`.
    pub fn ready(&self, up: Option<Duration>) -> bool {
        up.is_some_and(|up| self.asked || up >= SILENT)
    }

    /// The compositor exited. Whether its apps should start again with the next;
    /// if not (they were on trial), the ones to close are the ones this returns.
    pub fn compositor_gone(&mut self) -> Result<(), Vec<String>> {
        self.asked = false;
        if self.tried.take().is_some() {
            say!("the compositor didn't last with the apps that were open, so they're closed");
            let apps = self.apps();
            self.now = Saved::default();
            self.pending = false;
            self.kept.clear();
            self.write();
            return Err(apps);
        }
        self.pending = !self.now.layout.windows.is_empty();
        Ok(())
    }

    /// The apps to start now, if there are any and they `can` start.
    pub fn take_apps(&mut self, can: bool, now: Instant) -> Vec<String> {
        if !(self.pending && can) {
            return Vec::new();
        }
        self.pending = false;
        self.tried = Some(now);
        self.now.trying = true;
        // At once: whatever they do next, the file has to say so.
        self.write();
        let mut windows: Vec<_> = self.now.layout.windows.iter().collect();
        windows.sort_by_key(|w| w.nth);
        self.kept.clear();
        for w in windows {
            self.kept.entry(w.app.clone()).or_default().push(w.state.clone());
        }
        self.apps()
    }

    /// What `app`'s windows kept before the restart, in the order they opened: once,
    /// and only for an app started again lately.
    pub fn take_kept(&mut self, app: &str) -> Vec<Option<String>> {
        self.kept.remove(app).unwrap_or_default()
    }

    /// The apps with windows, those at the bottom first.
    fn apps(&self) -> Vec<String> {
        let mut apps: Vec<String> = Vec::new();
        for w in &self.now.layout.windows {
            if !apps.contains(&w.app) {
                apps.push(w.app.clone());
            }
        }
        apps
    }

    /// Write what has settled by `now`.
    pub fn tick(&mut self, now: Instant) {
        if self.tried.is_some_and(|t| now.duration_since(t) >= TRIAL) {
            self.tried = None;
            self.now.trying = false;
            // An app that hasn't asked by now doesn't: not for the user's next launch.
            self.kept.clear();
            // With the newest report, if that has settled; else soon, with it.
            self.changed.get_or_insert(now - SETTLED);
        }
        if self.changed.is_some_and(|t| now.duration_since(t) >= SETTLED) {
            self.changed = None;
            self.write();
        }
    }

    /// session is stopping because it was told to, with the compositor `up`: that's
    /// no fault of the apps on trial.
    pub fn stopping(&mut self, up: bool) {
        if up && self.written.trying {
            // Not a report that hasn't settled: it may be of apps already stopping.
            self.now = Saved { trying: false, layout: self.written.layout.clone() };
            self.write();
        }
    }

    fn write(&mut self) {
        if self.now == self.written {
            return;
        }
        self.written = self.now.clone();
        let Some(file) = &self.file else { return };
        let new = file.with_extension("new");
        let bytes = serde_json::to_vec(&self.now).expect("serializes");
        let done = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&new, bytes))
            .and_then(|()| std::fs::rename(&new, file));
        if let Err(e) = done {
            say!("cannot keep the open windows in {}: {e}", file.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::session::WindowPlace;

    fn layout(apps: &[&str]) -> WindowLayout {
        let place = |app: &&str| WindowPlace {
            app: (*app).into(),
            nth: 0,
            x: 10.0,
            y: 40.0,
            width: 300,
            height: 200,
            workspace: 1,
            maximized: false,
            minimized: false,
            state: None,
        };
        WindowLayout { workspace: 1, windows: apps.iter().map(place).collect() }
    }

    fn file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("session-windows-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join("windows.json")
    }

    /// A keeper whose file says `apps` were open, as after a restart.
    fn restarted(name: &str, apps: &[&str]) -> (PathBuf, Keeper) {
        let f = file(name);
        let t = Instant::now();
        let mut k = Keeper::load(Some(f.clone()));
        k.report(layout(apps), t);
        k.tick(t + SETTLED);
        (f.clone(), Keeper::load(Some(f)))
    }

    #[test]
    fn apps_start_again_once_when_they_can() {
        let (_, mut k) = restarted("again", &["a.reader", "a.music", "a.reader"]);
        let t = Instant::now();
        assert!(k.take_apps(false, t).is_empty(), "not yet");
        assert_eq!(k.take_apps(true, t), ["a.reader", "a.music"], "each once, bottom first");
        assert!(k.take_apps(true, t).is_empty());
        assert_eq!(k.asked(), &layout(&["a.reader", "a.music", "a.reader"]), "for the compositor");
    }

    #[test]
    fn a_report_just_before_the_end_is_not_kept() {
        let f = file("end");
        let t = Instant::now();
        let mut k = Keeper::load(Some(f.clone()));
        k.report(layout(&["a.reader"]), t);
        k.tick(t + SETTLED);
        // Everything is being stopped: the app goes first.
        k.report(layout(&[]), t + SETTLED);
        k.tick(t + SETTLED + SETTLED / 2);
        k.stopping(true);
        assert_eq!(Keeper::load(Some(f.clone())).take_apps(true, t), ["a.reader"]);
        // Quit by the user, it stays closed.
        k.tick(t + SETTLED * 2);
        assert!(Keeper::load(Some(f)).take_apps(true, t).is_empty());
    }

    #[test]
    fn apps_the_desktop_does_not_survive_stay_closed() {
        let (f, mut k) = restarted("trial", &["a.bad"]);
        let t = Instant::now();
        assert_eq!(k.take_apps(true, t), ["a.bad"]);
        // session died: the next leaves it closed, and the one after has none either.
        let mut next = Keeper::load(Some(f.clone()));
        assert!(next.take_apps(true, t).is_empty());
        // Told to stop, it's no fault of the app's, unless the compositor is down.
        k.stopping(false);
        assert!(Keeper::load(Some(f.clone())).take_apps(true, t).is_empty());
        k.stopping(true);
        let mut k = Keeper::load(Some(f.clone()));
        assert_eq!(k.take_apps(true, t), ["a.bad"]);
        // Nor once it has lasted.
        k.tick(t + TRIAL);
        assert_eq!(Keeper::load(Some(f)).take_apps(true, t), ["a.bad"]);
    }

    #[test]
    fn a_new_compositor_gets_the_apps_back_unless_they_were_on_trial() {
        let t = Instant::now();
        let mut k = Keeper::load(None);
        k.asked();
        k.report(layout(&["a.reader"]), t);
        assert!(k.ready(Some(Duration::ZERO)));
        assert_eq!(k.compositor_gone(), Ok(()));
        assert!(!k.ready(None) && !k.ready(Some(Duration::ZERO)), "the new one hasn't asked");
        assert!(k.ready(Some(SILENT)), "an older one never does");
        k.asked();
        assert_eq!(k.take_apps(true, t), ["a.reader"]);
        assert_eq!(k.compositor_gone(), Err(vec!["a.reader".to_owned()]), "twice in a minute");
        assert!(k.take_apps(true, t).is_empty());
    }

    #[test]
    fn an_app_started_again_hears_once_what_its_windows_kept() {
        let f = file("kept");
        let t = Instant::now();
        let mut open = layout(&["a.reader", "a.music", "a.reader"]);
        // The second window it opened is under the first.
        (open.windows[0].nth, open.windows[0].state) = (1, Some("two".into()));
        open.windows[2].state = Some("one".into());
        let mut k = Keeper::load(Some(f.clone()));
        k.report(open, t);
        k.tick(t + SETTLED);
        assert!(k.take_kept("a.reader").is_empty(), "nothing restarted");
        let mut k = Keeper::load(Some(f.clone()));
        k.take_apps(true, t);
        assert_eq!(k.take_kept("a.reader"), [Some("one".to_owned()), Some("two".to_owned())]);
        assert!(k.take_kept("a.reader").is_empty(), "once");
        assert!(k.take_kept("a.other").is_empty());
        // One that never asked isn't told when the user starts it later.
        k.tick(t + TRIAL);
        assert!(k.take_kept("a.music").is_empty());
    }

    #[test]
    fn a_damaged_file_is_no_windows() {
        let f = file("damaged");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, "{").unwrap();
        assert!(Keeper::load(Some(f)).take_apps(true, Instant::now()).is_empty());
    }
}
