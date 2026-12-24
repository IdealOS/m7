//! Which conversations the user shares, and whether macOS lets this app read them (#1338).
//!
//! It's off at first, and while it's off the Messages database isn't so much as opened.

use std::collections::BTreeSet;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use super::{Conversation, Error, Messages};

/// How many conversations there are to choose from, besides those chosen: the newest ones.
const MOST: usize = 200;
/// How many the user can share.
pub const MOST_SHARED: usize = 100;

/// What the user chose, kept in `messages.json` beside the app's database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    on: bool,
    /// By [`Conversation::id`].
    chosen: BTreeSet<String>,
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
    /// The newest conversations, and any others that are shared.
    pub conversations: Vec<Choice>,
}

pub struct Sharing {
    /// The Messages database; none if there's no home folder to look in.
    messages: Option<PathBuf>,
    path: PathBuf,
    settings: Mutex<Settings>,
}

impl Sharing {
    /// `dir` is where the app keeps its things.
    pub fn open(messages: Option<PathBuf>, dir: &Path) -> Sharing {
        let path = dir.join("messages.json");
        let settings = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
                log::warn!("messages: {} is damaged, so none are shared: {e}", path.display());
                Settings::default()
            }),
            Err(_) => Settings::default(),
        };
        Sharing { messages, path, settings: Mutex::new(settings) }
    }

    fn settings(&self) -> MutexGuard<'_, Settings> {
        self.settings.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> SharingStatus {
        let Settings { on, chosen } = self.settings().clone();
        if !on {
            return SharingStatus { on, access: Access::Unknown, conversations: Vec::new() };
        }
        // Opened each time: that's how it learns that it's allowed now, or isn't any more.
        let all = match &self.messages {
            Some(path) => Messages::open(path).and_then(|m| m.conversations(usize::MAX)),
            None => Err(Error::Missing),
        };
        let (access, all) = match all {
            Ok(all) => (Access::Allowed, all),
            Err(Error::Denied) => (Access::Denied, Vec::new()),
            Err(Error::Missing) => (Access::Missing, Vec::new()),
            Err(e @ Error::Failed(_)) => {
                log::warn!("messages: {e}");
                (Access::Failed, Vec::new())
            }
        };
        let choices = all.into_iter().enumerate().filter_map(|(i, conversation)| {
            let shared = chosen.contains(&conversation.id);
            (shared || i < MOST).then_some(Choice { conversation, shared })
        });
        SharingStatus { on, access, conversations: choices.collect() }
    }

    pub fn set(&self, change: Change) -> Result<(), String> {
        let mut settings = self.settings();
        let mut next = settings.clone();
        next.on = change.on.unwrap_or(next.on);
        next.chosen.extend(change.share);
        for id in &change.unshare {
            next.chosen.remove(id);
        }
        if next.chosen.len() > MOST_SHARED && next.chosen.len() > settings.chosen.len() {
            return Err(format!("You can share up to {MOST_SHARED} conversations."));
        }
        if next == *settings {
            return Ok(());
        }
        self.save(&next).map_err(|e| format!("Couldn't save which conversations you share: {e}"))?;
        *settings = next;
        Ok(())
    }

    /// Whole or not at all, and for the user alone to read: it says who they write with.
    fn save(&self, settings: &Settings) -> std::io::Result<()> {
        let new = self.path.with_extension("json.new");
        let mut options = std::fs::OpenOptions::new();
        let mut file = options.write(true).create(true).truncate(true).mode(0o600).open(&new)?;
        file.write_all(&serde_json::to_vec_pretty(settings)?)?;
        file.sync_all()?;
        std::fs::rename(&new, &self.path)
    }
}

/// Show the user where to allow it. The app is in the list there once it has tried to read.
pub fn ask() {
    let pane = "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
    if let Err(e) = std::process::Command::new("/usr/bin/open").arg(pane).status() {
        log::warn!("System Settings: {e}");
    }
}
