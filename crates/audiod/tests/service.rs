//! audiod with dbd on a real broker, playing silently (and faster than real
//! time): play an album through, count its plays, and drive the queue.

use std::io::{Seek, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bus_client::{CallError, Client};
use protocol::audio::{AudioStatus, PlayState, Repeat, code};
use serde_json::{Value, json};
use tokio::net::UnixListener;

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> TempDir {
        let d = std::env::temp_dir().join(format!("audiod-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        TempDir(d)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A broker, dbd and audiod playing silently at `speed` times real time.
async fn start(dir: &Path, speed: f64) -> Client {
    start_unpluggable(dir, speed).await.0
}

/// [`start`], and a switch that makes audiod's output stop as an unplugged
/// device's does.
async fn start_unpluggable(dir: &Path, speed: f64) -> (Client, Arc<AtomicBool>) {
    let socket = dir.join("bus.sock");
    tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
    let path = dir.join("moxon.db");
    let db_bus = Client::connect(&socket).await.unwrap();
    db_bus.claim(protocol::db::SERVICE).await.unwrap();
    tokio::spawn(dbd::serve(db_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
    let audio_bus = Client::connect(&socket).await.unwrap();
    audio_bus.claim(protocol::audio::SERVICE).await.unwrap();
    let config = audiod::Config { silent: true, tone_input: true, speed, ..audiod::Config::default() };
    let engine = audiod::Engine::start(&config);
    let unplug = engine.unplug_switch();
    tokio::spawn(audiod::serve(audio_bus, engine));
    (Client::connect(&socket).await.unwrap(), unplug)
}

/// `secs` of a tone as 8 kHz mono WAV bytes.
fn wav(secs: f64) -> Vec<u8> {
    let frames = (8000.0 * secs) as u32;
    let mut w = b"RIFF".to_vec();
    w.extend((36 + frames * 2).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend([1, 0, 1, 0]);
    w.extend(8000u32.to_le_bytes());
    w.extend(16000u32.to_le_bytes());
    w.extend([2, 0, 16, 0]);
    w.extend(b"data");
    w.extend((frames * 2).to_le_bytes());
    for n in 0..frames {
        w.extend((((n as f64 * 0.3).sin() * 5000.0) as i16).to_le_bytes());
    }
    w
}

/// Store `bytes` as a blob: its hash.
async fn blob(c: &Client, dir: &Path, bytes: &[u8]) -> String {
    let path = dir.join(format!("blob-{}", bytes.len()));
    let mut f =
        std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
    f.write_all(bytes).unwrap();
    f.rewind().unwrap();
    let reply = c
        .request_with(protocol::db::SERVICE, "put_blob", Value::Null, vec![OwnedFd::from(f)], None)
        .await
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    reply.result["hash"].as_str().unwrap().to_owned()
}

/// A Track of `secs` seconds called `title`: its id.
async fn track(c: &Client, dir: &Path, title: &str, secs: f64) -> String {
    let hash = blob(c, dir, &wav(secs)).await;
    let data = json!({"title": title, "artist": "The Testers", "album": "Tones", "duration": secs, "audio": {"$blob": hash}});
    let doc =
        c.request(protocol::db::SERVICE, "create", json!({"type": "Track", "data": data})).await.unwrap();
    doc["id"].as_str().unwrap().to_owned()
}

async fn call(c: &Client, method: &str, params: Value) -> Result<AudioStatus, CallError> {
    let v = c.request(protocol::audio::SERVICE, method, params).await?;
    Ok(serde_json::from_value(v).unwrap())
}

async fn status(c: &Client) -> AudioStatus {
    call(c, "status", Value::Null).await.unwrap()
}

/// Wait until `ok` holds for the status.
async fn until(c: &Client, what: &str, ok: impl Fn(&AudioStatus) -> bool) -> AudioStatus {
    for _ in 0..1000 {
        let s = status(c).await;
        if ok(&s) {
            return s;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never {what}: {:?}", status(c).await);
}

fn code_of(e: CallError) -> String {
    match e {
        CallError::Bus(e) => e.code,
        CallError::Disconnected => "disconnected".into(),
    }
}

#[tokio::test(flavor = "current_thread")]
async fn plays_an_album_through_and_counts_each_track() {
    let dir = TempDir::new("album");
    let c = start(&dir.0, 5.0).await;
    let ids = [
        track(&c, &dir.0, "One", 1.0).await,
        track(&c, &dir.0, "Two", 1.0).await,
        track(&c, &dir.0, "Three", 1.0).await,
    ];
    let mut watch = c.request_stream(protocol::audio::SERVICE, "watch", Value::Null).await.unwrap();
    let first: AudioStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
    assert_eq!(first.state, PlayState::Stopped);
    assert!(first.queue.is_empty());

    let s = call(&c, "play", json!({"tracks": ids})).await.unwrap();
    assert_eq!(s.state, PlayState::Playing);
    assert_eq!(s.current, Some(0));
    assert_eq!(s.queue.iter().map(|q| q.title.as_str()).collect::<Vec<_>>(), ["One", "Two", "Three"]);
    assert_eq!(s.queue[0].artist.as_deref(), Some("The Testers"));
    assert_eq!(s.output, None, "silent");

    // Watchers see each track start, then the end; at 5x, 3 s of music takes 0.6 s
    // (each track lasting longer than the service's tick).
    let mut seen = Vec::new();
    loop {
        let s: AudioStatus = serde_json::from_value(watch.next().await.unwrap().unwrap()).unwrap();
        if s.state == PlayState::Playing && seen.last() != Some(&s.current) {
            seen.push(s.current);
        }
        if s.state == PlayState::Stopped {
            assert_eq!(s.current, Some(0), "ready to play again from the top");
            assert_eq!(s.position, 0.0);
            break;
        }
    }
    assert_eq!(seen, [Some(0), Some(1), Some(2)]);

    // Each was heard to its end once.
    for id in &ids {
        let doc = c.request(protocol::db::SERVICE, "get", json!({"id": id})).await;
        let doc = until_counted(&c, id, doc.unwrap()).await;
        assert_eq!(doc["data"]["playCount"], 1, "{id}");
        assert!(doc["data"]["lastPlayed"].as_i64().unwrap() > 0);
    }
}

/// The document `id` once its play has been counted (it's written just after).
async fn until_counted(c: &Client, id: &str, mut doc: Value) -> Value {
    for _ in 0..200 {
        if doc["data"]["playCount"].is_number() {
            return doc;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        doc = c.request(protocol::db::SERVICE, "get", json!({"id": id})).await.unwrap();
    }
    doc
}

#[tokio::test(flavor = "current_thread")]
async fn pause_seek_skip_and_change_the_queue() {
    let dir = TempDir::new("controls");
    let c = start(&dir.0, 1.0).await;
    let a = track(&c, &dir.0, "A", 30.0).await;
    let b = track(&c, &dir.0, "B", 30.0).await;
    let d = track(&c, &dir.0, "D", 30.0).await;

    call(&c, "play", json!({"tracks": [a, b], "start": 1})).await.unwrap();
    let s = until(&c, "playing B", |s| s.current == Some(1) && s.position > 0.05).await;
    assert_eq!(s.duration, Some(30.0));

    let s = call(&c, "pause", Value::Null).await.unwrap();
    assert_eq!(s.state, PlayState::Paused);
    let held = s.position;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(status(&c).await.position, held, "paused, the position holds");

    let s = call(&c, "seek", json!({"position": 20.0})).await.unwrap();
    assert_eq!(s.state, PlayState::Paused, "seeking keeps it paused");
    assert_eq!(s.position, 20.0);
    let s = call(&c, "resume", Value::Null).await.unwrap();
    assert_eq!(s.state, PlayState::Playing);
    until(&c, "moving on from 20 s", |s| s.position > 20.05).await;

    // Well into a track, previous goes back to its start; near the start, to the one before.
    call(&c, "previous", Value::Null).await.unwrap();
    let s = until(&c, "back at the start of B", |s| s.current == Some(1) && s.position < 1.0).await;
    assert_eq!(s.state, PlayState::Playing);
    let s = call(&c, "previous", Value::Null).await.unwrap();
    assert_eq!(s.current, Some(0));
    let s = call(&c, "previous", Value::Null).await.unwrap();
    assert_eq!(s.current, Some(0), "nothing before the first, without repeat");

    // Play next, then skip to it.
    let s = call(&c, "enqueue", json!({"tracks": [d], "next": true})).await.unwrap();
    assert_eq!(s.queue.iter().map(|q| q.title.as_str()).collect::<Vec<_>>(), ["A", "D", "B"]);
    let s = call(&c, "next", Value::Null).await.unwrap();
    assert_eq!(s.current, Some(1));
    until(&c, "playing D", |s| s.current == Some(1) && s.position > 0.05).await;

    // Removing the track that's playing moves on to the next.
    let s = call(&c, "remove", json!({"index": 1})).await.unwrap();
    assert_eq!(s.queue.iter().map(|q| q.title.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    assert_eq!(s.current, Some(1));
    assert_eq!(s.state, PlayState::Playing);

    // Past the last track: stop, without repeat; wrap around with it.
    let s = call(&c, "next", Value::Null).await.unwrap();
    assert_eq!((s.state, s.current), (PlayState::Stopped, Some(0)));
    call(&c, "repeat", json!({"repeat": "all"})).await.unwrap();
    call(&c, "jump", json!({"index": 1})).await.unwrap();
    let s = call(&c, "next", Value::Null).await.unwrap();
    assert_eq!((s.state, s.current, s.repeat), (PlayState::Playing, Some(0), Repeat::All));

    let s = call(&c, "volume", json!({"volume": 0.25})).await.unwrap();
    assert_eq!(s.volume, 0.25);
    let s = call(&c, "toggle", Value::Null).await.unwrap();
    assert_eq!(s.state, PlayState::Paused);
    let s = call(&c, "stop", Value::Null).await.unwrap();
    assert_eq!((s.state, s.position), (PlayState::Stopped, 0.0));
    let s = call(&c, "clear", Value::Null).await.unwrap();
    assert!(s.queue.is_empty());
    assert_eq!(code_of(call(&c, "next", Value::Null).await.unwrap_err()), code::EMPTY);
}

#[tokio::test(flavor = "current_thread")]
async fn shuffles_and_puts_the_order_back() {
    let dir = TempDir::new("shuffle");
    let c = start(&dir.0, 1.0).await;
    let mut ids = Vec::new();
    for i in 0..12 {
        ids.push(track(&c, &dir.0, &format!("T{i}"), 30.0).await);
    }
    let order = |s: &AudioStatus| s.queue.iter().map(|q| q.id.clone()).collect::<Vec<_>>();
    let s = call(&c, "play", json!({"tracks": ids})).await.unwrap();
    assert_eq!(order(&s), ids);
    let s = call(&c, "shuffle", json!({"on": true})).await.unwrap();
    assert!(s.shuffle);
    assert_eq!(s.queue[0].id, ids[0], "the playing track stays first");
    assert_ne!(order(&s), ids);
    let s = call(&c, "shuffle", json!({"on": false})).await.unwrap();
    assert_eq!(order(&s), ids);
    assert_eq!(s.current, Some(0));
    // Shuffle on, a new album starts with the track picked, the rest shuffled.
    call(&c, "shuffle", json!({"on": true})).await.unwrap();
    let s = call(&c, "play", json!({"tracks": ids, "start": 5})).await.unwrap();
    assert_eq!(s.queue[0].id, ids[5]);
    assert_eq!(s.current, Some(0));
    assert_eq!(s.queue.len(), 12);
}

#[tokio::test(flavor = "current_thread")]
async fn skips_what_it_cannot_play_and_refuses_what_is_not_a_track() {
    let dir = TempDir::new("bad");
    let c = start(&dir.0, 10.0).await;
    let junk_hash = blob(&c, &dir.0, &[9u8; 5000]).await;
    let junk = c
        .request(
            protocol::db::SERVICE,
            "create",
            json!({"type": "Track", "data": {"title": "Junk", "audio": {"$blob": junk_hash}}}),
        )
        .await
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let good = track(&c, &dir.0, "Good", 0.5).await;
    call(&c, "play", json!({"tracks": [junk, good]})).await.unwrap();
    let s =
        until(&c, "playing the good one", |s| s.current == Some(1) && s.state == PlayState::Playing).await;
    assert!(s.error.as_deref().is_some_and(|e| e.starts_with("Junk: ")), "{:?}", s.error);
    until(&c, "done", |s| s.state == PlayState::Stopped).await;

    // A queue of nothing but junk stops rather than spinning.
    call(&c, "repeat", json!({"repeat": "all"})).await.unwrap();
    call(&c, "play", json!({"tracks": [junk]})).await.unwrap();
    until(&c, "giving up", |s| s.state == PlayState::Stopped).await;

    let note = c
        .request(protocol::db::SERVICE, "create", json!({"type": "Note", "data": {"title": "x"}}))
        .await
        .unwrap();
    let e = call(&c, "play", json!({"tracks": [note["id"]]})).await.unwrap_err();
    assert_eq!(code_of(e), code::NOT_FOUND);
    let e = call(&c, "play", json!({"tracks": ["no-such-id"]})).await.unwrap_err();
    assert_eq!(code_of(e), code::NOT_FOUND);
    let e = call(&c, "play", json!({"tracks": []})).await.unwrap_err();
    assert_eq!(code_of(e), protocol::bus::code::BAD_REQUEST);
    let e = call(&c, "play", json!({"tracks": [good], "start": 3})).await.unwrap_err();
    assert_eq!(code_of(e), code::NOT_FOUND);
    let e = call(&c, "jump", json!({"index": 99})).await.unwrap_err();
    assert_eq!(code_of(e), code::NOT_FOUND);
}

#[tokio::test(flavor = "current_thread")]
async fn follows_the_output_and_levelling_settings_without_losing_its_place() {
    let dir = TempDir::new("settings");
    let c = start(&dir.0, 1.0).await;
    let t = track(&c, &dir.0, "Long", 30.0).await;
    call(&c, "play", json!({"tracks": [t]})).await.unwrap();
    let before = until(&c, "playing a while", |s| s.state == PlayState::Playing && s.position > 0.5).await;

    // Choosing another output starts again there, from where the music was.
    let put = |key: &str, value: Value| {
        let c = c.clone();
        let data = json!({"key": key, "value": value});
        async move {
            c.request(protocol::db::SERVICE, "create", json!({"type": "Setting", "data": data}))
                .await
                .unwrap()
        }
    };
    put(protocol::audio::OUTPUT_KEY, json!("no such output")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let after = until(&c, "playing on after the switch", |s| {
        s.state == PlayState::Playing && s.position > before.position + 0.4
    })
    .await;
    assert_eq!(after.current, Some(0));
    assert!(after.position < before.position + 3.0, "went on from where it was: {after:?}");

    // Levelling another way goes on from where the music is too.
    put(protocol::audio::LEVELING_KEY, json!("album")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let later = until(&c, "playing on after levelling", |s| {
        s.state == PlayState::Playing && s.position > after.position + 0.2
    })
    .await;
    assert!(later.position < after.position + 3.0, "{later:?}");

    // The outputs there are (this machine's), with none current while silent.
    let outputs: protocol::audio::OutputsResult =
        serde_json::from_value(c.request(protocol::audio::SERVICE, "outputs", Value::Null).await.unwrap())
            .unwrap();
    assert_eq!(outputs.current, None);
}

/// The output stops, as an unplugged device's does: audiod notices, opens it
/// again, and plays on from where it stopped. A paused output, which still
/// asks for frames, is left alone.
#[tokio::test]
async fn opens_a_stopped_output_again_and_plays_on() {
    let dir = TempDir::new("lost");
    let (c, unplug) = start_unpluggable(&dir.0, 1.0).await;
    let a = track(&c, &dir.0, "A", 30.0).await;

    call(&c, "play", json!({"tracks": [a]})).await.unwrap();
    until(&c, "playing", |s| s.position > 0.2).await;

    // Paused for longer than it takes to notice a stopped output: nothing changes.
    let held = call(&c, "pause", Value::Null).await.unwrap().position;
    tokio::time::sleep(Duration::from_millis(2600)).await;
    let s = status(&c).await;
    assert_eq!((s.state, s.position, s.error), (PlayState::Paused, held, None), "paused is not gone");
    call(&c, "resume", Value::Null).await.unwrap();
    until(&c, "playing on", |s| s.position > held + 0.2).await;

    // The output stops: the music stands still where it was...
    unplug.store(true, Ordering::Relaxed);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let stopped = status(&c).await.position;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(status(&c).await.position - stopped < 0.1, "nothing is heard while it's stopped");

    // ...until audiod opens it again and goes on from there.
    let s = until(&c, "playing again past where it stopped", |s| s.position > stopped + 0.2).await;
    assert_eq!(s.state, PlayState::Playing);
    assert_eq!(s.error, None, "the same output came back: a hiccup, not an error");
    assert!(
        s.position < stopped + 1.0,
        "it went on from where it stopped, not from where it would have been"
    );
}

/// What `sound`'s stream says next.
async fn sound_part(s: &mut bus_client::Stream) -> protocol::audio::SoundEvent {
    let part = tokio::time::timeout(Duration::from_secs(5), s.next())
        .await
        .expect("a part in 5 s")
        .expect("the stream is open")
        .expect("a part, not an error");
    serde_json::from_value(part).unwrap()
}

/// videod's test clip: 1 s of 64x32 H.264 with a 440 Hz AAC track.
fn clip() -> OwnedFd {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../videod/testdata/clip.mp4");
    OwnedFd::from(std::fs::File::open(path).unwrap())
}

#[tokio::test(flavor = "current_thread")]
async fn a_video_sound_plays_over_paused_music_and_tells_its_clock() {
    use protocol::audio::SoundEvent;
    let dir = TempDir::new("sound");
    let c = start(&dir.0, 1.0).await;
    let music = track(&c, &dir.0, "Song", 10.0).await;
    call(&c, "play", json!({"tracks": [music]})).await.unwrap();

    // A file with no sound in it, and no file, are refused.
    let text = dir.0.join("text");
    std::fs::write(&text, b"not a video").unwrap();
    let fd = OwnedFd::from(std::fs::File::open(&text).unwrap());
    let mut s =
        c.request_stream_with(protocol::audio::SERVICE, "sound", Value::Null, vec![fd]).await.unwrap();
    let e = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap().unwrap_err();
    assert_eq!(code_of(e), code::NO_SOUND);
    let mut s = c.request_stream_with(protocol::audio::SERVICE, "sound", Value::Null, vec![]).await.unwrap();
    assert_eq!(code_of(s.next().await.unwrap().unwrap_err()), "bad_request");

    // Opened paused at the start, with its length.
    let mut sound =
        c.request_stream_with(protocol::audio::SERVICE, "sound", Value::Null, vec![clip()]).await.unwrap();
    let SoundEvent::Opened { id, duration } = sound_part(&mut sound).await else { panic!("not opened") };
    let duration = duration.expect("MP4 says");
    assert!((1.0..1.1).contains(&duration), "{duration}");
    assert!(matches!(sound_part(&mut sound).await, SoundEvent::Clock { position: 0.0, playing: false, .. }));
    assert_eq!(status(&c).await.state, PlayState::Playing, "music goes on until the sound plays");

    // Played: the music pauses, and the clock runs from the start at real time.
    let set = json!({"id": id, "position": 0.0, "playing": true, "seq": 1});
    assert_eq!(c.request(protocol::audio::SERVICE, "sound_set", set).await.unwrap(), Value::Null);
    assert_eq!(status(&c).await.state, PlayState::Paused);
    let (position, at) = loop {
        match sound_part(&mut sound).await {
            SoundEvent::Clock { position, at, playing: true, seq } => {
                assert_eq!(seq, 1, "after the set");
                break (position, at);
            }
            SoundEvent::Clock { .. } => {}
            other => panic!("{other:?}"),
        }
    };
    assert!(position < 0.2, "from the start: {position}");
    let now = protocol::audio::monotonic_ns();
    assert!(at.abs_diff(now) < 500_000_000, "heard about now");

    // To its end, held there; clocks that went on for ever would loop here for
    // ever, as they did when the end was never heard (#256).
    let began = std::time::Instant::now();
    loop {
        assert!(began.elapsed() < Duration::from_secs(10), "never ended");
        match sound_part(&mut sound).await {
            SoundEvent::Ended => break,
            SoundEvent::Clock { position, playing: false, .. } => {
                assert!((position - duration).abs() < 0.05, "held at the end: {position}");
            }
            SoundEvent::Clock { .. } => {}
            other => panic!("{other:?}"),
        }
    }

    // Another sound replaces it, and a stale id is refused.
    let mut again =
        c.request_stream_with(protocol::audio::SERVICE, "sound", Value::Null, vec![clip()]).await.unwrap();
    assert!(matches!(sound_part(&mut again).await, SoundEvent::Opened { .. }));
    let e = tokio::time::timeout(Duration::from_secs(5), sound.next()).await.unwrap().unwrap().unwrap_err();
    assert_eq!(code_of(e), code::REPLACED);
    let set = json!({"id": id, "position": 0.0, "playing": true});
    let e = c.request(protocol::audio::SERVICE, "sound_set", set).await.unwrap_err();
    assert_eq!(code_of(e), code::NOT_FOUND);
}

#[tokio::test(flavor = "current_thread")]
async fn chimes_over_whatever_plays_without_touching_the_queue() {
    let dir = TempDir::new("chime");
    let c = start(&dir.0, 1.0).await;
    let s = call(&c, "chime", Value::Null).await.unwrap();
    assert_eq!(s.state, PlayState::Stopped, "the chime isn't music");
    assert!(s.queue.is_empty());
    // Twice at once: the second waits its turn in the ring, as far as it has room.
    call(&c, "chime", Value::Null).await.unwrap();
}

/// Apps' own sound: read as it's heard, so many at once, and ended when the output is.
#[tokio::test]
async fn apps_play_their_own_sound() {
    let dir = TempDir::new("samples");
    let (c, unplug) = start_unpluggable(&dir.0, 1.0).await;
    let open = async || {
        let (read, write) = std::io::pipe().unwrap();
        let mut s = c
            .request_stream_with(protocol::audio::SERVICE, "samples", Value::Null, vec![read.into()])
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap();
        (s, write, first)
    };
    let mut playing = Vec::new();
    for _ in 0..protocol::audio::MAX_SAMPLES {
        let (s, write, first) = open().await;
        let rate = first.unwrap()["rate"].as_u64().unwrap() as usize;
        playing.push((s, write, rate));
    }
    assert_eq!(code_of(open().await.2.unwrap_err()), code::TOO_MANY);

    // Half a second takes about that long to be taken, less what waits on the way.
    let (_, write, rate) = &playing[0];
    let (mut write, bytes) = (write.try_clone().unwrap(), vec![0; rate * 8 / 2]);
    let began = std::time::Instant::now();
    tokio::task::spawn_blocking(move || write.write_all(&bytes).unwrap()).await.unwrap();
    let took = began.elapsed();
    assert!(took > Duration::from_millis(150) && took < Duration::from_secs(3), "{took:?}");

    // One ending makes room for another.
    drop(playing.pop());
    let mut room = open().await;
    for _ in 0..100 {
        if room.2.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
        room = open().await;
    }
    assert!(room.2.is_ok(), "{:?}", room.2);

    // The output goes: the streams end, to be opened again.
    unplug.store(true, Ordering::Relaxed);
    let (s, ..) = &mut playing[0];
    let e = tokio::time::timeout(Duration::from_secs(10), s.next()).await.unwrap().unwrap().unwrap_err();
    assert_eq!(code_of(e), code::OUTPUT_CHANGED);
}

/// The microphone (a tone here): one at a time, said in the status, and let go when the caller is done.
#[tokio::test]
async fn records_for_one_caller_at_a_time() {
    let dir = TempDir::new("record");
    let c = start(&dir.0, 1.0).await;
    let record = async |params: Value| {
        let (read, write) = std::io::pipe().unwrap();
        let mut s = c
            .request_stream_with(protocol::audio::SERVICE, "record", params, vec![write.into()])
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap();
        (s, read, first)
    };
    assert_eq!(status(&c).await.recording, None);
    let (s, mut read, first) = record(Value::Null).await;
    assert_eq!(first.unwrap(), json!({"rate": 16_000, "input": "USB Headset"}));
    let heard = tokio::task::spawn_blocking(move || {
        let mut bytes = vec![0; 4 * 4000];
        std::io::Read::read_exact(&mut read, &mut bytes).unwrap();
        (read, bytes)
    });
    let (read, bytes) = tokio::time::timeout(Duration::from_secs(5), heard).await.unwrap().unwrap();
    assert!(bytes.as_chunks::<4>().0.iter().any(|b| f32::from_le_bytes(*b) > 0.4));
    until(&c, "the status says who records", |s| s.recording.as_deref() == Some("tool")).await;
    assert_eq!(code_of(record(Value::Null).await.2.unwrap_err()), code::BUSY);

    // Cancelled: the microphone is free again.
    drop(s);
    drop(read);
    until(&c, "it stops", |s| s.recording.is_none()).await;
    let (mut s, read, first) = record(json!({"rate": 48_000})).await;
    assert_eq!(first.unwrap()["rate"], 48_000);
    // The reader going ends the stream too.
    drop(read);
    assert!(tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().is_none_or(|r| r.is_ok()));
    until(&c, "it stops", |s| s.recording.is_none()).await;

    let e = record(json!({"rate": 1})).await.2.unwrap_err();
    assert_eq!(code_of(e), protocol::bus::code::BAD_REQUEST);
}

/// A recording of the screen hears what's playing, on through a change of output.
#[tokio::test]
async fn whats_playing_can_be_tapped() {
    use protocol::audio::TapBlock;
    let dir = TempDir::new("tap");
    let (c, unplug) = start_unpluggable(&dir.0, 1.0).await;
    let tap = async |c: &Client| {
        let (read, write) = std::io::pipe().unwrap();
        let mut s = c
            .request_stream_with(protocol::audio::SERVICE, "tap", Value::Null, vec![write.into()])
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap();
        (s, read, first)
    };
    let block = async |mut read: std::io::PipeReader| {
        let next = tokio::task::spawn_blocking(move || (TapBlock::read(&mut read).unwrap().unwrap(), read));
        tokio::time::timeout(Duration::from_secs(10), next).await.unwrap().unwrap()
    };
    let (mut old, read, first) = tap(&c).await;
    assert_eq!(first.unwrap(), json!({"rate": 48_000}));
    let (silence, _read) = block(read).await;
    assert!(silence.samples.iter().all(|&s| s == 0.0));

    // A newer one takes over.
    let (mut s, mut read, first) = tap(&c).await;
    first.unwrap();
    let e = tokio::time::timeout(Duration::from_secs(5), old.next()).await.unwrap().unwrap().unwrap_err();
    assert_eq!(code_of(e), code::REPLACED);

    unplug.store(true, Ordering::Relaxed);
    let (samples, write) = std::io::pipe().unwrap();
    // Sound an app makes once audiod has another output.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let _playing = c
        .request_stream_with(protocol::audio::SERVICE, "samples", Value::Null, vec![samples.into()])
        .await
        .unwrap();
    let half: Vec<u8> = std::iter::repeat_n(0.5f32.to_le_bytes(), 8000).flatten().collect();
    let mut write = write;
    write.write_all(&half).unwrap();
    let heard = loop {
        let (b, r) = block(read).await;
        read = r;
        if b.samples.contains(&0.5) {
            break b;
        }
    };
    let now = protocol::audio::monotonic_ns();
    assert!(now.abs_diff(heard.at) < 2_000_000_000, "{} at {now}", heard.at);

    drop(read);
    let end = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap();
    assert!(end.is_none_or(|r| r.is_ok()));
}

/// Apps can't tap what others play.
#[tokio::test]
async fn apps_cant_tap_whats_playing() {
    let dir = TempDir::new("tap-app");
    let bus = busd::testing::TestBus::start(&dir.0.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let audio = bus.system().await;
    audio.claim(protocol::audio::SERVICE).await.unwrap();
    let config = audiod::Config { silent: true, ..audiod::Config::default() };
    tokio::spawn(audiod::serve(audio, audiod::Engine::start(&config)));
    let (_read, write) = std::io::pipe().unwrap();
    let app = bus.app("org.example.listener").await;
    let mut s = app
        .request_stream_with(protocol::audio::SERVICE, "tap", Value::Null, vec![write.into()])
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap();
    assert_eq!(code_of(first.unwrap_err()), protocol::bus::code::PERMISSION_DENIED);
}

/// An app needs the `microphone` grant to listen, and stops hearing as soon as it's taken back.
#[tokio::test]
async fn apps_need_a_grant_to_record() {
    const APP: &str = "org.example.recorder";
    let dir = TempDir::new("record-grant");
    let bus = busd::testing::TestBus::start(&dir.0.join("bus.sock"), Box::new(busd::AllowAll)).await;
    // A stand-in permd, which has granted nothing yet, and publishes the grants below.
    let perm = bus.system().await;
    perm.claim(protocol::perm::SERVICE).await.unwrap();
    let (mut requests, answers) = (perm.take_requests().unwrap(), perm.clone());
    tokio::spawn(async move {
        while let Some(bus_client::Incoming::Request { id, .. }) = requests.next().await {
            answers.respond(id, Ok(json!({"version": 0, "grants": []}))).await.unwrap();
        }
    });
    let audio = bus.system().await;
    audio.claim(protocol::audio::SERVICE).await.unwrap();
    let config = audiod::Config { silent: true, tone_input: true, ..audiod::Config::default() };
    tokio::spawn(audiod::serve(audio, audiod::Engine::start(&config)));

    let app = bus.app(APP).await;
    // A service recording for the app, as speechd does.
    let speech = bus.system().await;
    speech.claim(protocol::speech::SERVICE).await.unwrap();
    let record_by = async |by: &Client, params: Value| {
        let (read, write) = std::io::pipe().unwrap();
        let mut s = by
            .request_stream_with(protocol::audio::SERVICE, "record", params, vec![write.into()])
            .await
            .unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap();
        (s, read, first)
    };
    let denied = protocol::bus::code::PERMISSION_DENIED;
    let record = async || record_by(&app, Value::Null).await;
    assert_eq!(code_of(record().await.2.unwrap_err()), denied);
    assert_eq!(code_of(record_by(&speech, json!({"for_app": APP})).await.2.unwrap_err()), denied);

    let grants = |version: i64, grants: Value| json!({"version": version, "grants": grants});
    let one = json!([{"id": 1, "app": APP, "capability": "microphone", "granted": 0, "by": "t"}]);
    let mut version = 0;
    let (s, read) = loop {
        // Published again until audiod has subscribed and heard it.
        version += 1;
        assert!(version < 250, "the grant is heard");
        perm.publish(protocol::perm::GRANTS_TOPIC, grants(version, one.clone())).await.unwrap();
        let (s, read, first) = record().await;
        if first.is_ok() {
            break (s, read);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(status(&app).await.recording.as_deref(), Some(APP));
    drop((s, read));
    until(&app, "it stops", |s| s.recording.is_none()).await;
    // An app can't record as another.
    let (s, read, first) = record_by(&app, json!({"for_app": "org.example.other"})).await;
    first.unwrap();
    assert_eq!(status(&app).await.recording.as_deref(), Some(APP));
    drop((s, read));
    until(&app, "it stops", |s| s.recording.is_none()).await;

    // For the app, the service's recording is the app's: shown as its, and ended
    // with its grant.
    let (mut s, _read, first) = record_by(&speech, json!({"for_app": APP})).await;
    first.unwrap();
    assert_eq!(status(&app).await.recording.as_deref(), Some(APP));
    perm.publish(protocol::perm::GRANTS_TOPIC, grants(version + 1, json!([]))).await.unwrap();
    let e = tokio::time::timeout(Duration::from_secs(5), s.next()).await.unwrap().unwrap().unwrap_err();
    assert_eq!(code_of(e), denied);
    assert_eq!(status(&app).await.recording, None);
}
