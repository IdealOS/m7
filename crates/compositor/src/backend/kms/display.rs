//! A KMS display: the connected output, its scanout buffers, and page flips.
//!
//! With two buffers the next frame cannot start until the pending flip completes,
//! because the only free buffer is still on screen. With three, the next frame
//! renders while the flip is pending, so work that nearly fills a vblank period no
//! longer costs a whole extra period.
//!
//! The pointer is a hardware cursor, so moving it never redraws the scene.
//!
//! The buffers can be smaller than the display mode ([`Display::scale_from`]): the
//! primary plane then scales them up to fill the screen, in the display hardware.
//!
//! After the first frame, frames flip with atomic commits where the driver has them
//! ([`super::plane`]), which can put a video frame on an overlay plane in the same
//! commit ([`Display::flip_with`]).

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use super::canvas_plane::CanvasShow;
use super::plane::{self, Atomic};
use super::window_plane::WindowShow;
use crate::cursor::Bitmap;
use crate::overlay::{Area, Placement};
use crate::pictures::Choice;
use crate::plane_load::{Load, Room, Shown as Cost, Timing, room, room_alone, room_under};

use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::{
    Device as ControlDevice, Event, Mode, ModeFlags, ModeTypeFlags, PageFlipFlags, connector, crtc,
    dumbbuffer::DumbBuffer, framebuffer, property,
};
use drm::{ClientCapability, Device as _};

/// Pixel format of the scanout buffers. BGRA bytes in memory are XRGB8888 on
/// little-endian, so a `Bgra8UnormSrgb` texture's rows copy straight over.
pub const RENDER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

/// The open DRM device. Public so a probe can drive planes the display doesn't
/// (decode-probe's video overlay) through the `drm` crate's traits.
pub struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl ControlDevice for Card {}

/// Moves the hardware cursor, from any thread. The kernel takes cursor moves beside
/// the frame loop's flips.
pub struct CursorMover {
    card: Card,
    crtc: crtc::Handle,
    /// The mode's size over the frame's: the cursor plane is in the mode's pixels.
    scale: (f32, f32),
    /// The shown picture's, once there is one ([`Display::show_cursor`] gives it).
    pub hotspot: Option<(i32, i32)>,
}

impl CursorMover {
    /// Put the cursor's hotspot at `(x, y)` in the frame. Does nothing before it's shown.
    #[allow(deprecated)] // see Display::show_cursor
    pub fn move_to(&self, (x, y): (f32, f32)) -> Result<(), String> {
        let Some(hotspot) = self.hotspot else { return Ok(()) };
        let pos = ((x * self.scale.0) as i32 - hotspot.0, (y * self.scale.1) as i32 - hotspot.1);
        self.card.move_cursor(self.crtc, pos).map_err(|e| format!("move cursor: {e}"))
    }
}

struct Output {
    connector: connector::Handle,
    crtc: crtc::Handle,
    mode: Mode,
    name: String,
}

fn find_output(card: &Card, size: Option<(u32, u32)>) -> Result<Output, String> {
    let res = card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
    for &handle in res.connectors() {
        let info = card.get_connector(handle, true).map_err(|e| format!("get connector: {e}"))?;
        if info.state() != connector::State::Connected || info.modes().is_empty() {
            continue;
        }
        let name = format!("{:?}-{}", info.interface(), info.interface_id());
        let mode = match size {
            // The first progressive mode of that size: connectors list modes best first.
            Some((w, h)) => info
                .modes()
                .iter()
                .find(|m| m.size() == (w as u16, h as u16) && !m.flags().contains(ModeFlags::INTERLACE))
                .copied()
                .ok_or_else(|| {
                    let offered: Vec<String> =
                        info.modes().iter().map(|m| format!("{}x{}", m.size().0, m.size().1)).collect();
                    format!("{name} has no {w}x{h} mode; it offers {}", offered.join(" "))
                })?,
            None => info
                .modes()
                .iter()
                .find(|m| m.mode_type().contains(ModeTypeFlags::PREFERRED))
                .copied()
                .unwrap_or(info.modes()[0]),
        };
        let encoder = info.current_encoder().or_else(|| info.encoders().first().copied());
        let crtc = encoder
            .and_then(|e| card.get_encoder(e).ok())
            .and_then(|e| e.crtc().or_else(|| res.filter_crtcs(e.possible_crtcs()).first().copied()))
            .ok_or("no CRTC for the connected connector")?;
        return Ok(Output { connector: handle, crtc, mode, name });
    }
    Err("no connected display".into())
}

struct Scanout {
    buffer: DumbBuffer,
    fb: framebuffer::Handle,
}

/// Scanout buffers have a whole number of 16-row macroblocks, even when the frame
/// shown in them doesn't (1080 rows). The Pi's video codec (`bcm2835-codec`), which
/// screen sharing hands these buffers to, works in macroblocks and refuses a dma-buf
/// shorter than that. The rows past the frame are never shown.
pub const BUFFER_ROW_ALIGN: u32 = 16;

/// Rows past those, so an alias of a rectangle that reaches the bottom of the
/// frame still fits in the buffer (see [`crate::alias`]). v3dv sizes an imported
/// image's memory past its last row, rounded up to its alignment, and refuses a
/// dma-buf shorter than offset plus that. Before these rows, tall rectangles
/// (552x1294 on a 3440x1440 screen, the buffer exactly the frame's height) were
/// refused, and that turned aliases off. A tile's rows (64) cover any rounding.
pub const ALIAS_SLACK_ROWS: u32 = 64;

/// A dumb buffer as the framebuffer sees it: only the frame's rows, not the padding.
struct Shown<'a>(&'a DumbBuffer, (u32, u32));

impl drm::buffer::Buffer for Shown<'_> {
    fn size(&self) -> (u32, u32) {
        self.1
    }
    fn format(&self) -> DrmFourcc {
        self.0.format()
    }
    fn pitch(&self) -> u32 {
        self.0.pitch()
    }
    fn handle(&self) -> drm::buffer::Handle {
        self.0.handle()
    }
}

impl Scanout {
    /// A buffer to show `size` frames in, with rows padded to [`BUFFER_ROW_ALIGN`]
    /// and then [`ALIAS_SLACK_ROWS`] more.
    fn new(card: &Card, size: (u32, u32)) -> Result<Scanout, String> {
        let (w, h) = size;
        let buffer = card
            .create_dumb_buffer(
                (w, h.next_multiple_of(BUFFER_ROW_ALIGN) + ALIAS_SLACK_ROWS),
                DrmFourcc::Xrgb8888,
                32,
            )
            .map_err(|e| format!("create dumb buffer: {e}"))?;
        match card.add_framebuffer(&Shown(&buffer, size), 24, 32) {
            Ok(fb) => Ok(Scanout { buffer, fb }),
            Err(e) => {
                let _ = card.destroy_dumb_buffer(buffer);
                Err(format!("add framebuffer: {e}"))
            }
        }
    }
}

pub struct Display {
    card: Card,
    /// N of `/dev/dri/cardN`, which a CEC adapter names to say which display it's on.
    card_no: u32,
    output: Output,
    buffers: Vec<Scanout>,
    /// The buffer the next frame is drawn into: neither on screen nor pending.
    back: usize,
    /// A page flip is queued and its event has not arrived yet.
    pending: bool,
    /// When the last page flip happened (its vblank).
    last_vblank: Option<Instant>,
    /// The CRTC has been set, so later frames page-flip.
    shown: bool,
    driver: String,
    /// The cursor image, once [`Display::show_cursor`] has succeeded.
    cursor: Option<Cursor>,
    /// Size of the scanout buffers: the mode's, unless [`Display::scale_from`] made
    /// them smaller.
    render: (u32, u32),
    /// The primary plane, once [`Display::scale_from`] has made it scale.
    scaled_plane: Option<drm::control::plane::Handle>,
    /// Atomic commits, once the first frame is up, where the driver has them.
    atomic: Option<Atomic>,
    /// Commits made that send a page-flip event, and events received: a buffer a
    /// commit took off screen is free once its event has come.
    flips_queued: u64,
    flips_done: u64,
    /// The most the planes may take of the display controller's clock, instead of what
    /// [`crate::plane_load`] works out for the mode.
    plane_limit: Option<f64>,
    /// Which planes were too much for it when last asked: said once, when it changes.
    too_much: [bool; 2],
    /// How the desktop makes room for the video last asked about.
    video_room: Room,
    /// A window fills the screen: the frame draws the background, if any of it shows.
    full_screen: bool,
    /// All the next frame draws, besides video, is black.
    black: bool,
    /// Whether the driver shows a video with no desktop plane, once asked.
    takes_alone: Option<bool>,
    /// The areas over a video the driver said it can or can't show the frame's part of,
    /// with no other plane of the desktop's.
    takes_over: std::collections::HashMap<Area, bool>,
    /// What of the desktop the next commit shows, and the latest one did.
    desktop: Desktop,
    was: Desktop,
}

/// What of the desktop is on screen with a video.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Desktop {
    /// Its frame, on the primary plane or its own.
    Whole,
    /// An area of its frame, over the video: what's drawn there. Else black.
    Over(Area),
    /// Nothing: all else is black.
    Off,
}

/// A plane over the desktop's, as asked of [`Display::keeps_up`].
#[derive(Debug, Clone, Copy)]
enum Over {
    Window,
    Canvas,
}

