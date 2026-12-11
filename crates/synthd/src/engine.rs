//! The live engine: a web-audio-api context with no sound device, a tap at its
//! end that takes each rendered block, and a thread that writes those blocks
//! to audiod's pipe.
//!
//! The context renders on its own timer (128 frames at a time). The tap skips
//! silent blocks, so between sounds nothing is written and audiod's ring runs
//! empty, and the context is suspended after [`IDLE`] with nothing playing.

use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use protocol::synth::Sound;
use web_audio_api::context::{AudioContext, AudioContextOptions, AudioContextState, BaseAudioContext};
use web_audio_api::node::AudioNode;
use web_audio_api::worklet::{
    AudioParamValues, AudioWorkletGlobalScope, AudioWorkletNode, AudioWorkletNodeOptions,
    AudioWorkletProcessor,
};

use crate::graph::{self, Built};

/// How far ahead of the context's clock a sound starts, in seconds: time for
/// the render thread to take its nodes.
pub const LEAD: f64 = 0.01;
/// How long the context runs with nothing playing before it's suspended.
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

/// The tap: the last node, handing each block that isn't silent to the pump.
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
        let input = inputs.first().copied().unwrap_or(&[]);
        let Some(left) = input.first() else { return true };
        let right = input.get(1).unwrap_or(left);
        if left.iter().chain(right.iter()).all(|s| *s == 0.0) {
            return true;
        }
        let Ok(mut chunk) = self.ring.write_chunk_uninit(2 * left.len()) else {
            self.stats.dropped.fetch_add(1, Ordering::Relaxed);
            return true;
        };
        let (a, b) = chunk.as_mut_slices();
        let samples = left.iter().zip(right.iter()).flat_map(|(l, r)| [*l, *r]);
        for (slot, s) in a.iter_mut().chain(b.iter_mut()).zip(samples) {
            slot.write(s);
        }
        // SAFETY: every slot of the chunk was written just above (the chunk
        // is 2 * len slots, and the samples are as many).
        unsafe { chunk.commit_all() };
        self.stats.sent.fetch_add(1, Ordering::Relaxed);
        true
    }
}

/// A sound playing.
struct Playing {
    built: Built,
}

pub struct Engine {
    ctx: AudioContext,
    _tap: AudioWorkletNode,
    pub rate: u32,
    playing: HashMap<String, Playing>,
    next: u64,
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
        let (ring, out) = rtrb::RingBuffer::new(2 * (rate as f64 * QUEUED) as usize);
        let stats = Arc::new(Stats::default());
        let tap = AudioWorkletNode::new::<Tap>(
            &ctx,
            AudioWorkletNodeOptions {
                number_of_inputs: 1,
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
        ctx.suspend_sync();
        Engine {
            ctx,
            _tap: tap,
            rate,
            playing: HashMap::new(),
            next: 0,
            idle_since: None,
            stats,
            stop,
            pump: Some(pump),
        }
    }

    /// How many sounds are playing.
    pub fn playing(&self) -> usize {
        self.playing.len()
    }

    /// Play `sound` (checked) now. Returns its id.
    pub fn play(&mut self, sound: &Sound) -> String {
        if self.ctx.state() != AudioContextState::Running {
            self.ctx.resume_sync();
        }
        self.idle_since = None;
        let t0 = self.ctx.current_time() + LEAD;
        let built = graph::build(&self.ctx, sound, &self._tap, t0);
        self.next += 1;
        let id = self.next.to_string();
        self.playing.insert(id.clone(), Playing { built });
        id
    }

    /// Stop sound `id`: whether it was playing.
    pub fn stop(&mut self, id: &str) -> bool {
        let now = self.ctx.current_time();
        match self.playing.get_mut(id) {
            Some(p) => {
                p.built.stop(now);
                true
            }
            None => false,
        }
    }

    /// Let go of the sounds that have ended, and suspend the context once it
    /// has had nothing to play for [`IDLE`].
    pub fn tick(&mut self) {
        let now = self.ctx.current_time();
        self.playing.retain(|_, p| p.built.end + LEAD > now);
        if !self.playing.is_empty() || self.ctx.state() != AudioContextState::Running {
            return;
        }
        let since = *self.idle_since.get_or_insert_with(Instant::now);
        if since.elapsed() >= IDLE {
            self.ctx.suspend_sync();
            self.idle_since = None;
        }
    }

    /// Whether the context is rendering.
    pub fn running(&self) -> bool {
        self.ctx.state() == AudioContextState::Running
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
