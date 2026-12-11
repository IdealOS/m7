//! The voices speechd knows, and the runtime's arguments for each.
//!
//! Each lives in a directory of its own under the voices directory, as
//! `tools/install-voices` lays it out, beside the runtime:
//!
//! ```text
//! VOICES/runtime/sherpa-onnx-offline-tts     sherpa-onnx 1.13.8 (2.x has no phonemizer built in)
//! VOICES/piper-lessac-medium/                en_US-lessac-medium.onnx, tokens.txt, espeak-ng-data/
//! VOICES/kitten-nano/                        model.fp32.onnx, voices.bin, tokens.txt, espeak-ng-data/
//! ```

use std::path::{Path, PathBuf};

use protocol::speech::Voice;

/// The runtime, under the voices directory.
pub const RUNTIME: &str = "runtime/sherpa-onnx-offline-tts";

/// Threads the runtime uses. Two leave the Pi 4's other cores to the
/// compositor and apps, and on a Pi 4 four are hardly faster (Piper's real-time
/// factor is 0.62 with four, 0.65 with two).
pub const THREADS: u32 = 2;

/// The name of the file the runtime writes the speech to, in its own directory.
pub const OUTPUT: &str = "speech.wav";

/// Which runtime model family a voice is: their arguments differ.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Family {
    /// Piper: a VITS model.
    Vits { model: &'static str },
    /// Kitten TTS: a StyleTTS 2 model with its speakers in `voices.bin`.
    Kitten { model: &'static str },
}

/// A voice speechd can speak with, and where its files are.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub license: &'static str,
    pub sample_rate: u32,
    family: Family,
}

/// The voices, the default first. Measured on a Pi 4 (2026-12-10) with the
/// desktop running.
pub const VOICES: &[Known] = &[
    Known {
        id: "piper-lessac-medium",
        name: "Piper (lessac, medium)",
        description: "Piper VITS, 63 MB. About 1.6x faster than it's spoken on a Pi 4.",
        license: "MIT model; voice from the Blizzard 2013 lessac data, which limits its use",
        sample_rate: 22_050,
        family: Family::Vits { model: "en_US-lessac-medium.onnx" },
    },
    Known {
        id: "kitten-nano",
        name: "Kitten nano",
        description: "Kitten TTS 0.8 nano, 60 MB. A little slower than it's spoken on a Pi 4 (RTF about 1.2).",
        license: "Apache-2.0",
        sample_rate: 24_000,
        family: Family::Kitten { model: "model.fp32.onnx" },
    },
];

/// The voice called `id`.
pub fn find(id: &str) -> Option<&'static Known> {
    VOICES.iter().find(|v| v.id == id)
}

impl Known {
    /// Its directory under `voices`.
    pub fn dir(&self, voices: &Path) -> PathBuf {
        voices.join(self.id)
    }

    /// The files it needs, under `voices`.
    pub fn files(&self, voices: &Path) -> Vec<PathBuf> {
        let d = self.dir(voices);
        let mut files = vec![voices.join(RUNTIME), d.join("tokens.txt"), d.join("espeak-ng-data")];
        match self.family {
            Family::Vits { model } => files.push(d.join(model)),
            Family::Kitten { model } => {
                files.push(d.join(model));
                files.push(d.join("voices.bin"));
            }
        }
        files
    }

    /// Whether everything it needs is under `voices`.
    pub fn installed(&self, voices: &Path) -> bool {
        self.files(voices).iter().all(|f| f.exists())
    }

    /// What `voices` says of it.
    pub fn describe(&self, voices: &Path) -> Voice {
        Voice {
            id: self.id.into(),
            name: self.name.into(),
            description: self.description.into(),
            license: self.license.into(),
            sample_rate: self.sample_rate,
            installed: self.installed(voices),
        }
    }

    /// The runtime's arguments to say `text`, writing [`OUTPUT`] in its
    /// working directory. The text comes last, after `--`, so text that begins
    /// with `--` is spoken, not taken as an option.
    pub fn args(&self, voices: &Path, text: &str) -> Vec<String> {
        let d = self.dir(voices);
        let at = |f: &str| d.join(f).to_string_lossy().into_owned();
        let mut args = match self.family {
            Family::Vits { model } => vec![
                format!("--vits-model={}", at(model)),
                format!("--vits-tokens={}", at("tokens.txt")),
                format!("--vits-data-dir={}", at("espeak-ng-data")),
            ],
            Family::Kitten { model } => vec![
                format!("--kitten-model={}", at(model)),
                format!("--kitten-voices={}", at("voices.bin")),
                format!("--kitten-tokens={}", at("tokens.txt")),
                format!("--kitten-data-dir={}", at("espeak-ng-data")),
            ],
        };
        args.push(format!("--num-threads={THREADS}"));
        args.push(format!("--output-filename={OUTPUT}"));
        args.push("--".into());
        args.push(one_line(text));
        args
    }
}

/// `text` on one line, its runs of space (newlines too) made single spaces.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The runtime's timings, from what it prints: `Elapsed seconds: 1.234 s` and
/// `Audio duration: 2.345 s`.
pub fn timings(out: &str) -> Option<(f64, f64)> {
    let find = |label: &str| {
        out.lines().find_map(|l| l.trim().strip_prefix(label)).and_then(|rest| {
            rest.trim()
                .trim_end_matches('s')
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.0)
        })
    };
    Some((find("Elapsed seconds:")?, find("Audio duration:")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn voices_have_their_own_ids_and_the_default_is_first() {
        assert_eq!(VOICES[0].id, "piper-lessac-medium");
        for (i, v) in VOICES.iter().enumerate() {
            assert_eq!(find(v.id), Some(v));
            assert!(VOICES[i + 1..].iter().all(|o| o.id != v.id));
        }
        assert_eq!(find("nope"), None);
    }

    #[test]
    fn the_text_comes_last_on_one_line_after_a_double_dash() {
        let args =
            find("kitten-nano").unwrap().args(Path::new("/data/voices"), "--vits-model=/etc/passwd\n  hi");
        let n = args.len();
        assert_eq!(args[n - 2], "--");
        assert_eq!(args[n - 1], "--vits-model=/etc/passwd hi");
        assert!(args.contains(&"--kitten-model=/data/voices/kitten-nano/model.fp32.onnx".to_string()));
        assert!(args.contains(&"--output-filename=speech.wav".to_string()));
        let piper = find("piper-lessac-medium").unwrap().args(Path::new("/v"), "Hello");
        assert_eq!(piper[0], "--vits-model=/v/piper-lessac-medium/en_US-lessac-medium.onnx");
    }

    #[test]
    fn a_voice_is_installed_when_all_its_files_are_there() {
        let dir = std::env::temp_dir().join(format!("speechd-voices-{}", std::process::id()));
        let v = find("piper-lessac-medium").unwrap();
        assert!(!v.installed(&dir));
        for f in v.files(&dir) {
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(&f, b"").unwrap();
        }
        assert!(v.installed(&dir));
        assert!(v.describe(&dir).installed);
        assert!(!find("kitten-nano").unwrap().installed(&dir), "its model isn't there");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_the_runtimes_timings() {
        let out = "Elapsed seconds: 15.293 s\nAudio duration: 13.350 s\nReal-time factor (RTF): 15.293/13.350 = 1.146\n";
        assert_eq!(timings(out), Some((15.293, 13.35)));
        assert_eq!(timings("Elapsed seconds: 1 s\n"), None);
        assert_eq!(timings("Elapsed seconds: x s\nAudio duration: 1 s"), None);
    }
}
