//! Playing music: `audiod` plays `Track` documents and owns the queue.
//!
//! audiod claims `audio`, and apps reach it with the `service:audio` grant. It
//! reads tracks as the app that asked (db's `as`), so an app can only queue the
//! tracks it may read; system services and tools act with audiod's own rights.
//! Playback lives in the service, not in an app, so music keeps playing when the
//! app that started it closes or stalls; an app, the top bar and `osctl` are all
//! remote controls, and follow what's playing with `watch`.
//!
//! The queue is in play order. Turning shuffle on shuffles what comes after the
//! current track, and turning it off puts the original order back. When a track
//! plays to its end, audiod adds one to its `playCount` and sets `lastPlayed`.
//!
//! Two `Setting` documents, which Settings writes, steer it, and it follows
//! them as they change: [`OUTPUT_KEY`] picks the sound output (one of those
//! `outputs` lists, by id; missing or `null` for the system's default), and
//! [`LEVELING_KEY`] how loud tracks play ([`Leveling`]).
//!
//! Besides music, audiod plays a video's sound (`sound`), for videod: one at a
//! time, summed with the music by the mixer, though music pauses when a video's
//! sound starts playing. videod hands over the video's file (or for a stream from
//! a Jellyfin server, its address, read over HTTP); audiod plays its
//! audio track and streams back a [`SoundEvent::Clock`] whenever that changes,
//! and once a second while it plays. The clock is what's heard (the output's
//! latency taken off), on [`monotonic_ns`]'s timeline, so videod shows each frame
//! when its moment is heard.
//!
//! audiod also records from a microphone (`record`), for one caller at a time: an
//! app needs the `microphone` capability besides `service:audio`, and
//! [`AudioStatus::recording`] names whoever is listening. [`INPUT_KEY`] picks the
//! microphone (one of those `inputs` lists).

use serde::{Deserialize, Serialize};

/// The name audiod claims.
pub const SERVICE: &str = "audio";

/// Most tracks the queue holds.
pub const MAX_QUEUE: usize = 10_000;

/// The `Setting` whose value is the id of the sound output to play to (as
/// `outputs` gives it), or `null` for the system's default.
pub const OUTPUT_KEY: &str = "audio.output";
/// The `Setting` whose value is a [`Leveling`]: `"off"`, `"track"` or `"album"`.
pub const LEVELING_KEY: &str = "audio.leveling";
/// The `Setting` whose value says whether audiod plays to a Bluetooth headset
/// as it connects (and goes back to [`OUTPUT_KEY`]'s output, paused, as it
/// leaves): `true`, as when there's no setting, or `false`. The switch
/// doesn't change [`OUTPUT_KEY`].
pub const AUTO_SWITCH_KEY: &str = "audio.auto_switch";
/// The `Setting` whose value says whether alarms (synthd's sounds played as
/// alarms) are heard at volume 0, at [`ALARM_FLOOR`]: `true`, or `false` as
/// when there's no setting.
pub const ALARMS_AT_ZERO_KEY: &str = "audio.alarms_at_zero";
/// The volume, 0 to 1 as the dial goes, that alarms play at at least with
/// [`ALARMS_AT_ZERO_KEY`] on.
pub const ALARM_FLOOR: f32 = 0.5;

/// The `Setting` whose value is the id of the microphone to record from (as
/// `inputs` gives it), or `null` for the first one there is.
pub const INPUT_KEY: &str = "audio.input";