/// One KMS plane, from [`Display::planes`].
pub struct PlaneReport {
    pub id: u32,
    /// `primary`, `overlay` or `cursor`, from the plane's `type` property.
    pub kind: String,
    /// The plane can be used with this display's CRTC.
    pub this_display: bool,
    /// Pixel formats as fourcc codes, e.g. `XR24`.
    pub formats: Vec<String>,
    /// Each property's name and value, with the choices or range it allows.
    pub properties: Vec<(String, String)>,
}

/// A property's value as text: an enum's choice and the ones it allows, a range's
/// value and bounds. Read-only properties say so.
fn describe_property(prop: &property::Info, raw: property::RawValue) -> String {
    use property::ValueType;
    let text = match prop.value_type() {
        ValueType::Enum(choices) => {
            let (_, choices) = choices.values();
            let current = choices
                .iter()
                .find(|c| c.value() == raw)
                .map_or_else(|| raw.to_string(), |c| c.name().to_string_lossy().into_owned());
            let all: Vec<_> = choices.iter().map(|c| c.name().to_string_lossy()).collect();
            format!("{current} (of {})", all.join(", "))
        }
        ValueType::Boolean => (raw != 0).to_string(),
        ValueType::UnsignedRange(min, max) => format!("{raw} ({min}..={max})"),
        ValueType::SignedRange(min, max) => format!("{} ({min}..={max})", raw as i64),
        ValueType::Bitmask => format!("{raw:#x} (bitmask)"),
        ValueType::Blob => format!("blob {raw}"),
        ValueType::Object => format!("object {raw}"),
        ValueType::CRTC => format!("CRTC {raw}"),
        ValueType::Connector => format!("connector {raw}"),
        ValueType::Encoder => format!("encoder {raw}"),
        ValueType::Framebuffer => format!("framebuffer {raw}"),
        ValueType::Plane => format!("plane {raw}"),
        ValueType::Property => format!("property {raw}"),
        ValueType::Unknown => raw.to_string(),
    };
    if prop.mutable() { text } else { format!("{text}, read-only") }
}

/// A fourcc pixel format code as its four characters, e.g. `XR24`.
pub(super) fn fourcc_name(code: u32) -> String {
    code.to_le_bytes().iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '?' }).collect()
}

/// The bytes a dumb buffer takes: its rows, in whole pages, as the kernel makes it.
pub(super) fn dumb_bytes(b: &DumbBuffer) -> u64 {
    (u64::from(b.pitch()) * u64::from(b.size().1)).next_multiple_of(4096)
}

struct Cursor {
    buffer: DumbBuffer,
    hotspot: (i32, i32),
}

/// Side of the cursor buffer. 64x64 is the size every KMS driver supports.
const CURSOR_SIZE: u32 = 64;

impl Display {
    /// Open `card` (e.g. `/dev/dri/card1`), or with `None` the first card that has a
    /// connected display, and allocate `buffers` (2 or 3) scanout buffers.
    ///
    /// A Pi 4 has two DRM cards: `v3d` renders but has no outputs, and `vc4` drives
    /// HDMI. Their numbering depends on probe order, so search rather than assume.
    pub fn open(card: Option<&str>, buffers: usize) -> Result<Display, String> {
        Display::open_mode(card, buffers, None)
    }

