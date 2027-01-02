//! Speech: `speechd` turns text into speech on the device and has audiod play it.
//!
//! speechd claims `speech`, and apps reach it with the `service:speech` grant.
//! It knows a few [`Voice`]s, each a neural text-to-speech model run on the CPU
//! by the sherpa-onnx runtime. The runtime and the models aren't in the image
//! (they're about 340 MB): `install` fetches them into the device's voices
//! directory (`/data/voices`), as `tools/install-voices` does from a Mac, and a
//! voice not there is listed with `installed: false`.
//!
//! With `stream` set, `speak` makes the speech a piece at a time (a sentence or
//! a few) and plays each piece as soon as it's made, making the next while it
//! plays: the first sound comes soon after the first sentence is made, not the
//! whole text. It starts only once the rest can be expected to be made in time,
//! so a voice slower than it's spoken starts later instead of pausing. speechd
//! keeps the last voice used loaded for a few minutes, so the next utterance is
//! made sooner than the first.
//!
//! One utterance at a time: a new `speak` stops the one before, whose request
//! ends with the error [`code::STOPPED`]. The speech plays as audiod's sound
//! (as a video's does), so music pauses while it's heard.
//!
//! It also turns speech into text, with a [`Recognizer`] (Moonshine) run by the
//! same runtime. `listen` hears the microphone, a sample [`Clip`] from the
//! voices directory, or speech it makes itself from text (a round trip, to test
//! a voice and a recognizer together). A `listen` is one of the utterances: it
//! stops the one before, and a `speak` or `stop` stops it.
//!
//! Listening to the microphone goes on until it's stopped, and must be streamed:
//! each utterance comes as a [`ListenPart::Heard`] soon after it's said. An app
//! that asks for it must hold the `microphone` grant too, and is the one the top
//! bar says is listening. `stop` closes the microphone and the answer comes once
//! the last words are recognized; a second `stop`, or cancelling the request,
//! ends it at once. The sound goes from audiod to the recognizer, and is kept
//! nowhere.

use serde::{Deserialize, Serialize};

/// The name speechd claims.
pub const SERVICE: &str = "speech";

/// The longest text `speak` takes (and `listen` says for a round trip), in bytes.
pub const MAX_TEXT: usize = 2_000;

/// speechd's methods.
///
/// | method   | params          | result |
/// |----------|-----------------|--------|
/// | `voices` | none            | [`VoicesResult`] |
/// | `speak`  | [`SpeakParams`] | [`SpeakResult`] once it has been heard; streamed, [`SpeakPart`]s first |
/// | `stop`   | none            | null: the utterance under way, if any, stops (listening to the microphone finishes what was said) |
/// | `recognizers` | none       | [`RecognizersResult`] |
/// | `listen` | [`ListenParams`] | [`ListenResult`]; streamed, [`ListenPart`]s first |
/// | `install` | none           | null once the voices, recognizers and runtime are in; streamed, [`crate::progress::Part`]s first |
///
/// `install` fetches everything from the sherpa-onnx releases on GitHub (about
/// 300 MB of archives, of which 340 MB is kept), checks each archive's SHA-256,
/// and swaps the new voices directory in for the old only once all are in, so a
/// failed or cancelled install leaves the voices there as they were. Its
/// progress counts the archives' bytes, with the one being fetched as its
/// `step`. One install at a time: another while one is under way is refused
/// with [`code::BUSY`]. Cancelling the request stops it.
pub mod method {
    pub const VOICES: &str = "voices";
    pub const SPEAK: &str = "speak";
    pub const STOP: &str = "stop";
    pub const RECOGNIZERS: &str = "recognizers";
    pub const LISTEN: &str = "listen";
    pub const INSTALL: &str = "install";
}

/// speechd's error codes, besides the bus's.
pub mod code {
    /// The voice's model or the runtime isn't in the voices directory.
    pub const NOT_INSTALLED: &str = "not_installed";
    /// The runtime failed to make the speech.
    pub const FAILED: &str = "failed";
    /// `stop`, or a newer `speak`, stopped it.
    pub const STOPPED: &str = "stopped";
    /// An `install` is already under way.
    pub const BUSY: &str = "busy";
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
    /// Make and play it a piece at a time (a sentence or a few), each piece
    /// playing as soon as it's made while the next is made, rather than all of
    /// it once it's all made.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stream: bool,
}

/// How long making an utterance took, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    /// From asking for the speech to having it, loading the voice's model
    /// included when it wasn't loaded already.
    pub total: f64,
    /// Making the speech, without loading the model.
    pub generate: f64,
    /// How long the speech is.
    pub audio: f64,
    /// The real-time factor: `generate` over `audio`. Under 1 is faster than
    /// it's spoken.
    pub rtf: f64,
}

/// Which piece of a `stream`ed utterance is playing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Piece {
    /// Counting from 0.
    pub index: u32,
    /// How many pieces there are.
    pub count: u32,
}

/// Each part of a streamed `speak`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum SpeakPart {
    /// The runtime is making the speech.
    Synthesizing,
    /// The speech (or, with `stream`, a piece of it) is made, and starting to
    /// play; `timing` is making that piece's.
    Speaking {
        timing: Timing,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        piece: Option<Piece>,
    },
}

