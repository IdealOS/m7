//! Passing the chosen conversations to a device of the same vault, over the home network
//! (#1339, `computer_link::messages`).
//!
//! [`Relay`] is what the window sees and sets. Its one thread finds the chosen device,
//! connects to it, and says what it lacks: first everything recent, then whatever changes in
//! the Mac's Messages database, which it looks at twice a second.
//!
//! What's no longer shared is taken back. Turned off, or with another device chosen, the
//! device that has some is told to forget them as soon as it's on the network.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use computer_link::PING_EVERY;
use computer_link::client::{Listener, Speaker, connect};
use computer_link::messages::{
    Change as Said, Conversation, MAX_MESSAGES, MAX_PEOPLE, OFF, Reply, Request, VERSION, batches,
};
use serde::Serialize;

use super::contacts::Names;
use super::hand::{self, Hand, Permission};
use super::passed::{Now, Passed};
use super::replies::{self, Replies};
use super::share::{self, Change, Sharing, SharingStatus};
use super::{Error, Messages, Window};
use crate::control::{Device, Find, Near, identity};
use crate::core::Core;

/// How often to look for new messages.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How often to look even if there are none, as those there grow old.
const GROWN_OLD: Duration = Duration::from_secs(3600);
/// How long the device may take over a batch, as long as it answers pings meanwhile. A long
/// list that shrinks has it erase thousands of messages.
const KEEPING: Duration = Duration::from_secs(600);
/// How long what's new waits for a message that's being sent, so that the device hears what
/// came of that before it gets the message itself.
const HOLD: Duration = Duration::from_secs(3);
/// Longer than this without a word from the device, by the clock, and the Mac was asleep.
const ASLEEP: Duration = Duration::from_secs(20);
/// How long to leave it before trying again: to pass messages on, and to take them back.
const AGAIN: Duration = Duration::from_secs(3);
const BACK_AGAIN: Duration = Duration::from_secs(60);
/// How long to go on sending before looking at what's new, which then goes first.
const LOOK_UP: Duration = Duration::from_secs(5);
/// How often to say how many were sent.
const COUNT_EVERY: Duration = Duration::from_secs(1);
/// The longest, as it grows with each connection that comes to nothing.
const AT_MOST: Duration = Duration::from_secs(60);

fn locked<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// How far it has got.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    #[default]
    Off,
    /// This Mac hasn't joined a vault, which is how a device knows it.
    Join,
    /// The messages can't be read. [`SharingStatus::access`] says why.
    Unread,
    /// Looking for the chosen device, or for any.
    Looking,
    /// There are devices, and none is chosen.
    Choose,
    Connecting,
    /// The user must allow this Mac's messages on the device.
    Waiting,
    /// Messages are on their way.
    Passing,
    /// The device has them all.
    Ready,
    /// The device's key isn't the one it had when it was chosen.
    Changed,
    /// The device isn't of this vault.
    Refused,
    /// The device can't show messages: it needs a newer version.
    Old,
}

/// How many messages were sent, of those there are to send.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub sent: usize,
    pub of: usize,
}

/// All there is to show.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    #[serde(flatten)]
    pub sharing: SharingStatus,
    /// Whether macOS lets this app send, if the device may have it do so.
    pub sending: Permission,
    pub stage: Stage,
    /// While they're [`Stage::Passing`].
    pub progress: Progress,
    /// The devices on the network.
    pub found: Vec<Device>,
    /// The names of those that still have what's no longer shared with them.
    pub holding: Vec<String>,
    /// What went wrong last.
    pub why: Option<String>,
}

#[derive(Default)]
struct View {
    near: Vec<Near>,
    stage: Stage,
    progress: Progress,
    why: Option<String>,
}

