//! Surfaces: pixels drawn by another process, shown in a window.
//!
//! Most of a window is drawn by the compositor from the app's scene graph. A
//! `surface` node is the exception: its pixels come from a service (`web`, whose
//! pages Servo draws, is the first), which the app names with the node's
//! `service` and `id` props. As with a terminal, the compositor attaches to the
//! service itself, acting for the app, so frames and input never pass through it.
//!
//! `attach` is a streamed request. The service answers with a [`SurfacePart::Buffers`]
//! part carrying shared-memory descriptors, one per buffer, and then a
//! [`SurfacePart::Frame`] part each time it has drawn into one. The compositor
//! copies the frame out and hands the buffer back with `release`; until then the
//! service draws into another. A size change (`resize`) brings new buffers.
//!
//! What's typed and pointed at while the node has focus or the pointer goes to the
//! service as `input`, in the surface's own pixels (its buffers' pixels), so the
//! service never needs to know where the window is. It is told how many of those
//! pixels make one of the screen's logical pixels (`scale`, 2 on a Retina
//! display), for content that sizes itself in such units, as a page's CSS does.
//!
//! **Buffers on the GPU.** Where the compositor can sample a dma-buf in place, it
//! says so when it attaches (`dmabuf`). A service that draws on the GPU may then
//! send dma-bufs instead of shared memory ([`SurfacePart::Buffers`] with a
//! [`DmabufLayout`]): it draws each frame straight into one and the compositor
//! shows that buffer, with no copy either side. The frame is finished drawing
//! before its part is sent, and the compositor holds a dma-buf for as long as it
//! may still read it: it hands one back (`release`) once a newer frame has been
//! drawn on screen, so a service wants three. Rows of an RGBA dma-buf's frame go
//! bottom up, as OpenGL draws them.
//!
//! **Video.** A decoder's frames come as [`DRM_FORMAT_NV12`] dma-bufs: a full-size
//! luma plane, then a half-size plane of interleaved Cb and Cr at `chroma_offset`,
//! both with rows of `stride` bytes, top row first. The compositor converts them
//! with the colour matrix and range the layout names (BT.709, limited range, unless
//! it says otherwise).
//!
//! The Pi 4's H.265 decoder writes its frames in columns 128 bytes wide, each its rows
//! of luma and then its rows of chroma: [`DRM_FORMAT_NV12`], or [`DRM_FORMAT_P030`] for
//! 10-bit video, with the modifier [`columns_modifier`]. `stride` is then a column's
//! width, 128, and `chroma_offset` where the first column's chroma starts.
//!
//! Intel's decoders write NV12, or [`DRM_FORMAT_P010`] for 10-bit video, in the tiles
//! their graphics read fastest: [`DRM_FORMAT_MOD_Y_TILED`]. `stride` is then a row of pixels' bytes across all the
//! tiles, as if they were rows, and each plane starts at a tile.
//!
//! **Pixels an app draws itself.** An app has no name on the bus to attach to, so it
//! goes the other way: it asks the compositor to `offer_surface`
//! ([`OfferSurfaceParams`]), a streamed request whose parts ([`SurfaceEvent`]) say
//! how big it's shown and what's done to it, and sends each frame with
//! `draw_surface` ([`DrawSurfaceParams`]). A `surface` node of the app's with that
//! `id` and no `service` shows it. app-host does this for apps (`crates/app-host/src/surface.rs`).
//!
//! The service checks that the session is the app's: an app may only show its own,
//! and only a system service may act for an app (`"as"`: the app's id, or
//! `conn:N` for a tool's connection, as an app run with `app-host --bundle` is).

use serde::{Deserialize, Serialize};

/// The largest surface, in pixels on a side.
pub const MAX_SIDE: u32 = 4096;
/// Most buffers one surface has at once. A drawn surface needs two or three; a
/// hardware video decoder decodes into each of its own set in turn (videod's take
/// the decoder's minimum and four more), and every one is shared. H.264 may refer back
/// to 16 frames. (No more than a message's descriptors: `unix::MAX_FDS_PER_MESSAGE`.)
pub const MAX_BUFFERS: u32 = 24;

