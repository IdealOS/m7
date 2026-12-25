//! Which conversations the user shares, and whether macOS lets this app read them (#1338).
//!
//! It's off at first, and while it's off the Messages database isn't so much as opened.

use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use computer_link::messages::MAX_SHARED;
use serde::{Deserialize, Serialize};

use super::contacts::{self, Book, Contacts, Names};
use super::{Conversation, Error, Messages, Result as Read};
use crate::control::Device;

/// How many conversations there are to choose from, besides those chosen: the newest ones.
const MOST: usize = 200;

/// What the user chose, kept in `messages.json` beside the app's database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    on: bool,
    /// By [`Conversation::id`].
    chosen: BTreeSet<String>,
    /// Where they're shown.
    device: Option<Device>,
}

/// What to change; what's missing stays.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Change {
    pub on: Option<bool>,
    /// The conversations to share, or not to.
    #[serde(default)]
    pub share: Vec<String>,
    #[serde(default)]
    pub unshare: Vec<String>,
    /// The device to show them on.
    pub device: Option<Device>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    /// It's off, so nobody has looked.
    Unknown,
    Allowed,
    /// macOS must be told to allow it.
    Denied,
    /// This Mac has no messages.
    Missing,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    #[serde(flatten)]
    pub conversation: Conversation,
    pub shared: bool,
}

/// All there is to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharingStatus {
    pub on: bool,
    pub access: Access,
    /// Whether people can be shown by name. Nobody has looked unless [`Self::access`] is allowed.
    pub contacts: contacts::Access,
    pub device: Option<Device>,
    /// The newest conversations, and any others that are shared.
    pub conversations: Vec<Choice>,
}

pub struct Sharing {
    /// The Messages database; none if there's no home folder to look in.
    messages: Option<PathBuf>,
    book: Book,
    path: PathBuf,
    settings: Mutex<Settings>,
}

impl Sharing {
    /// `dir` is where the app keeps its things.
    pub fn open(messages: Option<PathBuf>, contacts: Box<dyn Contacts>, dir: &Path) -> Sharing {
        let path = dir.join("messages.json");
        let settings = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("messages: {} is damaged, so none are shared: {e}", path.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        Sharing { messages, book: Book::new(contacts), path, settings: Mutex::new(settings) }
    }

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> SharingStatus {
        let Settings { on, chosen, device } = self.settings().clone();
        if !on {
            return SharingStatus {
                on,
                access: Access::Unknown,
                contacts: contacts::Access::default(),
                device,
                conversations: Vec::new(),
            };
        }
        // Opened each time: that's how it learns that it's allowed now, or isn't any more.
        let (access, all) = match self.messages().and_then(|m| m.conversations(usize::MAX)) {
            Ok(all) => (Access::Allowed, all),
            Err(Error::Denied) => (Access::Denied, Vec::new()),
            Err(Error::Missing) => (Access::Missing, Vec::new()),
            Err(e @ Error::Failed(_)) => {
                log::warn!("messages: {e}");
                (Access::Failed, Vec::new())
            }
        };
        let (contacts, names) = match access {
            Access::Allowed => self.book.names(),
            _ => Default::default(),
        };
        let choices = all.into_iter().enumerate().filter_map(|(i, mut conversation)| {
            let shared = chosen.contains(&conversation.id);
            (shared || i < MOST).then(|| {
                names.fill(&mut conversation.people);
                Choice { conversation, shared }
            })
        });
        SharingStatus { on, access, contacts, device, conversations: choices.collect() }
    }

    /// What the user's contacts call people: nothing if it's off, or they haven't allowed it.
    /// It's the same `Arc` for as long as the names stay the same.
    pub fn names(&self) -> Arc<Names> {
        if self.on() { self.book.names().1 } else { Arc::default() }
    }

    /// Have macOS ask whether this app may read the contacts, if messages are on. `done` is
    /// called once the user has answered.
    pub fn ask_for_names(&self, done: Box<dyn Fn() + Send + Sync>) {
        if self.on() {
            self.book.ask(done);
        }
    }

    /// The Mac's messages, opened.
    pub fn messages(&self) -> Read<Messages> {
        Messages::open(self.messages.as_deref().ok_or(Error::Missing)?)
    }

    pub fn on(&self) -> bool {
        self.settings().on
    }

    /// The conversations shared now: none if it's off.
    pub fn chosen(&self) -> BTreeSet<String> {
        let settings = self.settings();
        if settings.on { settings.chosen.clone() } else { BTreeSet::new() }
    }

    /// The device they're shared with now: none if it's off.
    pub fn device(&self) -> Option<Device> {
        let settings = self.settings();
        settings.device.clone().filter(|_| settings.on)
    }

    pub fn set(&self, change: Change) -> Result<(), String> {
        let mut settings = self.settings();
        let mut next = settings.clone();
        next.on = change.on.unwrap_or(next.on);
        next.device = change.device.or(next.device);
        next.chosen.extend(change.share);
        for id in &change.unshare {
            next.chosen.remove(id);
        }
        if next.chosen.len() > MAX_SHARED && next.chosen.len() > settings.chosen.len() {
            return Err(format!("You can share up to {MAX_SHARED} conversations."));
        }
        if next == *settings {
            return Ok(());
        }
        save(&self.path, &next).map_err(|e| format!("Couldn't save which conversations you share: {e}"))?;
        if !next.on {
            self.book.forget();
        }
        *settings = next;
        Ok(())
    }
}

/// Write `what` to `path`, whole or not at all, and for the user alone to read: it says who
/// they write with.
pub(super) fn save(path: &Path, what: &impl Serialize) -> std::io::Result<()> {
    let new = path.with_extension("json.new");
    let mut options = std::fs::OpenOptions::new();
    let mut file = options.write(true).create(true).truncate(true).mode(0o600).open(&new)?;
    file.write_all(&serde_json::to_vec(what)?)?;
    file.sync_all()?;
    std::fs::rename(&new, path)
}

/// Show the user where to allow it. The app is in the list there once it has tried to read.
pub fn ask() {
    let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
    if let Err(e) = std::process::Command::new("/usr/bin/open").arg(pane).status() {
        log::warn!("System Settings: {e}");
    }
}