/// audiod's methods.
///
/// | method     | params            | result |
/// |------------|-------------------|--------|
/// | `status`   | none              | [`AudioStatus`] |
/// | `watch`    | none              | streamed [`AudioStatus`]es: now, then each change |
/// | `play`     | [`PlayParams`]    | [`AudioStatus`]: the queue replaced, playing |
/// | `enqueue`  | [`EnqueueParams`] | [`AudioStatus`] |
/// | `pause`    | none              | [`AudioStatus`] |
/// | `resume`   | none              | [`AudioStatus`] |
/// | `toggle`   | none              | [`AudioStatus`]: paused if playing, else playing |
/// | `stop`     | none              | [`AudioStatus`]: stopped, the queue kept |
/// | `next`     | none              | [`AudioStatus`] |
/// | `previous` | none              | [`AudioStatus`]: back to the start of the track, or to the one before if near its start |
/// | `jump`     | [`IndexParams`]   | [`AudioStatus`]: playing that queue entry |
/// | `remove`   | [`IndexParams`]   | [`AudioStatus`] |
/// | `clear`    | none              | [`AudioStatus`]: stopped, the queue empty |
/// | `seek`     | [`SeekParams`]    | [`AudioStatus`] |
/// | `volume`   | [`VolumeParams`]  | [`AudioStatus`] |
/// | `shuffle`  | [`ShuffleParams`] | [`AudioStatus`] |
/// | `repeat`   | [`RepeatParams`]  | [`AudioStatus`] |
/// | `outputs`  | none              | [`OutputsResult`]: the sound outputs there are now |
/// | `chime`    | none              | [`AudioStatus`]: a short chime played over whatever plays, at the volume, so an output or a volume can be heard as it's chosen |
/// | `sound`    | none, and the video's file as a descriptor; [`SoundFileParams`] and a socket; or [`SoundParams`] | streamed [`SoundEvent`]s; services only, not apps |
/// | `sound_set`| [`SoundSetParams`]| null |
/// | `synth`    | none, and the reading end of a pipe as a descriptor | streamed: one [`SynthOpened`], then nothing until it ends; services only, not apps (synthd) |
/// | `samples`  | none, and the reading end of a pipe as a descriptor | streamed: one [`SamplesOpened`], then nothing until it ends |
/// | `inputs`   | none              | [`InputsResult`]: the microphones there are now |
/// | `record`   | [`RecordParams`], and the writing end of a pipe as a descriptor | streamed: one [`RecordOpened`], then nothing until it ends; apps need the `microphone` capability |
/// | `tap`      | none, and the writing end of a pipe as a descriptor | streamed: one [`TapOpened`], then nothing until it ends; services only, not apps (the compositor, for recordings of the screen) |
pub mod method {
    pub const STATUS: &str = "status";
    pub const WATCH: &str = "watch";
    pub const PLAY: &str = "play";
    pub const ENQUEUE: &str = "enqueue";
    pub const PAUSE: &str = "pause";
    pub const RESUME: &str = "resume";
    pub const TOGGLE: &str = "toggle";
    pub const STOP: &str = "stop";
    pub const NEXT: &str = "next";
    pub const PREVIOUS: &str = "previous";
    pub const JUMP: &str = "jump";
    pub const REMOVE: &str = "remove";
    pub const CLEAR: &str = "clear";
    pub const SEEK: &str = "seek";
    pub const VOLUME: &str = "volume";
    pub const SHUFFLE: &str = "shuffle";
    pub const REPEAT: &str = "repeat";
    pub const OUTPUTS: &str = "outputs";
    pub const SOUND: &str = "sound";
    pub const CHIME: &str = "chime";
    pub const SOUND_SET: &str = "sound_set";
    pub const SYNTH: &str = "synth";
    pub const SAMPLES: &str = "samples";
    pub const INPUTS: &str = "inputs";
    pub const TAP: &str = "tap";
    pub const RECORD: &str = "record";
}

