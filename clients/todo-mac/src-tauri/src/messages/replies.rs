//! Sending what the user wrote on the device, each once at most (`computer_link::messages`).
//!
//! What's to be sent is noted in `messages-sent.json` before Messages is asked to, so that
//! nothing is sent again after a crash or on another connection. That Messages says it went
//! well proves nothing, so it's looked for in the database afterwards. What isn't there may
//! still have gone out, and only the user can say to send it again.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use computer_link::messages::{MAX_ID, MAX_TEXT, Outcome};
use serde::{Deserialize, Serialize};

use super::Messages;
use super::hand::{Hand, Trouble};
use super::share::{self, Sharing};

/// The most that wait their turn.
const MOST: usize = 100;
/// The device tells the user after 90 seconds that nothing came of it. What has waited this
/// long isn't begun, so that it's never sent after that.
const TURN: Duration = Duration::from_secs(30);
/// The least time to look for one that was begun before the app was started again. The script
/// may still be running.
const LOOK_BACK: Duration = Duration::from_secs(3);
const LOOK_EVERY: Duration = Duration::from_millis(100);
/// How long it's known what came of one.
const KEEP_MS: i64 = 60 * 24 * 3600 * 1000;

const UNSURE: &str = "Messages on your Mac may not have sent this. Check there before you try again.";
const LOST: &str = "Your Mac lost track of what it sent. Check Messages there before you try again.";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Note {
    /// When it came, in ms since the Unix epoch.
    at: i64,
    /// The database's newest row before it was sent.
    after: i64,
    /// None until it's known. Then it may have been sent.
    outcome: Option<Outcome>,
}

struct Job {
    id: String,
    conversation: String,
    text: String,
    came: SystemTime,
}

#[derive(Default)]
struct State {
    /// By the id the device gave it.
    notes: BTreeMap<String, Note>,
    waiting: VecDeque<Job>,
    /// The id of the one that's being sent, and since when.
    going: Option<(String, Instant)>,
    over: bool,
}

struct Inner {
    sharing: Arc<Sharing>,
    hand: Arc<dyn Hand>,
    path: PathBuf,
    state: Mutex<State>,
    more: Condvar,
    /// The notes couldn't be read, so until then the device may hand over what was sent.
    lost_until: Option<Instant>,
}

/// See the module's own words. Dropping it ends it, after the one that's being sent.
pub struct Replies {
    inner: Arc<Inner>,
}

impl Replies {
    /// `path` is where the notes are kept.
    pub fn start(sharing: Arc<Sharing>, hand: Arc<dyn Hand>, path: PathBuf) -> Replies {
        let read = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(e.to_string()),
        };
        let mut lost_until = None;
        let notes = read.unwrap_or_else(|e| {
            log::warn!("messages: {} is damaged: {e}", path.display());
            lost_until = Some(Instant::now() + Duration::from_secs(120));
            BTreeMap::new()
        });
        let state = Mutex::new(State { notes, ..State::default() });
        let inner = Arc::new(Inner { sharing, hand, path, state, more: Condvar::new(), lost_until });
        let running = inner.clone();
        std::thread::spawn(move || running.run());
        Replies { inner }
    }

    /// The device hands one over: for the first time, or again.
    pub fn take(&self, id: String, conversation: String, text: String) {
        let mut state = self.inner.state();
        let known = state.notes.get(&id).is_some_and(|n| n.outcome.is_some());
        let there = state.going.as_ref().is_some_and(|(going, _)| *going == id)
            || state.waiting.iter().any(|j| j.id == id);
        if known || there {
            return;
        }
        let begun = state.notes.contains_key(&id);
        let refused = if begun {
            None
        } else if self.inner.lost_until.is_some_and(|until| Instant::now() < until) {
            Some(Outcome::Unsure { reason: LOST.into() })
        } else if text.trim().is_empty() {
            Some(failed("There's nothing in this message to send."))
        } else if text.len() > MAX_TEXT {
            Some(failed("This message is too long to send."))
        } else if state.waiting.len() >= MOST {
            Some(failed("Too many messages were waiting to be sent."))
        } else {
            None
        };
        if let Some(outcome) = refused {
            drop(state);
            return self.inner.done(&id, outcome);
        }
        state.waiting.push_back(Job { id, conversation, text, came: SystemTime::now() });
        self.inner.more.notify_all();
    }

    /// What came of `id`, once that's known.
    pub fn outcome(&self, id: &str) -> Option<Outcome> {
        self.inner.state().notes.get(id)?.outcome.clone()
    }

    /// How long the one that's being sent has taken.
    pub fn sending(&self) -> Option<Duration> {
        self.inner.state().going.as_ref().map(|(_, since)| since.elapsed())
    }

    /// Send nothing more.
    pub fn stop(&self) {
        self.inner.state().over = true;
        self.inner.more.notify_all();
    }
}

impl Drop for Replies {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Whether the device may call a message `id`.
pub fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID
}

