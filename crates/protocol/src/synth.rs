//! Synth: `synthd` plays sounds made from oscillators, filters and envelopes,
//! for apps' sound effects and alarms (epic #650).
//!
//! synthd claims `synth`, and apps reach it with the `service:synth` grant. A
//! [`Sound`] is a chain of [`Node`]s named after the Web Audio API's: a source
//! (an [`Node::Oscillator`]) and then effects, each connected to the next. The
//! last node plays into synthd's output, which audiod mixes over whatever else
//! plays, at the volume. Sounds play at once, over each other, up to
//! [`MAX_PLAYING`].
//!
//! A [`Melody`] is a voice (a sound's nodes) and [`Note`]s, each playing the
//! voice at its own pitch, from its own start, for its own length. A sound or
//! melody can be saved, by name: as a `Sound` document ([`DOC_TYPE`]), or
//! among synthd's starter sounds ([`STARTERS`]); `play` takes a name too, and
//! looks in the documents first.
//!
//! synthd makes the samples itself (web-audio-api-rs, with no sound device) and
//! streams them to audiod with [`crate::audio::method::SYNTH`]; apps never
//! compute samples.

use serde::{Deserialize, Serialize};

/// The name synthd claims.
pub const SERVICE: &str = "synth";

/// Most sounds playing at once; `play` refuses more with [`code::TOO_MANY`].
pub const MAX_PLAYING: usize = 32;

/// Most nodes in one sound.
pub const MAX_NODES: usize = 16;

/// The longest a sound may be held, in seconds (its `length`).
pub const MAX_LENGTH: f64 = 30.0;

/// The longest any envelope stage may be, in seconds.
pub const MAX_STAGE: f64 = 10.0;

/// Most notes in one melody.
pub const MAX_NOTES: usize = 256;

/// The document type of saved sounds: `{name, sound}` or `{name, melody}`.
pub const DOC_TYPE: &str = "Sound";

/// The names of synthd's starter sounds, which `play` finds when no `Sound`
/// document has the name.
pub const STARTERS: &[&str] = &["notification", "alarm", "success", "error", "click"];

/// synthd's methods.
///
/// | method | params         | result |
/// |--------|----------------|--------|
/// | `play` | [`PlayParams`]: one of `sound`, `melody` or `name` | [`PlayResult`], as soon as it starts |
/// | `stop` | [`StopParams`] | null: the sound fades out over its release, or stops at once with no envelope |
pub mod method {
    pub const PLAY: &str = "play";
    pub const STOP: &str = "stop";
}

/// synthd's error codes, besides the bus's.
pub mod code {
    /// [`super::MAX_PLAYING`] sounds are already playing.
    pub const TOO_MANY: &str = "too_many";
    /// No sound with that id is playing, or none saved with that name.
    pub const NOT_FOUND: &str = "not_found";
    /// audiod isn't taking synthd's sound yet (it hasn't started, or its
    /// output is changing).
    pub const NO_OUTPUT: &str = "no_output";
}

/// An oscillator's wave, as Web Audio's `OscillatorNode.type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthWave"))]
#[serde(rename_all = "lowercase")]
pub enum Wave {
    #[default]
    Sine,
    Square,
    Sawtooth,
    Triangle,
}

/// A filter's kind, as Web Audio's `BiquadFilterNode.type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthFilterType"))]
#[serde(rename_all = "lowercase")]
pub enum FilterType {
    #[default]
    Lowpass,
    Highpass,
    Bandpass,
    Lowshelf,
    Highshelf,
    Peaking,
    Notch,
    Allpass,
}

/// How a [`Node::Gain`]'s loudness moves over a sound: up to its `gain` over
/// `attack`, down to `sustain` times that over `decay`, held there until the
/// sound's `length` is over (or it's stopped), then down to nothing over
/// `release`. Times are in seconds, 0 to [`MAX_STAGE`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthEnvelope"))]
pub struct Envelope {
    pub attack: f64,
    pub decay: f64,
    /// 0 to 1, a share of the gain.
    pub sustain: f64,
    pub release: f64,
}

