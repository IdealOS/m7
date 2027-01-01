//! Video on screen: `videod` plays a `Video` document into a surface, decoded by
//! the device's hardware.
//!
//! videod claims `video`. An app opens a video with `open`, a streamed request that
//! lasts as long as the app keeps it open: its first part ([`VideoEvent::Opened`])
//! says the session's id and the picture's size and rate, once the decoder has read
//! the stream's headers. Cancelling it closes the video. A session starts paused on
//! its first frame; [`method::PLAY`], [`method::PAUSE`] and [`method::SEEK`] steer
//! it, [`VideoEvent::Position`] parts say which frame shows (after each change,
//! and four times a second while playing), a [`VideoEvent::Ended`] part says
//! it played to the end, and [`VideoEvent::Buffering`] parts say when playing is
//! held up waiting on the network, and when it goes on.
//!
//! The app shows the video in a `surface` node with `service: "video"` and the
//! session's id as its `id` ([`crate::surface`]). Frames go to the compositor as the
//! decoder wrote them, NV12 dma-bufs it draws in place, never copied; each comes
//! back with `release` once the compositor is done with it. The frames are the
//! video's own size, whatever the node's: the compositor scales them to it, so the
//! app gives the node the picture's shape.
//!
//! A video is opened as the app: videod reads it from `db` with `"as"` the app's id,
//! so an app may play only a video it may read. A session belongs to the app that
//! opened it; only that app (or a system service acting for it with `"as"`, as the
//! compositor does) may steer it or attach to it.
//!
//! A video on the Jellyfin server jellyfind is signed in to is opened with a
//! ticket instead of a document: the app asks jellyfind for one (`play`, see
//! [`crate::jellyfin`]), and videod trades it with jellyfind for the stream's
//! address, so the address (which carries the access token) never reaches the
//! app. videod then reads the stream over HTTP, as it would a file.
//!
//! A `Video`'s `video` blob is H.264, raw (Annex B) or in an MP4 or Matroska file,
//! taken to be at a constant frame rate. A file's sound is played by audiod,
//! which videod's frames follow ([`crate::audio`]).
//!
//! A video can be cut: [`method::CUT`] makes a new `Video` of parts of one, their coded
//! pictures and sound copied as they are, so nothing is lost and it takes about as long
//! as copying the file. A part starts at a keyframe and ends before another, which
//! [`method::CUT_POINTS`] lists. Only H.264 in an MP4 file can be.
//!
//! importd asks videod what a video file is before making it a `Video`
//! ([`method::PROBE`]): videod reads containers anyway, and has the decoder for
//! a poster frame. Apps may not ask.

use serde::{Deserialize, Serialize};

/// The name videod claims.
pub const SERVICE: &str = "video";

/// Most videos videod plays at once, for every app together: each holds the
/// decoder's memory, which the Pi has little of.
pub const MAX_SESSIONS: usize = 2;

/// The frame rate a `Video` that doesn't say is played at.
pub const DEFAULT_FRAME_RATE: f64 = 30.0;

/// videod's methods, beside the surface methods ([`crate::surface::method`]).
///
/// | method  | params             | result |
/// |---------|--------------------|--------|
/// | `open`  | [`OpenVideoParams`] | streamed [`VideoEvent`]s |
/// | `play`  | [`SessionParams`]   | null |
/// | `pause` | [`SessionParams`]   | null |
/// | `seek`  | [`SeekParams`]      | null |
/// | `describe` | [`DescribeParams`] | [`VideoInfo`]: what a `Video`'s file holds, for showing its details |
/// | `cut_points` | [`DescribeParams`] | [`CutPoints`]: where a `Video` can be cut |
/// | `cut` | [`CutParams`] | [`CutResult`], once the new `Video` is stored |
/// | `decodes` | none | [`Decodes`]: what this device's decoder takes |
/// | `probe` | none, with the file as a descriptor | [`ProbeResult`], with the poster (a JPEG) as a descriptor when `poster` |
pub mod method {
    pub const OPEN: &str = "open";
    pub const PLAY: &str = "play";
    pub const PAUSE: &str = "pause";
    pub const SEEK: &str = "seek";
    pub const PROBE: &str = "probe";
    pub const DESCRIBE: &str = "describe";
    pub const CUT_POINTS: &str = "cut_points";
    pub const CUT: &str = "cut";
    pub const DECODES: &str = "decodes";
}

/// Error codes of `open`, beside the bus's own.
pub mod code {
    /// It isn't a stream the decoder can play, or decoding it failed.
    pub const UNREADABLE: &str = "unreadable";
    /// This device has no hardware decoder videod can use.
    pub const NO_DECODER: &str = "no_decoder";
    /// It plays, perhaps, but isn't a kind that can be cut.
    pub const NOT_CUTTABLE: &str = "not_cuttable";
    /// There isn't room for the new video.
    pub const NO_SPACE: &str = "no_space";
}

/// Params of `open`: the `Video` to play, or a ticket from jellyfind for a
/// video on the Jellyfin server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenVideoParams {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub doc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
}

/// Params of `play` and `pause`: the session, as `opened` named it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SessionParams {
    pub id: String,
}

