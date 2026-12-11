//! Speech: `speechd` turns text into speech on the device and has audiod play it.
//!
//! speechd claims `speech`, and apps reach it with the `service:speech` grant.
//! It knows a few [`Voice`]s, each a neural text-to-speech model run on the CPU
//! by the sherpa-onnx runtime. The runtime and the models aren't in the image
//! (they're about 150 MB): `tools/install-voices` puts them in the device's
//! voices directory (`/data/voices`), and a voice not there is listed with
//! `installed: false`.
//!
//! One utterance at a time: a new `speak` stops the one before, whose request
//! ends with the error [`code::STOPPED`]. The speech plays as audiod's sound
//! (as a video's does), so music pauses while it's heard.

use serde::{Deserialize, Serialize};

/// The name speechd claims.
pub const SERVICE: &str = "speech";

/// The longest text `speak` takes, in bytes.
pub const MAX_TEXT: usize = 2_000;

/// speechd's methods.
///
/// | method   | params          | result |
/// |----------|-----------------|--------|
/// | `voices` | none            | [`VoicesResult`] |
/// | `speak`  | [`SpeakParams`] | [`SpeakResult`] once it has been heard; streamed, [`SpeakPart`]s first |
/// | `stop`   | none            | null: the utterance under way, if any, stops |
pub mod method {
    pub const VOICES: &str = "voices";
    pub const SPEAK: &str = "speak";
    pub const STOP: &str = "stop";
}

/// speechd's error codes, besides the bus's.
pub mod code {
    /// The voice's model or the runtime isn't in the voices directory.
    pub const NOT_INSTALLED: &str = "not_installed";
    /// The runtime failed to make the speech.
    pub const FAILED: &str = "failed";
    /// `stop`, or a newer `speak`, stopped it.
    pub const STOPPED: &str = "stopped";
}

/// A voice speechd can speak with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Voice {
    /// What `speak` takes, such as `piper-lessac-medium`.
    pub id: String,
    /// Its name to show, such as `Piper (lessac, medium)`.
    pub name: String,
    /// A line about it: the model, its size, how fast it is on a Pi 4.
    pub description: String,
    /// The model's license, as its authors give it.
    pub license: String,
    /// The samples per second it makes.
    pub sample_rate: u32,
    /// Whether its model (and the runtime) are in the voices directory.
    pub installed: bool,
}

/// `voices`' answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VoicesResult {
    pub voices: Vec<Voice>,
}

/// `speak`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpeakParams {
    /// A [`Voice`]'s id.
    pub voice: String,
    /// What to say: 1 to [`MAX_TEXT`] bytes, not all space.
    pub text: String,
}

/// How long making an utterance took, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    /// From starting the runtime to having the speech, loading the model included.
    pub total: f64,
    /// Making the speech, without loading the model.
    pub generate: f64,
    /// How long the speech is.
    pub audio: f64,
    /// The real-time factor: `generate` over `audio`. Under 1 is faster than
    /// it's spoken.
    pub rtf: f64,
}

/// Each part of a streamed `speak`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SpeakPart {
    /// The runtime is making the speech.
    Synthesizing,
    /// The speech is made, and starting to play.
    Speaking { timing: Timing },
}

/// `speak`'s answer, once the speech has been heard to its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SpeakResult {
    pub timing: Timing,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parts_say_their_state() {
        assert_eq!(serde_json::to_value(SpeakPart::Synthesizing).unwrap(), json!({"state": "synthesizing"}));
        let t = Timing { total: 3.0, generate: 1.0, audio: 2.0, rtf: 0.5 };
        assert_eq!(
            serde_json::to_value(SpeakPart::Speaking { timing: t }).unwrap(),
            json!({"state": "speaking", "timing": {"total": 3.0, "generate": 1.0, "audio": 2.0, "rtf": 0.5}})
        );
    }
}