struct Inner {
    core: Arc<Core>,
    sharing: Arc<Sharing>,
    hand: Arc<dyn Hand>,
    replies: Arc<Replies>,
    find: Find,
    /// This Mac's name, for the device's list.
    name: String,
    /// By the device's key; kept in `messages-passed.json`.
    passed: Mutex<BTreeMap<String, Passed>>,
    passed_path: PathBuf,
    view: Mutex<View>,
    /// Counts changes of the settings, and is told of the end.
    turn: Mutex<Turn>,
    turned: Condvar,
    /// The connection there is, to end it.
    line: Mutex<Option<Speaker>>,
    tell: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct Turn {
    count: u64,
    over: bool,
}

/// See the module's own words. Dropping it, or [`Relay::stop`], ends it.
pub struct Relay {
    inner: Arc<Inner>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Relay {
    /// Start, as the user left it. `tell` is called when [`Relay::status`] may have changed.
    pub fn start(
        core: Arc<Core>,
        sharing: Sharing,
        hand: Arc<dyn Hand>,
        find: Find,
        name: String,
        tell: impl Fn() + Send + Sync + 'static,
    ) -> Relay {
        let passed_path = core.dir.join("messages-passed.json");
        let passed = std::fs::read(&passed_path).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let sharing = Arc::new(sharing);
        let sent = core.dir.join("messages-sent.json");
        let replies = Arc::new(Replies::start(sharing.clone(), hand.clone(), sent));
        let inner = Arc::new(Inner {
            core,
            sharing,
            hand,
            replies,
            find,
            name,
            passed: Mutex::new(passed.unwrap_or_default()),
            passed_path,
            view: Mutex::default(),
            turn: Mutex::default(),
            turned: Condvar::new(),
            line: Mutex::default(),
            tell: Box::new(tell),
        });
        let running = inner.clone();
        let thread = std::thread::spawn(move || running.run());
        Relay { inner, thread: Mutex::new(Some(thread)) }
    }

    pub fn status(&self) -> Status {
        let sharing = self.inner.sharing.status();
        let holding = self.inner.holding().into_iter().map(|(_, name)| name).collect();
        let view = locked(&self.inner.view);
        let stage = if sharing.on { view.stage } else { Stage::Off };
        let found = view.near.iter().map(|n| n.device.clone()).collect();
        let sending = match sharing.on && sharing.replies {
            true => self.inner.hand.permission(false),
            false => Permission::Unknown,
        };
        Status {
            sending,
            stage,
            progress: view.progress,
            found,
            holding,
            why: view.why.clone().filter(|_| sharing.on),
            sharing,
        }
    }

    pub fn set(&self, change: Change) -> Result<(), String> {
        let replies = self.inner.sharing.replies();
        self.inner.sharing.set(change)?;
        self.inner.turn(false);
        if !replies && self.inner.sharing.replies() {
            self.ask_macos();
        }
        Ok(())
    }

    /// Have macOS ask the user whether this app may send with Messages, or show them where to
    /// allow it if they said no.
    pub fn ask_to_send(&self) {
        match self.inner.hand.permission(false) {
            Permission::Refused => hand::show_settings(),
            _ => self.ask_macos(),
        }
    }

    fn ask_macos(&self) {
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            inner.hand.permission(true);
            (inner.tell)();
        });
    }

    /// Have macOS ask the user for the names in their contacts.
    pub fn ask_for_names(&self) {
        let inner = self.inner.clone();
        self.inner.sharing.ask_for_names(Box::new(move || (inner.tell)()));
    }

