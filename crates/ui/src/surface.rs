//! The `surface` node: frames another process draws (a web page), in a window.
//!
//! An app creates a `surface` node naming a service and a session of its own
//! there (`service: "web"`, `id`). The compositor attaches to the session itself,
//! as the app ([`protocol::surface`]): the service sends shared-memory buffers,
//! then a part for each frame it draws into one. Each frame is copied out here
//! into an [`Image`], drawn like an image node's, and the buffer is handed back.
//!
//! Where the GPU can sample dma-bufs in place, the service may send those instead
//! ([`SharedBuffer`]): nothing is copied, the renderer shows the buffer itself, and
//! the desktop hands a buffer back only once a newer frame has been drawn. Video
//! comes this way as NV12 ([`SharedFormat::Nv12`]), which the renderer converts to
//! RGB on the GPU.
//!
//! A node with no `service` shows pixels its own app draws: the app offers the
//! surface and hears of its size and input as parts of that request
//! ([`protocol::surface::OfferSurfaceParams`]).
//!
//! The node's size, in screen pixels, is sent as the surface's size, and the
//! pointer and keys go to the service in those pixels.

use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use protocol::surface::{
    COLUMN, Colour, DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_Y_TILED, DRM_FORMAT_NV12,
    DRM_FORMAT_P010, DRM_FORMAT_P030, DmabufLayout, MAX_BUFFERS, MAX_SIDE, SurfacePart, Y_TILE, column_rows,
};
use serde_json::{Value, json};

use crate::image::Image;
use crate::input::{Key, Mods};

/// One surface node's session and its latest frame.
#[derive(Debug)]
pub struct View {
    /// Empty for a surface the app draws itself.
    pub service: String,
    pub session: String,
    /// Who it's shown for, which the compositor acts as: an app's id, or `conn:N`
    /// for an app run as a tool in development (see `Apps::owner_of`).
    pub app: Option<String>,
    buffers: Buffers,
    width: u32,
    height: u32,
    stride: u32,
    /// The bytes one frame takes in a buffer (both planes of an NV12 frame).
    frame_bytes: u64,
    /// The size last asked of the service, in pixels.
    pub asked: Option<(u32, u32)>,
    /// The image-cache key of the frame shown now (a new key per frame, so the
    /// renderer and damage tracking see each frame as new pixels).
    pub key: Option<String>,
    /// The dma-buf frame shown now, as (buffer, seq): held until a newer one has
    /// been drawn.
    pub shown: Option<(u32, u64)>,
    /// Whether the service was last told the surface can be seen (see
    /// [`protocol::surface::VisibleParams`]): yes until told otherwise.
    pub visible: bool,
    /// Frames shown of a surface the app draws itself, which numbers them here.
    pub drawn: u64,
    /// The latest of those, for a plane.
    moving: Option<Moving>,
}

/// A frame of a surface the app draws itself, as [`crate::overlay`] sees it.
#[derive(Debug, Clone, Copy)]
struct Moving {
    /// As [`SharedBuffer::id`], and never the same as one.
    id: u64,
    opaque: bool,
    at: Instant,
    /// How long after the one before it came.
    gap: Duration,
}

/// Frames this close together are an animation, which a plane is for...
const MOVING_GAP: Duration = Duration::from_millis(100);
/// ...until this long after the last one.
const STILL_AFTER: Duration = Duration::from_secs(1);

#[derive(Debug)]
enum Buffers {
    Memory(Vec<File>),
    Gpu(Vec<Arc<SharedBuffer>>),
}

impl Buffers {
    /// How many there are, of either kind.
    fn len(&self) -> usize {
        match self {
            Buffers::Memory(files) => files.len(),
            Buffers::Gpu(shared) => shared.len(),
        }
    }
}

/// A dma-buf a service draws frames into, which the renderer samples in place.
#[derive(Debug)]
pub struct SharedBuffer {
    /// Different for every buffer this compositor has been given, so the renderer
    /// can keep each one imported, and tell when it's gone.
    pub id: u64,
    /// The id of the first buffer given with this one: a surface's buffers take
    /// turns showing its frames, so the renderer can keep one thing per surface.
    pub set: u64,
    pub fd: OwnedFd,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub offset: u32,
    pub format: SharedFormat,
}

