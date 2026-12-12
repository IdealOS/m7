use super::*;
use protocol::synth::{Envelope, FilterType, Node, Sound, Wave};
use serde_json::json;
use web_audio_api::context::{BaseAudioContext, OfflineAudioContext};

const RATE: f32 = 48_000.0;

fn tone(gain: Node, length: f64) -> Sound {
    Sound {
        nodes: vec![Node::Oscillator { wave: Wave::Sine, frequency: 1_000.0, detune: 0.0 }, gain],
        length,
    }
}

/// `sound` rendered offline from 0, for `secs`: the left channel.
fn render(sound: &Sound, secs: f64) -> Vec<f32> {
    let mut ctx = OfflineAudioContext::new(2, (RATE as f64 * secs) as usize, RATE);
    let _built = graph::build(&ctx, sound, &ctx.destination(), 0, 0.0);
    ctx.start_rendering_sync().get_channel_data(0).to_vec()
}

/// The loudest sample in `[from, to)` seconds.
fn peak(samples: &[f32], from: f64, to: f64) -> f32 {
    let i = |t: f64| ((t * RATE as f64) as usize).min(samples.len());
    samples[i(from)..i(to)].iter().fold(0.0, |m, s| m.max(s.abs()))
}

#[test]
fn envelope_has_its_shape() {
    let e = Envelope { attack: 0.05, decay: 0.05, sustain: 0.5, release: 0.1 };
    let s = tone(Node::Gain { gain: 0.8, envelope: Some(e) }, 0.3);
    let out = render(&s, 0.5);
    // Rising through the attack.
    assert!(peak(&out, 0.0, 0.01) < 0.2, "starts quiet");
    // At its peak where the attack ends, and down to the sustain after the decay.
    assert!((peak(&out, 0.045, 0.055) - 0.8).abs() < 0.05, "peak {}", peak(&out, 0.045, 0.055));
    assert!((peak(&out, 0.15, 0.3) - 0.4).abs() < 0.02, "sustain {}", peak(&out, 0.15, 0.3));
    // Halfway through the release, and silent after it.
    assert!((peak(&out, 0.348, 0.352) - 0.2).abs() < 0.03, "release {}", peak(&out, 0.348, 0.352));
    assert_eq!(peak(&out, 0.41, 0.5), 0.0, "silent after the release");
}

#[test]
fn a_plain_gain_holds_for_the_length() {
    let s = tone(Node::Gain { gain: 0.5, envelope: None }, 0.2);
    let out = render(&s, 0.4);
    assert!((peak(&out, 0.0, 0.2) - 0.5).abs() < 0.01);
    assert_eq!(peak(&out, 0.21, 0.4), 0.0);
}

#[test]
fn a_lowpass_takes_off_a_high_tone() {
    let open = render(&tone(Node::Gain { gain: 1.0, envelope: None }, 0.3), 0.3);
    let mut s = tone(Node::Filter { kind: FilterType::Lowpass, frequency: 100.0, q: 1.0, gain: 0.0 }, 0.3);
    s.nodes.push(Node::Gain { gain: 1.0, envelope: None });
    let low = render(&s, 0.3);
    assert!(peak(&low, 0.1, 0.3) < 0.05 * peak(&open, 0.1, 0.3), "lowpass {}", peak(&low, 0.1, 0.3));
}

#[test]
fn stopping_releases_early() {
    let e = Envelope { attack: 0.01, decay: 0.0, sustain: 1.0, release: 0.05 };
    let s = tone(Node::Gain { gain: 1.0, envelope: Some(e) }, 5.0);
    let mut ctx = OfflineAudioContext::new(2, (RATE * 0.5) as usize, RATE);
    let mut built = graph::build(&ctx, &s, &ctx.destination(), 0, 0.0);
    assert!((built.end - 5.05).abs() < 1e-9);
    // Offline, the stop is scheduled ahead: release from 0.2 s.
    assert!((built.stop(0.2) - 0.25).abs() < 1e-9);
    let out = ctx.start_rendering_sync().get_channel_data(0).to_vec();
    assert!(peak(&out, 0.1, 0.2) > 0.9);
    assert_eq!(peak(&out, 0.26, 0.5), 0.0);
}