    /// End, without forgetting what was chosen.
    pub fn stop(&self) {
        self.inner.turn(true);
        self.inner.replies.stop();
        if let Some(line) = locked(&self.inner.line).take() {
            line.close();
        }
        // A device being looked for or connected to isn't waited for.
        let until = Instant::now() + Duration::from_secs(1);
        if let Some(t) = locked(&self.thread).take() {
            while !t.is_finished() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Why a connection was of no use.
enum Trouble {
    /// As the network has it.
    Lost(io::Error),
    /// Something to tell the user.
    Stage(Stage),
    Why(String),
}

impl From<io::Error> for Trouble {
    fn from(e: io::Error) -> Trouble {
        Trouble::Lost(e)
    }
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Trouble {
        log::warn!("messages: {e}");
        Trouble::Stage(Stage::Unread)
    }
}

/// A connection to a device, on which each thing said is answered.
struct Line {
    speaker: Speaker,
    listener: Listener,
    number: u64,
    /// If the device may have this Mac send messages.
    replies: Option<Arc<Replies>>,
    /// The ids of those it handed over that it doesn't know the outcome of.
    open: Vec<String>,
    /// When it last said something.
    heard: SystemTime,
}

/// Pings every [`PING_EVERY`] while this end waits for something else. The device's silence is
/// then that of one that's gone.
struct Pinging {
    over: mpsc::Sender<()>,
    thread: JoinHandle<usize>,
}

impl Pinging {
    fn start(speaker: Speaker) -> Pinging {
        let (over, wait) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut pings = 0;
            // It ends when it's stopped or dropped, or the connection has.
            while wait.recv_timeout(PING_EVERY) == Err(mpsc::RecvTimeoutError::Timeout)
                && speaker.send(&Request::Ping).is_ok()
            {
                pings += 1;
            }
            pings
        });
        Pinging { over, thread }
    }

    /// How many there were.
    fn stop(self) -> usize {
        drop(self.over);
        self.thread.join().unwrap_or(0)
    }
}

impl Line {
    /// The next thing the device says that isn't a message to send. Those are taken here, and
    /// it's told what came of them.
    fn hear(&mut self) -> Result<Reply, Trouble> {
        loop {
            self.tell_outcomes()?;
            let reply = self.listener.hear_messages()?;
            // The Mac slept. What the device said before that is too old to act on.
            if self.heard.elapsed().is_ok_and(|e| e > ASLEEP) {
                return Err(io::Error::from(io::ErrorKind::TimedOut).into());
            }
            self.heard = SystemTime::now();
            let Reply::Send { id, conversation, text } = reply else { return Line::checked(reply) };
            if let Some(replies) = &self.replies
                && replies::is_id(&id)
            {
                if !self.open.contains(&id) {
                    self.open.push(id.clone());
                }
                replies.take(id, conversation, text);
            }
        }
    }

    fn tell_outcomes(&mut self) -> io::Result<()> {
        let Some(replies) = &self.replies else { return Ok(()) };
        for id in std::mem::take(&mut self.open) {
            match replies.outcome(&id) {
                Some(outcome) => self.speaker.send(&Request::Sent { id, outcome })?,
                None => self.open.push(id),
            }
        }
        Ok(())
    }

    fn checked(reply: Reply) -> Result<Reply, Trouble> {
        match reply {
            Reply::Ended { reason } => Err(Trouble::Why(reason)),
            Reply::Unsupported { .. } => Err(Trouble::Stage(Stage::Old)),
            reply => Ok(reply),
        }
    }

    /// Returns once the device has it in its database.
    fn batch(&mut self, shared: Option<Vec<String>>, changes: Vec<Said>) -> Result<(), Trouble> {
        self.number += 1;
        self.speaker.send(&Request::Batch { number: self.number, shared, changes })?;
        let sent = Instant::now();
        let pinging = Pinging::start(self.speaker.clone());
        let mut pongs = 0;
        loop {
            match self.hear()? {
                Reply::Stored { number } if number == self.number => break,
                Reply::Pong if sent.elapsed() > KEEPING => {
                    return Err(Trouble::Why("it took too long to keep the messages".into()));
                }
                Reply::Pong => pongs += 1,
                _ => {}
            }
        }
        // So that the next ping isn't taken for answered.
        let pings = pinging.stop();
        while pongs < pings {
            pongs += usize::from(self.hear()? == Reply::Pong);
        }
        Ok(())
    }

