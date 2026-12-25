//! Passing made-up messages to a pretend device that keeps to the protocol to the letter.
#![cfg(target_os = "macos")]

#[path = "common/chat_db.rs"]
mod chat_db;
mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::prelude::{BASE64_STANDARD, Engine};
use chat_db::{ADA, GROUP, Mac, NOON, apple, mac};
use common::{BackupServer, TempDir, joined, temp};
use computer_link::client::{read_frame, write_frame};
use computer_link::messages::{Change as Said, MAX_TEXT, Message, Outcome, Reply, Request, VERSION};
use computer_link::{Handshake, Identity};
use todo_mac::control::{Device as Known, Near};
use todo_mac::core::Core;
use todo_mac::messages::contacts::Access;
use todo_mac::messages::hand::{Permission, Trouble};
use todo_mac::messages::link::{Relay, Stage, Status};
use todo_mac::messages::share::{Change, Sharing};

/// What a device does, and what it has.
#[derive(Default)]
struct State {
    allowed: bool,
    /// From before there were messages.
    old: bool,
    store: String,
    shared: BTreeSet<String>,
    conversations: BTreeMap<String, i64>,
    /// What people are called, by conversation.
    people: BTreeMap<String, Vec<Option<String>>>,
    messages: BTreeMap<String, Message>,
    /// It takes photos.
    photos: bool,
    /// The bytes of each, by conversation and address.
    faces: BTreeMap<(String, String), Vec<u8>>,
    /// The changes it was sent, ever.
    sent: usize,
    /// Take this long over each batch, answering pings meanwhile.
    slow: Duration,
    /// Never answer the next batch, or anything after it.
    mute: bool,
    /// Say this rather than keep the next batch.
    end: Option<String>,
    /// The Mac sends messages, as it said on the last connection.
    sends: bool,
    /// What it's to send, by id: the conversation and the text. All are handed over on each
    /// connection, those with an outcome too.
    letters: BTreeMap<String, (String, String)>,
    /// What came of them, as often as it was said.
    outcomes: Vec<(String, Outcome)>,
}

struct Device {
    near: Near,
    state: Arc<Mutex<State>>,
    /// It takes connections.
    on: Arc<AtomicBool>,
    connections: Arc<AtomicUsize>,
}

impl Device {
    fn new(name: &str, vault: [u8; 32]) -> Device {
        let me = Identity::generate();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at: SocketAddr = listener.local_addr().unwrap();
        let near = Near { device: Known { key: me.key(), name: name.into() }, at };
        let state = State { allowed: true, store: "first".into(), ..State::default() };
        let state = Arc::new(Mutex::new(state));
        let (on, connections) = (Arc::new(AtomicBool::new(true)), Arc::new(AtomicUsize::new(0)));
        let (s, o, c) = (state.clone(), on.clone(), connections.clone());
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                if o.load(Ordering::Relaxed) {
                    c.fetch_add(1, Ordering::Relaxed);
                    let _ = attend(socket.unwrap(), &me, &vault, &s, &o);
                }
            }
        });
        Device { near, state, on, connections }
    }

    fn has(&self) -> Vec<String> {
        let state = self.state.lock().unwrap();
        let mut all: Vec<_> = state.messages.values().collect();
        all.sort_by_key(|m| m.sent);
        all.iter().map(|m| m.text.clone()).collect()
    }

    fn sent(&self) -> usize {
        self.state.lock().unwrap().sent
    }
}