/// Error codes audiod sends, besides the broker's.
pub mod code {
    /// A track id that isn't a `Track` the caller may read, or a queue index past
    /// the end.
    pub const NOT_FOUND: &str = "not_found";
    /// Nothing is queued.
    pub const EMPTY: &str = "empty";
    /// More than [`super::MAX_QUEUE`] tracks, or [`super::MAX_SAMPLES`] `samples` streams.
    pub const TOO_MANY: &str = "too_many";
    /// The file given to `sound` has no audio audiod can play.
    pub const NO_SOUND: &str = "no_sound";
    /// A newer `sound` (or `tap`) took over: this one's stream ends with it.
    pub const REPLACED: &str = "replaced";
    /// The sound output changed (and maybe its rate): a `synth` or `samples`
    /// stream ends, to be opened again.
    pub const OUTPUT_CHANGED: &str = "output_changed";
    /// There's no microphone, or it couldn't be opened, or it went away while
    /// recording.
    pub const NO_INPUT: &str = "no_input";
    /// Something else is recording: one caller has the microphone at a time.
    pub const BUSY: &str = "busy";
}

/// The first part of `synth`'s stream. The pipe given to `synth` carries
/// frames of four `f32`s, little-endian, at `rate` Hz: the effects' left and
/// right, then the alarms' left and right. audiod mixes them over the rest
/// as they come: the effects at the volume, and the alarms at it too (or at
/// [`ALARM_FLOOR`] at least, with [`ALARMS_AT_ZERO_KEY`] on), with the music
/// and a video's sound ducked while alarms are heard. It reads only as fast as
/// it plays, keeping little queued, so the pipe fills and the writer waits.
/// A newer `synth` replaces it, and the stream ends when the pipe closes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SynthOpened {
    pub rate: u32,
}

/// Most `samples` streams open at once, between all apps.
pub const MAX_SAMPLES: usize = 4;

/// The first part of `samples`' stream: sound an app makes as it goes, such as
/// a game's. The pipe given to `samples` carries stereo frames of two `f32`s,
/// little-endian, at `rate` Hz. audiod mixes them over the rest at the volume,
/// ducked under alarms as music is. It reads as `synth` does ([`SynthOpened`]),
/// and what doesn't come in time is silence. Up to [`MAX_SAMPLES`] play at once.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SamplesOpened {
    pub rate: u32,
}

/// The rate `record` gives when none is asked for: what speech recognition takes.
pub const RECORD_RATE: u32 = 16_000;
/// The rates `record` can be asked for, lowest and highest.
pub const RECORD_RATES: (u32, u32) = (8_000, 48_000);

/// Params of `record`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecordParams {
    /// Samples a second, within [`RECORD_RATES`] (default [`RECORD_RATE`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate: Option<u32>,
    /// The app a service is recording for (speechd, when an app asks it to
    /// listen). That app must hold `microphone`, as if it had asked itself, and
    /// it's who `status` says is recording. An app's own requests are always for
    /// itself, whatever this says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_app: Option<String>,
}

/// The first part of `record`'s stream. audiod writes mono `f32` samples,
/// little-endian, at `rate` Hz to the pipe given to `record`, as they're
/// heard, whatever the microphone's own rate and channels. It never waits for
/// the reader: sound that doesn't fit in the pipe is dropped. Recording stops when
/// the stream is cancelled or the pipe's other end is closed, and the stream ends
/// with [`code::NO_INPUT`] if the microphone goes away.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RecordOpened {
    pub rate: u32,
    /// The microphone's name.
    pub input: String,
}

/// The rate `tap` gives, whatever the output's.
pub const TAP_RATE: u32 = 48_000;

/// The first part of `tap`'s stream. audiod writes what it's playing to the pipe given
/// to `tap`: everything it mixes, as if the volume were all the way up, in
/// [`TapBlock`]s. While the output is closed there are none, and one's time may be
/// later than the last one's end. It never waits for the reader: blocks that don't fit
/// in the pipe are dropped. It goes on when the output changes, and stops when the
/// stream is cancelled, the pipe's other end is closed or a newer `tap` replaces it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct TapOpened {
    /// [`TAP_RATE`].
    pub rate: u32,
}

