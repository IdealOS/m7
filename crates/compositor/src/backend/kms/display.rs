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

use std::fs::{File, OpenOptions};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::{Duration, Instant};

use crate::cursor::Bitmap;

use drm::buffer::{Buffer as _, DrmFourcc};
use drm::control::{
    Device as ControlDevice, Event, Mode, ModeFlags, ModeTypeFlags, PageFlipFlags, connector, crtc,
    dumbbuffer::DumbBuffer, framebuffer, plane, property,
};
use drm::{ClientCapability, Device as _};

/// Pixel format of the scanout buffers. BGRA bytes in memory are XRGB8888 on
/// little-endian, so a `Bgra8UnormSrgb` texture's rows copy straight over.
pub const RENDER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Bgra8UnormSrgb;

struct Card(File);

impl AsFd for Card {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
impl drm::Device for Card {}
impl ControlDevice for Card {}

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
    /// A buffer to show `size` frames in, with rows padded to [`BUFFER_ROW_ALIGN`].
    fn new(card: &Card, size: (u32, u32)) -> Result<Scanout, String> {
        let (w, h) = size;
        let buffer = card
            .create_dumb_buffer((w, h.next_multiple_of(BUFFER_ROW_ALIGN)), DrmFourcc::Xrgb8888, 32)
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
    scaled_plane: Option<plane::Handle>,
    /// The overlay plane's buffer, once [`Display::show_overlay`] has shown it.
    overlay: Option<Scanout>,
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
fn fourcc_name(code: u32) -> String {
    code.to_le_bytes().iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '?' }).collect()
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
            overlay: None,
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

    /// Spike for #108 (kms-probe --bg-plane): show `rows` (tightly packed,
    /// [`RENDER_FORMAT`] bytes with premultiplied alpha, the mode's size) on a free
    /// overlay plane over the primary one, for the whole screen, as ARGB8888: the
    /// windows over a desktop the primary plane shows through. The buffer stays on
    /// screen until the display is dropped. Returns the plane's id.
    pub fn show_overlay(&mut self, rows: &[u8]) -> Result<u32, String> {
        assert!(self.shown, "show a frame on the primary plane first");
        let (w, h) = self.mode_size();
        self.card
            .set_client_capability(ClientCapability::UniversalPlanes, true)
            .map_err(|e| format!("can't list planes: {e}"))?;
        let ids: Vec<u32> = self
            .planes()?
            .into_iter()
            .filter(|p| p.kind == "overlay" && p.this_display && p.formats.iter().any(|f| f == "AR24"))
            .map(|p| p.id)
            .collect();
        let plane = self
            .card
            .plane_handles()
            .map_err(|e| format!("list planes: {e}"))?
            .into_iter()
            .filter(|&p| ids.contains(&u32::from(p)) && Some(p) != self.scaled_plane)
            .find(|&p| self.card.get_plane(p).is_ok_and(|i| i.crtc().is_none() && i.framebuffer().is_none()))
            .ok_or("no free ARGB8888 overlay plane for this display")?;
        let mut buffer = self
            .card
            .create_dumb_buffer((w, h), DrmFourcc::Argb8888, 32)
            .map_err(|e| format!("create dumb buffer: {e}"))?;
        {
            let row_bytes = (w * 4) as usize;
            let pitch = buffer.pitch() as usize;
            let mut map =
                self.card.map_dumb_buffer(&mut buffer).map_err(|e| format!("map dumb buffer: {e}"))?;
            let dst = map.as_mut();
            for (y, src) in rows.chunks(row_bytes).enumerate().take(h as usize) {
                dst[y * pitch..y * pitch + row_bytes].copy_from_slice(src);
            }
        }
        // Depth 32: the alpha byte counts (ARGB8888, not XRGB8888).
        let fb = self.card.add_framebuffer(&buffer, 32, 32).map_err(|e| format!("add framebuffer: {e}"))?;
        self.card
            .set_plane(plane, self.output.crtc, Some(fb), 0, (0, 0, w, h), (0, 0, w << 16, h << 16))
            .map_err(|e| format!("show the overlay plane: {e}"))?;
        self.overlay = Some(Scanout { buffer, fb });
        Ok(u32::from(plane))
    }

    /// A resource's properties by name: their handles and current values.
    fn props_of<H: drm::control::ResourceHandle>(
        &self,
        h: H,
    ) -> Result<std::collections::HashMap<String, (property::Handle, property::RawValue)>, String> {
        let values = self.card.get_properties(h).map_err(|e| format!("properties: {e}"))?;
        let mut out = std::collections::HashMap::new();
        for (&prop, &raw) in &values {
            if let Ok(info) = self.card.get_property(prop) {
                out.insert(info.name().to_string_lossy().into_owned(), (prop, raw));
            }
        }
        Ok(out)
    }