    fn ping(&mut self) -> Result<(), Trouble> {
        self.speaker.send(&Request::Ping)?;
        while self.hear()? != Reply::Pong {}
        Ok(())
    }
}

impl Inner {
    /// The settings changed, or it's over.
    fn turn(&self, over: bool) {
        let mut turn = locked(&self.turn);
        turn.count += 1;
        turn.over |= over;
        self.turned.notify_all();
    }

    /// Wait until the settings change after `seen`, or `at_most` this long.
    fn wait(&self, seen: Turn, at_most: Duration) -> Turn {
        let turn = locked(&self.turn);
        let waited = self.turned.wait_timeout_while(turn, at_most, |t| *t == seen);
        *waited.unwrap_or_else(|e| e.into_inner()).0
    }

    fn stand(&self, stage: Stage, why: Option<String>) {
        let mut view = locked(&self.view);
        let same = view.stage == stage && view.why == why;
        (view.stage, view.why) = (stage, why);
        drop(view);
        if !same {
            (self.tell)();
        }
    }

    /// The devices that have what's no longer shared with them: their keys and names.
    fn holding(&self) -> Vec<(String, String)> {
        let chosen = self.sharing.device();
        let passed = locked(&self.passed);
        let holding =
            passed.iter().filter(|(key, p)| p.holds && chosen.as_ref().is_none_or(|d| d.key != **key));
        holding.map(|(key, p)| (key.clone(), p.name.clone())).collect()
    }

    /// Change what's known of the device `key`, and keep it.
    fn passed(&self, key: &str, f: impl FnOnce(&mut Passed)) -> Result<(), Trouble> {
        let mut all = locked(&self.passed);
        f(all.entry(key.to_owned()).or_default());
        share::save(&self.passed_path, &*all)
            .map_err(|e| Trouble::Why(format!("Couldn't keep track of what was sent: {e}")))
    }

    /// They're shown on the device `key`.
    fn chosen(&self, key: &str) -> bool {
        self.sharing.device().is_some_and(|d| d.key == key)
    }

    fn run(&self) {
        let mut last = Turn::default();
        let mut pause = AGAIN;
        loop {
            let seen = *locked(&self.turn);
            if seen.over {
                return;
            }
            // The user did something, so it's worth trying soon.
            if std::mem::replace(&mut last, seen) != seen {
                pause = AGAIN;
            }
            let rest = self.round(seen, &mut pause);
            locked(&self.line).take();
            self.wait(seen, rest);
        }
    }

    /// Get as far as can be. Returns how long to leave it before trying again.
    fn round(&self, seen: Turn, pause: &mut Duration) -> Duration {
        let chosen = self.sharing.device();
        let on = self.sharing.on();
        if !on && self.holding().is_empty() {
            self.stand(Stage::Off, None);
            return GROWN_OLD;
        }
        let vault = locked(&self.core.keys).as_ref().map(|k| k.vault.computers_key());
        let Some(vault) = vault else {
            self.stand(Stage::Join, None);
            return AGAIN;
        };
        if on && matches!(locked(&self.view).stage, Stage::Off | Stage::Join) {
            self.stand(Stage::Looking, None);
        }
        let mut near = (self.find)();
        near.sort_by(|a, b| (&a.device.name, &a.device.key).cmp(&(&b.device.name, &b.device.key)));
        let was = std::mem::replace(&mut locked(&self.view).near, near.clone());
        if was != near {
            (self.tell)();
        }

        for (key, name) in self.holding() {
            let Some(device) = near.iter().find(|n| n.device.key == key) else { continue };
            match self.connect(device, &vault, false).and_then(|line| self.take_back(&key, line)) {
                Ok(()) => log::info!("messages: a device has forgotten what was shared"),
                Err(e) => log::info!("messages: taking them back from {name}: {}", self.explain(e, &name).1),
            }
            (self.tell)();
        }
        if !on {
            self.stand(Stage::Off, None);
            return if self.holding().is_empty() { GROWN_OLD } else { BACK_AGAIN };
        }

        let Some(chosen) = chosen else {
            self.stand(if near.is_empty() { Stage::Looking } else { Stage::Choose }, None);
            return AGAIN;
        };
        let Some(device) = near.iter().find(|n| n.device.key == chosen.key) else {
            let renewed = near.iter().any(|n| n.device.name == chosen.name);
            self.stand(if renewed { Stage::Changed } else { Stage::Looking }, None);
            return AGAIN;
        };
        let messages = match self.sharing.messages() {
            Ok(m) => m,
            Err(_) => {
                self.stand(Stage::Unread, None);
                return AGAIN;
            }
        };
        // What went wrong before stays in sight until this goes well.
        let why = locked(&self.view).why.clone();
        self.stand(Stage::Connecting, why);
        let replies = self.sharing.replies();
        match self
            .connect(device, &vault, replies)
            .and_then(|line| self.pass(seen, &chosen, line, &messages, pause))
        {
            Ok(()) => Duration::ZERO,
            Err(e) => {
                // It may not listen from here on, so there's no asking later.
                if matches!(&e, Trouble::Why(why) if why == OFF) {
                    let _ = self.passed(&chosen.key, |p| p.only(&BTreeSet::new()));
                }
                let (stage, why) = self.explain(e, &chosen.name);
                self.stand(stage, Some(why).filter(|w| !w.is_empty()));
                let rest = *pause;
                *pause = (rest * 2).min(AT_MOST);
                rest
            }
        }
    }

