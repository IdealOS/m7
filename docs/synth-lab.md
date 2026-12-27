# Synth Lab

Research and plan, recorded 2026-12-11. Tracked in epic
[#650](https://github.com/moxonhq/moxon-os/issues/650) (steps #651 to #657).

Synth Lab makes synth voices, short tones and melodies that apps use as sound
effects and alarms, and an app to design them.

## Summary

Build it on [web-audio-api-rs](https://github.com/orottier/web-audio-api-rs),
running in a new `synthd` service whose output feeds a fourth voice in
audiod's mixer. Apps describe a sound as a small JSON graph (oscillators, ADSR
envelopes, filters, notes) and send it over the bus. They never compute
samples in JS.

One library covers most of the goals: oscillators and ADSR (through AudioParam
automation), short tones and melodies, biquad filters, and most of what Web
Audio does. Audio pipelines are Web Audio graphs. MIDI input is a separate
small crate, [midir](https://docs.rs/crate/midir/) 0.11, on ALSA.

The crate can run without opening a sound device. Its `cpal` feature is
optional, and `sink_id: "none"` runs the graph with no output, so audiod keeps
sole ownership of the speaker.

## Where audio stands today

audiod on main already mixes three voices, and already synthesizes one sound
in code: the chime.

| Voice | What feeds it | Who uses it |
| --- | --- | --- |
| Music | Track documents from db, decoded by symphonia | Music app |
| Sound | One stream from a URL; a new request replaces the old one | videod, speechd (TTS) |
| Chime | Samples computed in `crates/audiod/src/chime.rs`: two sine notes a fifth apart, 0.9 s, with attack and decay | Settings (volume and output test) |

The output is cpal on ALSA at 48 kHz, and each voice reads from a lock-free
`rtrb` ring that the mixer sums without blocking. Apps can't send raw samples
or synth parameters today. They're TypeScript on QuickJS, which is too slow
for per-sample DSP, so synthesis has to happen in Rust. The chime is a small
proof of that pattern: it computes samples in Rust and writes them into its
own ring.

## Engine choice

web-audio-api-rs fits best because "most of what Web Audio can do" is a goal,
and this crate is the Web Audio spec. fundsp is the fallback if the Pi
measurements come out too heavy.

| Crate | Version | What it gives | Fit for Synth Lab |
| --- | --- | --- | --- |
| [web-audio-api](https://docs.rs/crate/web-audio-api/) | 1.8, MIT | Oscillators, gain, biquad and IIR filters, convolver, delay, compressor, wave shaper, panner, analyser, AudioParam automation, AudioWorklet for custom nodes, offline rendering | Best. Spec-shaped, so the TS API can mirror the Web Audio docs. cpal is an optional feature; `sink_id: "none"` renders with no device |
| [fundsp](https://github.com/SamiPerttu/fundsp) | 0.23 | Rust graph notation for DSP: oscillators, envelopes, filters, reverb and more | Good. Small and flexible, but graphs are built in Rust syntax, so apps would need our own JSON format |
| [rsfxr](https://lib.rs/crates/rsfxr) | 0.2.3, Apache-2.0 | sfxr-style random blips: coin, jump, laser | A model for Synth Lab's randomize tool; not a general synth |
| [Glicol](https://github.com/chaosprint/glicol) | not checked | A live-coding music language and engine in Rust | A fun app later; too opinionated for the system engine |
| [midir](https://docs.rs/crate/midir/) | 0.11 | MIDI input and output on ALSA | Needed for MIDI either way |

Web Audio's ADSR isn't a node. It's built from `setValueAtTime`,
`linearRampToValueAtTime` and `setTargetAtTime` calls on a gain's AudioParam,
so a small helper can turn `{attack, decay, sustain, release}` into those
calls.

The `"none"` backend renders on its own wall-clock timer (128 frames every
2.67 ms), not on the sound card's clock. Over a long run the two clocks can
drift, so synthd may need to drop or pad a frame now and then, or audiod may
need to pull.

## Goals mapped to the plan

| Goal | How it's covered | Issue |
| --- | --- | --- |
| A voice from a standard oscillator and ADSR | OscillatorNode (sine, square, saw, triangle, custom wave) into a GainNode with an ADSR helper | #652 |
| Short tones and melodies for sound effects and alarms | A note list (pitch, start, length, velocity) played through a voice, saved as a named sound apps play by id | #653, #654 |
| Playing with filters | BiquadFilterNode (lowpass, highpass, bandpass, notch, peaking, shelves), with cutoff and Q as automatable params | #652, #655 |
| Using an existing synth and audio crate | web-audio-api-rs | #651 |
| Most of what Web Audio can do | The same crate; the bus API mirrors Web Audio node and param names | #652 to #656 |
| Maybe MIDI device support | midir on ALSA in synthd; note-on and note-off drive the current voice | #657 |
| Maybe audio pipelines | A pipeline is a Web Audio graph; Synth Lab edits it as JSON, and later as a node editor | #656 |

## Architecture

```
 Synth Lab app ──save──▶ ┌─ synthd (new service) ──────┐      ┌─ audiod mixer ──────┐
                         │  Sound library              │      │  Music              │
 Any app ───────play───▶ │  Web Audio graph            │─PCM─▶│  Sound (video, TTS) │
                         │  (web-audio-api-rs,         │      │  Chime              │
 MIDI keyboard ─notes──▶ │   no device)                │      │  Synth (new voice)  │
                         │  MIDI input (midir)         │      │        │            │
                         └─────────────────────────────┘      │  cpal on ALSA       │
                                                              └─────────────────────┘
```

synthd is a separate service, so a heavy or broken graph can't stall music or
speech. It renders with `sink_id: "none"` and streams 48 kHz stereo frames to
audiod, which mixes them in a fourth ring next to the chime. Apps talk to
synthd over the bus with JSON: they save sounds to a library and play them by
id, or send a graph directly for previews.

The bus API mirrors Web Audio's names, for example
`{type: "oscillator", wave: "saw", freq: 220}` into
`{type: "filter", kind: "lowpass", cutoff: 1200, q: 4}` into
`{type: "gain", adsr: [0.01, 0.1, 0.6, 0.3]}`, so the Synth Lab app can follow
the MDN Web Audio docs closely.

## Decisions

- **synthd is its own process.** A heavy graph can't stall music or speech.
- **Saved sounds are db documents, like Tracks.** Apps can also ship their own
  sounds as JSON files.
- **Alarms duck the music.** Alarms also play when the volume is at zero, but
  that is a user setting in Settings.
- **sfxr-style random blips are a Synth Lab tool.** A randomize generator in
  the app makes a sound you can tweak and save. It isn't a separate system
  service.

## Steps

1. **[#651](https://github.com/moxonhq/moxon-os/issues/651) Engine spike.** Build
   web-audio-api-rs without cpal, run voices (oscillator, filter, ADSR) with
   `sink_id: "none"`, and pull frames out through an AudioWorklet tap. Measure
   CPU per voice, latency and binary size on the Mac, then on the Pi under the
   lease; compare with fundsp. Done 2026-12-11
   ([results](https://github.com/moxonhq/moxon-os/issues/651#issuecomment-7636155322)).
   On the Pi, with notes scheduled 200 ms ahead, 8 voices use 10% of one core,
   32 voices 25% and 64 voices 48%, with no underruns and render gaps under
   5 ms; the static binary is 3.2 MB. fundsp costs about 2.4 times less per
   voice (0.31% of a core). Scheduling every note up front makes the cost grow
   with the notes waiting, so synthd keeps only a short horizon scheduled.
2. **[#652](https://github.com/moxonhq/moxon-os/issues/652) synthd and the synth
   voice.** The new service, a fourth ring in audiod, and a bus call that plays
   a JSON graph: oscillator, filter, gain with ADSR.
3. **[#653](https://github.com/moxonhq/moxon-os/issues/653) Tones, melodies and the
   sound library.** Note lists, sounds saved as db documents or shipped as JSON
   in an app, and an SDK call apps use for effects and alarms.
4. **[#654](https://github.com/moxonhq/moxon-os/issues/654) Alarms.** Duck the
   music while an alarm plays, with a Settings switch to play alarms even at
   zero volume.
5. **[#655](https://github.com/moxonhq/moxon-os/issues/655) Synth Lab app.** A
   voice editor (waveform, ADSR, filter type, cutoff, Q), an on-screen
   keyboard, a melody strip, and an sfxr-style randomize button, all
   previewing live.
6. **[#656](https://github.com/moxonhq/moxon-os/issues/656) Pipelines.** Effects
   chains (delay, reverb by convolver, compressor), then a node editor if it's
   still wanted.
7. **[#657](https://github.com/moxonhq/moxon-os/issues/657) MIDI.** midir in
   synthd, so a USB keyboard plays the current voice.

Step 1 decides the engine. Step 2 comes next; 3, 5 and 7 need 2; 4 needs 3;
6 needs 2 and fits best after 5.

## Not in scope

ML-generated audio (a Stable Audio–class model is too slow to run live on the
Pi), text to speech (speechd, done), and recording from a microphone.

## Sources

- [web-audio-api-rs on GitHub](https://github.com/orottier/web-audio-api-rs)
  and [on docs.rs](https://docs.rs/crate/web-audio-api/) (optional cpal
  feature, `sink_id: "none"`)
- [fundsp](https://github.com/SamiPerttu/fundsp)
- [midir](https://docs.rs/crate/midir/)
- [rsfxr](https://lib.rs/crates/rsfxr)
- [Glicol](https://github.com/chaosprint/glicol)
- moxonhq/moxon-os main: `crates/audiod/src/chime.rs`, `output.rs`, `lib.rs`;
  `crates/protocol/src/audio.rs`
