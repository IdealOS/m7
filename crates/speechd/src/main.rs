//! `speechd [--socket PATH] [--voices DIR] [--scratch DIR] [--fake WAV]`: run the
//! `speech` service. The voices (and the runtime) are in DIR, where
//! `tools/install-voices` puts them: `/data/voices` on the device, else
//! `~/.local/share/idealos/voices` (on a Mac, for `make mac`). Speech is written, and each
//! recording heard, under the scratch directory. `--fake` "speaks" every utterance as a
//! copy of WAV, and hears every `listen` as the same sentence, without the
//! runtime. (`speechd --engine VOICE DIR` is the process it speaks with, which it
//! starts itself.)

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bus_client::service;
use speechd::listen::{FakeListener, Listener};
use speechd::synth::{Fake, Runtime, Synth};
use speechd::{AudiodPlayer, Speechd};

const USAGE: &str = "usage: speechd [--socket PATH] [--voices DIR] [--scratch DIR] [--fake WAV]";

/// Where the voices are on the device.
const DEVICE_VOICES: &str = "/data/voices";

/// The voices directory when none is given: the device's, or one in the user's
/// data directory away from it.
fn default_voices() -> PathBuf {
    let device = PathBuf::from(DEVICE_VOICES);
    if device.is_dir() || std::path::Path::new("/data").is_dir() {
        return device;
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")));
    data.map(|d| d.join("idealos/voices")).unwrap_or(device)
}

fn main() {
    speechd::engine::serve_if_asked();
    service::init_logging();
    let mut socket: Option<PathBuf> = None;
    let mut voices: Option<PathBuf> = None;
    let mut scratch: Option<PathBuf> = None;
    let mut fake: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .map(PathBuf::from)
                .unwrap_or_else(|| service::usage_error("speechd", &format!("{arg} needs a value"), USAGE))
        };
        match arg.as_str() {
            "--socket" => socket = Some(value()),
            "--voices" => voices = Some(value()),
            "--scratch" => scratch = Some(value()),
            "--fake" => fake = Some(value()),
            other => service::usage_error("speechd", &format!("unknown argument {other}"), USAGE),
        }
    }
    let voices = voices.unwrap_or_else(default_voices);
    // Not under /run/idealos, where the bus's socket is: that directory stays root's.
    let scratch = scratch.unwrap_or_else(|| {
        // SAFETY: geteuid(2) takes nothing and can't fail.
        if unsafe { libc::geteuid() } == 0 {
            PathBuf::from("/run/idealos-speech")
        } else {
            std::env::temp_dir().join(format!("idealos-speech-{}", std::process::id()))
        }
    });
    let (synth, listener): (Arc<dyn Synth>, Arc<dyn Listener>) = match fake {
        Some(wav) => (
            Arc::new(Fake::new(wav, Duration::from_millis(300))),
            Arc::new(FakeListener::new(speechd::listen::CLIPS[0].text, Duration::from_millis(300))),
        ),
        None => {
            let sandboxed = std::env::var_os("IDEALOS_NO_SANDBOX").is_none();
            let runtime = Arc::new(Runtime::new(voices.clone(), scratch, sandboxed));
            (runtime.clone(), runtime)
        }
    };
    let installed: Vec<&str> =
        speechd::voices::VOICES.iter().filter(|v| v.installed(&voices)).map(|v| v.id).collect();
    service::run("speechd", async move {
        let bus = service::connect_and_claim(socket, protocol::speech::SERVICE).await?;
        if installed.is_empty() {
            log::info!("speechd: no voices in {} yet (tools/install-voices)", voices.display());
        } else {
            log::info!("speechd: speaking with {} from {}", installed.join(", "), voices.display());
        }
        let hearing: Vec<&str> =
            speechd::listen::RECOGNIZERS.iter().filter(|r| r.installed(&voices)).map(|r| r.id).collect();
        if !hearing.is_empty() {
            log::info!("speechd: listening with {}", hearing.join(", "));
        }
        let player = AudiodPlayer { bus: bus.clone() };
        speechd::serve(bus, Speechd::new(voices, synth, listener, player)).await
    });
}