    fn explain(&self, e: Trouble, name: &str) -> (Stage, String) {
        match e {
            Trouble::Stage(stage) => (stage, String::new()),
            Trouble::Why(why) => (Stage::Looking, format!("{name}: {why}")),
            Trouble::Lost(e) => {
                log::info!("messages: {e}");
                (Stage::Looking, format!("The connection to {name} was lost."))
            }
        }
    }

    fn connect(&self, to: &Near, vault: &[u8; 32], replies: bool) -> Result<Line, Trouble> {
        let me = identity(&self.core).map_err(Trouble::Why)?;
        let (speaker, listener, peer) = connect(to.at, &me, vault, &self.name).map_err(|e| {
            log::info!("messages: {}: {e}", to.at);
            match e.kind() {
                io::ErrorKind::PermissionDenied => Trouble::Stage(Stage::Refused),
                _ => Trouble::Why("couldn't connect".into()),
            }
        })?;
        // What it says on the network is anyone's to say. This it has proved.
        if peer.key != to.device.key {
            speaker.close();
            return Err(Trouble::Stage(Stage::Changed));
        }
        *locked(&self.line) = Some(speaker.clone());
        speaker.send(&computer_link::Request::Messages { version: VERSION, sends: replies })?;
        let replies = replies.then(|| self.replies.clone());
        Ok(Line { speaker, listener, number: 0, replies, open: Vec::new(), heard: SystemTime::now() })
    }

    /// The device's first answer. One from before there were messages hangs up instead.
    fn first(&self, line: &mut Line) -> Result<Reply, Trouble> {
        line.hear().map_err(|e| match e {
            Trouble::Lost(e)
                if matches!(e.kind(), io::ErrorKind::UnexpectedEof | io::ErrorKind::ConnectionReset) =>
            {
                Trouble::Stage(Stage::Old)
            }
            e => e,
        })
    }

    /// Have a device forget all it was passed.
    fn take_back(&self, key: &str, mut line: Line) -> Result<(), Trouble> {
        let answer = self.first(&mut line).and_then(|answer| match answer {
            Reply::Ready { .. } => line.batch(Some(Vec::new()), Vec::new()),
            // The user has turned this Mac away there, and that forgets them too.
            Reply::Waiting => Ok(()),
            other => Err(Trouble::Why(format!("it answered {other:?}"))),
        });
        match answer {
            // So does turning all messages off there.
            Err(Trouble::Why(why)) if why == OFF => {}
            answer => answer?,
        }
        line.speaker.close();
        self.passed(key, |p| p.only(&BTreeSet::new()))
    }

