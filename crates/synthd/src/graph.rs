//! A [`Sound`] built as Web Audio nodes, and the envelope (ADSR) helper.
//!
//! Building is generic over the context, so tests render a sound offline
//! (`OfflineAudioContext`) with the same code that plays it live.

use protocol::synth::{Envelope, FilterType, Node, Sound, Wave};
use web_audio_api::AudioParam;
use web_audio_api::context::BaseAudioContext;
use web_audio_api::node::{
    AudioNode, AudioScheduledSourceNode, BiquadFilterNode, BiquadFilterType, GainNode, OscillatorNode,
    OscillatorType,
};

/// The shortest fade when a sound with no envelope is stopped, in seconds: so
/// it doesn't click.
pub const FADE: f64 = 0.01;

/// A sound's nodes, connected and started: kept to stop it early.
pub struct Built {
    source: OscillatorNode,
    /// Each gain, with its loudness and envelope.
    gains: Vec<(GainNode, f32, Option<Envelope>)>,
    /// The filters, kept only so the sound holds all its nodes.
    _filters: Vec<BiquadFilterNode>,
    /// When it starts and its length, on the context's clock.
    t0: f64,
    length: f64,
    /// When it ends if not stopped, on the context's clock.
    pub end: f64,
}

fn wave(w: Wave) -> OscillatorType {
    match w {
        Wave::Sine => OscillatorType::Sine,
        Wave::Square => OscillatorType::Square,
        Wave::Sawtooth => OscillatorType::Sawtooth,
        Wave::Triangle => OscillatorType::Triangle,
    }
}

fn filter_type(f: FilterType) -> BiquadFilterType {
    match f {
        FilterType::Lowpass => BiquadFilterType::Lowpass,
        FilterType::Highpass => BiquadFilterType::Highpass,
        FilterType::Bandpass => BiquadFilterType::Bandpass,
        FilterType::Lowshelf => BiquadFilterType::Lowshelf,
        FilterType::Highshelf => BiquadFilterType::Highshelf,
        FilterType::Peaking => BiquadFilterType::Peaking,
        FilterType::Notch => BiquadFilterType::Notch,
        FilterType::Allpass => BiquadFilterType::Allpass,
    }
}

/// Shape `param` by `e`: from 0 at `t0` up to `peak` over the attack, down to
/// `sustain` of it over the decay, held, and from `t0 + e.off(length)` down to 0
/// over the release. Returns when it's back at 0.
pub fn envelope(param: &AudioParam, peak: f32, e: &Envelope, t0: f64, length: f64) -> f64 {
    let sustain = peak * e.sustain as f32;
    let off = t0 + e.off(length);
    param.set_value_at_time(0.0, t0);
    param.linear_ramp_to_value_at_time(peak, t0 + e.attack);
    param.linear_ramp_to_value_at_time(sustain, t0 + e.attack + e.decay);
    param.set_value_at_time(sustain, off);
    param.linear_ramp_to_value_at_time(0.0, off + e.release);
    off + e.release
}

/// Build `sound` in `ctx`, playing into `out`'s input `input` from `t0` (on
/// the context's clock). The sound must have passed [`Sound::check`].
pub fn build<C: BaseAudioContext>(
    ctx: &C,
    sound: &Sound,
    out: &dyn AudioNode,
    input: usize,
    t0: f64,
) -> Built {
    let Node::Oscillator { wave: w, frequency, detune } = sound.nodes[0] else {
        unreachable!("checked: the first node is an oscillator")
    };
    let mut source = ctx.create_oscillator();
    source.set_type(wave(w));
    source.frequency().set_value(frequency);
    source.detune().set_value(detune);
    // Each effect, made first, then connected in order.
    let steps: Vec<Step> = sound.nodes[1..]
        .iter()
        .map(|node| match *node {
            Node::Oscillator { .. } => unreachable!("checked: only the first node is an oscillator"),
            Node::Filter { kind, frequency, q, gain } => {
                let mut f = ctx.create_biquad_filter();
                f.set_type(filter_type(kind));
                f.frequency().set_value(frequency);
                f.q().set_value(q);
                f.gain().set_value(gain);
                Step::Filter(f)
            }
            Node::Gain { gain, envelope: e } => {
                let g = ctx.create_gain();
                match &e {
                    Some(e) => {
                        g.gain().set_value(0.0);
                        envelope(g.gain(), gain, e, t0, sound.length);
                    }
                    None => {
                        g.gain().set_value(gain);
                    }
                }
                Step::Gain(g, gain, e)
            }
        })
        .collect();
    let mut prev: &dyn AudioNode = &source;
    for step in &steps {
        prev.connect(step.node());
        prev = step.node();
    }
    prev.connect_from_output_to_input(out, 0, input);
    let end = t0 + sound.duration();
    source.start_at(t0);
    source.stop_at(end);
    let mut gains = Vec::new();
    let mut filters = Vec::new();
    for step in steps {
        match step {
            Step::Filter(f) => filters.push(f),
            Step::Gain(g, gain, e) => gains.push((g, gain, e)),
        }
    }
    Built { source, gains, _filters: filters, t0, length: sound.length, end }
}

/// An effect node of a sound.
enum Step {
    Filter(BiquadFilterNode),
    Gain(GainNode, f32, Option<Envelope>),
}

impl Step {
    fn node(&self) -> &dyn AudioNode {
        match self {
            Step::Filter(f) => f,
            Step::Gain(g, ..) => g,
        }
    }
}

impl Built {
    /// Stop it from `now`: each envelope releases from where it is, and gains
    /// without one fade over [`FADE`]. Returns when it has stopped.
    ///
    /// The level to release from is worked out here ([`level`]) and set,
    /// rather than left to `cancel_and_hold_at_time`, which in
    /// web-audio-api-rs 1.8 doesn't hold mid-ramp: the release would ramp from
    /// the last event instead.
    pub fn stop(&mut self, now: f64) -> f64 {
        let now = now.max(self.t0);
        let mut end = now + FADE;
        for (g, gain, e) in &self.gains {
            let (from, release) = match e {
                Some(e) => (level(e, *gain, now - self.t0, self.length), e.release.max(FADE)),
                None => (*gain, FADE),
            };
            g.gain().cancel_scheduled_values(now);
            g.gain().set_value_at_time(from, now);
            g.gain().linear_ramp_to_value_at_time(0.0, now + release);
            end = end.max(now + release);
        }
        if end < self.end {
            self.source.stop_at(end);
            self.end = end;
        }
        self.end
    }
}

/// The level of envelope `e` peaking at `peak`, `t` seconds into a sound held
/// `length` seconds: what [`envelope`] schedules.
pub fn level(e: &Envelope, peak: f32, t: f64, length: f64) -> f32 {
    let sustain = peak * e.sustain as f32;
    let off = e.off(length);
    let lerp = |a: f32, b: f32, x: f64| a + (b - a) * x.clamp(0.0, 1.0) as f32;
    if t < 0.0 {
        0.0
    } else if t < e.attack {
        lerp(0.0, peak, t / e.attack)
    } else if t < e.attack + e.decay {
        lerp(peak, sustain, (t - e.attack) / e.decay)
    } else if t < off {
        sustain
    } else if t < off + e.release {
        lerp(sustain, 0.0, (t - off) / e.release)
    } else {
        0.0
    }
}
