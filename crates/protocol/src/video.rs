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
/// | `probe` | none, with the file as a descriptor | [`ProbeResult`], with the poster (a JPEG) as a descriptor when `poster` |
pub mod method {
    pub const OPEN: &str = "open";
    pub const PLAY: &str = "play";
    pub const PAUSE: &str = "pause";
    pub const SEEK: &str = "seek";
    pub const PROBE: &str = "probe";
}

/// Error codes of `open`, beside the bus's own.
pub mod code {
    /// It isn't a stream the decoder can play, or decoding it failed.
    pub const UNREADABLE: &str = "unreadable";
    /// This device has no hardware decoder videod can use.
    pub const NO_DECODER: &str = "no_decoder";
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

/// Params of `seek`: go to the keyframe at or before `frame` (from 0), and show it.
/// Playing or paused, it stays so.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct SeekParams {
    pub id: String,
    pub frame: u32,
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
        assert_eq!(seek, SeekParams { id: "1".into(), frame: 90 });
    }
}