    /// End a connection. If the device isn't wanted any more, it's told to forget first: now
    /// is when it's surely there.
    fn leave(&self, key: &str, mut line: Line) -> Result<(), Trouble> {
        if locked(&self.turn).over || self.chosen(key) {
            line.speaker.close();
            return Ok(());
        }
        line.batch(Some(Vec::new()), Vec::new())?;
        line.speaker.close();
        self.passed(key, |p| p.only(&BTreeSet::new()))
    }

    /// Pass on what's shared, and then what's new, until the settings want otherwise.
    fn pass(
        &self,
        mut seen: Turn,
        to: &Device,
        mut line: Line,
        messages: &Messages,
        pause: &mut Duration,
    ) -> Result<(), Trouble> {
        // A device learns whether it may send as the connection begins.
        let sends = line.replies.is_some();
        let wanted = || self.chosen(&to.key) && self.sharing.replies() == sends;
        // What it hands over is heard with the answer to a ping.
        let ping_every = if sends { LOOK_EVERY } else { PING_EVERY };
        let mut reply = self.first(&mut line)?;
        let mut pinging = false;
        let (store, photos) = 'ready: loop {
            // All it has to say, up to the answer to the last ping.
            while reply != Reply::Pong {
                match reply {
                    Reply::Ready { store, photos } => break 'ready (store, photos),
                    Reply::Waiting => {
                        // Whatever it had went when this Mac was turned away.
                        if locked(&self.passed).get(&to.key).is_some_and(|p| p.holds) {
                            self.passed(&to.key, |p| p.only(&BTreeSet::new()))?;
                        }
                        self.stand(Stage::Waiting, None);
                    }
                    _ => {}
                }
                if !pinging {
                    break;
                }
                reply = line.hear()?;
            }
            seen = self.wait(seen, PING_EVERY);
            if seen.over || !wanted() {
                return Ok(());
            }
            line.speaker.send(&Request::Ping)?;
            pinging = true;
            reply = line.hear()?;
        };
        self.passed(&to.key, |p| {
            to.name.clone_into(&mut p.name);
            p.at(&store);
            if !photos {
                p.without_photos();
            }
        })?;