/// One step of a [`Sound`], named after a Web Audio node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthNode"))]
#[serde(tag = "node", rename_all = "lowercase")]
pub enum Node {
    /// A tone: `frequency` in Hz (1 to 20,000), shifted by `detune` cents.
    /// It must come first, and only first.
    Oscillator {
        #[serde(rename = "type", default)]
        wave: Wave,
        frequency: f32,
        #[serde(default)]
        detune: f32,
    },
    /// A biquad filter: `frequency` in Hz (1 to 20,000), `q` (0.0001 to 1,000),
    /// and `gain` in dB for the shelf and peaking kinds (-40 to 40).
    Filter {
        #[serde(rename = "type", default)]
        kind: FilterType,
        frequency: f32,
        #[serde(default = "one")]
        q: f32,
        #[serde(default)]
        gain: f32,
    },
    /// Loudness: `gain` 0 to 1 (1 if not given), shaped over time by
    /// `envelope` if given.
    Gain {
        #[serde(default = "one")]
        gain: f32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<Envelope>,
    },
}

fn one() -> f32 {
    1.0
}

/// A sound: `nodes` connected in order, held for `length` seconds (0 to
/// [`MAX_LENGTH`]) before any envelope's release.
///
/// ```json
/// {"nodes": [
///    {"node": "oscillator", "type": "sawtooth", "frequency": 220},
///    {"node": "filter", "type": "lowpass", "frequency": 1200, "q": 4},
///    {"node": "gain", "gain": 0.3,
///     "envelope": {"attack": 0.01, "decay": 0.1, "sustain": 0.6, "release": 0.3}}
///  ],
///  "length": 0.4}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthSound"))]
pub struct Sound {
    pub nodes: Vec<Node>,
    pub length: f64,
}

/// `play`'s params: what to play, as one of the three.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthPlayParams"))]
pub struct PlayParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<Sound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub melody: Option<Melody>,
    /// A saved sound's name: a `Sound` document's, or a starter's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Play it as an alarm: the music ducks under it, and with the
    /// `audio.alarms_at_zero` setting on, it's heard at volume 0. A saved
    /// sound can be an alarm itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alarm: bool,
}

/// A pitch: a note's name, such as `C4` (middle C), `F#5` or `Bb3`, or a MIDI
/// note number (60 is middle C).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthPitch"))]
#[serde(untagged)]
pub enum Pitch {
    Midi(u8),
    Name(String),
}

/// One note of a [`Melody`]: its pitch, when it starts and how long it's held,
/// in seconds from the melody's start, and how loud, 0 to 1 (1 if not given).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthNote"))]
pub struct Note {
    pub note: Pitch,
    pub start: f64,
    pub length: f64,
    #[serde(default = "one64")]
    pub velocity: f64,
}

fn one64() -> f64 {
    1.0
}

/// A melody: `notes`, each played with `voice` (a sound's nodes, whose
/// oscillator takes each note's pitch), all within [`MAX_LENGTH`] seconds.
///
/// ```json
/// {"voice": [
///    {"node": "oscillator", "type": "triangle", "frequency": 440},
///    {"node": "gain", "gain": 0.3,
///     "envelope": {"attack": 0.01, "decay": 0.05, "sustain": 0.6, "release": 0.1}}
///  ],
///  "notes": [
///    {"note": "C5", "start": 0, "length": 0.1},
///    {"note": "E5", "start": 0.12, "length": 0.1},
///    {"note": "G5", "start": 0.24, "length": 0.2, "velocity": 0.8}
///  ]}
/// ```
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthMelody"))]
pub struct Melody {
    pub voice: Vec<Node>,
    pub notes: Vec<Note>,
}

/// A saved sound: a `Sound` document's data ([`DOC_TYPE`]), and the shape of
/// each starter sound. One of `sound` or `melody`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthSavedSound"))]
pub struct SavedSound {
    /// What `play` finds it by, such as `alarm-gentle`.
    #[serde(default)]
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sound: Option<Sound>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub melody: Option<Melody>,
    /// It plays as an alarm (see [`PlayParams::alarm`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alarm: bool,
}

/// What `play` plays, checked: a sound, or a melody as its notes' sounds.
#[derive(Debug, Clone, PartialEq)]
pub enum Playable {
    Sound(Sound),
    Melody(Melody),
}

/// `play`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthPlayResult"))]
pub struct PlayResult {
    /// What `stop` takes.
    pub id: String,
    /// How long it plays if not stopped, release included, in seconds.
    pub duration: f64,
}

/// `stop`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schema", schemars(rename = "SynthStopParams"))]
pub struct StopParams {
    pub id: String,
}