fn beep() -> Value {
    json!({"sound": {"nodes": [
        {"node": "oscillator", "type": "square", "frequency": 440},
        {"node": "gain", "gain": 0.2, "envelope": {"attack": 0.01, "decay": 0.05, "sustain": 0.5, "release": 0.1}}
    ], "length": 0.2}})
}

#[test]
fn play_and_stop() {
    let mut s = Synthd::new();
    let e = s.handle(method::PLAY, beep()).unwrap_err();
    assert_eq!(e.code, code::NO_OUTPUT, "no engine before audiod says its rate");
    s.set_rate(48_000);
    let r: PlayResult = serde_json::from_value(s.handle(method::PLAY, beep()).unwrap()).unwrap();
    assert!((r.duration - 0.3).abs() < 1e-9);
    assert!(s.engine().is_some(), "started for the first sound");
    assert_eq!(s.handle(method::STOP, json!({"id": r.id})).unwrap(), Value::Null);
    let e = s.handle(method::STOP, json!({"id": "nope"})).unwrap_err();
    assert_eq!(e.code, code::NOT_FOUND);
    let e = s.handle(method::PLAY, json!({"sound": {"nodes": [], "length": 1}})).unwrap_err();
    assert_eq!(e.code, protocol::bus::code::BAD_REQUEST);
    let e = s.handle("sing", Value::Null).unwrap_err();
    assert_eq!(e.code, protocol::bus::code::BAD_REQUEST);
}

#[test]
fn limits_sounds_playing() {
    let mut s = Synthd::new();
    s.set_rate(48_000);
    let long = json!({"sound": {"nodes": [{"node": "oscillator", "frequency": 220}], "length": 10}});
    for _ in 0..MAX_PLAYING {
        s.handle(method::PLAY, long.clone()).unwrap();
    }
    let e = s.handle(method::PLAY, long).unwrap_err();
    assert_eq!(e.code, code::TOO_MANY);
}