    /// Spike for #108 (kms-probe --bg-plane --writeback): what the display hardware
    /// makes of the planes on this display now, composited by it and written to
    /// memory through the card's writeback connector (vc4's TXP). The planes are
    /// copied onto free planes of the writeback CRTC, sharing their framebuffers, for
    /// one frame. Returns tightly packed RGBA rows at the mode's size.
    pub fn writeback_capture(&mut self) -> Result<Vec<u8>, String> {
        use drm::control::{AtomicCommitFlags, atomic::AtomicModeReq, connector::Interface};
        use property::Value;
        for cap in [
            ClientCapability::UniversalPlanes,
            ClientCapability::Atomic,
            ClientCapability::WritebackConnectors,
        ] {
            self.card
                .set_client_capability(cap, true)
                .map_err(|e| format!("client capability {cap:?}: {e}"))?;
        }
        let res = self.card.resource_handles().map_err(|e| format!("resource handles: {e}"))?;
        let (wb, wb_crtc) = res
            .connectors()
            .iter()
            .filter_map(|&c| self.card.get_connector(c, false).ok().map(|i| (c, i)))
            .filter(|(_, i)| i.interface() == Interface::Writeback)
            .find_map(|(c, i)| {
                let enc = self.card.get_encoder(*i.encoders().first()?).ok()?;
                let crtc =
                    res.filter_crtcs(enc.possible_crtcs()).into_iter().find(|&k| k != self.output.crtc)?;
                Some((c, crtc))
            })
            .ok_or("no writeback connector with a free CRTC")?;

        // Each plane on this display, and a free one of the same type for the
        // writeback CRTC.
        let kind = |p: plane::Handle| -> String {
            self.props_of(p)
                .ok()
                .and_then(|m| m.get("type").map(|&(h, raw)| (h, raw)))
                .and_then(|(h, raw)| {
                    let info = self.card.get_property(h).ok()?;
                    match info.value_type() {
                        property::ValueType::Enum(e) => e
                            .values()
                            .1
                            .iter()
                            .find(|c| c.value() == raw)
                            .map(|c| c.name().to_string_lossy().into_owned()),
                        _ => None,
                    }
                })
                .unwrap_or_default()
        };
        let planes = self.card.plane_handles().map_err(|e| format!("list planes: {e}"))?;
        let shown: Vec<plane::Handle> = planes
            .iter()
            .copied()
            .filter(|&p| self.card.get_plane(p).is_ok_and(|i| i.crtc() == Some(self.output.crtc)))
            .collect();
        let mut used = Vec::new();
        let mut pairs = Vec::new();
        for &from in &shown {
            let want = kind(from);
            let to = planes
                .iter()
                .copied()
                .filter(|p| !used.contains(p) && !shown.contains(p))
                .filter(|&p| {
                    self.card.get_plane(p).is_ok_and(|i| {
                        i.crtc().is_none()
                            && i.framebuffer().is_none()
                            && res.filter_crtcs(i.possible_crtcs()).contains(&wb_crtc)
                    })
                })
                .find(|&p| kind(p) == want)
                .ok_or_else(|| format!("no free {want} plane for the writeback CRTC"))?;
            used.push(to);
            pairs.push((from, to));
        }

        // Where the composited frame goes.
        let (w, h) = self.mode_size();
        let out = Scanout::new(&self.card, (w, h))?;
        let blob =
            self.card.create_property_blob(&self.output.mode).map_err(|e| format!("mode blob: {e}"))?;
        let blob_id = match blob {
            Value::Blob(id) => id,
            _ => return Err("the mode blob isn't a blob".into()),
        };
        let crtc_props = self.props_of(wb_crtc)?;
        let conn_props = self.props_of(wb)?;
        let prop = |m: &std::collections::HashMap<String, (property::Handle, property::RawValue)>,
                    name: &str| {
            m.get(name).map(|&(h, _)| h).ok_or_else(|| format!("no {name} property"))
        };
        let mut req = AtomicModeReq::new();
        req.add_property(wb, prop(&conn_props, "CRTC_ID")?, Value::CRTC(Some(wb_crtc)));
        req.add_property(wb, prop(&conn_props, "WRITEBACK_FB_ID")?, Value::Framebuffer(Some(out.fb)));
        req.add_property(wb_crtc, prop(&crtc_props, "ACTIVE")?, Value::Boolean(true));
        req.add_property(wb_crtc, prop(&crtc_props, "MODE_ID")?, Value::Blob(blob_id));
        const COPIED: [&str; 10] =
            ["FB_ID", "SRC_X", "SRC_Y", "SRC_W", "SRC_H", "CRTC_X", "CRTC_Y", "CRTC_W", "CRTC_H", "zpos"];
        for &(from, to) in &pairs {
            let (src, dst) = (self.props_of(from)?, self.props_of(to)?);
            req.add_property(to, prop(&dst, "CRTC_ID")?, Value::CRTC(Some(wb_crtc)));
            for name in COPIED {
                // Only what can be set: a primary plane's zpos is fixed.
                if let (Some(&(_, raw)), Some(&(h, _))) = (src.get(name), dst.get(name))
                    && self.card.get_property(h).is_ok_and(|i| i.mutable())
                {
                    req.add_property(to, h, Value::Unknown(raw));
                }
            }
        }
        let commit = self.card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, req);
        let result = commit.map_err(|e| format!("writeback commit: {e}")).map(|()| {
            // The frame is written in the next frame time; there's no hurry.
            std::thread::sleep(Duration::from_millis(250));
        });

