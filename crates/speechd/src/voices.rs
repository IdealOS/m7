//! The voices speechd knows, and the files of each.
//!
//! Heart is built into speechd (see [`crate::heart`]) and has none. Each other lives in a directory of its own under the voices directory, as
//! `tools/install-voices` lays it out, beside the runtime:
//!
//! ```text
//! VOICES/runtime/libsherpa-onnx-c-api.so     sherpa-onnx 1.13.8 (2.x has no phonemizer built in)
//! VOICES/runtime/libonnxruntime.so           what it runs models with (both .dylib on a Mac)
//! VOICES/piper-lessac-medium/                en_US-lessac-medium.onnx, tokens.txt, espeak-ng-data/
//! VOICES/kitten-nano/                        model.fp32.onnx, voices.bin, tokens.txt, espeak-ng-data/
//! ```

use std::path::{Path, PathBuf};

use protocol::speech::Voice;

use crate::heart;

/// sherpa-onnx's C library, under the voices directory.
pub const LIBRARY: &str = if cfg!(target_os = "macos") {
    "runtime/libsherpa-onnx-c-api.dylib"
} else {
    "runtime/libsherpa-onnx-c-api.so"
};

/// The library that one runs models with, which it finds beside it.
pub const ONNX_LIBRARY: &str =
    if cfg!(target_os = "macos") { "runtime/libonnxruntime.dylib" } else { "runtime/libonnxruntime.so" };

/// Threads a voice speaks with: all of a Pi 4's cores. Against two, Piper's
/// real-time factor there is 0.42, not 0.58, and Kitten's 0.83, not 1.04: faster
/// than it's spoken. While speech is made, an animation over the whole screen
/// takes 47 ms a frame, not 43 (41 with no speech). Three threads cost it as much.
pub const THREADS: u32 = 4;

/// The niceness the engine runs at, so audiod, the compositor and apps get a core
/// before it does. It counts only among programs of one session, as session's are.
pub const NICE: i32 = 10;

/// Which of sherpa-onnx's model families a voice is: their files differ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Model {
    /// Piper: a VITS model.
    Vits { model: &'static str },
    /// Kitten TTS: a StyleTTS 2 model with its speakers in `voices.bin`.
    Kitten { model: &'static str },
    /// Heart, built in: [`crate::heart`].
    Heart,
}

/// A voice speechd can speak with, and where its files are.
#[derive(Debug, Clone, PartialEq)]
pub struct Known {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub license: &'static str,
    pub sample_rate: u32,
    pub(crate) model: Model,
}

/// The voices, the default first. Measured on a Pi 4 (2026-12-10) with the
/// desktop running.
pub const VOICES: &[Known] = &[
    Known {
        id: "piper-lessac-medium",
        name: "Piper (lessac, medium)",
        description: "Piper VITS, 63 MB. About 2.3x faster than it's spoken on a Pi 4.",
        license: "MIT model; voice from the Blizzard 2013 lessac data, which limits its use",
        sample_rate: 22_050,
        model: Model::Vits { model: "en_US-lessac-medium.onnx" },
    },
    Known {
        id: "kitten-nano",
        name: "Kitten nano",
        description: "Kitten TTS 0.8 nano, 60 MB. A little faster than it's spoken on a Pi 4 (RTF about 0.8).",
        license: "Apache-2.0",
        sample_rate: 24_000,
        model: Model::Kitten { model: "model.fp32.onnx" },
    },
    Known {
        id: "heart",
        name: "Heart",
        description: "Heart v4, 1.3 MB, built in. US English. About 30x faster than it's spoken on a Pi 4.",
        license: "Apache-2.0",
        sample_rate: heart::RATE,
        model: Model::Heart,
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

    /// The files of its model, under `voices`: its tokens, its phonemizer's data
    /// (a directory), its model, then its speakers if it has them. None for one built in.
    pub fn model_files(&self, voices: &Path) -> Vec<PathBuf> {
        if self.model == Model::Heart {
            return Vec::new();
        }
        let d = self.dir(voices);
        let mut files = vec![d.join("tokens.txt"), d.join("espeak-ng-data")];
        match self.model {
            Model::Vits { model } => files.push(d.join(model)),
            Model::Kitten { model } => files.extend([d.join(model), d.join("voices.bin")]),
            Model::Heart => {}
        }
        files
    }

    /// The files it needs, under `voices`: its model's, and the runtime's. None for one built in.
    pub fn files(&self, voices: &Path) -> Vec<PathBuf> {
        if self.model == Model::Heart {
            return Vec::new();
        }
        let mut files = vec![voices.join(LIBRARY), voices.join(ONNX_LIBRARY)];
        files.extend(self.model_files(voices));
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
}

/// `text` on one line, its runs of space (newlines too) made single spaces.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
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
    fn text_is_put_on_one_line() {
        assert_eq!(one_line("  Hello\nthere,\t you  "), "Hello there, you");
    }

    #[test]
    fn the_models_files_come_in_the_order_the_engine_takes_them() {
        let files = find("kitten-nano").unwrap().model_files(Path::new("/v"));
        let names: Vec<_> = files.iter().map(|f| f.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(names, ["tokens.txt", "espeak-ng-data", "model.fp32.onnx", "voices.bin"]);
        let files = find("piper-lessac-medium").unwrap().model_files(Path::new("/v"));
        assert_eq!(files[2], Path::new("/v/piper-lessac-medium/en_US-lessac-medium.onnx"));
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
        assert!(find("heart").unwrap().installed(Path::new("/nowhere")), "it's built in");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
