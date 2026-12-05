//! Video on screen: `videod` plays a `Video` document into a surface, decoded by
//! the device's hardware.
//!
//! videod claims `video`. An app opens a video with `open`, a streamed request that
//! lasts as long as the app keeps it open: its first part ([`VideoEvent::Opened`])
//! says the session's id and the picture's size and rate, once the decoder has read
//! the stream's headers. Cancelling it closes the video. A session starts paused on
//! its first frame; [`method::PLAY`], [`method::PAUSE`] and [`method::SEEK`] steer
//! it, and a [`VideoEvent::Ended`] part says it played to the end.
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
//! A `Video`'s `video` blob is H.264, raw (Annex B) or in an MP4 or Matroska file,
//! taken to be at a constant frame rate. Sound comes later.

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
pub mod method {
    pub const OPEN: &str = "open";
    pub const PLAY: &str = "play";
    pub const PAUSE: &str = "pause";
    pub const SEEK: &str = "seek";
}

/// Error codes of `open`, beside the bus's own.
pub mod code {
    /// It isn't a stream the decoder can play, or decoding it failed.
    pub const UNREADABLE: &str = "unreadable";
    /// This device has no hardware decoder videod can use.
    pub const NO_DECODER: &str = "no_decoder";
}

/// Params of `open`: the `Video` to play.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OpenVideoParams {
    pub doc: String,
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
        let seek: SeekParams = serde_json::from_value(json!({"id": "1", "frame": 90})).unwrap();
        assert_eq!(seek, SeekParams { id: "1".into(), frame: 90 });
    }
}
