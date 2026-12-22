//! The Heart voice, spoken by the real engine in its sandbox, with no voices installed.

use std::path::Path;
use std::sync::atomic::AtomicBool;

use speechd::synth::{Runtime, Synth};
use speechd::voices;

#[test]
fn heart_speaks_from_the_sandbox_with_nothing_installed() {
    let scratch = std::env::temp_dir().join(format!("speechd-heart-{}", std::process::id()));
    let speechd = Path::new(env!("CARGO_BIN_EXE_speechd"));
    let runtime = Runtime::running(speechd, "/nowhere/voices".into(), scratch.clone(), true);
    let heart = voices::find("heart").unwrap();
    assert!(heart.installed(runtime.voices()));
    let stop = AtomicBool::new(false);
    for text in ["Good afternoon. You have three new messages.", "And now, without loading it again."] {
        let made = runtime.make(heart, text, &stop).unwrap();
        assert!((1.0..6.0).contains(&made.audio), "{} s of {text:?}", made.audio);
    }
    std::fs::remove_dir_all(&scratch).unwrap();
}
