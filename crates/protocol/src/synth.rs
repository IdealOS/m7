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

/// synthd's methods.
///
/// | method | params         | result |
/// |--------|----------------|--------|
/// | `play` | [`PlayParams`] | [`PlayResult`], as soon as it starts |
/// | `stop` | [`StopParams`] | null: the sound fades out over its release, or stops at once with no envelope |
pub mod method {
    pub const PLAY: &str = "play";
    pub const STOP: &str = "stop";
}

/// synthd's error codes, besides the bus's.
pub mod code {
    /// [`super::MAX_PLAYING`] sounds are already playing.
    pub const TOO_MANY: &str = "too_many";
    /// No sound with that id is playing.
    pub const NOT_FOUND: &str = "not_found";
    /// audiod isn't taking synthd's sound yet (it hasn't started, or its
    /// output is changing).
    pub const NO_OUTPUT: &str = "no_output";
}

/// An oscillator's wave, as Web Audio's `OscillatorNode.type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
pub struct Sound {
    pub nodes: Vec<Node>,
    pub length: f64,
}

/// `play`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlayParams {
    pub sound: Sound,
}

/// `play`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlayResult {
    /// What `stop` takes.
    pub id: String,
    /// How long it plays if not stopped, release included, in seconds.
    pub duration: f64,
}

/// `stop`'s params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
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
}