#[test]
fn renders_only_while_sounds_play() {
    let mut s = Synthd::new();
    s.set_rate(48_000);
    assert!(s.engine().is_none(), "no engine until something plays");
    s.handle(method::PLAY, beep()).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    s.tick();
    let stats = &s.engine().expect("still there just after").stats;
    let sent = stats.sent.load(std::sync::atomic::Ordering::Relaxed);
    // About 0.3 s of sound is ~112 blocks of 128 frames, and silence isn't
    // sent. Fewer when tests running beside it starve the render thread.
    let blocks = stats.blocks.load(std::sync::atomic::Ordering::Relaxed);
    assert!((20..=140).contains(&sent), "sent {sent} of {blocks} blocks");
    // Let go of once idle, and started again for the next sound.
    // (Waiting on the context's clock, which lags on a busy machine.)
    let deadline = std::time::Instant::now() + engine::IDLE + Duration::from_secs(5);
    while s.engine().is_some() && std::time::Instant::now() < deadline {
        s.tick();
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(s.engine().is_none(), "let go of when idle");
    let r: PlayResult = serde_json::from_value(s.handle(method::PLAY, beep()).unwrap()).unwrap();
    assert!(s.engine().is_some());
    assert_eq!(r.id, "2", "ids go on across engines");
}

#[test]
fn level_follows_the_envelope() {
    let e = Envelope { attack: 0.1, decay: 0.1, sustain: 0.5, release: 0.2 };
    let at = |t| graph::level(&e, 1.0, t, 1.0);
    assert_eq!(at(-1.0), 0.0);
    assert!((at(0.05) - 0.5).abs() < 1e-6);
    assert!((at(0.1) - 1.0).abs() < 1e-6);
    assert!((at(0.15) - 0.75).abs() < 1e-6);
    assert!((at(0.5) - 0.5).abs() < 1e-6);
    assert!((at(1.1) - 0.25).abs() < 1e-6);
    assert_eq!(at(1.3), 0.0);
}

#[test]
fn plays_by_name_and_melodies() {
    let mut s = Synthd::new();
    s.set_rate(48_000);
    let r: PlayResult =
        serde_json::from_value(s.handle(method::PLAY, json!({"name": "success"})).unwrap()).unwrap();
    assert!(r.duration > 0.3 && r.duration < 1.0, "{}", r.duration);
    let e = s.handle(method::PLAY, json!({"name": "nope"})).unwrap_err();
    assert_eq!(e.code, code::NOT_FOUND);
    let e =
        s.handle(method::PLAY, json!({"name": "success", "sound": {"nodes": [], "length": 1}})).unwrap_err();
    assert_eq!(e.code, protocol::bus::code::BAD_REQUEST);
    let e = s.handle(method::PLAY, json!({})).unwrap_err();
    assert_eq!(e.code, protocol::bus::code::BAD_REQUEST);
    let e = s
        .handle(
            method::PLAY,
            json!({"melody": {"voice": [{"node": "oscillator", "frequency": 1}],
        "notes": [{"note": "Q4", "start": 0, "length": 0.1}]}}),
        )
        .unwrap_err();
    assert!(e.message.contains("Q4"), "{}", e.message);
}

#[test]
fn melody_notes_are_built_just_in_time() {
    let mut s = Synthd::new();
    s.set_rate(48_000);
    let melody = json!({"melody": {
    "voice": [{"node": "oscillator", "frequency": 1}, {"node": "gain", "gain": 0.2}],
    "notes": [
        {"note": "C5", "start": 0, "length": 0.05},
        {"note": "E5", "start": 0.1, "length": 0.05},
        {"note": "G5", "start": 1.0, "length": 0.05},
        {"note": "C6", "start": 1.6, "length": 0.05}
    ]}});
    let r: PlayResult = serde_json::from_value(s.handle(method::PLAY, melody).unwrap()).unwrap();
    assert!((r.duration - 1.65).abs() < 1e-9);
    assert_eq!(s.engine().unwrap().waiting(&r.id), Some(2), "only those within the horizon are built");
    // On the context's clock, which lags on a busy machine.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while s.engine().unwrap().waiting(&r.id) != Some(0) && std::time::Instant::now() < deadline {
        s.tick();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(s.engine().unwrap().waiting(&r.id), Some(0), "built as their time comes");
    // Stopping drops what's left to build, and it ends.
    let r: PlayResult =
        serde_json::from_value(s.handle(method::PLAY, json!({"name": "alarm"})).unwrap()).unwrap();
    assert!(s.engine().unwrap().waiting(&r.id).unwrap() > 0);
    s.handle(method::STOP, json!({"id": r.id})).unwrap();
    assert_eq!(s.engine().unwrap().waiting(&r.id), Some(0));
}

/// What the engine writes for `params` played on its own, as frames of four,
/// read from a real pipe for up to `secs`.
fn written(params: serde_json::Value, secs: f64) -> Vec<[f32; 4]> {
    use std::io::Read;
    let (read, write) = pipe().unwrap();
    let mut s = Synthd::new();
    s.set_rate(48_000);
    *s.sink().lock().unwrap() = Some(write);
    s.handle(method::PLAY, params).unwrap();
    let mut file = std::fs::File::from(read);
    // SAFETY: a valid descriptor this test owns.
    unsafe { libc::fcntl(std::os::fd::AsRawFd::as_raw_fd(&file), libc::F_SETFL, libc::O_NONBLOCK) };
    let mut bytes = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs_f64(secs);
    let mut buf = [0u8; 65_536];
    while std::time::Instant::now() < deadline {
        match file.read(&mut buf) {
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    let samples: Vec<f32> = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
    samples.as_chunks::<4>().0.to_vec()
}

#[test]
fn alarms_and_effects_go_out_side_by_side() {
    let loud = |frames: &[[f32; 4]], ch: usize| frames.iter().any(|f| f[ch].abs() > 0.01);
    let beep = json!({"nodes": [{"node": "oscillator", "frequency": 440}, {"node": "gain", "gain": 0.5}], "length": 0.1});
    let effect = written(json!({ "sound": beep }), 0.4);
    assert!(!effect.is_empty(), "something was written");
    assert!(loud(&effect, 0) && loud(&effect, 1), "the effect in the first pair");
    assert!(!loud(&effect, 2) && !loud(&effect, 3), "no alarm");
    let alarm = written(json!({ "sound": beep, "alarm": true }), 0.4);
    assert!(loud(&alarm, 2) && loud(&alarm, 3), "the alarm in the second pair");
    assert!(!loud(&alarm, 0) && !loud(&alarm, 1), "no effect");
    // The alarm starter is an alarm by itself.
    let starter = written(json!({ "name": "alarm" }), 0.4);
    assert!(loud(&starter, 2) && !loud(&starter, 0));
}