/// What's in a [`SharedBuffer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SharedFormat {
    /// 8-bit RGBA, rows bottom first (a frame OpenGL drew).
    Rgba,
    /// Video: a luma plane at `offset`, then interleaved Cb and Cr at half size each
    /// way at `chroma_offset`, both `stride` bytes a row, top row first. If `tiled`, in
    /// Intel's Y tiles ([`DRM_FORMAT_MOD_Y_TILED`]) rather than rows. Samples are 8-bit,
    /// or if `ten`, 10-bit at the top of 16 ([`DRM_FORMAT_P010`]).
    Nv12 { chroma_offset: u32, colour: Colour, tiled: bool, ten: bool },
    /// Video in columns, as the Pi 4's H.265 decoder writes it.
    Columns(Columns),
}

impl SharedFormat {
    /// How a video frame's colours are to be read; `None` for RGBA.
    pub fn colour(&self) -> Option<Colour> {
        match self {
            SharedFormat::Rgba => None,
            SharedFormat::Nv12 { colour, .. } | SharedFormat::Columns(Columns { colour, .. }) => {
                Some(*colour)
            }
        }
    }
}

/// A video frame in columns [`COLUMN`] bytes wide, one after another, each its rows of
/// luma and then its rows of chroma (Cb and Cr in turn, half size each way).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    /// 10-bit samples, three to a little-endian 32-bit word, rather than 8-bit ones.
    pub ten: bool,
    /// Rows from the start of one column to the next.
    pub rows: u32,
    /// Where a column's chroma starts, in bytes from its own start.
    pub chroma_offset: u32,
    pub colour: Colour,
}

impl Columns {
    /// Samples across a column.
    pub fn across(&self) -> u32 {
        if self.ten { COLUMN / 4 * 3 } else { COLUMN }
    }

    /// Columns in a picture `width` wide.
    pub fn count(&self, width: u32) -> u32 {
        width.div_ceil(self.across())
    }

    /// Where column `n` starts, in bytes.
    pub fn start(&self, n: u32) -> u32 {
        n * self.rows * COLUMN
    }

    /// The bytes a `width` by `height` picture takes, checked: a column's planes within
    /// it, and not over each other.
    fn bytes(&self, width: u32, height: u32) -> Result<u64, String> {
        let row = u64::from(COLUMN);
        let (chroma, column) = (u64::from(self.chroma_offset), u64::from(self.rows) * row);
        let end = chroma + u64::from(height / 2) * row;
        if chroma % row != 0 || chroma < u64::from(height) * row || end > column {
            return Err(format!("columns of {} rows with chroma at {chroma} for {height}", self.rows));
        }
        let bytes = u64::from(self.count(width) - 1) * column + end;
        // Offsets into it are 32 bits.
        if bytes > u64::from(u32::MAX) { Err(format!("a frame of {bytes} bytes")) } else { Ok(bytes) }
    }
}

/// Buffers compare by which buffer, not by what's in them.
impl PartialEq for SharedBuffer {
    fn eq(&self, other: &SharedBuffer) -> bool {
        self.id == other.id
    }
}

static NEXT_BUFFER: AtomicU64 = AtomicU64::new(1);

/// What a part from the service amounts to.
#[derive(Debug)]
pub enum Got {
    /// New buffers; nothing to draw yet.
    Buffers,
    /// A frame, copied out: show it, then hand buffer `buffer` back.
    Frame { image: Arc<Image>, buffer: u32, seq: u64 },
    /// A frame in dma-buf `shared`, number `buffer` of the surface's: show it, and
    /// hand it back once a newer frame has been drawn.
    Shared { shared: Arc<SharedBuffer>, buffer: u32, seq: u64 },
    /// Text copied or cut in the surface, for the clipboard.
    Clipboard(String),
}

impl View {
    /// The bytes of its frame buffers, as the service shared them.
    pub fn bytes(&self) -> u64 {
        self.frame_bytes * self.buffers.len() as u64
    }

    /// [`View::bytes`] if they're GPU memory shared with the service (dma-bufs): 0 for
    /// ordinary memory, whose frames are uploaded as pictures.
    pub fn shared_bytes(&self) -> u64 {
        if matches!(self.buffers, Buffers::Gpu(_)) { self.bytes() } else { 0 }
    }

    pub fn new(service: String, session: String, app: Option<String>) -> View {
        View {
            service,
            session,
            app,
            buffers: Buffers::Memory(Vec::new()),
            width: 0,
            height: 0,
            stride: 0,
            frame_bytes: 0,
            asked: None,
            key: None,
            shown: None,
            visible: true,
            drawn: 0,
            moving: None,
        }
    }

