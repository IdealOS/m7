//! The live engine: a web-audio-api context with no sound device, a tap at its
//! end that takes each rendered block, and a thread that writes those blocks
//! to audiod's pipe.
//!
//! The context renders on its own timer (128 frames at a time). The tap skips
//! silent blocks, so between sounds nothing is written and audiod's ring runs
//! empty. After [`IDLE`] with nothing playing, [`Engine::tick`] says so, and
//! the service drops the engine: suspending the context isn't enough, as
//! web-audio-api-rs's "none" backend still wakes every render quantum while
//! suspended (375 times a second, about 2% of a Pi 4 core).

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protocol::synth::{Playable, Sound};
use web_audio_api::context::{AudioContext, AudioContextOptions, BaseAudioContext};
use web_audio_api::node::AudioNode;
use web_audio_api::worklet::{
    AudioParamValues, AudioWorkletGlobalScope, AudioWorkletNode, AudioWorkletNodeOptions,
    AudioWorkletProcessor,
};

use crate::graph::{self, Built};

/// How far ahead of the context's clock a sound starts, in seconds: time for
/// the render thread to take its nodes.
pub const LEAD: f64 = 0.01;
/// How long an engine runs with nothing playing before it's let go of.
pub const IDLE: Duration = Duration::from_secs(2);
/// The most sound waiting between the tap and the pipe, in seconds. More is
/// dropped (counted in [`Stats::dropped`]).
const QUEUED: f64 = 0.05;

/// Where the engine writes: audiod's pipe, once there is one.
pub type Sink = Arc<Mutex<Option<File>>>;

/// What the engine has done, for the log and tests.
#[derive(Default)]
pub struct Stats {
    /// Blocks rendered.
    pub blocks: AtomicU64,
    /// Blocks sent on (not silent).
    pub sent: AtomicU64,
    /// Blocks dropped: the pipe was behind.
    pub dropped: AtomicU64,
}

/// The frames of a render quantum.
const RENDER_QUANTUM: usize = 128;
/// The tap's input that plain sound effects play into.
pub const EFFECTS: usize = 0;
/// The tap's input that alarms play into: audiod ducks the music under them
/// (see `protocol::audio::SynthOpened`).
pub const ALARMS: usize = 1;

/// The tap: the last node, with an input for effects and one for alarms,
/// handing each block that isn't silent to the pump as frames of four.
struct Tap {
    ring: rtrb::Producer<f32>,
    stats: Arc<Stats>,
}

impl AudioWorkletProcessor for Tap {
    type ProcessorOptions = (rtrb::Producer<f32>, Arc<Stats>);

    fn constructor((ring, stats): Self::ProcessorOptions) -> Self {
        Tap { ring, stats }
    }