/// Some of what's playing. In the pipe it's [`tap_header`], and then the samples.
#[derive(Debug, Clone, PartialEq)]
pub struct TapBlock {
    /// When its first frame is heard, as [`monotonic_ns`] has it.
    pub at: u64,
    /// Stereo, at [`TAP_RATE`].
    pub samples: Vec<f32>,
}

/// What's before a block's samples: its time and its frames, little-endian, as the
/// samples are.
pub fn tap_header(at: u64, frames: u32) -> [u8; 12] {
    let mut head = [0; 12];
    head[..8].copy_from_slice(&at.to_le_bytes());
    head[8..].copy_from_slice(&frames.to_le_bytes());
    head
}

impl TapBlock {
    /// The next block from `pipe`, or `None` once it's closed.
    pub fn read(pipe: &mut impl std::io::Read) -> std::io::Result<Option<TapBlock>> {
        let mut head = [0; 12];
        match pipe.read_exact(&mut head) {
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
            r => r?,
        }
        let at = u64::from_le_bytes(head[..8].try_into().expect("eight bytes"));
        let frames = u32::from_le_bytes(head[8..].try_into().expect("four bytes"));
        // No more than a second comes at once.
        if frames > TAP_RATE {
            return Err(std::io::Error::other(format!("a block of {frames} frames")));
        }
        let mut bytes = vec![0; 8 * frames as usize];
        pipe.read_exact(&mut bytes)?;
        let samples = bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
        Ok(Some(TapBlock { at, samples }))
    }
}

/// Now on the system's monotonic clock (`CLOCK_MONOTONIC`), in nanoseconds: the
/// timeline [`SoundEvent::Clock`] is on, the same in every process.
pub fn monotonic_ns() -> u64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid timespec for the call to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut t) };
    (t.tv_sec as u64).saturating_mul(1_000_000_000).saturating_add(t.tv_nsec as u64)
}

/// Each part of `sound`'s stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SoundEvent {
    /// The sound is ready, paused at the start: `id` steers it (`sound_set`).
    Opened {
        id: String,
        /// Seconds, if the file says.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration: Option<f64>,
    },
    /// What's heard: `position` seconds into the sound at `at` ([`monotonic_ns`]).
    /// While `playing`, add the time since `at`. `seq` is the last `sound_set`'s,
    /// so a clock from before a set can be told apart.
    Clock {
        position: f64,
        at: u64,
        playing: bool,
        #[serde(default)]
        seq: u64,
    },
    /// It played to its end, and is paused there.
    Ended,
}

/// Params of `sound` with a descriptor that isn't the file but a socket to read it
/// through: a film videod downloads, which audiod has the sound of from the same
/// download (`httpfile`'s `Served`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SoundFileParams {
    pub served: bool,
}

/// Params of `sound` without a descriptor: the address of a live stream the server
/// makes as it's read (a Jellyfin server converting a film's sound), which can't
/// seek: to play from a time, audiod asks for it again with the query parameter
/// `start` set to the time in 100 ns ticks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SoundParams {
    pub url: String,
    pub start: String,
    /// Where the stream's first sound is in the video's time, in
    /// seconds (a film's sound often starts a little after its picture), since a
    /// live stream doesn't say. A file says itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<f64>,
}

/// Params of `sound_set`: play or pause a video's sound from `position` seconds.
/// A position close to where it is already just plays or pauses it there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SoundSetParams {
    pub id: String,
    pub position: f64,
    pub playing: bool,
    /// The caller's count of its sets, echoed in each [`SoundEvent::Clock`] after.
    #[serde(default)]
    pub seq: u64,
}

/// Whether music is playing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum PlayState {
    Playing,
    Paused,
    /// Nothing playing: never started, stopped, or the queue ran out.
    Stopped,
}

/// What happens at the end of the queue, or of a track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Repeat {
    /// Stop after the last track.
    #[default]
    Off,
    /// Start the queue again after the last track.
    All,
    /// Play the current track again and again.
    One,
}