    /// The app drew `image`, at `now`.
    pub fn drew(&mut self, image: &Image, now: Instant) {
        let gap = self.moving.map_or(Duration::MAX, |m| now.saturating_duration_since(m.at));
        let opaque = gap <= MOVING_GAP && image.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
        let id = NEXT_BUFFER.fetch_add(1, Ordering::Relaxed);
        self.moving = Some(Moving { id, opaque, at: now, gap });
    }

    /// The id of the frame shown at `now`, if it's one of an animation the app draws
    /// itself, and hides all that's under it: it may go on a plane. A still picture is
    /// better off in its window, as there's one plane for these and it's in the way of
    /// others.
    pub fn moving(&self, now: Instant) -> Option<u64> {
        let m = self.moving?;
        let lately = now.saturating_duration_since(m.at) < STILL_AFTER;
        (m.opaque && m.gap <= MOVING_GAP && lately).then_some(m.id)
    }

    /// Whether the app draws it itself, rather than a service.
    pub fn is_own(&self) -> bool {
        self.service.is_empty()
    }

    /// Params for a request about this session, made as its app.
    pub fn params(&self, mut extra: Value) -> Value {
        extra["id"] = json!(self.session);
        if let Some(app) = &self.app {
            extra["as"] = json!(app);
        }
        extra
    }

    /// Take a part of the attachment, and the descriptors that came with it.
    pub fn take(&mut self, part: Value, fds: Vec<OwnedFd>) -> Result<Got, String> {
        match serde_json::from_value::<SurfacePart>(part).map_err(|e| format!("a surface part: {e}"))? {
            SurfacePart::Clipboard { text } => Ok(Got::Clipboard(text)),
            SurfacePart::Buffers { width, height, stride, count, dmabuf } => {
                if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
                    return Err(format!("a {width}x{height} surface"));
                }
                let format = dmabuf.as_ref().map(shared_format).transpose()?;
                // A luma row takes a byte a pixel, or two; an RGBA row, four.
                let min_stride = match format {
                    Some(SharedFormat::Nv12 { ten, .. }) => width * if ten { 2 } else { 1 },
                    Some(SharedFormat::Columns(_)) => COLUMN,
                    Some(SharedFormat::Rgba) | None => width * 4,
                };
                if stride < min_stride || stride > MAX_SIDE * 4 {
                    return Err(format!("stride {stride} for {width} pixels"));
                }
                if count == 0 || count > MAX_BUFFERS || fds.len() != count as usize {
                    return Err(format!("{} descriptors for {count} buffers", fds.len()));
                }
                if format.is_some_and(|f| f.colour().is_some()) && (width % 2 == 1 || height % 2 == 1) {
                    return Err(format!("a video frame of {width}x{height}: its sides must be even"));
                }
                let need = match (dmabuf, format) {
                    (Some(l), Some(SharedFormat::Nv12 { .. })) => nv12_bytes(&l, height, stride)?,
                    (Some(l), Some(SharedFormat::Columns(c))) => {
                        if stride != COLUMN || l.offset != 0 {
                            return Err(format!("columns {stride} bytes wide from {}", l.offset));
                        }
                        c.bytes(width, height)?
                    }
                    _ => u64::from(stride) * u64::from(height),
                };
                let buffers = match dmabuf.zip(format) {
                    None => {
                        let mut buffers = Vec::with_capacity(fds.len());
                        for fd in fds {
                            let file = File::from(fd);
                            // A buffer shorter than it says would make every read fail.
                            let len = file.metadata().map_err(|e| e.to_string())?.len();
                            if len < need {
                                return Err(format!("a {len}-byte buffer for {need} bytes"));
                            }
                            buffers.push(file);
                        }
                        Buffers::Memory(buffers)
                    }
                    Some((layout, format)) => {
                        Buffers::Gpu(shared(fds, layout, format, width, height, stride, need)?)
                    }
                };
                (self.buffers, self.width, self.height, self.stride) = (buffers, width, height, stride);
                self.frame_bytes = need;
                self.shown = None;
                Ok(Got::Buffers)
            }
            SurfacePart::Frame { buffer, seq } => match &self.buffers {
                Buffers::Memory(files) => {
                    let file = files.get(buffer as usize).ok_or(format!("a frame in buffer {buffer}"))?;
                    Ok(Got::Frame { image: Arc::new(self.read(file)?), buffer, seq })
                }
                Buffers::Gpu(shared) => {
                    let shared = shared.get(buffer as usize).ok_or(format!("a frame in buffer {buffer}"))?;
                    Ok(Got::Shared { shared: shared.clone(), buffer, seq })
                }
            },
        }
    }

    /// The pixels in `file`, rows packed.
    fn read(&self, file: &File) -> Result<Image, String> {
        let row = self.width as usize * 4;
        let mut rgba = vec![0u8; row * self.height as usize];
        if self.stride as usize == row {
            file.read_exact_at(&mut rgba, 0).map_err(|e| e.to_string())?;
        } else {
            for (y, out) in rgba.chunks_exact_mut(row).enumerate() {
                file.read_exact_at(out, y as u64 * u64::from(self.stride)).map_err(|e| e.to_string())?;
            }
        }
        Ok(Image { width: self.width, height: self.height, rgba })
    }
}