    fn process<'a, 'b>(
        &mut self,
        inputs: &'b [&'a [&'a [f32]]],
        _outputs: &'b mut [&'a mut [&'a mut [f32]]],
        _params: AudioParamValues<'b>,
        _scope: &'b AudioWorkletGlobalScope,
    ) -> bool {
        self.stats.blocks.fetch_add(1, Ordering::Relaxed);
        const SILENT: [f32; RENDER_QUANTUM] = [0.0; RENDER_QUANTUM];
        // Each input's left and right; an input with nothing connected is
        // silent (and may come with no channels, or one).
        let channels = |i: usize| -> (&[f32], &[f32]) {
            let input = inputs.get(i).copied().unwrap_or(&[]);
            let left = input.first().copied().unwrap_or(&SILENT);
            (left, input.get(1).copied().unwrap_or(left))
        };
        let (el, er) = channels(EFFECTS);
        let (al, ar) = channels(ALARMS);
        let frames = el.len().min(er.len()).min(al.len()).min(ar.len());
        if [el, er, al, ar].iter().all(|c| c.iter().all(|s| *s == 0.0)) {
            return true;
        }
        let Ok(mut chunk) = self.ring.write_chunk_uninit(4 * frames) else {
            self.stats.dropped.fetch_add(1, Ordering::Relaxed);
            return true;
        };
        let (a, b) = chunk.as_mut_slices();
        let samples = (0..frames).flat_map(|i| [el[i], er[i], al[i], ar[i]]);
        for (slot, s) in a.iter_mut().chain(b.iter_mut()).zip(samples) {
            slot.write(s);
        }
        // SAFETY: every slot of the chunk was written just above (the chunk
        // is 4 * frames slots, and the samples are as many).
        unsafe { chunk.commit_all() };
        self.stats.sent.fetch_add(1, Ordering::Relaxed);
        true
    }
}

/// How far ahead a melody's notes are built, in seconds. Building every note
/// up front costs more as they wait in the graph (the #651 spike), so each is
/// built shortly before it starts; [`Engine::tick`] runs often enough.
pub const HORIZON: f64 = 0.5;

/// A sound or melody playing.
struct Playing {
    /// The notes built, until they've ended.
    built: Vec<Built>,
    /// Notes still to build, and when each starts, earliest first.
    pending: VecDeque<(f64, Sound)>,
    /// When it ends if not stopped, on the context's clock.
    end: f64,
    /// The tap's input it plays into: [`EFFECTS`] or [`ALARMS`].
    input: usize,
}

pub struct Engine {
    ctx: AudioContext,
    _tap: AudioWorkletNode,
    pub rate: u32,
    playing: HashMap<String, Playing>,
    /// When the last sound ended, while the context still runs.
    idle_since: Option<Instant>,
    pub stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    pump: Option<JoinHandle<()>>,
}

impl Engine {
    /// Start an engine rendering at `rate` Hz, writing to `sink`.
    pub fn new(rate: u32, sink: Sink) -> Engine {
        let ctx = AudioContext::new(AudioContextOptions {
            sink_id: "none".into(),
            sample_rate: Some(rate as f32),
            ..Default::default()
        });
        let (ring, out) = rtrb::RingBuffer::new(4 * (rate as f64 * QUEUED) as usize);
        let stats = Arc::new(Stats::default());
        let tap = AudioWorkletNode::new::<Tap>(
            &ctx,
            AudioWorkletNodeOptions {
                number_of_inputs: 2,
                number_of_outputs: 1,
                output_channel_count: vec![2],
                parameter_data: Default::default(),
                processor_options: (ring, stats.clone()),
                audio_node_options: Default::default(),
            },
        );
        // Only so the context renders it: the tap's own output is silent.
        tap.connect(&ctx.destination());
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let pump = std::thread::Builder::new()
            .name("synth-out".into())
            .spawn(move || pump(out, sink, &flag))
            .expect("start the synth output thread");
        Engine {
            ctx,
            _tap: tap,
            rate,
            playing: HashMap::new(),
            idle_since: None,
            stats,
            stop,
            pump: Some(pump),
        }
    }

    /// How many of sound `id`'s notes are still to build, if it's playing.
    #[doc(hidden)]
    pub fn waiting(&self, id: &str) -> Option<usize> {
        self.playing.get(id).map(|p| p.pending.len())
    }

    /// How many sounds are playing.
    pub fn playing(&self) -> usize {
        self.playing.len()
    }

    /// Play `what` (checked) now, as sound `id`: into the alarms' input of
    /// the tap if `alarm`, else the effects'.
    pub fn play(&mut self, id: String, what: &Playable, alarm: bool) {
        self.idle_since = None;
        let now = self.ctx.current_time();
        let t0 = now + LEAD;
        let pending = what.notes().into_iter().map(|(t, s)| (t0 + t, s)).collect();
        let input = if alarm { ALARMS } else { EFFECTS };
        let mut p = Playing { built: Vec::new(), pending, end: t0 + what.duration(), input };
        self.build_due(&mut p, now);
        self.playing.insert(id, p);
    }

    /// Build `p`'s notes that start within [`HORIZON`] of `now`.
    fn build_due(&self, p: &mut Playing, now: f64) {
        while p.pending.front().is_some_and(|(t, _)| *t < now + HORIZON) {
            let (t, sound) = p.pending.pop_front().expect("checked");
            p.built.push(graph::build(&self.ctx, &sound, &self._tap, p.input, t.max(now)));
        }
    }

    /// Stop sound `id`: whether it was playing.
    pub fn stop(&mut self, id: &str) -> bool {
        let now = self.ctx.current_time();
        match self.playing.get_mut(id) {
            Some(p) => {
                p.pending.clear();
                p.end = p.built.iter_mut().map(|b| b.stop(now)).fold(now, f64::max);
                true
            }
            None => false,
        }
    }

    /// Let go of the sounds that have ended. Returns whether it has had
    /// nothing to play for [`IDLE`].
    pub fn tick(&mut self) -> bool {
        let now = self.ctx.current_time();
        self.playing.retain(|_, p| p.end + LEAD > now);
        let mut playing = std::mem::take(&mut self.playing);
        for p in playing.values_mut() {
            p.built.retain(|b| b.end + LEAD > now);
            self.build_due(p, now);
        }
        self.playing = playing;
        if !self.playing.is_empty() {
            self.idle_since = None;
            return false;
        }
        self.idle_since.get_or_insert_with(Instant::now).elapsed() >= IDLE
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.ctx.close_sync();
        self.stop.store(true, Ordering::Relaxed);
        if let Some(p) = self.pump.take() {
            let _ = p.join();
        }
    }
}

/// Write what the tap took to `sink` until `stop`; with no sink, drop it.
fn pump(mut ring: rtrb::Consumer<f32>, sink: Sink, stop: &AtomicBool) {
    let mut bytes = Vec::with_capacity(4 * ring.buffer().capacity());
    while !stop.load(Ordering::Relaxed) {
        let n = ring.slots();
        if n == 0 {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        bytes.clear();
        if let Ok(chunk) = ring.read_chunk(n) {
            let (a, b) = chunk.as_slices();
            bytes.extend(a.iter().chain(b).flat_map(|s| s.to_le_bytes()));
            chunk.commit_all();
        }
        let mut sink = sink.lock().unwrap();
        if let Some(file) = sink.as_mut()
            && let Err(e) = file.write_all(&bytes)
        {
            log::warn!("synthd: writing to audiod: {e}");
            *sink = None;
        }
    }
}