/// The methods every surface service has, beside its own.
///
/// | method    | params             | result |
/// |-----------|--------------------|--------|
/// | `attach`  | [`AttachParams`]   | streamed [`SurfacePart`]s |
/// | `resize`  | [`SizeParams`]     | null |
/// | `release` | [`ReleaseParams`]  | null |
/// | `input`   | [`InputParams`]    | null |
/// | `visible` | [`VisibleParams`]  | null |
pub mod method {
    pub const ATTACH: &str = "attach";
    pub const RESIZE: &str = "resize";
    pub const RELEASE: &str = "release";
    pub const INPUT: &str = "input";
    pub const VISIBLE: &str = "visible";
}

/// Params of `attach`: the session, the size it's shown at (in pixels), and
/// how many of those pixels make a logical one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct AttachParams {
    pub id: String,
    pub width: u32,
    pub height: u32,
    #[serde(default = "one")]
    pub scale: f32,
    /// The compositor can show dma-bufs ([`DmabufLayout`]) as well as shared memory.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dmabuf: bool,
}

fn one() -> f32 {
    1.0
}

/// Params of `resize`.
pub type SizeParams = AttachParams;

/// Params of `release`: frame `seq`, in buffer `buffer`, has been copied out,
/// and the buffer may be drawn into. (The frame's number keeps a release that
/// crossed a resize from freeing a new buffer of the same number.)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct ReleaseParams {
    pub id: String,
    pub buffer: u32,
    pub seq: u64,
}

/// Params of `visible`: whether the surface can be seen now. It can't while its
/// window is minimized or on another workspace; a service may stop drawing it
/// until it can. Surfaces start out visible.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VisibleParams {
    pub id: String,
    pub visible: bool,
}

/// A part of `attach`'s streamed answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "part", rename_all = "lowercase")]
pub enum SurfacePart {
    /// New buffers, replacing any before: `count` descriptors come with this part,
    /// each `stride * height` bytes of 8-bit RGBA. Shared memory with rows top
    /// first, or with `dmabuf`, dma-bufs laid out as it says: RGBA rows bottom
    /// first, or NV12 (`stride` bytes a luma row) top first.
    Buffers {
        width: u32,
        height: u32,
        stride: u32,
        count: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dmabuf: Option<DmabufLayout>,
    },
    /// Buffer `buffer` holds a new frame. `seq` counts frames.
    Frame { buffer: u32, seq: u64 },
    /// Something in the surface was copied or cut: put `text` on the clipboard.
    Clipboard { text: String },
}

/// Most surfaces one app offers at once.
pub const MAX_OFFERED: usize = 16;

/// Params of the compositor's `offer_surface`, a streamed request: a surface the
/// app draws, shown by its `surface` node with this `id` and no `service`. (The
/// newest such node, if there are several.) It lasts as long as the request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct OfferSurfaceParams {
    pub id: String,
}

/// A part of `offer_surface`'s streamed answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SurfaceEvent {
    /// A node shows it, this many pixels big, `scale` of which make a logical one:
    /// time to draw it. Again when the size changes, or another node shows it.
    Size { width: u32, height: u32, scale: f32 },
    /// Whether it can be seen now (see [`VisibleParams`]).
    Visible { visible: bool },
    /// The user did something to it.
    Input { event: SurfaceInput },
}

/// Params of the compositor's `draw_surface`: a frame of 8-bit RGBA, rows top
/// first and packed, in the shared memory whose descriptor comes with the request.
/// It's shown at the node's size, whatever its own. The answer (null) comes once
/// it's been copied out, and the memory may be drawn into again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DrawSurfaceParams {
    pub id: String,
    pub width: u32,
    pub height: u32,
}

/// How a surface's dma-bufs are laid out, as DRM describes buffers. `Default` is
/// only for filling in the optional fields: a fourcc of 0 is no format.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct DmabufLayout {
    /// A DRM fourcc code: [`DRM_FORMAT_ABGR8888`] (bytes R, G, B, A, one plane) or
    /// [`DRM_FORMAT_NV12`] (video: luma, then interleaved chroma at `chroma_offset`).
    pub fourcc: u32,
    /// A DRM format modifier: [`DRM_FORMAT_MOD_LINEAR`] (rows one after another), or for
    /// video [`columns_modifier`] or [`DRM_FORMAT_MOD_Y_TILED`].
    pub modifier: u64,
    /// Where the pixels start in each buffer, in bytes.
    #[serde(default)]
    pub offset: u32,
    /// NV12 only: where the chroma plane starts in each buffer, in bytes. A decoder
    /// pads frames to whole macroblocks, so this is `stride` times the padded height
    /// (1088 rows for 1080p), not the shown one.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub chroma_offset: u32,
    /// NV12 only: how its YCbCr values map to RGB.
    #[serde(default, skip_serializing_if = "Colour::is_default")]
    pub colour: Colour,
}

