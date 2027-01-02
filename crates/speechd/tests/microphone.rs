//! Listening to the microphone over a real bus, with the real audiod recording
//! its test tone, and a pretend recognizer.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use speechd::listen::{FakeListener, RECOGNIZERS};
use speechd::{AudiodPlayer, Speechd, synth};

#[test]
fn a_stop_closes_the_microphone_and_brings_the_last_words() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let listening = tokio::task::LocalSet::new();
    rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(20), listening.run_until(listen_and_stop()))
            .await
            .expect("it ends");
    });
}

async fn listen_and_stop() {
    let dir = std::env::temp_dir().join(format!("speechd-microphone-bus-{}", std::process::id()));
    let voices = dir.join("voices");
    for f in RECOGNIZERS[0].files(&voices) {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, b"").unwrap();
    }
    let bus = busd::testing::TestBus::start(&dir.join("bus.sock"), Box::new(busd::AllowAll)).await;
    let audio = bus.system().await;
    audio.claim(protocol::audio::SERVICE).await.unwrap();
    let config = audiod::Config { silent: true, tone_input: true, ..audiod::Config::default() };
    tokio::spawn(audiod::serve(audio, audiod::Engine::start(&config)));
    let speech = bus.system().await;
    speech.claim(protocol::speech::SERVICE).await.unwrap();
    let s = Speechd::new(
        voices,
        Arc::new(synth::Fake::new(dir.join("none.wav"), Duration::ZERO)),
        Arc::new(FakeListener::new("heard it", Duration::from_millis(20))),
        AudiodPlayer { bus: speech.clone() },
    );
    tokio::task::spawn_local(speechd::serve(speech, s));

    let c = bus.system().await;
    let recording = async || c.request("audio", "status", Value::Null).await.unwrap()["recording"].clone();
    let params = json!({"recognizer": RECOGNIZERS[0].id, "source": {"kind": "microphone"}});
    let mut listening = c.request_stream("speech", "listen", params).await.unwrap();
    loop {
        let part = listening.next().await.expect("it goes on").unwrap();
        if part["state"] == "heard" {
            assert_eq!(part["text"], "heard it");
            break;
        }
    }
    assert_eq!(recording().await, "speech");
    c.request("speech", "stop", Value::Null).await.unwrap();
    while let Some(part) = listening.next().await {
        part.expect("no error");
    }
    assert_eq!(listening.result().expect("an answer")["text"], "heard it");
    // audiod closes it as the stream's cancel comes, which may be just after.
    while !recording().await.is_null() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