/// What `layout` says a dma-buf holds, if it's something the renderer can show.
fn shared_format(layout: &DmabufLayout) -> Result<SharedFormat, String> {
    let (chroma_offset, colour) = (layout.chroma_offset, layout.colour);
    match (layout.fourcc, layout.modifier, column_rows(layout.modifier)) {
        (DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR, _) => Ok(SharedFormat::Rgba),
        (
            fourcc @ (DRM_FORMAT_NV12 | DRM_FORMAT_P010),
            modifier @ (DRM_FORMAT_MOD_LINEAR | DRM_FORMAT_MOD_Y_TILED),
            _,
        ) => {
            let (tiled, ten) = (modifier != DRM_FORMAT_MOD_LINEAR, fourcc == DRM_FORMAT_P010);
            Ok(SharedFormat::Nv12 { chroma_offset, colour, tiled, ten })
        }
        (fourcc @ (DRM_FORMAT_NV12 | DRM_FORMAT_P030), _, Some(rows)) => {
            let ten = fourcc == DRM_FORMAT_P030;
            Ok(SharedFormat::Columns(Columns { ten, rows, chroma_offset, colour }))
        }
        (fourcc, modifier, _) => {
            Err(format!("dma-bufs in format {fourcc:#010x} with modifier {modifier:#x}"))
        }
    }
}

/// Dma-bufs `fds`, said to be laid out as `layout`, checked: each big enough for `need`
/// bytes from its offset (a dma-buf's size is where seeking to its end lands).
fn shared(
    fds: Vec<OwnedFd>,
    layout: DmabufLayout,
    format: SharedFormat,
    width: u32,
    height: u32,
    stride: u32,
    need: u64,
) -> Result<Vec<Arc<SharedBuffer>>, String> {
    let mut buffers: Vec<Arc<SharedBuffer>> = Vec::with_capacity(fds.len());
    for fd in fds {
        let mut file = File::from(fd);
        let len = file.seek(SeekFrom::End(0)).map_err(|e| format!("a dma-buf's size: {e}"))?;
        if len < u64::from(layout.offset) + need {
            return Err(format!("a {len}-byte dma-buf for {need} bytes at {}", layout.offset));
        }
        let id = NEXT_BUFFER.fetch_add(1, Ordering::Relaxed);
        buffers.push(Arc::new(SharedBuffer {
            id,
            set: buffers.first().map_or(id, |b| b.id),
            fd: file.into(),
            width,
            height,
            stride,
            offset: layout.offset,
            format,
        }));
    }
    Ok(buffers)
}

/// The bytes from the start of an NV12 (or P010) buffer to the end of its chroma plane,
/// checked: the chroma plane after the luma plane rather than over it. In tiles, each
/// plane takes whole rows of them.
fn nv12_bytes(layout: &DmabufLayout, height: u32, stride: u32) -> Result<u64, String> {
    let (across, rows) = if layout.modifier == DRM_FORMAT_MOD_Y_TILED { Y_TILE } else { (1, 1) };
    let tile = across * rows;
    let at_a_tile = |offset: u32| offset.is_multiple_of(tile);
    if !stride.is_multiple_of(across) || !at_a_tile(layout.offset) || !at_a_tile(layout.chroma_offset) {
        let (y, c) = (layout.offset, layout.chroma_offset);
        return Err(format!("a stride of {stride} and planes at {y} and {c}, which tiles don't fit"));
    }
    let plane = |height: u32| u64::from(stride) * u64::from(height.next_multiple_of(rows));
    let luma_end = u64::from(layout.offset) + plane(height);
    if u64::from(layout.chroma_offset) < luma_end {
        return Err(format!(
            "chroma at {} overlaps the luma plane, which ends at {luma_end}",
            layout.chroma_offset
        ));
    }
    // From the buffer's start, as `shared` measures it after adding `offset`.
    Ok(u64::from(layout.chroma_offset) - u64::from(layout.offset) + plane(height / 2))
}