    /// As [`Display::open`], but in the display mode of `size` (the first progressive
    /// one of that size the display offers) rather than its preferred mode. The
    /// probes use it to measure a screen size the monitor doesn't prefer.
    pub fn open_mode(
        card: Option<&str>,
        buffers: usize,
        size: Option<(u32, u32)>,
    ) -> Result<Display, String> {
        if let Some(card) = card {
            return Display::open_card(card, buffers, size);
        }
        let mut cards: Vec<String> = std::fs::read_dir("/dev/dri")
            .map_err(|e| format!("/dev/dri: {e}"))?
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|name| name.starts_with("card"))
            .map(|name| format!("/dev/dri/{name}"))
            .collect();
        cards.sort_by_key(|path| card_number(path));
        let mut errors = Vec::new();
        for card in &cards {
            match Display::open_card(card, buffers, size) {
                Ok(display) => return Ok(display),
                Err(e) => errors.push(e),
            }
        }
        if errors.is_empty() {
            Err("no DRM cards in /dev/dri".into())
        } else {
            Err(format!("no card with a connected display: {}", errors.join("; ")))
        }
    }

    fn open_card(path: &str, buffers: usize, size: Option<(u32, u32)>) -> Result<Display, String> {
        assert!((2..=3).contains(&buffers), "2 or 3 scanout buffers");
        let file =
            OpenOptions::new().read(true).write(true).open(path).map_err(|e| format!("{path}: {e}"))?;
        let card = Card(file);
        let driver = card.get_driver().map_err(|e| format!("{path}: get driver: {e}"))?;
        let driver =
            format!("{} ({})", driver.name().to_string_lossy(), driver.description().to_string_lossy());
        let output = find_output(&card, size).map_err(|e| format!("{path} ({driver}): {e}"))?;
        let mut display = Display {
            card,
            card_no: card_number(path),
            output,
            buffers: Vec::new(),
            back: 0,
            pending: false,
            last_vblank: None,
            shown: false,
            driver,
            cursor: None,
            render: (0, 0),
            scaled_plane: None,
            atomic: None,
            flips_queued: 0,
            flips_done: 0,
            plane_limit: None,
            too_much: [false; 2],
            video_room: Room::AsItIs,
            full_screen: false,
            black: false,
            takes_alone: None,
            desktop: Desktop::Whole,
            was: Desktop::Whole,
            takes_over: Default::default(),
        };
        display.render = display.mode_size();
        let (w, h) = display.render;
        for _ in 0..buffers {
            let scanout = Scanout::new(&display.card, (w, h))?;
            display.buffers.push(scanout);
        }
        Ok(display)
    }

    /// Size of the frames to draw: the display mode's, or smaller once
    /// [`Display::scale_from`] has succeeded.
    pub fn size(&self) -> (u32, u32) {
        self.render
    }

    /// Size of the display mode, the pixels on screen.
    pub fn mode_size(&self) -> (u32, u32) {
        let (w, h) = self.output.mode.size();
        (w as u32, h as u32)
    }

    /// Draw frames of `size` from now on, and have the display hardware scale them up
    /// to the mode. Rendering on the CPU costs per pixel, so this is how a Pi 3 gets a
    /// usable frame rate on a 1080p display.
    ///
    /// This sets the mode now (showing the first, black, buffer), then moves the CRTC's
    /// primary plane to a smaller buffer, scaled to the whole screen. Later frames
    /// page-flip between the small buffers; a flip keeps the plane's scaling. On an
    /// error, such as a driver that can't scale planes (virtio-gpu in QEMU), the
    /// buffers stay at the mode's size and frames are drawn at that size as before.
    pub fn scale_from(&mut self, size: (u32, u32)) -> Result<(), String> {
        assert!(!self.shown, "scale before the first flip");
        let (w, h) = size;
        let mode = self.mode_size();
        // The mode can only be set with a buffer as big as the mode: the first one.
        let base = self.buffers[0].fb;
        self.card
            .set_crtc(self.output.crtc, Some(base), (0, 0), &[self.output.connector], Some(self.output.mode))
            .map_err(|e| format!("set CRTC (is another process DRM master?): {e}"))?;
        self.shown = true;
        self.back = 1;
        // Planes, primary ones included, are only listed to clients that ask for them.
        self.card
            .set_client_capability(ClientCapability::UniversalPlanes, true)
            .map_err(|e| format!("can't list planes: {e}"))?;
        // The CRTC's primary plane is the one now showing the base buffer.
        let plane = self
            .card
            .plane_handles()
            .map_err(|e| format!("list planes: {e}"))?
            .into_iter()
            .find(|&p| self.card.get_plane(p).is_ok_and(|info| info.framebuffer() == Some(base)))
            .ok_or("no plane is showing the display's buffer")?;
        let mut small = Vec::new();
        let result = (|| {
            for _ in 0..self.buffers.len() {
                small.push(Scanout::new(&self.card, (w, h))?);
            }
            // Source coordinates are 16.16 fixed point.
            self.card
                .set_plane(
                    plane,
                    self.output.crtc,
                    Some(small[0].fb),
                    0,
                    (0, 0, mode.0, mode.1),
                    (0, 0, w << 16, h << 16),
                )
                .map_err(|e| format!("the display can't scale {w}x{h} up to {}x{}: {e}", mode.0, mode.1))
        })();
        // Whichever set of buffers isn't on screen now goes.
        let unused = match result {
            Ok(()) => std::mem::replace(&mut self.buffers, small),
            Err(_) => small,
        };
        for b in unused {
            let _ = self.card.destroy_framebuffer(b.fb);
            let _ = self.card.destroy_dumb_buffer(b.buffer);
        }
        let showing = if result.is_ok() { self.buffers[0].fb } else { base };
        self.start_atomic(showing);
        result?;
        self.render = size;
        self.scaled_plane = Some(plane);
        Ok(())
    }

    /// Every plane the card has (primary, overlay and cursor) with its formats and
    /// properties, for hardware reports.
    pub fn planes(&self) -> Result<Vec<PlaneReport>, String> {
        // Primary and cursor planes are only listed to clients that ask for them.
        self.card
            .set_client_capability(ClientCapability::UniversalPlanes, true)
            .map_err(|e| format!("can't list planes: {e}"))?;
        let res = self.card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let handles = self.card.plane_handles().map_err(|e| format!("list planes: {e}"))?;
        let mut planes = Vec::new();
        for handle in handles {
            let info = self.card.get_plane(handle).map_err(|e| format!("get plane: {e}"))?;
            let values = self.card.get_properties(handle).map_err(|e| format!("plane properties: {e}"))?;
            let mut kind = String::from("unknown");
            let mut properties = Vec::new();
            for (&prop, &raw) in &values {
                let Ok(prop) = self.card.get_property(prop) else { continue };
                let name = prop.name().to_string_lossy().into_owned();
                let value = describe_property(&prop, raw);
                if name == "type" {
                    kind = value.split(' ').next().unwrap_or("unknown").to_lowercase();
                }
                properties.push((name, value));
            }
            planes.push(PlaneReport {
                id: u32::from(handle),
                kind,
                this_display: res.filter_crtcs(info.possible_crtcs()).contains(&self.output.crtc),
                formats: info.formats().iter().map(|&f| fourcc_name(f)).collect(),
                properties,
            });
        }
        Ok(planes)
    }

    /// Set the scaling plane's `SCALING_FILTER` property to the choice called `name`
    /// (Linux offers `Default` and `Nearest Neighbor`; case doesn't matter), after
    /// [`Display::scale_from`]. Drivers that can't choose a filter don't have the
    /// property, and the error says so.
    pub fn set_scaling_filter(&self, name: &str) -> Result<(), String> {
        let plane = self.scaled_plane.ok_or("the display isn't scaling frames")?;
        let values = self.card.get_properties(plane).map_err(|e| format!("plane properties: {e}"))?;
        let prop = values
            .iter()
            .filter_map(|(&p, _)| self.card.get_property(p).ok())
            .find(|p| p.name().to_bytes() == b"SCALING_FILTER")
            .ok_or("the primary plane has no SCALING_FILTER property")?;
        let property::ValueType::Enum(choices) = prop.value_type() else {
            return Err("SCALING_FILTER isn't an enum".into());
        };
        let (_, choices) = choices.values();
        let choice = choices
            .iter()
            .find(|c| c.name().to_string_lossy().eq_ignore_ascii_case(name))
            .ok_or_else(|| {
                let names: Vec<_> = choices.iter().map(|c| c.name().to_string_lossy()).collect();
                format!("SCALING_FILTER has no {name:?}; it offers {}", names.join(", "))
            })?;
        self.card
            .set_property(plane, prop.handle(), choice.value())
            .map_err(|e| format!("set SCALING_FILTER to {name}: {e}"))
    }

    /// What the monitor shows now, every plane of it, read back through the display
    /// hardware (see [`super::writeback`]), with the `cursor` or without.
    pub fn capture(&mut self, cursor: bool) -> Result<crate::headless::Image, String> {
        self.capture_frames(1, cursor, |_, _| ())
    }

    /// [`Display::capture`] `count` frames in a row, keeping writeback on between
    /// them: `each` gets a frame's number and what it took. Returns the last.
    pub fn capture_frames(
        &mut self,
        count: usize,
        cursor: bool,
        mut each: impl FnMut(usize, super::writeback::Timing),
    ) -> Result<crate::headless::Image, String> {
        self.wait_for_flip()?;
        if self.atomic.is_none() {
            return Err("the display doesn't take atomic commits".into());
        }
        let started = Instant::now();
        let mut wb = super::writeback::Writeback::open(&self.card, self.output.crtc, self.output.mode)?;
        wb.cursor = cursor;
        let mut last = Err("no frames asked for".to_owned());
        for i in 0..count {
            last = wb.frame(&self.card);
            if last.is_err() {
                break;
            }
            each(i, wb.timing);
        }
        let t = wb.timing;
        wb.close(&self.card);
        log::info!(
            "kms: captured the screen's {} planes in {:.1} ms (the last frame: commit {:.1}, written {:.1}, read {:.1})",
            t.planes,
            started.elapsed().as_secs_f64() * 1000.0,
            t.commit.as_secs_f64() * 1000.0,
            t.written.as_secs_f64() * 1000.0,
            t.read.as_secs_f64() * 1000.0
        );
        last
    }

    /// The DRM device and the CRTC this display drives, for planes of a probe's own.
    pub fn card(&self) -> (&Card, crtc::Handle) {
        (&self.card, self.output.crtc)
    }

    pub fn refresh_hz(&self) -> u32 {
        self.output.mode.vrefresh()
    }

    /// The monitor's EDID, from the connector's property of that name: none from a
    /// virtual display, or a monitor that sends none.
    pub fn edid(&self) -> Option<Vec<u8>> {
        let values = self.card.get_properties(self.output.connector).ok()?;
        let blob = values.iter().find_map(|(&p, &value)| {
            let info = self.card.get_property(p).ok()?;
            (info.name().to_bytes() == b"EDID" && value != 0).then_some(value)
        })?;
        self.card.get_property_blob(blob).ok()
    }

    /// Connector name, e.g. `Virtual-1` or `HDMIA-1`.
    /// The DRM card number and the connector's id, as a CEC adapter names its
    /// connector.
    pub fn connector_ids(&self) -> (u32, u32) {
        (self.card_no, u32::from(self.output.connector))
    }

    pub fn output_name(&self) -> &str {
        &self.output.name
    }

    /// DRM driver name and description, e.g. `virtio_gpu (virtio GPU)`.
    pub fn driver(&self) -> &str {
        &self.driver
    }

    pub fn buffer_count(&self) -> usize {
        self.buffers.len()
    }

    /// The buffer the next frame goes into, as an index into [`Display::export_buffers`].
    /// With two buffers, wait for any pending flip first ([`Display::wait_for_flip`]):
    /// until then the back buffer is still on screen.
    pub fn back_index(&self) -> usize {
        self.back
    }

    /// The bytes of every buffer made for the display: the screen's, the cursor's and
    /// the planes'. The GPU draws into the same memory, so none of it is the
    /// renderer's too.
    pub fn buffer_bytes(&self) -> u64 {
        let screen: u64 = self.buffers.iter().map(|b| dumb_bytes(&b.buffer)).sum();
        let cursor = self.cursor.as_ref().map_or(0, |c| dumb_bytes(&c.buffer));
        screen + cursor + self.atomic.as_ref().map_or(0, Atomic::buffer_bytes)
    }

    /// The canvas plane's aliases of its buffers, if it has any.
    pub fn canvas_aliases(&self) -> Option<&super::aliases::Aliases> {
        self.atomic.as_ref().and_then(Atomic::canvas_aliases)
    }

    /// Each scanout buffer as a dma-buf, with its row pitch in bytes, in buffer order,
    /// so the GPU can render into them directly (direct scanout) instead of the CPU
    /// copying frames in. The buffers stay this display's: they're shown with
    /// [`Display::flip`] as usual. Call after [`Display::scale_from`], which replaces them.
    pub fn export_buffers(&self) -> Result<Vec<(OwnedFd, u32)>, String> {
        self.buffers
            .iter()
            .map(|b| {
                let flags = (libc::O_CLOEXEC | libc::O_RDWR) as u32;
                let fd = self
                    .card
                    .buffer_to_prime_fd(b.buffer.handle(), flags)
                    .map_err(|e| format!("export scanout buffer as a dma-buf: {e}"))?;
                Ok((fd, b.buffer.pitch()))
            })
            .collect()
    }

    /// Copy tightly packed rows (`width * 4` bytes each, [`RENDER_FORMAT`]) into the
    /// back buffer. With two buffers this first waits for any pending flip, because
    /// the back buffer is the one still on screen until then.
    pub fn copy_into_back(&mut self, rows: &[u8]) -> Result<(), String> {
        if self.buffers.len() < 3 {
            self.wait_for_flip()?;
        }
        let (w, _) = self.size();
        let row_bytes = (w * 4) as usize;
        let back = &mut self.buffers[self.back];
        let pitch = back.buffer.pitch() as usize;
        let mut map =
            self.card.map_dumb_buffer(&mut back.buffer).map_err(|e| format!("map dumb buffer: {e}"))?;
        let dst = map.as_mut();
        for (y, src) in rows.chunks(row_bytes).enumerate() {
            dst[y * pitch..y * pitch + row_bytes].copy_from_slice(src);
        }
        Ok(())
    }

    /// Set every pixel of scanout buffer `index` (its padding rows too) to `pixel`
    /// with the CPU, through the buffer's mapping. For kms-probe's bench, which fills
    /// a buffer before drawing part of it to see which pixels the GPU wrote.
    pub fn fill_buffer(&mut self, index: usize, pixel: u32) -> Result<(), String> {
        let b = self.buffers.get_mut(index).ok_or("no such buffer")?;
        let mut map =
            self.card.map_dumb_buffer(&mut b.buffer).map_err(|e| format!("map dumb buffer: {e}"))?;
        let bytes = pixel.to_le_bytes();
        for px in map.as_mut().as_chunks_mut::<4>().0 {
            *px = bytes;
        }
        Ok(())
    }

    /// The pixels of scanout buffer `index` at `points` (x, y), read by the CPU.
    pub fn read_pixels(&mut self, index: usize, points: &[(u32, u32)]) -> Result<Vec<u32>, String> {
        let b = self.buffers.get_mut(index).ok_or("no such buffer")?;
        let pitch = b.buffer.pitch() as usize;
        let map = self.card.map_dumb_buffer(&mut b.buffer).map_err(|e| format!("map dumb buffer: {e}"))?;
        let data = map.as_ref();
        points
            .iter()
            .map(|&(x, y)| {
                let at = y as usize * pitch + x as usize * 4;
                let px = data.get(at..at + 4).ok_or_else(|| format!("({x}, {y}) is outside the buffer"))?;
                Ok(u32::from_le_bytes([px[0], px[1], px[2], px[3]]))
            })
            .collect()
    }

    /// Say how much of the frame just committed (in the back buffer) isn't opaque, on
    /// a grid of points: on the frame plane those pixels show the background (#108).
    fn log_frame_alpha(&mut self, (w, h): (u32, u32)) {
        let points: Vec<(u32, u32)> =
            (0..32).flat_map(|i| (0..32).map(move |j| (i * w / 32 + w / 64, j * h / 32 + h / 64))).collect();
        match self.read_pixels(self.back, &points) {
            Ok(px) => {
                let clear = px.iter().filter(|p| *p >> 24 != 0xff).count();
                log::info!(
                    "kms: the frame is on its own plane; {clear} of {} sampled pixels aren't opaque",
                    px.len()
                );
            }
            Err(e) => log::warn!("kms: reading the frame's alpha: {e}"),
        }
    }

    /// The DRM device, to poll for page-flip events alongside other input.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.card.as_fd()
    }

    /// A page flip is queued and has not completed.
    pub fn flip_pending(&self) -> bool {
        self.pending
    }

    /// Whether a page flip is pending and hasn't happened yet, though nobody has read
    /// that it did ([`Display::dispatch_events`]).
    pub fn still_flipping(&self) -> bool {
        let mut fd = libc::pollfd { fd: self.fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `fd` is one valid pollfd for the whole call, which doesn't wait.
        self.pending && unsafe { libc::poll(&mut fd, 1, 0) } == 0
    }

    /// Read the DRM events waiting on [`Display::fd`]. Blocks if there are none, so
    /// call it only once the fd is readable or a flip is pending.
    pub fn dispatch_events(&mut self) -> Result<(), String> {
        for event in self.card.receive_events().map_err(|e| format!("receive events: {e}"))? {
            if let Event::PageFlip(flip) = event {
                self.pending = false;
                self.flips_done += 1;
                self.last_vblank = Some(monotonic_instant(flip.duration));
            }
        }
        Ok(())
    }

    /// When the next frame will reach the screen: a whole number of refresh periods
    /// after the last page flip, the first one still to come. Animations are
    /// sampled at this time, so motion is smooth even when a frame starts late.
    pub fn next_vblank(&self) -> Instant {
        let now = Instant::now();
        let period = Duration::from_secs_f64(1.0 / f64::from(self.refresh_hz().max(1)));
        match self.last_vblank {
            Some(v) if v <= now => {
                let periods = (now - v).as_secs_f64() / period.as_secs_f64();
                v + period.mul_f64(periods.floor() + 1.0)
            }
            _ => now,
        }
    }

    /// When the last page flip reached the screen, if one has.
    pub fn last_vblank(&self) -> Option<Instant> {
        self.last_vblank
    }

    /// Block until the pending page flip (if any) has happened, i.e. until vblank.
    /// Returns how long it waited.
    pub fn wait_for_flip(&mut self) -> Result<Duration, String> {
        if !self.pending {
            return Ok(Duration::ZERO);
        }
        let started = Instant::now();
        crate::gpu_work::flip_wait(|| {
            while self.pending {
                self.dispatch_events()?;
            }
            Ok(started.elapsed())
        })
    }

    /// Show `image` as the hardware cursor. Call after the first [`Display::flip`]:
    /// a cursor needs an active CRTC.
    //
    // The legacy cursor ioctls are deprecated in the drm crate in favor of cursor
    // planes, but the kernel applies legacy cursor updates asynchronously. Moving a
    // cursor plane with SETPLANE waits for vblank on atomic drivers such as vc4, which
    // would stall the frame loop on every pointer motion. Atomic commits with the
    // cursor plane are the long-term path.
    #[allow(deprecated)]
    pub fn show_cursor(&mut self, image: &Bitmap) -> Result<(), String> {
        assert!(image.width <= CURSOR_SIZE && image.height <= CURSOR_SIZE, "cursor fits the buffer");
        assert_eq!(image.pixels.len(), (image.width * image.height) as usize);
        let mut buffer = self
            .card
            .create_dumb_buffer((CURSOR_SIZE, CURSOR_SIZE), DrmFourcc::Argb8888, 32)
            .map_err(|e| format!("create cursor buffer: {e}"))?;
        let pitch = buffer.pitch() as usize;
        {
            let mut map =
                self.card.map_dumb_buffer(&mut buffer).map_err(|e| format!("map cursor buffer: {e}"))?;
            let dst = map.as_mut();
            dst.fill(0);
            for (y, row) in image.pixels.chunks(image.width as usize).enumerate() {
                for (x, px) in row.iter().enumerate() {
                    dst[y * pitch + x * 4..][..4].copy_from_slice(&px.to_le_bytes());
                }
            }
        }
        let hotspot = (image.hotspot.0 as i32, image.hotspot.1 as i32);
        if let Err(e) = self.card.set_cursor2(self.output.crtc, Some(&buffer), hotspot) {
            let _ = self.card.destroy_dumb_buffer(buffer);
            return Err(format!("set cursor (no hardware cursor on this output?): {e}"));
        }
        if let Some(old) = self.cursor.replace(Cursor { buffer, hotspot }) {
            let _ = self.card.destroy_dumb_buffer(old.buffer);
        }
        Ok(())
    }

    /// What moves the cursor. Make it once the frame's size is settled.
    pub fn cursor_mover(&self) -> Result<CursorMover, String> {
        let file = self.card.0.try_clone().map_err(|e| format!("dup the display's device: {e}"))?;
        let (mode, frame) = (self.mode_size(), self.size());
        Ok(CursorMover {
            card: Card(file),
            crtc: self.output.crtc,
            scale: (mode.0 as f32 / frame.0 as f32, mode.1 as f32 / frame.1 as f32),
            hotspot: self.cursor.as_ref().map(|c| c.hotspot),
        })
    }

    /// Turn the display off (`on` false) or back on, through the connector's DPMS
    /// property. With the signal gone, a monitor goes into its own power saving.
    /// Atomic drivers (vc4) turn the CRTC off and keep the planes as they were, so
    /// the last frame, the scaling and the cursor come back with it. Page flips fail
    /// while it's off, so draw nothing until it's on again. Waits for a pending flip
    /// first. Does nothing before the first frame.
    pub fn set_power(&mut self, on: bool) -> Result<(), String> {
        if !self.shown {
            return Ok(());
        }
        self.wait_for_flip()?;
        let connector = self.output.connector;
        let values = self.card.get_properties(connector).map_err(|e| format!("connector properties: {e}"))?;
        let prop = values
            .iter()
            .filter_map(|(&p, _)| self.card.get_property(p).ok())
            .find(|p| p.name().to_bytes() == b"DPMS")
            .ok_or("the connector has no DPMS property")?;
        let property::ValueType::Enum(choices) = prop.value_type() else {
            return Err("DPMS isn't an enum".into());
        };
        let want = if on { "On" } else { "Off" };
        let (_, choices) = choices.values();
        let choice = choices
            .iter()
            .find(|c| c.name().to_bytes() == want.as_bytes())
            .ok_or_else(|| format!("DPMS has no {want:?}"))?;
        self.card
            .set_property(connector, prop.handle(), choice.value())
            .map_err(|e| format!("set DPMS {want}: {e}"))
    }

    /// The CRTC's property `name` and its value now, if it has one.
    fn crtc_property(&self, name: &str) -> Option<(property::Handle, u64)> {
        let values = self.card.get_properties(self.output.crtc).ok()?;
        values
            .iter()
            .find(|&(&p, _)| self.card.get_property(p).is_ok_and(|p| p.name().to_bytes() == name.as_bytes()))
            .map(|(&p, &value)| (p, value))
    }

    /// How many entries the display's gamma table has: `None` without one (the Pi 4).
    pub fn gamma_size(&self) -> Option<usize> {
        self.crtc_property("GAMMA_LUT")?;
        let (_, size) = self.crtc_property("GAMMA_LUT_SIZE")?;
        usize::try_from(size).ok().filter(|&s| s >= 2)
    }

    /// Show everything with `gamma` ([`crate::panel`]), 1 for as it is: the hardware's
    /// table, which covers the planes and the cursor and costs a frame nothing. Waits
    /// for a pending flip first.
    pub fn set_gamma(&mut self, gamma: f32) -> Result<(), String> {
        let Some(size) = self.gamma_size() else { return Ok(()) };
        let Some((prop, now)) = self.crtc_property("GAMMA_LUT") else { return Ok(()) };
        let table = crate::panel::table(gamma, size);
        if table.is_none() && now == 0 {
            return Ok(());
        }
        self.wait_for_flip()?;
        // `struct drm_color_lut`: red, green, blue, and a reserved field.
        let blob = match table {
            Some(t) => {
                let entries: Vec<[u16; 4]> = t.into_iter().map(|v| [v, v, v, 0]).collect();
                let blob = self.card.create_property_blob(entries.as_slice());
                blob.map_err(|e| format!("make a gamma table: {e}"))?.into()
            }
            None => 0,
        };
        let set = self.card.set_property(self.output.crtc, prop, blob);
        if blob != 0 {
            // The display keeps the one it's using.
            let _ = self.card.destroy_property_blob(blob);
        }
        set.map_err(|e| format!("set the gamma table: {e}"))
    }

    /// Show the back buffer: set the CRTC on the first frame, page-flip after that.
    /// Only one flip may be queued, so this first waits for the previous one.
    /// Returns how long it waited.
    pub fn flip(&mut self) -> Result<Duration, String> {
        self.flip_with(None)
    }

    /// [`Display::flip`], showing `video` on the video plane (or nothing there) in the
    /// same commit. Only a placement [`Display::video_fits`] said yes to; without
    /// atomic commits there's no plane, and `video` must be `None`. Should the commit
    /// fail with the video anyway, the frame goes without it, and that placement is
    /// refused from then on (the caller draws it on the GPU).
    pub fn flip_with(&mut self, video: Option<&Placement>) -> Result<Duration, String> {
        self.flip_with_planes(video, None, None, None)
    }

    /// [`Display::flip_with`], also showing a window on the window plane (or nothing
    /// there): only one [`Display::prepare_window`] made and
    /// [`Display::window_fits`] said yes to. Should the commit fail with it anyway,
    /// the frame goes without it (one frame without the window, which was taken out
    /// of the frame), and that placement is refused from then on. The same goes
    /// for a canvas on the canvas plane ([`Display::prepare_canvas`]).
    ///
    /// `fence`: the frame's, if the GPU may still be drawing it. The kernel holds the
    /// flip until it's signalled, or it's waited for here where the display can't take
    /// it ([`Display::takes_fences`]). The window has a fence of its own, taken with
    /// [`Display::take_window_fence`] first. What goes on the other planes has been
    /// waited for.
    pub fn flip_with_planes(
        &mut self,
        video: Option<&Placement>,
        window: Option<&WindowShow>,
        canvas: Option<&CanvasShow>,
        fence: Option<OwnedFd>,
    ) -> Result<Duration, String> {
        let waited = self.wait_for_flip()?;
        // Closed on the way out, whatever happens: the kernel keeps the fence itself.
        let fence = match fence {
            Some(f) if !self.takes_fences() => {
                crate::frame_fence::wait(&f)?;
                None
            }
            f => f,
        };
        let fence = fence.as_ref().map(AsFd::as_fd);
        let fb = self.buffers[self.back].fb;
        let scale = self.video_scale();
        let (mode, frame_size) = (self.mode_size(), self.render);
        // The frame is drawn all the same, for when something shows over the video.
        let mut desktop = if video.is_some() { self.desktop } else { Desktop::Whole };
        let shown = Shown(&self.buffers[self.back].buffer, frame_size);
        let mut check_alpha = false;
        if let Some(atomic) = &mut self.atomic {
            // The frame on its plane over the background, as `prepare_background`
            // got ready (and tested), or alone on the primary plane. The latter is
            // also what's committed should anything with planes fail.
            let mut primary_only = drm::control::atomic::AtomicModeReq::new();
            let primary = atomic.primary_plane();
            match &atomic.frame {
                // Its own size again, after a background scaled up (#716).
                Some(_) => primary.show_sized(&mut primary_only, fb, frame_size, mode),
                None => primary.show(&mut primary_only, fb),
            }
            primary.fence(&mut primary_only, fence);
            if let Some(f) = atomic.frame.as_ref().filter(|f| f.is_committed()) {
                f.add(&mut primary_only, None, frame_size, mode);
            }
            let mut frame_on = false;
            let mut req = primary_only.clone();
            match desktop {
                Desktop::Whole => {}
                Desktop::Off => {
                    req = drm::control::atomic::AtomicModeReq::new();
                    atomic.no_desktop(&mut req, frame_size, mode);
                }
                Desktop::Over(area) => {
                    req = drm::control::atomic::AtomicModeReq::new();
                    primary.off(&mut req);
                    let f = atomic.frame.as_mut().ok_or("no plane for the frame")?;
                    let alpha = f.alpha_fb(&self.card, self.back, &shown)?;
                    f.add_over(&mut req, alpha, area);
                    f.fence(&mut req, fence);
                }
            }
            if let Some(f) = &atomic.frame
                && let Some(((bg, bg_size), alpha)) = f.ready().filter(|_| desktop == Desktop::Whole)
            {
                req = drm::control::atomic::AtomicModeReq::new();
                primary.show_sized(&mut req, bg, bg_size, mode);
                f.add(&mut req, Some(alpha), frame_size, mode);
                f.fence(&mut req, fence);
                frame_on = true;
            }
            let mut video = video;
            let mut window = window;
            let mut canvas = canvas;
            if let Some(v) = &mut atomic.video {
                v.add(&self.card, &mut req, video, scale)?;
            }
            if let Some(w) = &atomic.window {
                w.add(&mut req, window);
                w.fence(&mut req, window);
            }
            if let Some(c) = &atomic.canvas {
                c.add(&mut req, canvas);
            }
            let result = plane::flip(&self.card, &req);
            if let Err(e) = &result
                && (video.is_some() || window.is_some() || canvas.is_some() || frame_on)
            {
                log::warn!("kms: a commit with planes failed ({e}); drawing on the GPU instead");
                // Over a video the frame has only what's drawn there, on black, so shows
                // no video, once: the next is drawn with it.
                match std::mem::replace(&mut desktop, Desktop::Whole) {
                    Desktop::Whole => {}
                    Desktop::Off => self.takes_alone = Some(false),
                    Desktop::Over(area) => {
                        self.takes_over.insert(area, false);
                    }
                }
                if frame_on && let Some(f) = &mut atomic.frame {
                    // This frame left the background out, so shows black where it
                    // would be, once: the next is drawn with it.
                    f.refuse(&format!("{e}"));
                    frame_on = false;
                }
                if let (Some(p), Some(v)) = (video, &mut atomic.video) {
                    v.refuse(p, scale);
                }
                if let (Some(s), Some(w)) = (window, &mut atomic.window) {
                    w.refuse(s);
                }
                if let (Some(s), Some(c)) = (canvas, &mut atomic.canvas) {
                    c.refuse(s);
                }
                (video, window, canvas) = (None, None, None);
                let mut req = primary_only;
                if let Some(v) = &mut atomic.video {
                    v.add(&self.card, &mut req, None, scale)?;
                }
                if let Some(w) = &atomic.window {
                    w.add(&mut req, None);
                }
                if let Some(c) = &atomic.canvas {
                    c.add(&mut req, None);
                }
                plane::flip(&self.card, &req).map_err(|e| format!("atomic flip: {e}"))?;
            } else {
                result.map_err(|e| format!("atomic flip: {e}"))?;
            }
            if let Some(v) = &mut atomic.video {
                v.committed(&self.card, video, scale);
            }
            if let Some(w) = &mut atomic.window {
                w.committed(window);
            }
            if let Some(c) = &mut atomic.canvas {
                c.committed(canvas);
            }
            if let Some(f) = &mut atomic.frame {
                f.committed(frame_on, self.flips_queued + 1);
                if matches!(desktop, Desktop::Over(_)) {
                    f.committed_over();
                }
                check_alpha = frame_on && !std::mem::replace(&mut f.alpha_checked, true);
            }
            self.was = desktop;
            self.pending = true;
            self.flips_queued += 1;
        } else if self.shown {
            assert!(
                video.is_none() && window.is_none() && canvas.is_none(),
                "no planes without atomic commits"
            );
            self.card
                .page_flip(self.output.crtc, fb, PageFlipFlags::EVENT, None)
                .map_err(|e| format!("page flip: {e}"))?;
            self.pending = true;
            self.flips_queued += 1;
        } else {
            self.card
                .set_crtc(
                    self.output.crtc,
                    Some(fb),
                    (0, 0),
                    &[self.output.connector],
                    Some(self.output.mode),
                )
                .map_err(|e| format!("set CRTC (is another process DRM master?): {e}"))?;
            self.shown = true;
            self.start_atomic(fb);
        }
        if check_alpha {
            self.log_frame_alpha(frame_size);
        }
        self.back = (self.back + 1) % self.buffers.len();
        Ok(waited)
    }

    /// Flip with atomic commits from now on, if the driver can: `showing` is on
    /// screen. Otherwise frames page-flip the legacy way.
    fn start_atomic(&mut self, showing: framebuffer::Handle) {
        match Atomic::start(&self.card, self.output.crtc, showing) {
            Ok(a) => {
                log::info!("kms: frames flip with atomic commits");
                self.atomic = Some(a);
            }
            Err(e) => log::info!("kms: page flips the legacy way ({e}); video is drawn on the GPU"),
        }
    }

    /// Whether a flip can be given a frame's fence to wait for: with atomic commits (so
    /// not the first frame), where the planes frames go on take one.
    pub fn takes_fences(&self) -> bool {
        self.atomic.as_ref().is_some_and(Atomic::takes_fences)
    }

    /// How many times bigger the mode is than the frames, each way: placements are
    /// in frame pixels, planes in the mode's.
    fn video_scale(&self) -> (f64, f64) {
        let (mode, frame) = (self.mode_size(), self.render);
        (f64::from(mode.0) / f64::from(frame.0.max(1)), f64::from(mode.1) / f64::from(frame.1.max(1)))
    }

    /// Set the most planes may take of the display controller's clock, in Hz
    /// (`--plane-limit`), instead of what's worked out for the mode.
    pub fn set_plane_limit(&mut self, limit: Option<f64>) {
        self.plane_limit = limit;
    }

    /// The mode's timing.
    fn timing(&self) -> Timing {
        let mode = self.output.mode;
        Timing {
            clock_hz: f64::from(mode.clock()) * 1e3,
            width: u32::from(mode.size().0),
            total: u32::from(mode.hsync().2),
        }
    }

    /// Whether the display controller keeps up with a video of `cost` on its plane,
    /// if need be with the background drawn into the frame ([`crate::plane_load::room`]):
    /// [`Display::make_room`] then does that. `on`: a video is on the plane already.
    fn has_room(&mut self, cost: Cost, on: bool, desktop: Desktop) -> bool {
        if !self.driver.starts_with("vc4 ") {
            self.video_room = match desktop {
                Desktop::Whole => Room::AsItIs,
                Desktop::Over(_) => Room::Under,
                Desktop::Off => Room::Alone,
            };
            return true;
        }
        let frame = Cost::rgb(self.render, self.mode_size());
        let background = !self.full_screen
            && self.atomic.as_ref().and_then(|a| a.frame.as_ref()).is_some_and(|f| f.usable());
        let was = self.video_room;
        let now = if on { was } else { Room::Not };
        let (timing, limit) = (self.timing(), self.plane_limit);
        let (room, load) = match desktop {
            Desktop::Whole => room(timing, frame, background, cost, limit, now),
            Desktop::Over((.., w, h)) => room_under(timing, cost, (w, h), limit, now != Room::Not),
            Desktop::Off => room_alone(timing, cost, limit, now != Room::Not),
        };
        self.video_room = room;
        if room != was {
            log::info!(
                "kms: Video of {:?} shown at {:?} needs {load}: {}",
                cost.src,
                cost.dest,
                match room {
                    Room::AsItIs => "it can go on its plane",
                    Room::BackgroundInFrame => "it can go on its plane, the background drawn in the frame",
                    Room::Alone => "it can go on its plane, with no plane of the desktop's",
                    Room::Under => "it can go on its plane, under only what's drawn over it",
                    Room::Not => "it's drawn on the GPU",
                }
            );
        }
        room != Room::Not
    }

    /// Whether a window fills the screen, and whether all it draws besides video is
    /// `black`, in the frame about to be drawn: a video may then go without the
    /// desktop's planes. Before [`Display::video_fits`] is asked.
    pub fn set_full_screen(&mut self, on: bool, black: bool) {
        (self.full_screen, self.black) = (on, black);
    }

    /// Whether the driver shows `video` with no desktop plane: a test commit, once.
    fn takes_alone(&mut self, video: &Placement) -> bool {
        if let Some(takes) = self.takes_alone {
            return takes;
        }
        let (scale, mode, render) = (self.video_scale(), self.mode_size(), self.render);
        let Some(atomic) = self.atomic.as_mut() else { return false };
        let mut req = drm::control::atomic::AtomicModeReq::new();
        atomic.no_desktop(&mut req, render, mode);
        let Some(v) = &mut atomic.video else { return false };
        let tested = v.add(&self.card, &mut req, Some(video), scale).and_then(|()| {
            let test = drm::control::AtomicCommitFlags::TEST_ONLY;
            self.card.atomic_commit(test, req).map_err(|e| format!("test commit: {e}"))
        });
        match &tested {
            Ok(()) => log::info!("kms: a video can show with no plane of the desktop's"),
            Err(e) => log::info!("kms: a video can't show without the desktop's planes ({e})"),
        }
        self.takes_alone = Some(tested.is_ok());
        tested.is_ok()
    }

    /// Whether the driver shows `video` with `area` of the frame over it and nothing else
    /// of the desktop's: a test commit, once for each area.
    fn takes_over(&mut self, video: &Placement, area: Area) -> bool {
        if let Some(&takes) = self.takes_over.get(&area) {
            return takes;
        }
        let (scale, frame_size) = (self.video_scale(), self.render);
        if frame_size != self.mode_size() {
            return false;
        }
        let Some(atomic) = self.atomic.as_mut() else { return false };
        let primary = atomic.primary_plane();
        let (Some(f), Some(v)) = (&mut atomic.frame, &mut atomic.video) else { return false };
        if !f.goes_over() {
            return false;
        }
        let shown = Shown(&self.buffers[self.back].buffer, frame_size);
        let tested = f.alpha_fb(&self.card, self.back, &shown).and_then(|alpha| {
            let mut req = drm::control::atomic::AtomicModeReq::new();
            primary.off(&mut req);
            f.add_over(&mut req, alpha, area);
            v.add(&self.card, &mut req, Some(video), scale)?;
            let test = drm::control::AtomicCommitFlags::TEST_ONLY;
            self.card.atomic_commit(test, req).map_err(|e| format!("test commit: {e}"))
        });
        match &tested {
            Ok(()) => log::info!("kms: a video can show under {area:?} of the frame"),
            Err(e) => log::info!("kms: a video can't show under {area:?} of the frame ({e})"),
        }
        // A menu growing over it makes many.
        if self.takes_over.len() >= 64 {
            self.takes_over.clear();
        }
        self.takes_over.insert(area, tested.is_ok());
        tested.is_ok()
    }

    /// Whether the next commit shows the desktop's planes another way than the latest
    /// did: it's to be a frame's, even if nothing drawn changed.
    pub fn desktop_changes(&self) -> bool {
        std::mem::discriminant(&self.desktop) != std::mem::discriminant(&self.was)
    }

    /// Have the next frame draw the background, if the `video` going on its plane needs
    /// the room ([`Display::video_fits`] found out), or have the background go on its
    /// own plane again. One commit does both, so the controller never shows all three.
    /// `over`: the video goes under that much of the frame ([`Display::video_fits_under`]).
    pub fn make_room(&mut self, video: bool, over: Option<Area>) {
        self.desktop = match over {
            Some(area) => Desktop::Over(area),
            None if video && self.video_room == Room::Alone => Desktop::Off,
            None => Desktop::Whole,
        };
        let aside = self.full_screen || (video && self.video_room == Room::BackgroundInFrame);
        if let Some(f) = self.atomic.as_mut().and_then(|a| a.frame.as_mut()) {
            f.set_aside(aside);
        }
    }

    /// Whether the display controller keeps up with `cost` on a plane over the
    /// desktop's ([`crate::plane_load`]). The Pi's driver doesn't say, and shows black
    /// where it doesn't (#1312). Other drivers are taken at their word. `on`: it's
    /// showing already.
    fn keeps_up(&mut self, over: Over, cost: Cost, on: bool) -> bool {
        if !self.driver.starts_with("vc4 ") {
            return true;
        }
        let timing = self.timing();
        // The frame, and the background under it if that's a plane of its own.
        let frame = Cost::rgb(self.render, self.mode_size());
        let background = self.atomic.as_ref().and_then(|a| a.frame.as_ref()).is_some_and(|f| f.on());
        let planes = if background { vec![frame, frame, cost] } else { vec![frame, cost] };
        let load = Load::of(timing, &planes, self.plane_limit);
        let fits = load.fits(on);
        let was = std::mem::replace(&mut self.too_much[over as usize], !fits);
        if was == fits {
            log::info!(
                "kms: {over:?} of {:?} shown at {:?} needs {load}: {}",
                cost.src,
                cost.dest,
                if fits { "it can go on its plane" } else { "it's drawn on the GPU" }
            );
        }
        fits
    }

    /// Whether `video` can go on the video plane: there is one, the display controller
    /// keeps up with it (see [`Display::make_room`]), and the driver takes the frame
    /// placed so (its scaler has limits; asked once for each placement).
    pub fn video_fits(&mut self, video: &Placement) -> bool {
        let alone = self.black && self.takes_alone(video);
        self.fits(video, if alone { Desktop::Off } else { Desktop::Whole })
    }

    /// Whether `video` can go on the video plane with `area` of the desktop's frame over
    /// it on the frame's, and nothing else.
    pub fn video_fits_under(&mut self, video: &Placement, area: Area) -> bool {
        self.takes_over(video, area) && self.fits(video, Desktop::Over(area))
    }

    /// [`Display::video_fits`], with that of the desktop.
    fn fits(&mut self, video: &Placement, desktop: Desktop) -> bool {
        let scale = self.video_scale();
        let Some(on) = self.atomic.as_ref().and_then(|a| a.video.as_ref()).map(|v| v.is_on()) else {
            return false;
        };
        if !self.has_room(plane::VideoPlane::cost(video, scale), on, desktop) {
            return false;
        }
        let Some(v) = self.atomic.as_mut().and_then(|a| a.video.as_mut()) else { return false };
        let fits = v.fits(&self.card, video, scale);
        if fits && !on {
            let cost = plane::VideoPlane::cost(video, scale);
            log::info!("kms: video of {:?} goes on its plane at {:?}", cost.src, cost.dest);
        }
        fits
    }

    /// Put `video` on the video plane (or take what's there off) without a new
    /// desktop frame, if that changes what it shows: a video frame came and nothing
    /// else did. Waits for a pending flip first. Returns whether it committed.
    pub fn show_video(&mut self, video: Option<&Placement>) -> Result<bool, String> {
        let scale = self.video_scale();
        if !self.video_changes(video) {
            return Ok(false);
        }
        self.wait_for_flip()?;
        let Some(v) = self.atomic.as_mut().and_then(|a| a.video.as_mut()) else { return Ok(false) };
        let req = v.request(&self.card, video, scale)?;
        if let Err(e) = plane::flip(&self.card, &req) {
            let Some(p) = video else { return Err(format!("take video off its plane: {e}")) };
            // Drawn on the GPU from the next frame.
            log::warn!("kms: putting video on its plane failed ({e}); drawing it on the GPU instead");
            v.refuse(p, scale);
            return Ok(false);
        }
        v.committed(&self.card, video, scale);
        self.pending = true;
        self.flips_queued += 1;
        Ok(true)
    }

    /// Whether showing `video` (or nothing) on the video plane would change it.
    pub fn video_changes(&self, video: Option<&Placement>) -> bool {
        let scale = self.video_scale();
        self.atomic.as_ref().and_then(|a| a.video.as_ref()).is_some_and(|v| v.changes(video, scale))
    }

    /// Put the frame on an overlay plane over the background (the
    /// `display.background_plane` setting, #108) from the next frame, or back.
    pub fn want_background_plane(&mut self, on: bool) {
        if let Some(f) = self.atomic.as_mut().and_then(|a| a.frame.as_mut()) {
            f.want(on);
        }
    }

    /// Get the frame plane's background ready for the next commit: `bg` (the
    /// desktop's background, [`crate::bg_plane`]) for a frame drawn at `scale`,
    /// drawn into a buffer of its own if none holds it (snow at half size, where
    /// the primary plane scales). Returns whether the next frame goes over a
    /// background, so is to leave it out: the setting is on, the driver hasn't
    /// refused it, frames are the mode's size, and a background is drawn (if not
    /// yet `bg`: one being drawn shows once the GPU is done, [`Display::show_background`]).
    /// Otherwise the next commit puts the frame back on the primary plane.
    pub fn prepare_background(
        &mut self,
        target: &mut crate::headless::Offscreen,
        bg: Option<&crate::bg_plane::PlaneBackground>,
        scale: f32,
    ) -> bool {
        let (mode, frame_size) = (self.mode_size(), self.render);
        let Some(atomic) = self.atomic.as_mut() else { return false };
        let scales = atomic.primary_plane().scales();
        let Some(f) = atomic.frame.as_mut() else { return false };
        f.unprepare();
        let Some(bg) = bg.filter(|_| f.on() && frame_size == mode) else { return false };
        let (at, size) = if scales { (bg.scale(scale), bg.buffer_size(mode, scale)) } else { (scale, mode) };
        // A still background is drawn now, into the buffer the latest commit took
        // off screen once that flips; snow or the globe, which come again, are drawn
        // next time.
        if !bg.animated()
            && f.needs_flip_for(bg, at, self.flips_done)
            && let Err(e) = self.wait_for_flip()
        {
            log::warn!("kms: {e}");
            return false;
        }
        let flips_done = self.flips_done;
        let Some(atomic) = self.atomic.as_mut() else { return false };
        let primary = atomic.primary_plane();
        let Some(f) = atomic.frame.as_mut() else { return false };
        let shown = Shown(&self.buffers[self.back].buffer, frame_size);
        // Drawn, and the driver takes this background and this buffer's frame over
        // it (a test commit, once for each pair): decided before the frame is drawn
        // without its background, so a refusal shows nothing black.
        let ready = f.prepare(&self.card, target, bg, at, size, flips_done).and_then(|drawn| {
            if !drawn {
                return Ok(false);
            }
            let bg = f.background().ok_or("no background drawn")?;
            let alpha = f.alpha_fb(&self.card, self.back, &shown)?;
            if !f.tested(bg.0, alpha) {
                let mut test = drm::control::atomic::AtomicModeReq::new();
                primary.show_sized(&mut test, bg.0, bg.1, mode);
                f.add(&mut test, Some(alpha), frame_size, mode);
                self.card
                    .atomic_commit(drm::control::AtomicCommitFlags::TEST_ONLY, test)
                    .map_err(|e| format!("test commit: {e}"))?;
                f.passed(bg.0, alpha);
            }
            f.set_ready(bg, alpha);
            Ok(true)
        });
        match ready {
            Ok(ready) => ready,
            Err(e) => {
                f.refuse(&e);
                false
            }
        }
    }

    /// Draw the snow step [`Display::prepare_background`] put off until this
    /// iteration's commit was made. A failure turns the plane off.
    pub fn draw_background(&mut self, target: &mut crate::headless::Offscreen) {
        let flips_done = self.flips_done;
        let Some(f) = self.atomic.as_mut().and_then(|a| a.frame.as_mut()) else { return };
        if let Err(e) = f.draw_deferred(&self.card, target, flips_done) {
            f.refuse(&e);
        }
    }

    /// Whether the GPU is drawing a background for the plane: the caller looks
    /// again soon ([`Display::show_background`]).
    pub fn background_drawing(&self) -> bool {
        self.atomic.as_ref().and_then(|a| a.frame.as_ref()).is_some_and(|f| f.drawing())
    }

    /// Show a background the GPU has finished drawing, the frame on its plane, in
    /// a commit of the primary plane alone: unless one is waiting to flip, so this
    /// never waits (the flip's event comes soon, and the caller looks again).
    /// Returns whether it committed.
    pub fn show_background(&mut self, target: &crate::headless::Offscreen) -> Result<bool, String> {
        if self.pending {
            return Ok(false);
        }
        let mode = self.mode_size();
        let Some(atomic) = self.atomic.as_mut() else { return Ok(false) };
        let primary = atomic.primary_plane();
        let Some(f) = atomic.frame.as_mut() else { return Ok(false) };
        let Some((bg, size)) = f.newer(target) else { return Ok(false) };
        let mut req = drm::control::atomic::AtomicModeReq::new();
        primary.show_sized(&mut req, bg, size, mode);
        if let Err(e) = plane::flip(&self.card, &req) {
            // Still showing the last one; the next frame draws the background.
            f.refuse(&format!("{e}"));
            return Ok(false);
        }
        f.background_committed(self.flips_queued + 1);
        self.pending = true;
        self.flips_queued += 1;
        Ok(true)
    }

    /// Whether there's a plane windows can go on.
    pub fn has_window_plane(&self) -> bool {
        self.atomic.as_ref().is_some_and(|a| a.window.is_some())
    }

    /// What's on planes of their own is drawn again for the next frame, though nothing
    /// in it changed: how it's drawn did (the text weight).
    pub fn forget_planes(&mut self) {
        let Some(a) = self.atomic.as_mut() else { return };
        if let Some(w) = a.window.as_mut() {
            w.forget();
        }
        if let Some(c) = a.canvas.as_mut() {
            c.forget();
        }
    }

    /// Draw `lifted` (a window taken out of the frame) into a buffer of the window
    /// plane's, if one doesn't hold it already, and say how the plane shows it and
    /// whether it drew.
    /// Drawing waits for a pending flip first: the buffer drawn into may be the one
    /// it takes off screen.
    pub fn prepare_window(
        &mut self,
        target: &mut crate::headless::Offscreen,
        lifted: &crate::overlay::Lifted,
        scale: f32,
    ) -> Result<(WindowShow, bool), String> {
        let mode = self.video_scale();
        let needs = self
            .atomic
            .as_ref()
            .and_then(|a| a.window.as_ref())
            .ok_or("no window plane")?
            .needs_draw(lifted, scale);
        if needs {
            self.wait_for_flip()?;
        }
        let w = self.atomic.as_mut().and_then(|a| a.window.as_mut()).ok_or("no window plane")?;
        Ok((w.prepare(&self.card, target, lifted, scale, mode)?, needs))
    }

    /// Take the fence of a window just drawn for its plane, so the commit that shows it
    /// waits for the GPU to finish it. Call before each commit, once the frame is
    /// submitted: it may wait for the GPU to wake, though not for it to draw.
    pub fn take_window_fence(&mut self, target: &mut crate::headless::Offscreen) -> Result<(), String> {
        match self.atomic.as_mut().and_then(|a| a.window.as_mut()) {
            Some(w) => w.take_fence(target),
            None => Ok(()),
        }
    }

    /// Draw `lifted`, a window about to open and still invisible, into a buffer of the
    /// window plane's for the next frame to show. Returns whether the plane will take
    /// it; if not, or it can't be drawn, it opens as it would have.
    pub fn prepare_ahead(
        &mut self,
        target: &mut crate::headless::Offscreen,
        lifted: &crate::overlay::Lifted,
        scale: f32,
    ) -> Result<bool, String> {
        let mode = self.video_scale();
        // As in prepare_window: the buffer may be going off screen.
        self.wait_for_flip()?;
        let w = self.atomic.as_mut().and_then(|a| a.window.as_mut()).ok_or("no window plane")?;
        let show = w.prepare_ahead(&self.card, target, lifted, scale, mode)?;
        let fits = w.fits(&self.card, &show) && self.keeps_up(Over::Window, show.cost(), false);
        if !fits {
            let w = self.atomic.as_mut().and_then(|a| a.window.as_mut()).ok_or("no window plane")?;
            w.take_fence(target)?;
            w.wait_drawn()?;
        }
        Ok(fits)
    }

    /// Whether the display controller keeps up with `show` on the window plane, and the
    /// driver takes it (a test commit, asked once for each size and place).
    pub fn window_fits(&mut self, show: &WindowShow) -> bool {
        let on = self.atomic.as_ref().and_then(|a| a.window.as_ref()).is_some_and(|w| w.is_on());
        if !self.keeps_up(Over::Window, show.cost(), on) {
            return false;
        }
        match self.atomic.as_mut().and_then(|a| a.window.as_mut()) {
            Some(w) => w.fits(&self.card, show),
            None => false,
        }
    }

    /// Whether a background newer than the one on screen is ready for the plane.
    pub fn background_changes(&self) -> bool {
        self.atomic.as_ref().and_then(|a| a.frame.as_ref()).is_some_and(|f| f.background_changes())
    }

    /// Whether showing `window` (or nothing) on the window plane would change it.
    pub fn window_changes(&self, window: Option<&WindowShow>) -> bool {
        self.atomic.as_ref().and_then(|a| a.window.as_ref()).is_some_and(|w| w.changes(window))
    }

    /// Move, fade or take off the window plane (and the video plane) without a new
    /// desktop frame, if that changes what they show: a dragged window moved, and
    /// nothing under it needs drawing. Waits for a pending flip first. Returns
    /// whether it committed.
    pub fn show_planes(
        &mut self,
        video: Option<&Placement>,
        window: Option<&WindowShow>,
        canvas: Option<&CanvasShow>,
    ) -> Result<bool, String> {
        let background = self.background_changes();
        if !self.window_changes(window) && !self.canvas_changes(canvas) && !background {
            return self.show_video(video);
        }
        let (scale, mode) = (self.video_scale(), self.mode_size());
        self.wait_for_flip()?;
        let Some(atomic) = self.atomic.as_mut() else { return Ok(false) };
        let mut req = drm::control::atomic::AtomicModeReq::new();
        if let Some(v) = &mut atomic.video {
            v.add(&self.card, &mut req, video, scale)?;
        }
        if let Some(w) = &atomic.window {
            w.add(&mut req, window);
            w.fence(&mut req, window);
        }
        if let Some(c) = &atomic.canvas {
            c.add(&mut req, canvas);
        }
        // A newer background, drawn at its own rate, goes with it (#716).
        let primary = atomic.primary_plane();
        if background && let Some((bg, size)) = atomic.frame.as_ref().and_then(|f| f.background()) {
            primary.show_sized(&mut req, bg, size, mode);
        }
        if let Err(e) = plane::flip(&self.card, &req) {
            if background && let Some(f) = &mut atomic.frame {
                f.refuse(&format!("{e}"));
            }
            if window.is_none() && canvas.is_none() {
                if background {
                    // The background stays as it was; the next frame draws it.
                    return Ok(false);
                }
                return Err(format!("take the window and canvas planes off: {e}"));
            }
            log::warn!("kms: moving the window or canvas plane failed ({e}); drawing on the GPU instead");
            if let (Some(s), Some(w)) = (window, &mut atomic.window) {
                w.refuse(s);
                // Nothing was queued that the GPU finishes first.
                w.wait_drawn()?;
            }
            if let (Some(s), Some(c)) = (canvas, &mut atomic.canvas) {
                c.refuse(s);
            }
            return Ok(false);
        }
        if background && let Some(f) = &mut atomic.frame {
            f.background_committed(self.flips_queued + 1);
        }
        if let Some(v) = &mut atomic.video {
            v.committed(&self.card, video, scale);
        }
        if let Some(w) = &mut atomic.window {
            w.committed(window);
        }
        if let Some(c) = &mut atomic.canvas {
            c.committed(canvas);
        }
        self.pending = true;
        self.flips_queued += 1;
        Ok(true)
    }

    /// Whether there's a plane a big canvas can go on.
    pub fn has_canvas_plane(&self) -> bool {
        self.atomic.as_ref().is_some_and(|a| a.canvas.is_some())
    }

    /// Bring a buffer of the canvas plane's up to date for `lift` (a canvas taken
    /// out of the frame), and say how the plane shows it and whether it drew; or
    /// `None` if the GPU should draw it this frame (zooming out). It never draws
    /// into a buffer on screen, or one a pending flip has yet to take off, but for a
    /// scroll view's strip, past the part of it that's shown.
    pub fn prepare_canvas(
        &mut self,
        target: &mut crate::headless::Offscreen,
        lift: &crate::canvas_plane::Lift,
        scale: f32,
    ) -> Result<Option<(CanvasShow, bool)>, String> {
        let mode = self.video_scale();
        let c = self.atomic.as_mut().and_then(|a| a.canvas.as_mut()).ok_or("no canvas plane")?;
        let (i, drew) = match c.choose(lift, scale, mode, self.pending) {
            Choice::Fallback => return Ok(None),
            Choice::Show(i) => (i, false),
            Choice::Draw(i, plan) => {
                c.draw(&self.card, target, i, &plan, lift, scale)?;
                (i, true)
            }
        };
        let Some(show) = c.show(i, lift, scale, mode) else { return Ok(None) };
        let on = c.is_on();
        if !self.keeps_up(Over::Canvas, show.cost(), on) {
            return Ok(None);
        }
        let c = self.atomic.as_mut().and_then(|a| a.canvas.as_mut()).ok_or("no canvas plane")?;
        Ok(c.fits(&self.card, &show).then_some((show, drew)))
    }

    /// Once the frame showing scroll view `lift` is handed over: get what the canvas
    /// plane shows next ready ([`super::canvas_plane::CanvasPlane::get_ready`]).
    pub fn ready_canvas(
        &mut self,
        target: &mut crate::headless::Offscreen,
        lift: &crate::canvas_plane::Lift,
        scale: f32,
    ) -> Result<(), String> {
        let c = self.atomic.as_mut().and_then(|a| a.canvas.as_mut()).ok_or("no canvas plane")?;
        c.get_ready(&self.card, target, lift, scale, self.pending)
    }

    /// Whether the canvas plane's buffers have gone unused for a while: freed, if
    /// nothing shows them.
    pub fn canvas_idle(&mut self) -> bool {
        let Some(c) = self.atomic.as_mut().and_then(|a| a.canvas.as_mut()) else { return false };
        c.free_idle(&self.card, self.pending);
        c.idle()
    }

    /// Whether showing `canvas` (or nothing) on the canvas plane would change it.
    pub fn canvas_changes(&self, canvas: Option<&CanvasShow>) -> bool {
        self.atomic.as_ref().and_then(|a| a.canvas.as_ref()).is_some_and(|c| c.changes(canvas))
    }

    /// A line on drawing into the canvas plane since the last, if it drew.
    pub fn canvas_report(&mut self) -> Option<String> {
        self.atomic.as_mut().and_then(|a| a.canvas.as_mut()).and_then(|c| c.report())
    }

    /// Commits queued so far that end in a page-flip event, and events received.
    /// Whatever a commit replaced on screen is free once `flips_done` reaches the
    /// `flips_queued` it was taken off in.
    pub fn flips(&self) -> (u64, u64) {
        (self.flips_queued, self.flips_done)
    }
}