/// Params of `seek`: go to the keyframe at or before `frame` (from 0), and show it; or if
/// `exact`, to `frame` itself, which takes longer, as those from the keyframe on are
/// decoded first. Playing or paused, it stays so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SeekParams {
    pub id: String,
    pub frame: u32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exact: bool,
}

/// Result of `decodes`: what the device's decoder takes, by codec. One it doesn't decode
/// is left out. jellyfind asks, to have the server convert only the rest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Decodes {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h264: Option<DecodeLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hevc: Option<DecodeLimits>,
}

/// The most a decoder takes in one codec.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DecodeLimits {
    /// The largest picture, in pixels.
    pub width: u32,
    pub height: u32,
    /// 10-bit samples too, not only 8.
    pub ten_bit: bool,
    /// The most pictures a second it plays when they're larger than 1080p.
    pub large_rate: f64,
}

impl Decodes {
    /// The Pi 4's: 1080p H.264 (its lines are stored as 1088), and H.265 up to 4K, of
    /// which it decodes about 60 pictures a second, with nothing to spare for showing
    /// them.
    pub const PI_4: Decodes = Decodes {
        h264: Some(DecodeLimits { width: 1920, height: 1088, ten_bit: false, large_rate: 31.0 }),
        hevc: Some(DecodeLimits { width: 4096, height: 2304, ten_bit: true, large_rate: 31.0 }),
    };
}

/// Params of `describe`: a `Video` the app may read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DescribeParams {
    pub doc: String,
}

/// What a video is, for showing its details: a file here (videod's `describe`), or
/// one on the Jellyfin server (jellyfind's). What isn't known is left out. Codecs,
/// containers and languages go by their codes (`hevc`, `mkv`, `eng`): the words
/// are the app's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct VideoInfo {
    /// `mp4`, `mkv`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container: Option<String>,
    /// Seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// The file's, in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// The whole file's, sound and all, in bits a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bitrate: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<PictureInfo>,
    #[serde(default)]
    pub sound: Vec<TrackInfo>,
    #[serde(default)]
    pub subtitles: Vec<TrackInfo>,
}

impl VideoInfo {
    /// With `bitrate` worked out from the size and length, if it's not said.
    pub fn with_bitrate(mut self) -> VideoInfo {
        if self.bitrate.is_none()
            && let (Some(size), Some(secs)) = (self.size, self.duration.filter(|&d| d > 0.0))
        {
            self.bitrate = Some((size as f64 * 8.0 / secs).round() as u64);
        }
        self
    }
}

/// A video's picture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct PictureInfo {
    /// `h264`, `hevc`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// The codec's profile, as it's named: `High`, `Main 10`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Bits a sample.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bit_depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// Pictures a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame_rate: Option<f64>,
    /// `SDR`, or which HDR: `HDR10`, `HLG`, `DOVI`, or just `HDR`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<String>,
}

/// A sound or subtitle track.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct TrackInfo {
    /// `eng`, `en`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    /// `aac`, `eac3`, `subrip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub codec: Option<String>,
    /// How many channels of sound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channels: Option<u32>,
    /// What the file calls it: `Commentary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Where a `Video` can be cut. Frames are numbered as `seek` has them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CutPoints {
    pub frame_rate: f64,
    /// How many frames it has: the end, where a part can end too.
    pub frames: u32,
    /// The keyframes, in order: the first is 0.
    pub points: Vec<u32>,
    /// It can be cut at any other frame as well, as this machine can code the pictures
    /// from there to the next keyframe again.
    pub exact: bool,
}

/// The most parts in one `cut`.
pub const MAX_PARTS: usize = 1000;

/// Params of `cut`: the parts of `Video` `doc` to keep, in order and apart, and the new
/// one's title. The app must hold the right to create a `Video`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CutParams {
    pub doc: String,
    pub title: String,
    pub parts: Vec<CutPart>,
    /// What to hide: this takes a `Video` whose cut points say `exact`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub covers: Vec<Cover>,
    /// Pictures to lay over the film's, on top of any covers, in this order: captions, say.
    /// As with covers, for a `Video` whose cut points say `exact`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overlays: Vec<Overlay>,
    /// Still pictures between the parts, or before or after them all: titles, say. Those
    /// before the same part go in this order. Also for a `Video` whose cut points say `exact`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cards: Vec<Card>,
}

/// The most covers in one `cut`.
pub const MAX_COVERS: usize = 200;

/// A box to hide in the frames `from` up to, not including, `to`, counted as the original
/// has them. Its place and size are parts of the picture's: 0 is its left or top, and 1
/// all of its width or height.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Cover {
    pub from: u32,
    pub to: u32,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub kind: CoverKind,
}

/// The most overlays in one `cut`, and the most bytes in all their pictures and the cards'.
pub const MAX_OVERLAYS: usize = 1000;
pub const MAX_OVERLAY_BYTES: u64 = 64 * 1024 * 1024;

/// A picture laid over the frames `from` up to, not including, `to`, counted as the
/// original has them: pixel for pixel, seen through where it's see-through.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Overlay {
    pub from: u32,
    pub to: u32,
    /// Where its top left is, as parts of the film's width and height.
    pub x: f64,
    pub y: f64,
    /// The hash of a PNG the app may read.
    pub blob: String,
}