/// A node `w` by `h` (logical pixels) on a screen of `scale` pixels per logical
/// one, as a surface size: whole pixels, at least 1, at most [`MAX_SIDE`].
pub fn pixels(w: f32, h: f32, scale: f32) -> (u32, u32) {
    let px = |v: f32| ((v * scale).round() as u32).clamp(1, MAX_SIDE);
    (px(w), px(h))
}

/// A key pressed, as the web names it (`KeyboardEvent.key`).
pub fn key_name(key: Key) -> String {
    match key {
        Key::Tab => "Tab",
        Key::Enter => "Enter",
        Key::Escape => "Escape",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Left => "ArrowLeft",
        Key::Right => "ArrowRight",
        Key::Up => "ArrowUp",
        Key::Down => "ArrowDown",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::PrintScreen => "PrintScreen",
        Key::Char(c) => return c.to_string(),
    }
    .into()
}

pub fn mods(m: Mods) -> protocol::surface::Mods {
    protocol::surface::Mods { shift: m.shift, ctrl: m.ctrl, alt: m.alt, logo: m.logo }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// An unnamed file holding `bytes`, as a service's shared buffer would.
    fn buffer(bytes: &[u8]) -> OwnedFd {
        // Numbered: tests run side by side, and the clock alone (microseconds on
        // macOS) gave two of them the same name.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "surface-test-{}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let mut f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        f.write_all(bytes).unwrap();
        f.into()
    }

    #[test]
    fn only_an_opaque_animation_may_go_on_a_plane() {
        let mut v = View::new(String::new(), "screen".into(), Some("app".into()));
        let image = |a| Image { width: 2, height: 1, rgba: vec![1, 2, 3, 255, 1, 2, 3, a] };
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        v.drew(&image(255), at(0));
        assert_eq!(v.moving(at(0)), None, "one frame is a picture");
        v.drew(&image(255), at(28));
        let first = v.moving(at(28)).expect("an animation");
        v.drew(&image(255), at(56));
        assert!(v.moving(at(56)).is_some_and(|id| id != first), "each frame has its own id");
        assert_eq!(v.moving(at(2000)), None, "it stopped");
        v.drew(&image(255), at(2000));
        assert_eq!(v.moving(at(2000)), None, "one more, long after");
        v.drew(&image(254), at(2028));
        assert_eq!(v.moving(at(2028)), None, "what's under it shows");
    }

    #[test]
    fn frames_are_copied_out_of_the_buffer_they_name() {
        let mut v = View::new("web".into(), "p1".into(), Some("org.moxon-os.web".into()));
        // 2x2 pixels in rows of 12 bytes (4 bytes of padding each).
        let a: Vec<u8> = (0..24).collect();
        let b = vec![9u8; 24];
        let part = json!({"part": "buffers", "width": 2, "height": 2, "stride": 12, "count": 2});
        assert!(matches!(v.take(part, vec![buffer(&a), buffer(&b)]), Ok(Got::Buffers)));
        let Ok(Got::Frame { image, buffer, seq }) =
            v.take(json!({"part": "frame", "buffer": 0, "seq": 7}), vec![])
        else {
            panic!()
        };
        assert_eq!((buffer, seq, image.width, image.height), (0, 7, 2, 2));
        assert_eq!(image.rgba, [0, 1, 2, 3, 4, 5, 6, 7, 12, 13, 14, 15, 16, 17, 18, 19]);
        let Ok(Got::Frame { image, .. }) = v.take(json!({"part": "frame", "buffer": 1, "seq": 8}), vec![])
        else {
            panic!()
        };
        assert!(image.rgba.iter().all(|&p| p == 9));
        assert_eq!(
            v.params(json!({"buffer": 1})),
            json!({"id": "p1", "as": "org.moxon-os.web", "buffer": 1})
        );
    }

    #[test]
    fn a_service_cant_make_the_compositor_read_past_what_it_sent() {
        let mut v = View::new("web".into(), "p1".into(), None);
        let part = |w: u32, h: u32, stride: u32, count: u32| json!({"part": "buffers", "width": w, "height": h, "stride": stride, "count": count});
        assert!(v.take(part(2, 2, 8, 1), vec![buffer(&[0; 15])]).is_err(), "too short");
        assert!(v.take(part(2, 2, 4, 1), vec![buffer(&[0; 16])]).is_err(), "stride under a row");
        assert!(v.take(part(MAX_SIDE + 1, 1, (MAX_SIDE + 1) * 4, 1), vec![buffer(&[0; 4])]).is_err());
        assert!(v.take(part(1, 1, 4, 2), vec![buffer(&[0; 4])]).is_err(), "fewer descriptors than buffers");
        let over = MAX_BUFFERS + 1;
        assert!(
            v.take(part(1, 1, 4, over), (0..over).map(|_| buffer(&[0; 4])).collect()).is_err(),
            "too many"
        );
        assert!(v.take(json!({"part": "frame", "buffer": 0, "seq": 1}), vec![]).is_err(), "no buffers yet");
        assert!(matches!(v.take(part(1, 1, 4, 1), vec![buffer(&[1, 2, 3, 4])]), Ok(Got::Buffers)));
        assert!(v.take(json!({"part": "frame", "buffer": 1, "seq": 1}), vec![]).is_err(), "no such buffer");
    }

    #[test]
    fn dma_bufs_are_shown_in_place_not_copied() {
        let mut v = View::new("web".into(), "p1".into(), None);
        let layout = json!({"fourcc": DRM_FORMAT_ABGR8888, "modifier": DRM_FORMAT_MOD_LINEAR});
        let part =
            json!({"part": "buffers", "width": 2, "height": 2, "stride": 8, "count": 2, "dmabuf": layout});
        // Plain files stand in for dma-bufs: both have a size to seek to.
        assert!(matches!(v.take(part, vec![buffer(&[0; 16]), buffer(&[0; 16])]), Ok(Got::Buffers)));
        let frame = |v: &mut View, b: u32, seq: u64| {
            v.take(json!({"part": "frame", "buffer": b, "seq": seq}), vec![])
        };
        let Ok(Got::Shared { shared: a, buffer: 1, seq: 4 }) = frame(&mut v, 1, 4) else { panic!() };
        assert_eq!((a.width, a.height, a.stride, a.offset), (2, 2, 8, 0));
        // The same buffer again is the same buffer; the other is another.
        let Ok(Got::Shared { shared: again, .. }) = frame(&mut v, 1, 6) else { panic!() };
        assert!(Arc::ptr_eq(&a, &again));
        let Ok(Got::Shared { shared: b, .. }) = frame(&mut v, 0, 5) else { panic!() };
        assert_ne!(a.id, b.id);
        assert!(frame(&mut v, 2, 7).is_err(), "no such buffer");
    }

    #[test]
    fn its_bytes_count_every_buffer_shared_memory_or_dma_buf() {
        let mut v = View::new("web".into(), "p1".into(), None);
        assert_eq!(v.bytes(), 0, "none yet");
        let part = json!({"part": "buffers", "width": 2, "height": 2, "stride": 12, "count": 2});
        assert!(matches!(v.take(part, vec![buffer(&[0; 24]), buffer(&[0; 24])]), Ok(Got::Buffers)));
        assert_eq!(v.bytes(), 2 * 12 * 2, "two shared-memory buffers of 2 rows of 12 bytes");
        let layout = json!({"fourcc": DRM_FORMAT_ABGR8888, "modifier": DRM_FORMAT_MOD_LINEAR});
        let part =
            json!({"part": "buffers", "width": 2, "height": 3, "stride": 8, "count": 3, "dmabuf": layout});
        assert!(matches!(v.take(part, (0..3).map(|_| buffer(&[0; 24])).collect()), Ok(Got::Buffers)));
        assert_eq!(v.bytes(), 3 * 8 * 3, "three dma-bufs of 3 rows of 8 bytes");
    }

    #[test]
    fn dma_bufs_the_renderer_cant_sample_or_too_short_are_refused() {
        let mut v = View::new("web".into(), "p1".into(), None);
        let part = |fourcc: u32, modifier: u64, offset: u32| {
            json!({"part": "buffers", "width": 2, "height": 2, "stride": 8, "count": 1,
                   "dmabuf": {"fourcc": fourcc, "modifier": modifier, "offset": offset}})
        };
        let xr24 = u32::from_le_bytes(*b"XR24");
        assert!(v.take(part(xr24, 0, 0), vec![buffer(&[0; 16])]).is_err(), "another format");
        assert!(v.take(part(DRM_FORMAT_ABGR8888, 7, 0), vec![buffer(&[0; 16])]).is_err(), "tiled");
        assert!(v.take(part(DRM_FORMAT_ABGR8888, 0, 0), vec![buffer(&[0; 15])]).is_err(), "too short");
        assert!(
            v.take(part(DRM_FORMAT_ABGR8888, 0, 4), vec![buffer(&[0; 16])]).is_err(),
            "short past its offset"
        );
        assert!(matches!(v.take(part(DRM_FORMAT_ABGR8888, 0, 4), vec![buffer(&[0; 20])]), Ok(Got::Buffers)));
    }

    #[test]
    fn video_frames_come_as_nv12_planes_checked_to_fit() {
        let mut v = View::new("video".into(), "p1".into(), None);
        let part = |w: u32, h: u32, stride: u32, chroma: u32, count: u32| {
            json!({"part": "buffers", "width": w, "height": h, "stride": stride, "count": count,
                   "dmabuf": {"fourcc": DRM_FORMAT_NV12, "modifier": 0, "chroma_offset": chroma,
                              "colour": {"matrix": "bt601", "full_range": true}}})
        };
        // 4x2: two luma rows of 4 bytes, then one row of 2 Cb,Cr pairs.
        assert!(v.take(part(4, 2, 4, 8, 1), vec![buffer(&[0; 11])]).is_err(), "too short for the chroma");
        assert!(v.take(part(4, 2, 4, 6, 1), vec![buffer(&[0; 16])]).is_err(), "chroma over the luma");
        assert!(v.take(part(3, 2, 4, 8, 1), vec![buffer(&[0; 16])]).is_err(), "an odd width");
        assert!(v.take(part(4, 3, 4, 12, 1), vec![buffer(&[0; 16])]).is_err(), "an odd height");
        assert!(v.take(part(4, 2, 3, 8, 1), vec![buffer(&[0; 16])]).is_err(), "stride under a row");
        assert!(matches!(
            v.take(part(4, 2, 4, 8, 2), vec![buffer(&[0; 12]), buffer(&[0; 12])]),
            Ok(Got::Buffers)
        ));
        assert_eq!(v.bytes(), 2 * 12, "luma, a gap of none, and chroma, twice");
        let frame = |v: &mut View, b: u32| v.take(json!({"part": "frame", "buffer": b, "seq": 1}), vec![]);
        let Ok(Got::Shared { shared: a, .. }) = frame(&mut v, 0) else { panic!() };
        let Ok(Got::Shared { shared: b, .. }) = frame(&mut v, 1) else { panic!() };
        let colour = Colour { matrix: protocol::surface::Matrix::Bt601, full_range: true };
        assert_eq!(a.format, SharedFormat::Nv12 { chroma_offset: 8, colour, tiled: false, ten: false });
        assert_eq!((a.set, b.set), (a.id, a.id), "one surface's buffers are one set");
    }

    #[test]
    fn video_frames_in_tiles_are_checked_to_fit() {
        let mut v = View::new("video".into(), "p1".into(), None);
        let part = |w: u32, h: u32, stride: u32, offset: u32, chroma: u32| {
            json!({"part": "buffers", "width": w, "height": h, "stride": stride, "count": 1,
                   "dmabuf": {"fourcc": DRM_FORMAT_NV12, "modifier": DRM_FORMAT_MOD_Y_TILED,
                              "offset": offset, "chroma_offset": chroma}})
        };
        // 200x40: two tiles across. Two rows of them for the luma, one for the chroma.
        let row = 256 * 32;
        let mut take = |p: Value, bytes: usize| v.take(p, vec![buffer(&vec![0; bytes])]).map(|_| v.bytes());
        let need = 3 * row as usize;
        assert_eq!(take(part(200, 40, 256, 0, 2 * row), need), Ok(need as u64));
        assert!(take(part(200, 40, 256, 0, 2 * row), need - 1).is_err(), "too short");
        assert!(take(part(200, 40, 256, 0, row), need).is_err(), "chroma over the luma's last tiles");
        assert!(take(part(200, 40, 200, 0, 2 * row), need).is_err(), "part of a tile across");
        assert!(take(part(200, 40, 256, 0, 2 * row + 256), 2 * need).is_err(), "partway down a tile");
        assert!(take(part(200, 40, 256, 128, 3 * row), 2 * need).is_err(), "luma partway in too");
        // 10-bit samples take two bytes each, so 200 of them are four tiles across.
        let ten = |stride: u32| {
            let mut p = part(200, 40, stride, 0, 2 * stride * 32);
            p["dmabuf"]["fourcc"] = json!(DRM_FORMAT_P010);
            p
        };
        assert_eq!(take(ten(512), 2 * need), Ok(2 * need as u64));
        assert!(take(ten(512), 2 * need - 1).is_err(), "too short for 10-bit");
        assert!(take(ten(256), 2 * need).is_err(), "a row of 8-bit samples only");
        let mut rgba = part(32, 32, 128, 0, 0);
        rgba["dmabuf"]["fourcc"] = json!(DRM_FORMAT_ABGR8888);
        assert!(take(rgba, 4096).is_err(), "RGBA in tiles");
        let mut other = part(200, 40, 256, 0, 2 * row);
        other["dmabuf"]["modifier"] = json!(DRM_FORMAT_MOD_Y_TILED + 1);
        assert!(take(other, need).is_err(), "other tiles");
    }

    #[test]
    fn video_frames_in_columns_are_checked_to_fit() {
        let mut v = View::new("video".into(), "p1".into(), None);
        let part = |fourcc: u32, w: u32, h: u32, rows: u32, chroma: u32| {
            json!({"part": "buffers", "width": w, "height": h, "stride": COLUMN, "count": 1,
                   "dmabuf": {"fourcc": fourcc, "modifier": protocol::surface::columns_modifier(rows),
                              "chroma_offset": chroma}})
        };
        // 100x4 in 10-bit: columns of 96 samples, so two of them, 8 rows each: 4 of luma,
        // 1 of padding, 2 of chroma. The last column's own padding needn't be there.
        let need = (8 + 7) * 128;
        let mut take = |p: Value, bytes: usize| v.take(p, vec![buffer(&vec![0; bytes])]).map(|_| v.bytes());
        assert_eq!(take(part(DRM_FORMAT_P030, 100, 4, 8, 5 * 128), need), Ok(need as u64));
        assert_eq!(take(part(DRM_FORMAT_NV12, 100, 4, 8, 5 * 128), 7 * 128), Ok(7 * 128), "one of 8-bit");
        assert!(take(part(DRM_FORMAT_P030, 100, 4, 8, 5 * 128), need - 1).is_err(), "too short");
        assert!(take(part(DRM_FORMAT_P030, 100, 4, 8, 3 * 128), need).is_err(), "chroma over the luma");
        assert!(take(part(DRM_FORMAT_P030, 100, 4, 6, 5 * 128), need).is_err(), "past the column's end");
        assert!(take(part(DRM_FORMAT_P030, 100, 4, 8, 5 * 128 + 4), 4096).is_err(), "partway along a row");
        assert!(take(part(DRM_FORMAT_P030, 99, 4, 8, 5 * 128), 4096).is_err(), "an odd width");
        assert!(take(part(DRM_FORMAT_P030, 100, 4, u32::MAX, 5 * 128), 4096).is_err(), "enormous");
        assert!(take(part(DRM_FORMAT_ABGR8888, 100, 4, 8, 0), 4096).is_err(), "RGBA in columns");
        let mut rows = part(DRM_FORMAT_P030, 100, 4, 8, 5 * 128);
        rows["dmabuf"]["modifier"] = json!(0);
        assert!(take(rows, 4096).is_err(), "P030 in rows");
    }

    #[test]
    fn sizes_and_keys_are_given_as_the_service_wants_them() {
        assert_eq!(pixels(640.5, 400.0, 2.0), (1281, 800));
        assert_eq!(pixels(0.0, 100_000.0, 1.0), (1, MAX_SIDE));
        assert_eq!(key_name(Key::Left), "ArrowLeft");
        assert_eq!(key_name(Key::Char('A')), "A");
    }
}