/// One connection, until it ends or the device is turned off.
fn attend(
    mut socket: TcpStream,
    me: &Identity,
    vault: &[u8; 32],
    state: &Mutex<State>,
    on: &AtomicBool,
) -> std::io::Result<()> {
    let fail = |_| std::io::Error::other("no good");
    let mut shake = Handshake::accept(me, vault, "Device");
    shake.read(&read_frame(&mut socket)?).map_err(fail)?;
    write_frame(&mut socket, &shake.write().map_err(fail)?)?;
    shake.read(&read_frame(&mut socket)?).map_err(fail)?;
    let (mut link, peer) = shake.finish().map_err(fail)?;
    assert_eq!(peer.name, "Test Mac");
    let first: computer_link::Request = link.open(&read_frame(&mut socket)?).map_err(fail)?;
    let computer_link::Request::Messages { version: VERSION, sends } = first else { panic!("{first:?}") };
    state.lock().unwrap().sends = sends;
    let mut handed = BTreeSet::new();
    if state.lock().unwrap().old {
        return Ok(());
    }
    let say = |link: &mut computer_link::Link, reply: Reply| {
        write_frame(&mut &socket, &link.seal(&reply).map_err(fail)?)
    };
    let mut ready = false;
    let mut number = 0;
    // What to say, and when.
    let mut later: Option<(Instant, Reply)> = None;
    let answer = |link: &mut computer_link::Link, ready: &mut bool| {
        let state = state.lock().unwrap();
        let reply = match state.allowed {
            true => Reply::Ready { store: state.store.clone(), photos: state.photos },
            false => Reply::Waiting,
        };
        if !*ready {
            *ready = state.allowed;
            say(link, reply)?;
        }
        std::io::Result::Ok(())
    };
    answer(&mut link, &mut ready)?;
    loop {
        let request = link.open(&read_frame(&mut &socket)?).map_err(fail)?;
        if !on.load(Ordering::Relaxed) {
            return Ok(());
        }
        if ready && sends {
            let letters = state.lock().unwrap().letters.clone();
            for (id, (conversation, text)) in letters {
                if handed.insert(id.clone()) {
                    say(&mut link, Reply::Send { id, conversation, text })?;
                }
            }
        }
        let reply = match request {
            Request::Sent { id, outcome } => {
                assert!(handed.contains(&id));
                state.lock().unwrap().outcomes.push((id, outcome));
                continue;
            }
            Request::Ping => {
                answer(&mut link, &mut ready)?;
                if let Some((_, reply)) = later.take_if(|(when, _)| *when <= Instant::now()) {
                    say(&mut link, reply)?;
                }
                Reply::Pong
            }
            Request::Batch { number: n, shared, changes } => {
                assert!(ready && n == number + 1);
                number = n;
                let mut s = state.lock().unwrap();
                if std::mem::take(&mut s.mute) {
                    drop(s);
                    while read_frame(&mut &socket).is_ok() {}
                    return Ok(());
                }
                if let Some(reason) = s.end.take() {
                    write_frame(&mut &socket, &link.seal(&Reply::Ended { reason }).map_err(fail)?)?;
                    return Ok(());
                }
                assert!(n > 1 || shared.is_some(), "a first batch says what's shared");
                if let Some(shared) = shared {
                    s.shared = shared.into_iter().collect();
                    let State { shared, conversations, messages, .. } = &mut *s;
                    conversations.retain(|id, _| shared.contains(id));
                    messages.retain(|_, m| shared.contains(&m.conversation));
                }
                s.sent += changes.len();
                for change in changes {
                    match change {
                        Said::Conversation(c) => {
                            assert!(s.shared.contains(&c.id), "only what's shared");
                            s.people.insert(c.id.clone(), c.people.into_iter().map(|p| p.name).collect());
                            s.conversations.insert(c.id, c.read);
                        }
                        Said::Message(m) => {
                            assert!(
                                s.conversations.contains_key(&m.conversation),
                                "its conversation is first"
                            );
                            s.messages.insert(m.id.clone(), m);
                        }
                        Said::Photo { conversation, address, jpeg } => {
                            assert!(s.photos && s.conversations.contains_key(&conversation));
                            let of = (conversation, address);
                            match jpeg {
                                Some(jpeg) => _ = s.faces.insert(of, BASE64_STANDARD.decode(jpeg).unwrap()),
                                None => _ = s.faces.remove(&of).unwrap(),
                            }
                        }
                        Said::Gone { messages, .. } => s.messages.retain(|id, _| !messages.contains(id)),
                    }
                }
                if s.slow > Duration::ZERO {
                    later = Some((Instant::now() + s.slow, Reply::Stored { number }));
                    continue;
                }
                Reply::Stored { number }
            }
        };
        write_frame(&mut &socket, &link.seal(&reply).map_err(fail)?)?;
    }
}

struct Desk {
    mac: Mac,
    core: Arc<Core>,
    relay: Relay,
    near: Arc<Mutex<Vec<Near>>>,
    vault: [u8; 32],
    _dir: TempDir,
}

/// How many seconds after [`NOON`] it is.
fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
    (now - NOON) / 1000
}