impl Sound {
    /// Why this sound can't be played, if it can't: what `play` refuses
    /// with a bad request.
    pub fn check(&self) -> Result<(), String> {
        let ok = |v: f64, lo: f64, hi: f64| v.is_finite() && v >= lo && v <= hi;
        if self.nodes.is_empty() {
            return Err("a sound needs at least one node".into());
        }
        if self.nodes.len() > MAX_NODES {
            return Err(format!("a sound has at most {MAX_NODES} nodes"));
        }
        if !ok(self.length, 0.0, MAX_LENGTH) {
            return Err(format!("length must be 0 to {MAX_LENGTH} seconds"));
        }
        for (i, node) in self.nodes.iter().enumerate() {
            match *node {
                Node::Oscillator { frequency, detune, .. } => {
                    if i != 0 {
                        return Err("an oscillator can only be the first node".into());
                    }
                    if !ok(frequency.into(), 1.0, 20_000.0) {
                        return Err("an oscillator's frequency must be 1 to 20000 Hz".into());
                    }
                    if !ok(detune.into(), -4_800.0, 4_800.0) {
                        return Err("detune must be -4800 to 4800 cents".into());
                    }
                }
                Node::Filter { frequency, q, gain, .. } => {
                    if !ok(frequency.into(), 1.0, 20_000.0) {
                        return Err("a filter's frequency must be 1 to 20000 Hz".into());
                    }
                    if !ok(q.into(), 0.0001, 1_000.0) {
                        return Err("q must be 0.0001 to 1000".into());
                    }
                    if !ok(gain.into(), -40.0, 40.0) {
                        return Err("a filter's gain must be -40 to 40 dB".into());
                    }
                }
                Node::Gain { gain, envelope } => {
                    if !ok(gain.into(), 0.0, 1.0) {
                        return Err("gain must be 0 to 1".into());
                    }
                    if let Some(e) = envelope {
                        for t in [e.attack, e.decay, e.release] {
                            if !ok(t, 0.0, MAX_STAGE) {
                                return Err(format!("envelope times must be 0 to {MAX_STAGE} seconds"));
                            }
                        }
                        if !ok(e.sustain, 0.0, 1.0) {
                            return Err("sustain must be 0 to 1".into());
                        }
                    }
                }
            }
        }
        if !matches!(self.nodes[0], Node::Oscillator { .. }) {
            return Err("the first node must be an oscillator".into());
        }
        Ok(())
    }

    /// How long it plays if not stopped, in seconds: its `length`, or with
    /// envelopes until the last has released ([`Envelope::end`]).
    pub fn duration(&self) -> f64 {
        self.nodes
            .iter()
            .filter_map(|n| match n {
                Node::Gain { envelope: Some(e), .. } => Some(e.end(self.length)),
                _ => None,
            })
            .fold(self.length, f64::max)
    }
}

impl Envelope {
    /// When the release starts, for a sound held `length` seconds: then, or
    /// once the attack and decay are over if that's later.
    pub fn off(&self, length: f64) -> f64 {
        length.max(self.attack + self.decay)
    }

    /// When it has released, for a sound held `length` seconds.
    pub fn end(&self, length: f64) -> f64 {
        self.off(length) + self.release
    }
}

impl Pitch {
    /// Its MIDI note number: `C4` is 60, `A4` 69. Octaves run from -1 to 9,
    /// with `#` or `b` after the letter for sharp or flat.
    pub fn midi(&self) -> Result<u8, String> {
        let name = match self {
            Pitch::Midi(n) if *n <= 127 => return Ok(*n),
            Pitch::Midi(n) => return Err(format!("MIDI note {n} is past 127")),
            Pitch::Name(name) => name,
        };
        let bad = || format!("{name:?} isn't a note, such as C4, F#5 or Bb3");
        let mut chars = name.chars();
        let step: i32 = match chars.next().map(|c| c.to_ascii_uppercase()) {
            Some('C') => 0,
            Some('D') => 2,
            Some('E') => 4,
            Some('F') => 5,
            Some('G') => 7,
            Some('A') => 9,
            Some('B') => 11,
            _ => return Err(bad()),
        };
        let rest = chars.as_str();
        let (shift, octave) = match rest.as_bytes().first() {
            Some(b'#') => (1, &rest[1..]),
            Some(b'b') => (-1, &rest[1..]),
            _ => (0, rest),
        };
        let octave: i32 = octave.parse().map_err(|_| bad())?;
        let n = (octave + 1) * 12 + step + shift;
        u8::try_from(n).ok().filter(|n| *n <= 127).ok_or_else(|| format!("{name:?} is out of MIDI's range"))
    }

