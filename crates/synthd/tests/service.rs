//! synthd and audiod on a real broker, audiod playing silently: synthd opens
//! its stream to audiod, plays a sound through it, and audiod keeps up.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bus_client::{CallError, Client};
use protocol::synth::{PlayResult, SERVICE, code};
use serde_json::{Value, json};
use synthd::Synthd;
use tokio::net::UnixListener;

async fn play(c: &Client, sound: Value) -> Result<PlayResult, CallError> {
    let v = c.request(SERVICE, "play", json!({ "sound": sound })).await?;
    Ok(serde_json::from_value(v).unwrap())
}

#[test]
fn plays_through_audiod() {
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

        match c.request(SERVICE, "stop", json!({"id": r.id})).await {
            Err(CallError::Bus(e)) => assert_eq!(e.code, code::NOT_FOUND, "it has ended"),
            other => panic!("expected not_found, got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    });
}