        // Back as it was: the writeback CRTC and its planes off.
        let mut off = AtomicModeReq::new();
        if let (Ok(c), Ok(a), Ok(m)) =
            (prop(&conn_props, "CRTC_ID"), prop(&crtc_props, "ACTIVE"), prop(&crtc_props, "MODE_ID"))
        {
            off.add_property(wb, c, Value::CRTC(None));
            off.add_property(wb_crtc, a, Value::Boolean(false));
            off.add_property(wb_crtc, m, Value::Blob(0));
        }
        for &(_, to) in &pairs {
            if let Ok(dst) = self.props_of(to)
                && let (Ok(fb), Ok(c)) = (prop(&dst, "FB_ID"), prop(&dst, "CRTC_ID"))
            {
                off.add_property(to, fb, Value::Framebuffer(None));
                off.add_property(to, c, Value::CRTC(None));
            }
        }
        let undone = self.card.atomic_commit(AtomicCommitFlags::ALLOW_MODESET, off);
        let _ = self.card.destroy_property_blob(blob_id);

        let mut out = out;
        let pixels = result.and_then(|()| {
            let pitch = out.buffer.pitch() as usize;
            let map = self.card.map_dumb_buffer(&mut out.buffer).map_err(|e| format!("map: {e}"))?;
            let data = map.as_ref();
            let mut rgba = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h as usize {
                for px in data[y * pitch..y * pitch + w as usize * 4].as_chunks::<4>().0 {
                    rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
                }
            }
            Ok(rgba)
        });
        let _ = self.card.destroy_framebuffer(out.fb);
        let _ = self.card.destroy_dumb_buffer(out.buffer);
        undone.map_err(|e| format!("turning writeback off: {e}"))?;
        pixels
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

    pub fn refresh_hz(&self) -> u32 {
        self.output.mode.vrefresh()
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

    /// The DRM device, to poll for page-flip events alongside other input.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.card.as_fd()
    }

    /// A page flip is queued and has not completed.
    pub fn flip_pending(&self) -> bool {
        self.pending
    }

    /// Read the DRM events waiting on [`Display::fd`]. Blocks if there are none, so
    /// call it only once the fd is readable or a flip is pending.
    pub fn dispatch_events(&mut self) -> Result<(), String> {
        for event in self.card.receive_events().map_err(|e| format!("receive events: {e}"))? {
            if let Event::PageFlip(flip) = event {
                self.pending = false;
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
        let started = Instant::now();
        while self.pending {
            self.dispatch_events()?;
        }
        Ok(started.elapsed())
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

    /// Put the cursor's hotspot at `(x, y)`. Does nothing before `show_cursor`.
    #[allow(deprecated)] // see show_cursor
    /// `(x, y)` is in frame coordinates; the cursor plane is in the mode's, which
    /// differ while the frame is scaled up.
    pub fn move_cursor(&self, x: f32, y: f32) -> Result<(), String> {
        let Some(cursor) = &self.cursor else { return Ok(()) };
        let (mode, frame) = (self.mode_size(), self.render);
        let x = x * mode.0 as f32 / frame.0 as f32;
        let y = y * mode.1 as f32 / frame.1 as f32;
        let pos = (x as i32 - cursor.hotspot.0, y as i32 - cursor.hotspot.1);
        self.card.move_cursor(self.output.crtc, pos).map_err(|e| format!("move cursor: {e}"))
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

    /// Show the back buffer: set the CRTC on the first frame, page-flip after that.
    /// Only one flip may be queued, so this first waits for the previous one.
    /// Returns how long it waited.
    pub fn flip(&mut self) -> Result<Duration, String> {
        let waited = self.wait_for_flip()?;
        let fb = self.buffers[self.back].fb;
        if self.shown {
            self.card
                .page_flip(self.output.crtc, fb, PageFlipFlags::EVENT, None)
                .map_err(|e| format!("page flip: {e}"))?;
            self.pending = true;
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
        }
        self.back = (self.back + 1) % self.buffers.len();
        Ok(waited)
    }
}

/// `/dev/dri/card10` sorts after `card9`.
fn card_number(path: &str) -> u32 {
    path.trim_start_matches("/dev/dri/card").parse().unwrap_or(u32::MAX)
}

impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.wait_for_flip();
        if let Some(cursor) = self.cursor.take() {
            #[allow(deprecated)] // see show_cursor
            let _ = self.card.set_cursor2(self.output.crtc, None::<&DumbBuffer>, (0, 0));
            let _ = self.card.destroy_dumb_buffer(cursor.buffer);
        }
        for b in std::mem::take(&mut self.buffers).into_iter().chain(self.overlay.take()) {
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