fn start(core: &Arc<Core>, mac: &Mac, near: &Arc<Mutex<Vec<Near>>>) -> Relay {
    let near = near.clone();
    let find = Box::new(move || near.lock().unwrap().clone());
    let sharing = Sharing::open(Some(mac.path.clone()), Box::new(mac.friends.clone()), &mac.dir.0);
    Relay::start(core.clone(), sharing, Arc::new(mac.texter.clone()), find, "Test Mac".into(), || {})
}

/// A Mac with some messages, and a device to have them.
fn desk(name: &str) -> (Desk, Device) {
    let dir = temp(name);
    let server = BackupServer::start(dir.0.join("server"));
    let (pi, core) = joined(&dir, &server, &["Todo"]);
    let core = Arc::new(core);
    let vault = *pi.keys.vault.computers_key();
    let mac = mac();
    let t = now() - 1000;
    mac.say(1, 1, t - 40 * 24 * 3600, "old", "too old");
    mac.say(1, 1, t, "a", "one");
    mac.say(1, 0, t + 1, "b", "two");
    mac.say(3, 2, t + 2, "c", "in the group");
    let device = Device::new("Kitchen", vault);
    let near = Arc::new(Mutex::new(vec![device.near.clone()]));
    let relay = start(&core, &mac, &near);
    (Desk { mac, core, relay, near, vault, _dir: dir }, device)
}