    /// Its frequency in Hz, in equal temperament with A4 at 440 Hz.
    pub fn hz(&self) -> Result<f32, String> {
        Ok(440.0 * 2f32.powf((self.midi()? as f32 - 69.0) / 12.0))
    }
}

impl Melody {
    /// The sound note `n` plays: the voice, its oscillator at the note's
    /// pitch, held for the note's length, and as loud as its velocity.
    pub fn note_sound(&self, n: &Note) -> Result<Sound, String> {
        let hz = n.note.hz()?;
        let mut nodes = self.voice.clone();
        if let Some(Node::Oscillator { frequency, .. }) = nodes.first_mut() {
            *frequency = hz;
        }
        if n.velocity != 1.0 {
            nodes.push(Node::Gain { gain: n.velocity as f32, envelope: None });
        }
        Ok(Sound { nodes, length: n.length })
    }

    /// Why this melody can't be played, if it can't.
    pub fn check(&self) -> Result<(), String> {
        if self.notes.is_empty() {
            return Err("a melody needs at least one note".into());
        }
        if self.notes.len() > MAX_NOTES {
            return Err(format!("a melody has at most {MAX_NOTES} notes"));
        }
        if self.voice.len() >= MAX_NODES {
            return Err(format!("a melody's voice has at most {} nodes", MAX_NODES - 1));
        }
        for n in &self.notes {
            if !(n.start.is_finite() && n.start >= 0.0 && n.start + n.length <= MAX_LENGTH) {
                return Err(format!("notes must start and end within {MAX_LENGTH} seconds"));
            }
            if !(n.velocity.is_finite() && (0.0..=1.0).contains(&n.velocity)) {
                return Err("velocity must be 0 to 1".into());
            }
            self.note_sound(n)?.check()?;
        }
        Ok(())
    }
}

impl Playable {
    /// What to play, from one of `sound` or `melody`, checked.
    pub fn new(sound: Option<Sound>, melody: Option<Melody>) -> Result<Playable, String> {
        match (sound, melody) {
            (Some(s), None) => s.check().map(|()| Playable::Sound(s)),
            (None, Some(m)) => m.check().map(|()| Playable::Melody(m)),
            _ => Err("give one of sound or melody".into()),
        }
    }

    /// Each sound to play and when it starts, in seconds from now, earliest
    /// first.
    pub fn notes(&self) -> Vec<(f64, Sound)> {
        match self {
            Playable::Sound(s) => vec![(0.0, s.clone())],
            Playable::Melody(m) => {
                let mut notes: Vec<(f64, Sound)> =
                    m.notes.iter().map(|n| (n.start, m.note_sound(n).expect("checked"))).collect();
                notes.sort_by(|a, b| a.0.total_cmp(&b.0));
                notes
            }
        }
    }