fn is_zero(v: &u32) -> bool {
    *v == 0
}

/// How a video frame's YCbCr values map to RGB: the matrix and the range of values.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Colour {
    #[serde(default)]
    pub matrix: Matrix,
    /// Full range (0–255) rather than limited (16–235 for luma, 16–240 for chroma).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub full_range: bool,
}

impl Colour {
    fn is_default(&self) -> bool {
        *self == Colour::default()
    }
}

/// The YCbCr matrix: BT.709 for HD video, BT.601 for SD.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Matrix {
    #[default]
    Bt709,
    Bt601,
}

/// `AB24`: 8-bit RGBA, bytes in that order (OpenGL's `GL_RGBA8`).
pub const DRM_FORMAT_ABGR8888: u32 = u32::from_le_bytes(*b"AB24");
/// `NV12`: 8-bit luma, then 8-bit Cb and Cr interleaved at half size each way.
pub const DRM_FORMAT_NV12: u32 = u32::from_le_bytes(*b"NV12");
/// `P010`: as NV12 with 10-bit samples, each at the top of a little-endian 16-bit word.
pub const DRM_FORMAT_P010: u32 = u32::from_le_bytes(*b"P010");
/// `P030`: as NV12 with 10-bit samples, three to a little-endian 32-bit word.
pub const DRM_FORMAT_P030: u32 = u32::from_le_bytes(*b"P030");
/// Pixels in rows, one after another, with no tiling.
pub const DRM_FORMAT_MOD_LINEAR: u64 = 0;
/// `I915_FORMAT_MOD_Y_TILED`: pixels in tiles of [`Y_TILE`] bytes by rows.
pub const DRM_FORMAT_MOD_Y_TILED: u64 = 1 << 56 | 2;
/// A tile's width in bytes, and its rows.
pub const Y_TILE: (u32, u32) = (128, 32);

/// A column's width in bytes ([`columns_modifier`]).
pub const COLUMN: u32 = 128;
/// `DRM_FORMAT_MOD_BROADCOM_SAND128`, before the column's rows (bits 8 up).
const SAND128: u64 = 7 << 56 | 4;

/// The modifier for frames in columns [`COLUMN`] bytes wide, `rows` rows from the start
/// of one to the next (`DRM_FORMAT_MOD_BROADCOM_SAND128_COL_HEIGHT`).
pub const fn columns_modifier(rows: u32) -> u64 {
    SAND128 | (rows as u64) << 8
}

/// A column's rows, if `modifier` is [`columns_modifier`]'s.
pub const fn column_rows(modifier: u64) -> Option<u32> {
    let rows = (modifier & !SAND128) >> 8;
    if rows <= u32::MAX as u64 && modifier == columns_modifier(rows as u32) {
        Some(rows as u32)
    } else {
        None
    }
}

/// Params of `input`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct InputParams {
    pub id: String,
    pub event: SurfaceInput,
}

/// Which mouse button.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum Button {
    Left,
    Middle,
    Right,
}

/// Modifier keys held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Mods {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shift: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ctrl: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alt: bool,
    /// Command on a Mac keyboard, the Windows key on others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub logo: bool,
}