/// `/dev/dri/card10` sorts after `card9`.
fn card_number(path: &str) -> u32 {
    path.trim_start_matches("/dev/dri/card").parse().unwrap_or(u32::MAX)
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.wait_for_flip();
        // Whatever shows next has the display as it was.
        let _ = self.set_gamma(1.0);
        if let Some(v) = self.atomic.as_mut().and_then(|a| a.video.as_mut()) {
            v.close(&self.card);
        }
        if let Some(w) = self.atomic.as_mut().and_then(|a| a.window.as_mut()) {
            // Off screen before its buffers go.
            let mut req = drm::control::atomic::AtomicModeReq::new();
            w.add(&mut req, None);
            let _ = self.card.atomic_commit(drm::control::AtomicCommitFlags::empty(), req);
            w.close(&self.card);
        }
        if let Some(c) = self.atomic.as_mut().and_then(|a| a.canvas.as_mut()) {
            let mut req = drm::control::atomic::AtomicModeReq::new();
            c.add(&mut req, None);
            let _ = self.card.atomic_commit(drm::control::AtomicCommitFlags::empty(), req);
            c.close(&self.card);
        }
        let (mode, frame_size) = (self.mode_size(), self.render);
        if let Some(atomic) = &self.atomic
            && let Some(f) = atomic.frame.as_ref().filter(|f| f.is_committed())
            && let Some(b) = self.buffers.get(self.back)
        {
            // The frame back on the primary before the background goes.
            let mut req = drm::control::atomic::AtomicModeReq::new();
            atomic.primary_plane().show_sized(&mut req, b.fb, frame_size, mode);
            f.add(&mut req, None, frame_size, mode);
            let _ = self.card.atomic_commit(drm::control::AtomicCommitFlags::empty(), req);
        }
        if let Some(f) = self.atomic.as_mut().and_then(|a| a.frame.as_mut()) {
            f.close(&self.card);
        }
        if let Some(cursor) = self.cursor.take() {
            #[allow(deprecated)] // see show_cursor
            let _ = self.card.set_cursor2(self.output.crtc, None::<&DumbBuffer>, (0, 0));
            let _ = self.card.destroy_dumb_buffer(cursor.buffer);
        }
        for b in std::mem::take(&mut self.buffers) {
            let _ = self.card.destroy_framebuffer(b.fb);
            let _ = self.card.destroy_dumb_buffer(b.buffer);
        }
    }
}

/// A CLOCK_MONOTONIC time (as DRM stamps events) as an `Instant`.
fn monotonic_instant(at: Duration) -> Instant {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: a valid timespec to fill.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    let now = Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32);
    Instant::now().checked_sub(now.saturating_sub(at)).unwrap_or_else(Instant::now)
}

#[cfg(test)]
mod tests {
    use super::{card_number, fourcc_name};

    #[test]
    fn cards_sort_numerically() {
        let mut cards = ["/dev/dri/card10", "/dev/dri/card1", "/dev/dri/card0", "/dev/dri/card9"];
        cards.sort_by_key(|p| card_number(p));
        assert_eq!(cards, ["/dev/dri/card0", "/dev/dri/card1", "/dev/dri/card9", "/dev/dri/card10"]);
    }

    #[test]
    fn fourcc_codes_read_as_text() {
        assert_eq!(fourcc_name(drm::buffer::DrmFourcc::Xrgb8888 as u32), "XR24");
        assert_eq!(fourcc_name(drm::buffer::DrmFourcc::Nv12 as u32), "NV12");
        assert_eq!(fourcc_name(0x0000_3132), "21??");
    }
}