        let mut told: Option<BTreeSet<String>> = None;
        let mut version = None;
        let mut named = Arc::default();
        let mut turn = None;
        let mut progress = Progress::default();
        let (mut looked, mut pinged, mut sought) = (Instant::now(), Instant::now(), Instant::now());
        loop {
            let hold = line.replies.as_ref().and_then(|r| r.sending()).is_some_and(|t| t < HOLD);
            line.tell_outcomes()?;
            // Asked before reading, so that what's written meanwhile is read the next time.
            let newest = Some(messages.version()?);
            let names = self.sharing.names();
            let turned = turn != Some(seen.count);
            let new = newest != version || !Arc::ptr_eq(&names, &named) || looked.elapsed() > GROWN_OLD;
            if turned || (new && !hold) {
                turn = Some(seen.count);
                let mut there = messages.conversations(usize::MAX)?;
                let (shared, _) = self.sharing.shared(&there);
                there.retain(|c| shared.contains(&c.id));
                let listed = told.as_ref() != Some(&shared);
                let now = Now::new(shared.clone(), recent(messages, &names, there, photos)?);
                let lacks = locked(&self.passed).get(&to.key).map(|p| p.lacks(&now)).unwrap_or_default();
                progress.of = progress.sent + count_messages(&lacks);
                let mut all = batches(lacks);
                if listed && all.is_empty() {
                    all.push(Vec::new());
                }
                if !shared.is_empty() && listed {
                    self.passed(&to.key, |p| p.holds = true)?;
                }
                if !all.is_empty() {
                    locked(&self.view).progress = progress;
                    self.stand(Stage::Passing, None);
                }
                let (count, mut told_it) = (all.len(), !listed);
                let (began, mut counted, mut whole) = (Instant::now(), Instant::now(), true);
                for (i, changes) in all.into_iter().enumerate() {
                    let list = (!told_it).then(|| shared.iter().cloned().collect());
                    line.batch(list, changes.clone())?;
                    let mut passed = locked(&self.passed);
                    let device = passed.entry(to.key.clone()).or_default();
                    if !told_it {
                        device.only(&shared);
                        told_it = true;
                    }
                    device.stored(&changes, &now);
                    drop(passed);
                    progress.sent += count_messages(&changes);
                    if counted.elapsed() > COUNT_EVERY {
                        counted = Instant::now();
                        locked(&self.view).progress = progress;
                        (self.tell)();
                    }
                    // It's kept when all is there, and now and then on the way. What's sent
                    // twice does no harm.
                    if i + 1 == count || i % 50 == 49 {
                        self.passed(&to.key, |_| {})?;
                    }
                    if locked(&self.turn).over || !wanted() {
                        self.passed(&to.key, |_| {})?;
                        return self.leave(&to.key, line);
                    }
                    // The user may have changed what's shared, or something new may have come.
                    let changed = *locked(&self.turn) != seen;
                    let new = began.elapsed() > LOOK_UP && Some(messages.version()?) != newest;
                    if i + 1 < count && (changed || new) {
                        self.passed(&to.key, |_| {})?;
                        whole = false;
                        break;
                    }
                }
                (told, version, named) = (Some(shared), newest, names);
                (looked, pinged) = (Instant::now(), Instant::now());
                if !whole {
                    seen = *locked(&self.turn);
                    turn = None;
                    continue;
                }
                progress = Progress::default();
            }
            self.stand(Stage::Ready, None);
            *pause = AGAIN;
            if pinged.elapsed() >= ping_every {
                line.ping()?;
                pinged = Instant::now();
            }
            seen = self.wait(seen, LOOK_EVERY);
            if seen.over || !wanted() {
                return self.leave(&to.key, line);
            }
            // Another device that must forget may be back. The next round sees to it.
            if sought.elapsed() > BACK_AGAIN {
                sought = Instant::now();
                let holding = self.holding();
                if !holding.is_empty()
                    && (self.find)().iter().any(|n| holding.iter().any(|(key, _)| *key == n.device.key))
                {
                    return Ok(());
                }
            }
        }
    }
}

fn count_messages(changes: &[Said]) -> usize {
    changes.iter().filter(|c| matches!(c, Said::Message(_))).count()
}

/// All there is of `shared`: each conversation, then their recent messages, in the same order,
/// and then, with `photos`, what the people in them look like.
fn recent(
    messages: &Messages,
    names: &Names,
    shared: Vec<super::Conversation>,
    photos: bool,
) -> super::Result<Vec<Said>> {
    let ids: Vec<String> = shared.iter().map(|c| c.id.clone()).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut faces = Vec::new();
    for c in shared.iter().filter(|_| photos) {
        // Those past the most that are named aren't there to have one.
        for p in c.people.iter().take(MAX_PEOPLE) {
            let (conversation, address) = (c.id.clone(), p.address.clone());
            let jpeg = names.photo(&address).map(str::to_owned);
            faces.extend(jpeg.map(|jpeg| Said::Photo { conversation, address, jpeg: Some(jpeg) }));
        }
    }
    let read = messages.read_until(&ids)?;
    let mut all: Vec<Said> = shared
        .into_iter()
        .map(|mut c| {
            names.fill(&mut c.people);
            let read = read.get(&c.id).copied().unwrap_or(0);
            Said::Conversation(Conversation {
                id: c.id,
                name: c.name,
                group: c.group,
                people: c.people,
                service: c.service,
                read,
            })
        })
        .collect();
    let mut said = messages.read(&ids, Window { since: share::since(), most: MAX_MESSAGES })?;
    let place: HashMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    said.sort_by_key(|m| place.get(m.conversation.as_str()));
    all.extend(said.into_iter().map(Said::Message));
    all.extend(faces);
    Ok(all)
}