/// `speak`'s answer, once the speech has been heard to its end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct SpeakResult {
    /// Making all of it: with `stream`, the pieces' timings added up.
    pub timing: Timing,
    /// Seconds from the request to the speech starting to play.
    #[serde(default)]
    pub first_sound: f64,
    /// How many pieces it was made in: 1 without `stream`.
    #[serde(default = "one")]
    pub pieces: u32,
}

fn one() -> u32 {
    1
}

/// A speech recognizer speechd can listen with.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Recognizer {
    /// What `listen` takes, such as `moonshine-v2-tiny`.
    pub id: String,
    /// Its name to show, such as `Moonshine v2 tiny`.
    pub name: String,
    /// A line about it: the model, its size, how fast and how accurate on a Pi 4.
    pub description: String,
    /// The model's license, as its authors give it.
    pub license: String,
    /// Whether its model (and the runtime) are in the voices directory.
    pub installed: bool,
}

/// A recording of someone speaking, to listen to, with what they said.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Clip {
    /// What `listen` takes, such as `jfk`.
    pub id: String,
    /// Its name to show.
    pub name: String,
    /// What is said in it, to compare a transcript with.
    pub text: String,
    /// Whether it's in the voices directory.
    pub installed: bool,
}

/// `recognizers`' answer: the recognizers, and the clips to try them on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecognizersResult {
    pub recognizers: Vec<Recognizer>,
    pub clips: Vec<Clip>,
}

/// What `listen` hears.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ListenSource {
    /// A [`Clip`], by its id.
    Clip { id: String },
    /// Speech made from `text` with a [`Voice`] (not played): a round trip.
    Speech { voice: String, text: String },
    /// The microphone audiod has chosen, until it's stopped.
    Microphone,
}

/// `listen`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListenParams {
    /// A [`Recognizer`]'s id.
    pub recognizer: String,
    pub source: ListenSource,
}

/// How long recognizing took, in seconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct RecognitionTiming {
    /// From starting the runtime to having the text, loading the model included.
    /// For an utterance from the microphone, from its end: the same as `decode`.
    pub total: f64,
    /// Recognizing, without loading the model.
    pub decode: f64,
    /// How long the speech heard is.
    pub audio: f64,
    /// The real-time factor: `decode` over `audio`. Under 1 is faster than
    /// it's spoken.
    pub rtf: f64,
}

/// Each part of a streamed `listen`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ListenPart {
    /// Making the speech to hear (a round trip only).
    Synthesizing,
    /// The recognizer is listening; `speech` is how long making the speech took
    /// (a round trip only).
    Recognizing {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speech: Option<Timing>,
    },
    /// Opening the microphone, and loading the recognizer meanwhile (the
    /// microphone only, as are the two below).
    Loading,
    /// The microphone, called `input`, is on. Until the recognizer is `ready`,
    /// what's said is kept for it. Said again once it is, and as someone starts
    /// and stops speaking.
    Listening { input: String, speaking: bool, ready: bool },
    /// What was just said, up to a pause.
    Heard { text: String, timing: RecognitionTiming },
}

/// `listen`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ListenResult {
    /// What the recognizer heard: from the microphone, every utterance.
    pub text: String,
    pub timing: RecognitionTiming,
    /// How long making the speech took (a round trip only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<Timing>,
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
            serde_json::to_value(SpeakPart::Speaking { timing: t.clone(), piece: None }).unwrap(),
            json!({"state": "speaking", "timing": {"total": 3.0, "generate": 1.0, "audio": 2.0, "rtf": 0.5}})
        );
        assert_eq!(
            serde_json::to_value(SpeakPart::Speaking {
                timing: t,
                piece: Some(Piece { index: 1, count: 3 })
            })
            .unwrap()["piece"],
            json!({"index": 1, "count": 3})
        );
    }

    #[test]
    fn stream_is_off_unless_asked() {
        let p: SpeakParams = serde_json::from_value(json!({"voice": "v", "text": "hi"})).unwrap();
        assert!(!p.stream);
        assert_eq!(serde_json::to_value(&p).unwrap(), json!({"voice": "v", "text": "hi"}));
        let p: SpeakParams =
            serde_json::from_value(json!({"voice": "v", "text": "hi", "stream": true})).unwrap();
        assert!(p.stream);
    }

    #[test]
    fn listen_says_its_source_by_kind() {
        let p: ListenParams =
            serde_json::from_value(json!({"recognizer": "r", "source": {"kind": "clip", "id": "jfk"}}))
                .unwrap();
        assert_eq!(p.source, ListenSource::Clip { id: "jfk".into() });
        let p: ListenParams = serde_json::from_value(
            json!({"recognizer": "r", "source": {"kind": "speech", "voice": "v", "text": "hi"}}),
        )
        .unwrap();
        assert_eq!(p.source, ListenSource::Speech { voice: "v".into(), text: "hi".into() });
        let p: ListenParams =
            serde_json::from_value(json!({"recognizer": "r", "source": {"kind": "microphone"}})).unwrap();
        assert_eq!(p.source, ListenSource::Microphone);
        assert_eq!(
            serde_json::to_value(ListenPart::Listening { input: "USB".into(), speaking: true, ready: true })
                .unwrap(),
            json!({"state": "listening", "input": "USB", "speaking": true, "ready": true})
        );
        assert_eq!(
            serde_json::to_value(ListenPart::Recognizing { speech: None }).unwrap(),
            json!({"state": "recognizing"})
        );
    }
}