/// Something the user did to a surface. Positions are in the surface's pixels,
/// from its top left.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SurfaceInput {
    /// The pointer moved to (x, y).
    Move { x: f32, y: f32 },
    /// A button went down or up at (x, y).
    Button { x: f32, y: f32, button: Button, pressed: bool },
    /// The wheel or trackpad scrolled by (dx, dy) pixels at (x, y); positive `dy`
    /// moves the view down the page, as the web's `deltaY` does. `mods` are the
    /// modifier keys held meanwhile (none, if left out).
    Wheel {
        x: f32,
        y: f32,
        dx: f32,
        dy: f32,
        #[serde(default)]
        mods: Mods,
    },
    /// A key went down or up. `key` is named as the web's `KeyboardEvent.key`: the
    /// character it types (`"a"`, `"A"`, `" "`), or a name (`"Enter"`, `"ArrowLeft"`).
    Key { key: String, pressed: bool, mods: Mods },
    /// The surface gained or lost the keyboard.
    Focus { on: bool },
    /// The person asked to copy, cut, paste or select all in the surface (with
    /// its shortcut, or from the Edit menu). A paste carries the clipboard's
    /// `text`: the service never reads the clipboard itself.
    Edit {
        action: EditAction,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

/// What an [`SurfaceInput::Edit`] asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum EditAction {
    Copy,
    Cut,
    Paste,
    SelectAll,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parts_and_input_read_as_documented() {
        let p: SurfacePart = serde_json::from_value(
            json!({"part": "buffers", "width": 4, "height": 2, "stride": 16, "count": 2}),
        )
        .unwrap();
        assert_eq!(p, SurfacePart::Buffers { width: 4, height: 2, stride: 16, count: 2, dmabuf: None });
        // Shared memory goes out as it always has: no `dmabuf` key.
        assert_eq!(serde_json::to_value(&p).unwrap().get("dmabuf"), None);
        let gpu = SurfacePart::Buffers {
            width: 4,
            height: 2,
            stride: 64,
            count: 3,
            dmabuf: Some(DmabufLayout {
                fourcc: DRM_FORMAT_ABGR8888,
                modifier: DRM_FORMAT_MOD_LINEAR,
                offset: 0,
                chroma_offset: 0,
                colour: Colour::default(),
            }),
        };
        let wire = serde_json::to_value(&gpu).unwrap();
        assert_eq!(wire["dmabuf"], json!({"fourcc": 0x3432_4241, "modifier": 0, "offset": 0}), "AB24");
        assert_eq!(serde_json::from_value::<SurfacePart>(wire).unwrap(), gpu);
        // Video: NV12 with its chroma plane and colours; BT.709 limited is unsaid.
        let video: DmabufLayout = serde_json::from_value(json!({
            "fourcc": DRM_FORMAT_NV12, "modifier": 0, "chroma_offset": 1920 * 1088,
            "colour": {"matrix": "bt601", "full_range": true}
        }))
        .unwrap();
        assert_eq!(video.chroma_offset, 2_088_960);
        assert_eq!(video.colour, Colour { matrix: Matrix::Bt601, full_range: true });
        assert_eq!(DRM_FORMAT_NV12, 0x3231_564e);
        let hd = DmabufLayout { colour: Colour::default(), ..video };
        assert_eq!(serde_json::to_value(hd).unwrap().get("colour"), None);
        // A compositor that says nothing about dma-bufs doesn't take them.
        let a: AttachParams = serde_json::from_value(json!({"id": "p1", "width": 4, "height": 2})).unwrap();
        assert!(!a.dmabuf);
        assert_eq!(serde_json::to_value(&a).unwrap().get("dmabuf"), None);
        let i: SurfaceInput = serde_json::from_value(
            json!({"kind": "key", "key": "Enter", "pressed": true, "mods": {"shift": true}}),
        )
        .unwrap();
        assert_eq!(
            i,
            SurfaceInput::Key {
                key: "Enter".into(),
                pressed: true,
                mods: Mods { shift: true, ..Mods::default() }
            }
        );
        assert_eq!(serde_json::to_value(Mods::default()).unwrap(), json!({}));
        let wheel = |mods| SurfaceInput::Wheel { x: 1.0, y: 2.0, dx: 0.0, dy: 30.0, mods };
        let i: SurfaceInput = serde_json::from_value(
            json!({"kind": "wheel", "x": 1, "y": 2, "dx": 0, "dy": 30, "mods": {"ctrl": true}}),
        )
        .unwrap();
        assert_eq!(i, wheel(Mods { ctrl: true, ..Mods::default() }));
        // A sender that says nothing about modifiers: none are held.
        let i: SurfaceInput =
            serde_json::from_value(json!({"kind": "wheel", "x": 1, "y": 2, "dx": 0, "dy": 30})).unwrap();
        assert_eq!(i, wheel(Mods::default()));
    }
}
