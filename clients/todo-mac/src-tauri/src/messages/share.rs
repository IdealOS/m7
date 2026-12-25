//! Which conversations the user shares, and whether macOS lets this app read them (#1338).
//!
//! It's off at first, and while it's off the Messages database isn't so much as opened.

use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use computer_link::messages::{DAYS, MAX_SHARED};
use serde::{Deserialize, Serialize};

use super::contacts::{self, Book, Contacts, Names};
use super::{Conversation, Error, Messages, Result as Read};
use crate::control::Device;

/// How many conversations there are to choose from, besides those chosen: the newest ones.
const MOST: usize = 200;
/// With all shared and more than [`MAX_SHARED`] of them, how near the top one must be to take
/// the place of another. Those further down stay as they are, so as not to come and go.
const SURE: usize = MAX_SHARED - 10;

/// What the user chose, kept in `messages.json` beside the app's database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    on: bool,
    /// By [`Conversation::id`].
    chosen: BTreeSet<String>,
    /// Share all of them, those to come too, rather than the chosen ones.
    all: bool,
    /// Those the user left out of all.
    except: BTreeSet<String>,
    /// Where they're shown.
    device: Option<Device>,
    /// That device may have this Mac send messages.
    replies: bool,
}

/// What to change; what's missing stays.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Change {
    pub on: Option<bool>,
    pub all: Option<bool>,
    /// The conversations to share, or not to.
    #[serde(default)]
    pub share: Vec<String>,
    #[serde(default)]
    pub unshare: Vec<String>,
    /// The device to show them on. Another may not send until the user says so.
    pub device: Option<Device>,
    pub replies: Option<bool>,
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
    /// It's among those that are passed on now.
    pub shared: bool,
    /// The user left it out of all.
    pub except: bool,
}

/// All there is to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharingStatus {
    pub on: bool,
    pub all: bool,
    /// There are more than can be shared.
    pub over: bool,
    pub access: Access,
    /// Whether people can be shown by name. Nobody has looked unless [`Self::access`] is allowed.
    pub contacts: contacts::Access,
    pub device: Option<Device>,
    pub replies: bool,
    /// The newest conversations, and any others that are shared.
    pub conversations: Vec<Choice>,
}

pub struct Sharing {
    /// The Messages database; none if there's no home folder to look in.
    messages: Option<PathBuf>,
    book: Book,
    path: PathBuf,
    settings: Mutex<Settings>,
    /// What was shared when it was last worked out.
    last: Mutex<BTreeSet<String>>,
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
        Sharing {
            messages,
            book: Book::new(contacts),
            path,
            settings: Mutex::new(settings),
            last: Mutex::default(),
        }
    }

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> SharingStatus {
        let Settings { on, all: every, except, device, replies, .. } = self.settings().clone();
        if !on {
            return SharingStatus {
                on,
                all: every,
                over: false,
                access: Access::Unknown,
                contacts: contacts::Access::default(),
                device,
                replies,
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
        let (shared, over) = self.shared(&all);
        let choices = all.into_iter().enumerate().filter_map(|(i, mut conversation)| {
            let shared = shared.contains(&conversation.id);
            let except = every && except.contains(&conversation.id);
            (shared || except || i < MOST).then(|| {
                names.fill(&mut conversation.people);
                Choice { conversation, shared, except }
            })
        });
        SharingStatus {
            on,
            all: every,
            over,
            access,
            contacts,
            device,
            replies,
            conversations: choices.collect(),
        }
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

    /// Which of `all`, newest first, are shared now, and whether there were too many. None are
    /// if it's off.
    ///
    /// With all shared, those are the newest with anything recent to pass on.
    pub fn shared(&self, all: &[Conversation]) -> (BTreeSet<String>, bool) {
        let settings = self.settings();
        if !settings.on {
            return Default::default();
        }
        if !settings.all {
            return (settings.chosen.clone(), false);
        }
        let since = since();
        let wanted = all.iter().filter(|c| c.last >= since && !settings.except.contains(&c.id));
        let wanted: Vec<&String> = wanted.map(|c| &c.id).collect();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        let (sure, rest) = wanted.split_at(wanted.len().min(SURE));
        let (had, new): (Vec<_>, Vec<_>) = rest.iter().partition(|id| last.contains(**id));
        let shared = sure.iter().copied().chain(had).chain(new).take(MAX_SHARED);
        *last = shared.cloned().collect();
        (last.clone(), wanted.len() > MAX_SHARED)
    }

    /// The device they're shared with now: none if it's off.
    pub fn device(&self) -> Option<Device> {
        let settings = self.settings();
        settings.device.clone().filter(|_| settings.on)
    }

    /// Whether that device may have this Mac send messages.
    pub fn replies(&self) -> bool {
        let settings = self.settings();
        settings.on && settings.device.is_some() && settings.replies
    }

    pub fn set(&self, change: Change) -> Result<(), String> {
        let mut settings = self.settings();
        let mut next = settings.clone();
        next.on = change.on.unwrap_or(next.on);
        next.device = change.device.or(next.device);
        let key = |s: &Settings| s.device.as_ref().map(|d| d.key.clone());
        next.replies = change.replies.unwrap_or(next.replies)
            && next.on
            && next.device.is_some()
            && key(&next) == key(&settings);
        next.all = change.all.unwrap_or(next.all);
        for id in change.share {
            next.except.remove(&id);
            if !next.all {
                next.chosen.insert(id);
            }
        }
        for id in change.unshare {
            next.chosen.remove(&id);
            if next.all {
                next.except.insert(id);
            }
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

/// From when on messages are passed on, in ms since the Unix epoch.
pub(super) fn since() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
    now - DAYS * 24 * 3600 * 1000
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