/// The most cards in one `cut`, and the most frames one lasts.
pub const MAX_CARDS: usize = 100;
pub const MAX_CARD_FRAMES: u32 = 3600;

/// A picture that's all there is to see for some frames, with no sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Card {
    /// Which of the parts it goes before, the first being 0; how many there are, for one
    /// after the last.
    pub before: u32,
    /// How long it's shown, in frames of the video's rate.
    pub frames: u32,
    /// The hash of a PNG the app may read, as big as the video's picture: a smaller one is
    /// in the middle, on black.
    pub blob: String,
    /// How many frames, as the new video has them, it takes to come up from black, and to
    /// go to black at its end. Together at most all there are.
    #[serde(default, skip_serializing_if = "is_none")]
    pub fade_in: u32,
    #[serde(default, skip_serializing_if = "is_none")]
    pub fade_out: u32,
}

/// How a box is hidden.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum CoverKind {
    /// Filled in: nothing's left of what was there.
    Fill,
    /// Blurred, coarsely. It's still made of what was there.
    Blur,
}

/// Frames `from` up to, not including, `to`: each a cut point, or `to` the end; or any
/// frame, if the cut points say `exact`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CutPart {
    pub from: u32,
    pub to: u32,
    /// How many times faster it's to be, up to [`MAX_SPEED`]: one picture in so many is
    /// kept, and it has no sound. Any but 1 takes a `Video` whose cut points say `exact`.
    #[serde(default = "as_it_is", skip_serializing_if = "is_as_it_is")]
    pub speed: u32,
    /// How many frames, as the new video has them, it takes to come up from black, and to
    /// go to black at its end. Together at most all there are. Any
    /// but 0 takes a `Video` whose cut points say `exact`. Its sound isn't faded.
    #[serde(default, skip_serializing_if = "is_none")]
    pub fade_in: u32,
    #[serde(default, skip_serializing_if = "is_none")]
    pub fade_out: u32,
}

/// The fastest a part can be made.
pub const MAX_SPEED: u32 = 64;

fn as_it_is() -> u32 {
    1
}

fn is_as_it_is(speed: &u32) -> bool {
    *speed == 1
}

fn is_none(frames: &u32) -> bool {
    *frames == 0
}

/// The new `Video`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct CutResult {
    pub doc: String,
}

/// What `probe` found in a video file (MP4 or Matroska with H.264).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct ProbeResult {
    /// The picture's size, as the container says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    pub frame_rate: f64,
    pub frames: u32,
    /// Seconds, if the container says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    /// It has a sound track.
    pub sound: bool,
    /// A poster frame comes with it, a JPEG at most [`POSTER_SIZE`] pixels on
    /// its long side. None when there's no decoder, or it's busy playing.
    pub poster: bool,
}

/// The longest side of a poster frame, in pixels.
pub const POSTER_SIZE: u32 = 640;

/// A part of `open`'s streamed answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "event", rename_all = "lowercase")]
pub enum VideoEvent {
    /// The first part: the session's id (the surface's `id`), the picture's size
    /// in pixels, its frame rate, and how many frames it has.
    Opened { id: String, width: u32, height: u32, frame_rate: f64, frames: u32 },
    /// It played to its last frame, which stays on screen; it's paused now.
    Ended,
    /// Frame `frame` (from 0) is showing, and whether it's playing: after each
    /// play, pause and seek (the frame a seek landed on), at the end, and every
    /// quarter of a second while playing.
    Position { frame: u32, playing: bool },
    /// Playing is held up (`buffering`), or goes on again: a stream from a
    /// server is waiting on the network, or the picture on its sound. The frame
    /// showing stays until it goes on. Said only on a change, and only while
    /// playing or seeking: a paused video that's still reading ahead isn't held up.
    Buffering { buffering: bool },
    /// Decoding failed partway; the stream ends after this.
    Failed { reason: String },
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn events_go_as_the_sdk_reads_them() {
        let opened =
            VideoEvent::Opened { id: "1".into(), width: 1920, height: 1080, frame_rate: 30.0, frames: 600 };
        assert_eq!(
            serde_json::to_value(&opened).unwrap(),
            json!({"event": "opened", "id": "1", "width": 1920, "height": 1080, "frame_rate": 30.0, "frames": 600})
        );
        assert_eq!(serde_json::to_value(VideoEvent::Ended).unwrap(), json!({"event": "ended"}));
        assert_eq!(
            serde_json::to_value(VideoEvent::Position { frame: 30, playing: true }).unwrap(),
            json!({"event": "position", "frame": 30, "playing": true})
        );
        assert_eq!(
            serde_json::to_value(VideoEvent::Buffering { buffering: true }).unwrap(),
            json!({"event": "buffering", "buffering": true})
        );
        let seek: SeekParams = serde_json::from_value(json!({"id": "1", "frame": 90})).unwrap();
        assert_eq!(seek, SeekParams { id: "1".into(), frame: 90, exact: false });
    }
}