#[track_caller]
fn until(what: &str, seconds: u64, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(seconds);
    while !f() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Desk {
    fn set(&self, change: Change) {
        self.relay.set(change).unwrap();
    }

    fn share_with(&self, device: &Device, ids: &[&str]) {
        let share = ids.iter().map(|id| (*id).to_owned()).collect();
        let device = Some(device.near.device.clone());
        self.set(Change { on: Some(true), share, device, ..Change::default() });
    }

    #[track_caller]
    fn stage(&self, stage: Stage) -> Status {
        until(&format!("{stage:?}"), 15, || self.relay.status().stage == stage);
        self.relay.status()
    }
}

#[test]
fn only_whats_chosen_is_passed_on_and_then_whats_new() {
    let (desk, device) = desk("link-chosen");
    assert_eq!(desk.relay.status().stage, Stage::Off);
    desk.set(Change { on: Some(true), share: vec![ADA.into()], ..Change::default() });
    let status = desk.stage(Stage::Choose);
    assert_eq!(status.found, std::slice::from_ref(&device.near.device));
    assert_eq!(device.connections.load(Ordering::Relaxed), 0, "it isn't chosen yet");

    desk.share_with(&device, &[]);
    until("the first ones", 10, || device.has() == ["one", "two"]);
    desk.stage(Stage::Ready);
    assert_eq!(device.sent(), 3, "a conversation and two messages");

    let t = now();
    desk.mac.say(1, 1, t - 10, "d", "three");
    until("a new one", 5, || device.has() == ["one", "two", "three"]);
    desk.mac.set("d", "text = ?2, date_edited = 5", "three, edited");
    until("an edit", 5, || device.has() == ["one", "two", "three, edited"]);
    desk.mac.react(1, 0, t - 5, "d", 2001, None);
    until("a reaction", 5, || !device.state.lock().unwrap().messages["d"].reactions.is_empty());
    desk.mac.db.execute("DELETE FROM message WHERE guid = 'b'", []).unwrap();
    until("a deletion", 5, || device.has() == ["one", "three, edited"]);

    desk.share_with(&device, &[GROUP]);
    until("another conversation", 5, || device.has() == ["one", "in the group", "three, edited"]);
    desk.set(Change { unshare: vec![ADA.into()], ..Change::default() });
    until("one is taken back", 5, || device.has() == ["in the group"]);
    assert_eq!(device.connections.load(Ordering::Relaxed), 1);
}

/// A picture `side` pixels wide and high, all of one shade, as a PNG.
fn picture(side: u32, shade: u8) -> Vec<u8> {
    let mut made = Vec::new();
    let mut to = png::Encoder::new(&mut made, side, side);
    to.set_color(png::ColorType::Grayscale);
    let mut to = to.write_header().unwrap();
    to.write_image_data(&vec![shade; (side * side) as usize]).unwrap();
    to.finish().unwrap();
    made
}

#[test]
fn photos_of_the_people_shared_are_passed_on_small_to_a_device_that_takes_them() {
    let (desk, device) = desk("link-photos");
    let friends = &desk.mac.friends;
    friends.are(&[("Ada", "(555) 010-0001"), ("Ben", "ben@example.com"), ("Someone else", "555 010 0077")]);
    friends.picture("Ada", Some(picture(640, 90)));
    friends.picture("Ben", Some(b"not a picture".to_vec()));
    friends.picture("Someone else", Some(picture(64, 1)));
    friends.answer(Access::Allowed);
    let faces = || device.state.lock().unwrap().faces.clone();
    // As one from before there were photos.
    desk.share_with(&device, &[ADA]);
    until("the first ones", 10, || device.has() == ["one", "two"]);
    desk.stage(Stage::Ready);
    assert!(faces().is_empty());

    // It's updated, which starts it again.
    device.state.lock().unwrap().photos = true;
    device.state.lock().unwrap().end = Some("It was started again".into());
    desk.mac.say(1, 1, now() - 10, "d", "three");
    until("a photo", 15, || faces().len() == 1);
    let ada = faces()[&(ADA.to_owned(), ADA.to_owned())].clone();
    assert!(ada.starts_with(&[0xff, 0xd8, 0xff]) && ada.len() < 4096, "a small JPEG: {}", ada.len());
    desk.share_with(&device, &[GROUP]);
    until("hers in the group", 5, || faces().len() == 2);
    desk.stage(Stage::Ready);

    let sent = device.sent();
    friends.picture("Ada", Some(picture(640, 200)));
    until("another photo", 5, || faces().values().all(|f| *f != ada));
    assert_eq!(device.sent(), sent + 2, "nothing else");
    friends.picture("Ada", None);
    until("none", 5, || faces().is_empty());
}

#[test]
fn names_are_passed_on_without_the_messages() {
    let (desk, device) = desk("link-names");
    desk.mac.friends.are(&[("Ada", "(555) 010-0001"), ("Someone else", "555 010 0077")]);
    desk.share_with(&device, &[ADA, GROUP]);
    until("the first ones", 10, || device.has() == ["one", "two", "in the group"]);
    desk.stage(Stage::Ready);
    let sent = device.sent();
    let called = |id: &str| device.state.lock().unwrap().people[id].clone();
    assert_eq!((called(ADA), called(GROUP)), (vec![None], vec![None, None]));

    desk.relay.ask_for_names();
    let ada = || Some("Ada".to_owned());
    until("a name", 5, || called(ADA) == [ada()] && called(GROUP) == [ada(), None]);
    assert_eq!(device.sent(), sent + 2, "only the two conversations");

    desk.mac.friends.are(&[("Ada", "(555) 010-0001"), ("Ben", "ben@example.com")]);
    until("another name", 5, || called(GROUP) == [ada(), Some("Ben".into())]);
    assert_eq!(device.sent(), sent + 3, "only the group");

    desk.mac.friends.answer(Access::Refused);
    until("no names", 5, || called(ADA) == [None] && called(GROUP) == [None, None]);
    assert_eq!(device.sent(), sent + 5);
    assert_eq!(device.connections.load(Ordering::Relaxed), 1);
}

#[test]
fn a_device_may_take_its_time_but_not_fall_silent() {
    let (desk, device) = desk("link-slow");
    // Longer than silence is put up with.
    device.state.lock().unwrap().slow = Duration::from_secs(6);
    let start = Instant::now();
    desk.share_with(&device, &[ADA]);
    desk.stage(Stage::Ready);
    assert!(start.elapsed() > Duration::from_secs(6));
    assert_eq!((device.has().len(), device.connections.load(Ordering::Relaxed)), (2, 1));

    let mut state = device.state.lock().unwrap();
    (state.slow, state.mute) = (Duration::ZERO, true);
    drop(state);
    desk.mac.say(1, 1, now(), "d", "three");
    until("another try", 12, || device.has() == ["one", "two", "three"]);
    assert_eq!(device.connections.load(Ordering::Relaxed), 2);
}

#[test]
fn all_are_passed_on_as_they_come_and_go() {
    let (desk, device) = desk("link-all");
    desk.share_with(&device, &[ADA]);
    until("the chosen one", 10, || device.has() == ["one", "two"]);
    desk.set(Change { all: Some(true), ..Change::default() });
    until("the other", 5, || device.has() == ["one", "two", "in the group"]);
    let t = now();
    desk.mac.say(4, 1, t - 10, "d", "a new one");
    until("a new one", 5, || device.has() == ["one", "two", "in the group", "a new one"]);
    desk.set(Change { unshare: vec![ADA.into()], ..Change::default() });
    until("one is left out", 5, || device.has() == ["in the group", "a new one"]);
    // Its only message grows too old.
    let old = apple(NOON + (t - 31 * 24 * 3600) * 1000);
    desk.mac.db.execute("UPDATE chat_message_join SET message_date = ?1 WHERE chat_id = 4", [old]).unwrap();
    until("one is too old", 5, || device.has() == ["in the group"]);
    desk.set(Change { all: Some(false), share: vec![GROUP.into()], ..Change::default() });
    desk.set(Change { share: vec![ADA.into()], ..Change::default() });
    until("those chosen", 5, || device.has() == ["one", "two", "in the group"]);
    assert_eq!(device.connections.load(Ordering::Relaxed), 1);
}

/// 100 conversations of 200 messages. The device here keeps them at once, so it's the Mac's
/// own part that's measured.
#[test]
#[ignore = "a measurement"]
fn a_first_send_of_twenty_thousand() {
    let (desk, device) = desk("link-big");
    let t = now() - 100_000;
    desk.mac.db.execute_batch("CREATE INDEX message_guid ON message (guid); BEGIN").unwrap();
    for chat in 100..200 {
        let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
        desk.mac.db.execute(row, rusqlite::params![chat, format!("person {chat}")]).unwrap();
        for m in 0..200 {
            desk.mac.say(chat, m % 2, t + m, &format!("{chat}-{m}"), "a message of a usual length");
        }
    }
    desk.mac.db.execute_batch("COMMIT").unwrap();
    let start = Instant::now();
    desk.set(Change { all: Some(true), ..Change::default() });
    desk.share_with(&device, &[]);
    until("all", 120, || device.sent() >= 100 + 98 * 200);
    desk.stage(Stage::Ready);
    println!("all sent in {:?}", start.elapsed());
    for i in 0..3 {
        let start = Instant::now();
        desk.mac.say(1, 1, now(), &format!("new{i}"), &format!("new {i}"));
        until("a new one", 10, || device.state.lock().unwrap().messages.contains_key(&format!("new{i}")));
        println!("a new one after {:?}", start.elapsed());
    }
    assert_eq!(device.connections.load(Ordering::Relaxed), 1);
}

#[test]
fn the_device_must_allow_it_and_may_end_it() {
    let (desk, device) = desk("link-allow");
    device.state.lock().unwrap().allowed = false;
    desk.share_with(&device, &[ADA]);
    desk.stage(Stage::Waiting);
    // Longer than either end puts up with silence.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(desk.relay.status().stage, Stage::Waiting);
    assert_eq!((device.sent(), device.connections.load(Ordering::Relaxed)), (0, 1));
    device.state.lock().unwrap().allowed = true;
    until("they come", 5, || device.has() == ["one", "two"]);
    desk.stage(Stage::Ready);

    device.state.lock().unwrap().end = Some("It was turned off there.".into());
    desk.mac.say(1, 1, now(), "d", "three");
    until("why", 5, || desk.relay.status().why.as_deref() == Some("Kitchen: It was turned off there."));
    until("it comes in the end", 10, || device.has() == ["one", "two", "three"]);
}

#[test]
fn a_device_gets_only_what_it_lacks_again_unless_it_starts_afresh() {
    let (mut desk, device) = desk("link-again");
    desk.share_with(&device, &[ADA]);
    until("the first ones", 10, || device.has() == ["one", "two"]);
    desk.stage(Stage::Ready);
    let sent = device.sent();

    // The app is quit, and a message comes meanwhile.
    desk.relay.stop();
    desk.mac.say(1, 1, now(), "d", "three");
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    until("the new one", 10, || device.has() == ["one", "two", "three"]);
    assert_eq!(device.sent(), sent + 1);

    desk.relay.stop();
    *device.state.lock().unwrap() = State { allowed: true, store: "second".into(), ..State::default() };
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    until("all of them", 10, || device.has() == ["one", "two", "three"]);
}

#[test]
fn whats_turned_off_while_the_device_is_away_is_taken_back_later() {
    let (mut desk, device) = desk("link-back");
    desk.share_with(&device, &[ADA]);
    until("the first ones", 10, || device.has() == ["one", "two"]);
    desk.stage(Stage::Ready);
    let near = std::mem::take(&mut *desk.near.lock().unwrap());
    device.on.store(false, Ordering::Relaxed);
    desk.stage(Stage::Looking);
    desk.set(Change { on: Some(false), ..Change::default() });
    until("it's off", 5, || desk.relay.status().stage == Stage::Off);
    assert_eq!(desk.relay.status().holding, ["Kitchen"]);
    assert_eq!(device.has().len(), 2);

    // Not forgotten when the app is quit.
    desk.relay.stop();
    device.on.store(true, Ordering::Relaxed);
    *desk.near.lock().unwrap() = near;
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    until("they're gone", 10, || device.has().is_empty());
    until("that's known", 5, || desk.relay.status().holding.is_empty());
}

#[test]
fn another_device_chosen_takes_them_back_from_the_first() {
    let (desk, kitchen) = desk("link-other");
    desk.share_with(&kitchen, &[ADA]);
    until("the first ones", 10, || kitchen.has() == ["one", "two"]);
    let workshop = Device::new("Workshop", desk.vault);
    desk.near.lock().unwrap().push(workshop.near.clone());
    desk.share_with(&workshop, &[]);
    until("the second has them", 10, || workshop.has() == ["one", "two"]);
    until("the first doesn't", 5, || kitchen.has().is_empty());
    assert!(desk.relay.status().holding.is_empty());
}

#[test]
fn a_device_that_cant_have_them_is_told_apart() {
    let (desk, device) = desk("link-cant");
    device.state.lock().unwrap().old = true;
    desk.share_with(&device, &[ADA]);
    desk.stage(Stage::Old);

    let strange = Device::new("Neighbour", [9; 32]);
    desk.near.lock().unwrap().push(strange.near.clone());
    desk.share_with(&strange, &[]);
    desk.stage(Stage::Refused);
    assert_eq!(strange.sent(), 0);

    // Someone else answers in the kitchen's place.
    let impostor = Device::new("Kitchen", desk.vault);
    *desk.near.lock().unwrap() = vec![Near { at: impostor.near.at, ..device.near.clone() }];
    desk.share_with(&device, &[]);
    desk.stage(Stage::Changed);
    assert_eq!(impostor.sent(), 0);
    *desk.near.lock().unwrap() = vec![impostor.near.clone()];
    desk.stage(Stage::Changed);
}

#[test]
fn messages_that_cant_be_read_are_never_taken_for_deleted() {
    use std::os::unix::fs::PermissionsExt;
    let (mut desk, device) = desk("link-denied");
    desk.share_with(&device, &[ADA]);
    until("the first ones", 10, || device.has() == ["one", "two"]);
    desk.stage(Stage::Ready);
    desk.relay.stop();
    let mode = |m| std::fs::set_permissions(&desk.mac.path, std::fs::Permissions::from_mode(m)).unwrap();
    mode(0o000);
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    desk.stage(Stage::Unread);
    assert_eq!(device.has(), ["one", "two"]);
    mode(0o600);
    desk.stage(Stage::Ready);
    assert_eq!(device.has(), ["one", "two"]);
}

#[test]
fn many_messages_go_in_more_than_one_batch() {
    let (desk, device) = desk("link-many");
    desk.mac.db.execute_batch("BEGIN").unwrap();
    let t = now() - 900;
    for i in 0..600 {
        desk.mac.say(3, 1, t + i, &format!("m{i}"), &format!("{i} {}", "word ".repeat(40)));
    }
    desk.mac.db.execute_batch("COMMIT").unwrap();
    desk.share_with(&device, &[GROUP]);
    until("the newest 500", 20, || device.has().len() == 500);
    desk.stage(Stage::Ready);
    let all = device.has();
    assert!(all[0].starts_with("100 ") && all[499].starts_with("599 "));
}

/// The most there can be. Neither end may be silent for four seconds.
#[test]
#[ignore = "takes a while"]
fn the_most_there_can_be_goes_over_one_connection() {
    let (desk, device) = desk("link-most");
    let t = now() - 60_000;
    desk.mac.db.execute_batch("BEGIN").unwrap();
    let ids: Vec<String> = (0..100).map(|i| format!("person {i}")).collect();
    for (i, id) in ids.iter().enumerate() {
        let chat = 100 + i as i64;
        let row = "INSERT INTO chat VALUES (?1, ?2, 45, ?2, 'SMS', NULL)";
        desk.mac.db.execute(row, rusqlite::params![chat, id]).unwrap();
        for m in 0..500 {
            desk.mac.say(
                chat,
                1,
                t + m,
                &format!("0F6E1B52-{i}-{m}"),
                "a message of a usual length, more or less",
            );
        }
    }
    desk.mac.db.execute_batch("COMMIT").unwrap();
    let start = Instant::now();
    desk.share_with(&device, &ids.iter().map(String::as_str).collect::<Vec<_>>());
    until("all of them", 200, || device.state.lock().unwrap().messages.len() == 50_000);
    println!("sent in {:?}", start.elapsed());
    desk.stage(Stage::Ready);
    let start = Instant::now();
    desk.mac.say(100, 1, now(), "new", "a new one");
    until("a new one", 60, || device.state.lock().unwrap().messages.contains_key("new"));
    println!("a new one after {:?}", start.elapsed());
    assert_eq!(device.connections.load(Ordering::Relaxed), 1);
}

impl Device {
    fn write(&self, id: &str, conversation: &str, text: &str) {
        self.state.lock().unwrap().letters.insert(id.into(), (conversation.into(), text.into()));
    }

    /// What came of `id`, each time it was said.
    fn outcomes(&self, id: &str) -> Vec<Outcome> {
        let state = self.state.lock().unwrap();
        state.outcomes.iter().filter(|(i, _)| i == id).map(|(_, o)| o.clone()).collect()
    }

    /// What came of `id`, once that's said.
    #[track_caller]
    fn outcome(&self, id: &str) -> Outcome {
        until(&format!("an outcome of {id}"), 10, || !self.outcomes(id).is_empty());
        self.outcomes(id).pop().unwrap()
    }
}

/// [`desk`], with Ada shared, and replies allowed.
fn replying(name: &str) -> (Desk, Device) {
    let (desk, device) = desk(name);
    desk.share_with(&device, &[ADA]);
    desk.set(Change { replies: Some(true), ..Change::default() });
    until("it's told", 10, || device.state.lock().unwrap().sends);
    desk.stage(Stage::Ready);
    (desk, device)
}

fn sent(message: &str) -> Outcome {
    Outcome::Sent { message: message.into() }
}

#[test]
fn a_reply_is_sent_to_the_newest_chat_and_said_to_be_the_message_it_became() {
    let (desk, device) = replying("link-reply");
    // Two that say the same are two.
    device.write("x", ADA, "On my way 👋🏽\n\"soon\"");
    device.write("y", ADA, "On my way 👋🏽\n\"soon\"");
    assert_eq!((device.outcome("x"), device.outcome("y")), (sent("sent1"), sent("sent2")));
    until("they're there too", 5, || device.has().len() == 4);
    assert!(device.state.lock().unwrap().messages["sent1"].mine);
    let ada = |text: &str| ("any;-;+15550100001".to_owned(), text.to_owned());
    assert_eq!(desk.mac.texter.asked(), [ada("On my way 👋🏽\n\"soon\""), ada("On my way 👋🏽\n\"soon\"")]);
    // She writes by SMS now.
    desk.mac.say(2, 1, now() + 1, "d", "by SMS");
    device.write("z", ADA, "ok");
    assert_eq!(device.outcome("z"), sent("sent3"));
    assert_eq!(desk.mac.texter.asked()[2].0, "SMS;-;+15550100001");
}

#[test]
fn only_with_leave_and_it_is_asked_for_once() {
    let (desk, device) = desk("link-leave");
    device.write("x", ADA, "hi");
    desk.set(Change { replies: Some(true), ..Change::default() });
    assert!(!desk.relay.status().sharing.replies, "there's no device yet");
    desk.share_with(&device, &[ADA]);
    desk.stage(Stage::Ready);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(!device.state.lock().unwrap().sends && desk.mac.texter.asked().is_empty());
    assert_eq!((desk.mac.texter.prompts(), desk.relay.status().sending), (0, Permission::Unknown));

    let passed = device.sent();
    desk.set(Change { replies: Some(true), ..Change::default() });
    assert_eq!(device.outcome("x"), sent("sent1"));
    assert_eq!((desk.mac.texter.prompts(), desk.relay.status().sending), (1, Permission::Allowed));
    until("it's passed on", 5, || device.has().len() == 3);
    assert!(device.sent() <= passed + 3, "nothing was taken back for it");

    desk.set(Change { replies: Some(false), ..Change::default() });
    until("it's told", 10, || !device.state.lock().unwrap().sends);
    device.write("y", ADA, "hi again");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!((desk.mac.texter.asked().len(), device.has().len()), (1, 3));

    // Another device, or messages turned off and on, needs leave of its own.
    let replies = |change: Change| {
        desk.set(Change { replies: Some(true), ..Change::default() });
        assert!(desk.relay.status().sharing.replies);
        desk.set(change);
        desk.relay.status().sharing.replies
    };
    assert!(replies(Change { device: Some(device.near.device.clone()), ..Change::default() }));
    assert!(!replies(Change { on: Some(false), ..Change::default() }));
    desk.set(Change { on: Some(true), ..Change::default() });
    assert!(!desk.relay.status().sharing.replies);
    let other = Known { key: "another".into(), name: "Workshop".into() };
    assert!(!replies(Change { device: Some(other), ..Change::default() }));
}

#[test]
fn nothing_is_sent_twice_however_often_its_handed_over() {
    let (mut desk, device) = replying("link-once");
    device.write("x", ADA, "hi");
    assert_eq!(device.outcome("x"), sent("sent1"));
    // The app is started again, and the device hasn't heard.
    desk.relay.stop();
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    until("it's said again", 10, || device.outcomes("x").len() == 2);
    assert_eq!(device.outcome("x"), sent("sent1"));

    // The app went as it was sending these: one got out, and one can't be found.
    desk.relay.stop();
    let path = desk._dir.0.join("mac/messages-sent.json");
    let mut notes: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    let newest: i64 = desk.mac.db.query_row("SELECT max(ROWID) FROM message", [], |r| r.get(0)).unwrap();
    let at = notes["x"]["at"].clone();
    for id in ["out", "lost"] {
        notes[id] = serde_json::json!({"at": at, "after": newest, "outcome": null});
    }
    std::fs::write(&path, notes.to_string()).unwrap();
    desk.mac.say(1, 0, now(), "itself", "it got out");
    device.write("out", ADA, "it got out");
    device.write("lost", ADA, "did it?");
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    assert_eq!(device.outcome("out"), sent("itself"));
    assert!(matches!(device.outcome("lost"), Outcome::Unsure { .. }));
    assert_eq!(desk.mac.texter.asked().len(), 1);

    // There's no knowing what the notes said.
    desk.relay.stop();
    std::fs::write(&path, "{").unwrap();
    device.write("new", ADA, "hello?");
    desk.relay = start(&desk.core, &desk.mac, &desk.near);
    assert!(matches!(device.outcome("new"), Outcome::Unsure { .. }));
    assert_eq!(desk.mac.texter.asked().len(), 1);
}

#[test]
fn what_surely_wasnt_sent_is_told_from_what_may_have_been() {
    let (desk, device) = replying("link-unsent");
    let texter = &desk.mac.texter;
    device.write("group", GROUP, "not shared");
    device.write("long", ADA, &"x".repeat(MAX_TEXT + 1));
    device.write("empty", ADA, " \n");
    for id in ["group", "long", "empty"] {
        assert!(matches!(device.outcome(id), Outcome::Failed { .. }), "{id}");
    }
    assert!(texter.asked().is_empty());

    for (id, trouble) in [("a", Trouble::Refused), ("b", Trouble::NoChat), ("c", Trouble::NotStarted)] {
        texter.does(Some(trouble), true);
        device.write(id, ADA, "hi");
        assert!(matches!(device.outcome(id), Outcome::Failed { .. }), "{id}");
    }
    // Messages says that it's sent, and it's nowhere.
    texter.does(None, true);
    device.write("d", ADA, "hi");
    assert!(matches!(device.outcome("d"), Outcome::Unsure { .. }));
    // It says that something went wrong, and it's there all the same.
    texter.does(Some(Trouble::Unsure), false);
    device.write("e", ADA, "hi");
    assert_eq!(device.outcome("e"), sent("sent5"));
    assert_eq!(texter.asked().len(), 5);
    assert!(device.connections.load(Ordering::Relaxed) <= 2, "one for each setting");
}

#[test]
fn a_reply_goes_out_during_a_long_batch() {
    let (desk, device) = replying("link-reply-batch");
    device.state.lock().unwrap().slow = Duration::from_secs(5);
    let batches = device.sent();
    desk.mac.say(1, 1, now(), "d", "three");
    until("a batch", 5, || device.sent() > batches);
    let start = Instant::now();
    device.write("x", ADA, "hi");
    assert_eq!(device.outcome("x"), sent("sent1"));
    assert!(start.elapsed() < Duration::from_secs(4), "it didn't wait for the batch");
}