    /// How long it plays if not stopped, releases included, in seconds.
    pub fn duration(&self) -> f64 {
        self.notes().iter().map(|(t, s)| t + s.duration()).fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn beep() -> Sound {
        serde_json::from_value(json!({
            "nodes": [
                {"node": "oscillator", "type": "sawtooth", "frequency": 220},
                {"node": "filter", "type": "lowpass", "frequency": 1200, "q": 4},
                {"node": "gain", "gain": 0.3,
                 "envelope": {"attack": 0.01, "decay": 0.1, "sustain": 0.6, "release": 0.3}}
            ],
            "length": 0.4
        }))
        .expect("parses")
    }

    #[test]
    fn reads_web_audio_names() {
        let s = beep();
        assert_eq!(s.nodes[0], Node::Oscillator { wave: Wave::Sawtooth, frequency: 220.0, detune: 0.0 });
        assert_eq!(
            s.nodes[1],
            Node::Filter { kind: FilterType::Lowpass, frequency: 1200.0, q: 4.0, gain: 0.0 }
        );
        assert!(s.check().is_ok());
        assert!((s.duration() - 0.7).abs() < 1e-9);
    }

    #[test]
    fn defaults() {
        let s: Sound = serde_json::from_value(json!({
            "nodes": [{"node": "oscillator", "frequency": 440}, {"node": "gain"}],
            "length": 1
        }))
        .unwrap();
        assert_eq!(s.nodes[0], Node::Oscillator { wave: Wave::Sine, frequency: 440.0, detune: 0.0 });
        assert_eq!(s.nodes[1], Node::Gain { gain: 1.0, envelope: None });
        assert_eq!(s.duration(), 1.0);
    }

    #[test]
    fn refuses_bad_sounds() {
        let short = Envelope { attack: 0.2, decay: 0.3, sustain: 0.5, release: 0.1 };
        let mut s = beep();
        s.nodes[2] = Node::Gain { gain: 1.0, envelope: Some(short) };
        s.length = 0.1;
        assert!((s.duration() - 0.6).abs() < 1e-9, "held through the decay");
        let mut s = beep();
        s.nodes.swap(0, 1);
        assert!(s.check().unwrap_err().contains("oscillator"));
        let mut s = beep();
        s.length = 31.0;
        assert!(s.check().is_err());
        let mut s = beep();
        s.length = f64::NAN;
        assert!(s.check().is_err());
        let mut s = beep();
        s.nodes[2] = Node::Gain { gain: 2.0, envelope: None };
        assert!(s.check().is_err());
        let mut s = beep();
        s.nodes = vec![s.nodes[0].clone(); MAX_NODES + 1];
        assert!(s.check().is_err());
        let s = Sound { nodes: vec![], length: 1.0 };
        assert!(s.check().is_err());
    }

    #[test]
    fn note_names() {
        let midi = |n: &str| Pitch::Name(n.into()).midi();
        assert_eq!(midi("C4"), Ok(60));
        assert_eq!(midi("A4"), Ok(69));
        assert_eq!(midi("c#4"), Ok(61));
        assert_eq!(midi("Db4"), Ok(61));
        assert_eq!(midi("B3"), Ok(59));
        assert_eq!(midi("C-1"), Ok(0));
        assert_eq!(midi("G9"), Ok(127));
        assert!(midi("G#9").is_err());
        assert!(midi("H4").is_err());
        assert!(midi("C").is_err());
        assert!(midi("").is_err());
        assert!((Pitch::Name("A4".into()).hz().unwrap() - 440.0).abs() < 1e-3);
        assert!((Pitch::Midi(72).hz().unwrap() - 523.251).abs() < 1e-2);
        assert!(Pitch::Midi(128).midi().is_err());
    }

    fn arpeggio() -> Melody {
        serde_json::from_value(json!({
            "voice": [
                {"node": "oscillator", "type": "triangle", "frequency": 1},
                {"node": "gain", "gain": 0.5,
                 "envelope": {"attack": 0.01, "decay": 0.05, "sustain": 0.6, "release": 0.1}}
            ],
            "notes": [
                {"note": "G5", "start": 0.24, "length": 0.2, "velocity": 0.5},
                {"note": "C5", "start": 0, "length": 0.1},
                {"note": 64, "start": 0.12, "length": 0.1}
            ]
        }))
        .expect("parses")
    }

    #[test]
    fn melodies_are_timed_notes() {
        let m = arpeggio();
        assert!(m.check().is_ok());
        let p = Playable::new(None, Some(m)).unwrap();
        let notes = p.notes();
        let starts: Vec<f64> = notes.iter().map(|n| n.0).collect();
        assert_eq!(starts, [0.0, 0.12, 0.24], "earliest first");
        let hz = |s: &Sound| match s.nodes[0] {
            Node::Oscillator { frequency, .. } => frequency,
            _ => unreachable!(),
        };
        assert!((hz(&notes[0].1) - 523.25).abs() < 0.01, "C5");
        assert!((hz(&notes[1].1) - 329.63).abs() < 0.01, "MIDI 64 is E4");
        assert_eq!(notes[1].1.nodes.len(), 2, "full velocity adds no gain");
        assert_eq!(notes[2].1.nodes[2], Node::Gain { gain: 0.5, envelope: None }, "velocity");
        // The last note ends at 0.24 + 0.2, released over 0.1.
        assert!((p.duration() - 0.54).abs() < 1e-9);
    }

    #[test]
    fn refuses_bad_melodies() {
        let mut m = arpeggio();
        m.notes[0].note = Pitch::Name("X9".into());
        assert!(m.check().is_err());
        let mut m = arpeggio();
        m.notes[0].start = 29.95;
        assert!(m.check().is_err(), "past the longest");
        let mut m = arpeggio();
        m.notes[0].velocity = 2.0;
        assert!(m.check().is_err());
        let mut m = arpeggio();
        m.notes.clear();
        assert!(m.check().is_err());
        assert!(Playable::new(None, None).is_err());
        assert!(Playable::new(Some(beep()), Some(arpeggio())).is_err());
    }
}
