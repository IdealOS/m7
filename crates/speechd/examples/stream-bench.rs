//! `cargo run --release -p speechd --example stream-bench [VOICES] [VOICE]`: say
//! a paragraph with the real engine, whole and streamed, first with the voice not
//! loaded and then with it loaded, and print how soon each was heard and how long
//! it paused between pieces. Nothing is played: the player waits as long as each
//! WAV lasts, as audiod would. VOICES defaults to the `make mac` directory. As
//! root (on a device) the engine is sandboxed, as speechd's is.

use std::cell::RefCell;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use speechd::synth::{Runtime, Synth};
use speechd::{Microphone, NoParts, Player, Speechd};

const TEXT: &str = "Good afternoon. You have three new messages, and your backup finished at two fifteen. \
    The weather today is sunny with a high of sixty two degrees, and a light wind from the west. \
    Your next meeting is the design review at four, with Dana and Sam, in the small room by the kitchen. \
    Don't forget to pick up the groceries on the way home.";

/// Waits as long as the WAV lasts, noting when each starts and ends.
#[derive(Clone, Default)]
struct Wait(Rc<RefCell<Vec<(Instant, Instant)>>>);

impl Microphone for Wait {
    async fn record(
        &self,
        _: Option<String>,
        _: std::os::fd::OwnedFd,
        _: tokio::sync::oneshot::Sender<String>,
    ) -> Result<(), protocol::BusError> {
        unreachable!("nothing listens")
    }
}

impl Player for Wait {
    async fn play(&self, mut wav: File) -> Result<(), String> {
        let started = Instant::now();
        let mut head = [0u8; 44];
        wav.read_exact(&mut head).map_err(|e| e.to_string())?;
        let rate = u32::from_le_bytes(head[24..28].try_into().unwrap());
        let bytes = wav.seek(SeekFrom::End(0)).map_err(|e| e.to_string())? - 44;
        tokio::time::sleep(Duration::from_secs_f64(bytes as f64 / 2.0 / rate as f64)).await;
        self.0.borrow_mut().push((started, Instant::now()));
        Ok(())
    }
}

fn main() {
    speechd::engine::serve_if_asked();
    let mut args = std::env::args().skip(1);
    let voices = args
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| bus_client::paths::home_data().expect("a HOME").join("voices"));
    let voice = args.next().unwrap_or_else(|| "piper-lessac-medium".into());
    let scratch = std::env::temp_dir().join(format!("stream-bench-{}", std::process::id()));
    // SAFETY: geteuid(2) takes nothing and can't fail.
    let sandboxed = unsafe { libc::geteuid() } == 0;
    let runtime = Arc::new(Runtime::new(voices.clone(), scratch.clone(), sandboxed));
    let player = Wait::default();
    let s = Speechd::new(voices, runtime.clone(), runtime.clone(), player.clone());
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for (stream, loaded) in [(false, false), (false, true), (true, false), (true, true)] {
        if !loaded {
            runtime.rest(Duration::ZERO);
        }
        player.0.borrow_mut().clear();
        let started = Instant::now();
        let params = json!({ "voice": voice, "text": TEXT, "stream": stream });
        let answer: Value =
            tokio::task::LocalSet::new().block_on(&rt, s.handle(1, None, "speak", params, &NoParts)).unwrap();
        let pauses: Vec<String> =
            player.0.borrow().windows(2).map(|w| format!("{:.2}", (w[1].0 - w[0].1).as_secs_f64())).collect();
        println!(
            "{voice}, {}, {}: first sound {:.2} s, all heard {:.2} s; {:.2} s of speech, RTF {:.2}; pauses [{}]",
            if stream { "streamed" } else { "whole" },
            if loaded { "loaded" } else { "not loaded" },
            answer["firstSound"].as_f64().unwrap(),
            started.elapsed().as_secs_f64(),
            answer["timing"]["audio"].as_f64().unwrap(),
            answer["timing"]["rtf"].as_f64().unwrap(),
            pauses.join(", "),
        );
    }
    let _ = std::fs::remove_dir_all(scratch);
}