fn failed(reason: &str) -> Outcome {
    Outcome::Failed { reason: reason.into() }
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn run(&self) {
        loop {
            let state = self.state();
            let idle = |s: &mut State| !s.over && s.waiting.is_empty();
            let mut state = self.more.wait_while(state, idle).unwrap_or_else(|e| e.into_inner());
            if state.over {
                return;
            }
            let Some(job) = state.waiting.pop_front() else { continue };
            state.going = Some((job.id.clone(), Instant::now()));
            let begun = state.notes.get(&job.id).map(|n| (n.at, n.after));
            drop(state);
            let outcome = match begun {
                Some((at, after)) => match self.sharing.messages() {
                    Ok(messages) => {
                        let since = Duration::from_millis((now_ms() - at).max(0) as u64);
                        let left = self.hand.patience().saturating_sub(since).max(LOOK_BACK);
                        self.look(&messages, &job, after, Instant::now() + left)
                    }
                    Err(_) => None,
                }
                .unwrap_or_else(|| Outcome::Unsure { reason: UNSURE.into() }),
                None => self.send(&job).unwrap_or_else(failed),
            };
            let kind = match &outcome {
                Outcome::Sent { .. } => "sent",
                Outcome::Failed { .. } => "not sent",
                Outcome::Unsure { .. } => "perhaps not sent",
            };
            log::info!("messages: one from the device was {kind}");
            self.done(&job.id, outcome);
            self.state().going = None;
        }
    }

    /// An error is why it surely wasn't sent.
    fn send(&self, job: &Job) -> Result<Outcome, &'static str> {
        // By the clock, which goes on while the Mac sleeps.
        if job.came.elapsed().is_ok_and(|waited| waited > TURN) {
            return Err("Your Mac was too busy to send this in time.");
        }
        let device = self.sharing.device().ok_or("Messages aren't shared from your Mac any more.")?;
        if !self.sharing.replies() {
            return Err("Replies are turned off on your Mac.");
        }
        const UNREAD: &str = "Your Mac can't read its messages now, so it didn't send this.";
        let messages = self.sharing.messages().map_err(|_| UNREAD)?;
        let there = messages.conversations(usize::MAX).map_err(|_| UNREAD)?;
        if !self.sharing.shared(&there).0.contains(&job.conversation) {
            return Err("Your Mac doesn't share this conversation any more.");
        }
        const NO_CHAT: &str = "Messages on your Mac doesn't have this conversation any more.";
        let chat = messages.newest_chat(&job.conversation).map_err(|_| UNREAD)?.ok_or(NO_CHAT)?;
        let after = messages.newest_row().map_err(|_| UNREAD)?;

        self.note(&job.id, Note { at: now_ms(), after, outcome: None })
            .map_err(|_| "Your Mac couldn't note that it was sending this, so it didn't.")?;
        // The user may have turned it off just now.
        let same = self.sharing.device().is_some_and(|d| d.key == device.key);
        if !same || !self.sharing.replies() || self.state().over {
            return Err("Replies were turned off on your Mac.");
        }
        let until = Instant::now() + self.hand.patience();
        match self.hand.send(&chat, &job.text) {
            Err(Trouble::Refused) => {
                return Err("macOS doesn't let the Companion app use Messages on your Mac.");
            }
            Err(Trouble::NoChat) => return Err(NO_CHAT),
            Err(Trouble::NotStarted) => return Err("Messages on your Mac didn't answer."),
            Ok(()) | Err(Trouble::Unsure) => {}
        }
        let found = self.look(&messages, job, after, until);
        Ok(found.unwrap_or_else(|| Outcome::Unsure { reason: UNSURE.into() }))
    }

    /// Look for it in the database. One that Messages couldn't deliver is there too, and says so.
    fn look(&self, messages: &Messages, job: &Job, after: i64, until: Instant) -> Option<Outcome> {
        loop {
            match messages.sent_after(after, &job.conversation, &job.text) {
                Ok(ids) => {
                    // Another with the same words has its own.
                    let state = self.state();
                    let had = |id: &String| {
                        let is =
                            |n: &Note| matches!(&n.outcome, Some(Outcome::Sent { message }) if message == id);
                        state.notes.values().any(is)
                    };
                    if let Some(message) = ids.into_iter().find(|id| !had(id)) {
                        return Some(Outcome::Sent { message });
                    }
                }
                Err(e) => log::warn!("messages: {e}"),
            }
            if Instant::now() >= until {
                return None;
            }
            std::thread::sleep(LOOK_EVERY);
        }
    }

    fn done(&self, id: &str, outcome: Outcome) {
        let after = self.state().notes.get(id).map_or(0, |n| n.after);
        let note = Note { at: now_ms(), after, outcome: Some(outcome) };
        if let Err(e) = self.note(id, note.clone()) {
            // It still counts for as long as the app runs.
            log::warn!("messages: couldn't note what was sent: {e}");
            self.state().notes.insert(id.to_owned(), note);
        }
    }

    /// Keep `note`, or leave things as they were.
    fn note(&self, id: &str, note: Note) -> std::io::Result<()> {
        let mut state = self.state();
        let mut notes = state.notes.clone();
        notes.retain(|_, n| n.at > note.at - KEEP_MS);
        notes.insert(id.to_owned(), note);
        share::save(&self.path, &notes)?;
        state.notes = notes;
        Ok(())
    }
}