/// How audiod evens out loudness between tracks, from their ReplayGain tags. A
/// track without them plays as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Leveling {
    /// Every track as it was mastered.
    Off,
    /// Each track at the same loudness.
    #[default]
    Track,
    /// Each album at the same loudness, its tracks as loud as each other as the
    /// album has them (a track without an album gain is levelled on its own).
    Album,
}

/// A sound output audiod can play to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OutputDevice {
    /// What the `audio.output` setting holds to choose it.
    pub id: String,
    /// What to show: "Headphones", "HDMI 1", a USB device's name.
    pub name: String,
    /// What sort of thing it plays through, to show an icon for (`other`
    /// when it isn't known).
    #[serde(default)]
    pub kind: OutputKind,
}

/// What sort of thing a sound output plays through.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum OutputKind {
    /// An HDMI port: the sound plays from the display or TV plugged in there.
    Hdmi,
    /// A headphone jack (the Raspberry Pi's 3.5 mm socket).
    Headphones,
    /// A Bluetooth headset or speaker.
    Bluetooth,
    /// A USB sound card, headset or speaker.
    Usb,
    /// Anything else, or not known.
    #[default]
    Other,
}

/// Result of `outputs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OutputsResult {
    pub outputs: Vec<OutputDevice>,
    /// The id of the one playing now, if it's one of them (not the system's
    /// default, or nowhere).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// A microphone audiod can record from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputDevice {
    /// What the `audio.input` setting holds to choose it.
    pub id: String,
    /// What to show: a USB headset's name.
    pub name: String,
    /// What sort of thing it is, to show an icon for.
    #[serde(default)]
    pub kind: OutputKind,
}

/// Result of `inputs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputsResult {
    pub inputs: Vec<InputDevice>,
    /// The id of the one `record` would use now, if there's one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// One entry of the queue: a track and what to show for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct QueueItem {
    /// The `Track` document's id.
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// Seconds, from its tags.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// Its cover's blob hash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artwork: Option<String>,
}

/// Result of most methods, and each part of `watch`.
///
/// Where the current track is: `position` seconds at `at` (milliseconds since the
/// Unix epoch). While playing, add the time since `at`; watchers aren't sent a
/// part for every second that passes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AudioStatus {
    pub state: PlayState,
    /// In play order.
    pub queue: Vec<QueueItem>,
    /// The index in `queue` of the track playing, paused, or to play next when
    /// stopped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<u32>,
    pub position: f64,
    pub at: i64,
    /// The current track's length in seconds, from its audio once it's playing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// 0 (silent) to 1.
    pub volume: f32,
    pub shuffle: bool,
    pub repeat: Repeat,
    /// The sound output in use, or none when there's nowhere to play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// Whether that output is a Bluetooth headset.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub headset: bool,
    /// Who is recording from the microphone, if anyone: an app's id, a
    /// service's name, or `tool`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recording: Option<String>,
    /// The last thing that went wrong, such as a track that couldn't be played
    /// (and was skipped). Cleared by the next `play`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Params of `play`: replace the queue with `tracks` and play from `start`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct PlayParams {
    /// `Track` document ids.
    pub tracks: Vec<String>,
    /// Which of them to start with (default 0, the first).
    #[serde(default)]
    pub start: u32,
}

/// Params of `enqueue`: add `tracks` at the end of the queue, or right after the
/// current track with `next`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct EnqueueParams {
    pub tracks: Vec<String>,
    #[serde(default)]
    pub next: bool,
}

/// Params of `jump` and `remove`: an index into the queue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct IndexParams {
    pub index: u32,
}

/// Params of `seek`: seconds from the start of the current track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SeekParams {
    pub position: f64,
}

/// Params of `volume`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VolumeParams {
    /// 0 (silent) to 1; values outside are clamped.
    pub volume: f32,
}

/// Params of `shuffle`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ShuffleParams {
    pub on: bool,
}

/// Params of `repeat`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct RepeatParams {
    pub repeat: Repeat,
}
