//! synthd and audiod on a real broker, audiod playing silently: synthd opens
//! its stream to audiod, plays a sound through it, and audiod keeps up; and
//! with dbd too, plays saved sounds by name.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bus_client::{CallError, Client};
use protocol::synth::{PlayResult, SERVICE, code};
use serde_json::{Value, json};
use synthd::Synthd;
use tokio::net::UnixListener;

/// One real-time test at a time: two audiods and synthds side by side starve
/// each other's render threads on a busy machine, and blocks drop.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

async fn play(c: &Client, sound: Value) -> Result<PlayResult, CallError> {
    let v = c.request(SERVICE, "play", json!({ "sound": sound })).await?;
    Ok(serde_json::from_value(v).unwrap())
}

#[test]
fn plays_through_audiod() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let dir = std::env::temp_dir().join(format!("synthd-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));

        let synth_bus = Client::connect(&socket).await.unwrap();
        synth_bus.claim(SERVICE).await.unwrap();
        let synthd = Rc::new(RefCell::new(Synthd::new()));
        tokio::task::spawn_local(synthd::serve(synth_bus, synthd.clone()));
        let c = Client::connect(&socket).await.unwrap();

        // No audiod yet: nothing to play through.
        let sound = json!({"nodes": [
            {"node": "oscillator", "type": "triangle", "frequency": 330},
            {"node": "gain", "gain": 0.3, "envelope": {"attack": 0.01, "decay": 0.1, "sustain": 0.7, "release": 0.2}}
        ], "length": 0.8});
        match play(&c, sound.clone()).await {
            Err(CallError::Bus(e)) => assert_eq!(e.code, code::NO_OUTPUT),
            other => panic!("expected no_output, got {other:?}"),
        }

        let audio_bus = Client::connect(&socket).await.unwrap();
        audio_bus.claim(protocol::audio::SERVICE).await.unwrap();
        let config = audiod::Config { silent: true, ..audiod::Config::default() };
        tokio::spawn(audiod::serve(audio_bus, audiod::Engine::start(&config)));

        // synthd finds audiod within its retry.
        let mut played = None;
        for _ in 0..60 {
            match play(&c, sound.clone()).await {
                Ok(r) => {
                    played = Some(r);
                    break;
                }
                Err(CallError::Bus(e)) if e.code == code::NO_OUTPUT => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                Err(e) => panic!("{e:?}"),
            }
        }
        let r = played.expect("synthd linked to audiod");
        assert!((r.duration - 1.0).abs() < 1e-9);
        tokio::time::sleep(Duration::from_millis(1300)).await;

        let (sent, dropped) = {
            let s = synthd.borrow();
            let stats = &s.engine().unwrap().stats;
            (stats.sent.load(Ordering::Relaxed), stats.dropped.load(Ordering::Relaxed))
        };
        // A second of sound is ~375 blocks of 128 frames, far more than the
        // pipe holds: few dropped means audiod read it as it played. On a busy
        // machine the render thread is starved and catches up in a burst,
        // which drops some (none when it isn't loaded).
        assert!(sent > 150, "sent {sent}");
        assert!(dropped * 4 < sent, "audiod fell behind: {dropped} dropped, {sent} sent");

        // With no db on the bus, a name still finds a starter sound.
        let v = c.request(SERVICE, "play", json!({"name": "click"})).await.unwrap();
        assert!(v["duration"].as_f64().unwrap() < 0.1);

        match c.request(SERVICE, "stop", json!({"id": r.id})).await {
            Err(CallError::Bus(e)) => assert_eq!(e.code, code::NOT_FOUND, "it has ended"),
            other => panic!("expected not_found, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    });
}

/// #1806: with nothing playing synthd's timer is off, so an idle synthd never
/// wakes; it runs while a sound plays, lets the engine go, and stops again.
#[test]
fn ticks_only_while_something_plays() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let dir = std::env::temp_dir().join(format!("synthd-idle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let audio_bus = Client::connect(&socket).await.unwrap();
        audio_bus.claim(protocol::audio::SERVICE).await.unwrap();
        let config = audiod::Config { silent: true, ..audiod::Config::default() };
        tokio::spawn(audiod::serve(audio_bus, audiod::Engine::start(&config)));
        let synth_bus = Client::connect(&socket).await.unwrap();
        synth_bus.claim(SERVICE).await.unwrap();
        let synthd = Rc::new(RefCell::new(Synthd::new()));
        tokio::task::spawn_local(synthd::serve(synth_bus, synthd.clone()));
        let c = Client::connect(&socket).await.unwrap();

        // Linked to audiod and idle for several ticks' time: not one tick.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(synthd.borrow().ticks(), 0, "an idle synthd does not tick");

        // A sound by name starts off the request loop, which must wake for it.
        let v = c.request(SERVICE, "play", json!({"name": "click"})).await.unwrap();
        assert!(v["duration"].as_f64().unwrap() < 0.1);
        let deadline = std::time::Instant::now() + synthd::engine::IDLE + Duration::from_secs(5);
        while synthd.borrow().engine().is_some() && std::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(synthd.borrow().engine().is_none(), "the engine is let go of once idle");
        let ticked = synthd.borrow().ticks();
        assert!(ticked > 0, "it ticked while the sound played");

        // And with the engine gone it is quiet again.
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert_eq!(synthd.borrow().ticks(), ticked, "no ticks once idle again");
        let _ = std::fs::remove_dir_all(&dir);
    });
}

#[test]
fn plays_saved_sounds_by_name() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let local = tokio::task::LocalSet::new();
    local.block_on(&runtime, async {
        let dir = std::env::temp_dir().join(format!("synthd-names-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join("bus.sock");
        tokio::spawn(busd::serve(UnixListener::bind(&socket).unwrap(), Box::new(busd::AllowAll), None));
        let path = dir.join("moxon.db");
        let db_bus = Client::connect(&socket).await.unwrap();
        db_bus.claim(protocol::db::SERVICE).await.unwrap();
        tokio::spawn(dbd::serve(db_bus, db::Store::open(&path).unwrap(), dbd::Config::beside(&path)));
        let audio_bus = Client::connect(&socket).await.unwrap();
        audio_bus.claim(protocol::audio::SERVICE).await.unwrap();
        let config = audiod::Config { silent: true, ..audiod::Config::default() };
        tokio::spawn(audiod::serve(audio_bus, audiod::Engine::start(&config)));
        let synth_bus = Client::connect(&socket).await.unwrap();
        synth_bus.claim(SERVICE).await.unwrap();
        tokio::task::spawn_local(synthd::serve(synth_bus, Rc::new(RefCell::new(Synthd::new()))));
        let c = Client::connect(&socket).await.unwrap();

        let save = |data: Value| {
            let c = &c;
            async move { c.request(protocol::db::SERVICE, "create", json!({"type": "Sound", "data": data})).await.unwrap() }
        };
        // A saved "success", held two seconds: it wins over the starter.
        save(json!({"name": "success", "sound": {"nodes": [{"node": "oscillator", "frequency": 440}], "length": 2}}))
            .await;
        save(json!({"name": "custom", "melody": {
            "voice": [{"node": "oscillator", "type": "square", "frequency": 1}],
            "notes": [{"note": "A4", "start": 0, "length": 0.1}, {"note": "A5", "start": 0.2, "length": 0.1}]}}))
        .await;
        save(json!({"name": "broken", "sound": {"nodes": [], "length": 1}})).await;

        let by_name = |name: &'static str| {
            let c = &c;
            async move { c.request(SERVICE, "play", json!({ "name": name })).await }
        };
        // synthd finds audiod within its retry.
        let mut first = None;
        for _ in 0..60 {
            match by_name("success").await {
                Err(CallError::Bus(e)) if e.code == code::NO_OUTPUT => {
                    tokio::time::sleep(Duration::from_millis(50)).await
                }
                other => {
                    first = Some(other);
                    break;
                }
            }
        }
        let duration = |r: Result<Value, CallError>| r.unwrap()["duration"].as_f64().unwrap();
        assert_eq!(duration(first.expect("linked")), 2.0, "the saved sound, not the starter");
        assert!((duration(by_name("custom").await) - 0.3).abs() < 1e-6, "a saved melody");
        assert!(duration(by_name("notification").await) > 0.1, "a starter, with no document");
        match by_name("nope").await {
            Err(CallError::Bus(e)) => assert_eq!(e.code, code::NOT_FOUND),
            other => panic!("expected not_found, got {other:?}"),
        }
        match by_name("broken").await {
            Err(CallError::Bus(e)) => {
                assert_eq!(e.code, protocol::bus::code::BAD_REQUEST);
                assert!(e.message.contains("broken"), "{}", e.message);
            }
            other => panic!("expected bad_request, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    });
}
