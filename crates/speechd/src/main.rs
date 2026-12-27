//! `speechd [--socket PATH] [--voices DIR] [--scratch DIR] [--fake WAV]`: run the
//! `speech` service. The voices that aren't built in (and the runtime) are in DIR, where
//! `tools/install-voices` puts them: `/data/voices` on the device, else
//! `~/.local/share/idealos/voices` (on a Mac, for `make mac`). Speech is written, and each
//! recording heard, under the scratch directory. `--fake` "speaks" every utterance as a
//! copy of WAV, and hears every `listen` as the same sentence, without the
//! runtime. (`speechd --engine VOICE DIR` is the process it speaks with, which it
//! starts itself.)

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bus_client::args::{Args, Spec};
use bus_client::{paths, service};
use speechd::listen::{FakeListener, Listener};
use speechd::synth::{Fake, Runtime, Synth};
use speechd::{AudiodPlayer, Speechd};

const SPEC: Spec = Spec {
    program: "speechd",
    flags: &[],
    values: &[("--voices", "DIR"), ("--scratch", "DIR"), ("--fake", "WAV")],
};

fn main() {
    speechd::engine::serve_if_asked();
    service::init_logging();
    let args = Args::from_env(&SPEC);
    let socket = args.socket();
    let voices = args.path("--voices");
    let scratch = args.path("--scratch");
    let fake = args.path("--fake");
    let voices = voices.unwrap_or_else(|| paths::data("voices", "voices"));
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
        // One is built in; tools/install-voices puts the others there.
        log::info!("speechd: speaking with {} (voices in {})", installed.join(", "), voices.display());
        let hearing: Vec<&str> =
            speechd::listen::RECOGNIZERS.iter().filter(|r| r.installed(&voices)).map(|r| r.id).collect();
        if !hearing.is_empty() {
            log::info!("speechd: listening with {}", hearing.join(", "));
        }
        let player = AudiodPlayer { bus: bus.clone() };
        speechd::serve(bus, Speechd::new(voices, synth, listener, player)).await
    });
}
