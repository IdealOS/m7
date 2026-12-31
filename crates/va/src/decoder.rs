//! A stream decoded by the graphics.
//!
//! From outside it works as the Pi's decoders do (`v4l2::hevc_decoder`): feed it access
//! units, take pictures in the order they're shown, hand their buffers back.
//!
//! Each picture is decoded into a surface of the driver's, one of a fixed number, each
//! exported once as a dma-buf that's shown in place. The driver only queues the work, and
//! the graphics do it in the order given. So a surface is written over only once every
//! picture that refers to it is done ([`v4l2::pictures`]).

use std::collections::VecDeque;
use std::ffi::{c_int, c_void};
use std::fs::File;
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::time::Duration;

use v4l2::pictures::Pictures;

use crate::fill::{Codec, LARGEST, Shape};
use crate::sys::{self, Id, Lib};

/// Pictures queued with the graphics at once: the one they're on, and two behind it, so
/// they never wait.
const INSIDE: usize = 3;
/// How long to let them finish what they have, when stopping. They reset themselves if
/// they're stuck for a few seconds.
const DRAIN: Duration = Duration::from_millis(500);

/// `DRM_FORMAT_MOD_LINEAR` and `I915_FORMAT_MOD_Y_TILED`.
const LINEAR: u64 = 0;
const Y_TILED: u64 = 1 << 56 | 2;

/// How a frame lies in its buffer: NV12, or P010 if it's 10-bit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// What's to be shown, in pixels: left, top, width and height.
    pub visible: (u32, u32, u32, u32),
    pub stride: u32,
    pub chroma_offset: u32,
    /// In Intel's Y tiles ([`crate::tiles`]), not rows.
    pub tiled: bool,
    /// Samples are the top 10 bits of 16, not 8.
    pub ten: bool,
}

/// The graphics, opened.
struct Graphics {
    lib: &'static Lib,
    display: sys::Display,
    /// The display is of this device: closed after it.
    _node: File,
}

impl Graphics {
    /// The first graphics device libva has a driver for.
    fn open() -> Result<Graphics, String> {
        let lib = Lib::system()?;
        let mut why = "there's no graphics device".to_string();
        for n in 128..136 {
            let path = format!("/dev/dri/renderD{n}");
            let node = match File::options().read(true).write(true).open(&path) {
                Ok(node) => node,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    why = format!("{path}: {e}");
                    continue;
                }
            };
            match Graphics::start(lib, node) {
                Ok(g) => return Ok(g),
                Err(e) => why = format!("{path}: {e}"),
            }
        }
        Err(why)
    }

    fn start(lib: &'static Lib, node: File) -> Result<Graphics, String> {
        // SAFETY: an open device, which outlives the display.
        let display = unsafe { (lib.get_display)(node.as_raw_fd()) };
        if display.is_null() {
            return Err("libva has no display for it".into());
        }
        // Made first, so that it's let go of if this fails.
        let g = Graphics { lib, display, _node: node };
        let (mut major, mut minor) = (0, 0);
        // SAFETY: a display, and places for two integers.
        g.check(unsafe { (lib.initialize)(display, &mut major, &mut minor) }, "libva has no driver for it")?;
        Ok(g)
    }

    fn vendor(&self) -> String {
        // SAFETY: a display that's started; the string is the driver's own.
        unsafe { sys::text((self.lib.vendor)(self.display)) }
    }

    /// The largest picture it decodes in `profile` into surfaces of `format`, if it does.
    fn largest(&self, profile: i32, format: u32) -> Option<(u32, u32)> {
        let kinds = [sys::CONFIG_RT_FORMAT, sys::CONFIG_MAX_WIDTH, sys::CONFIG_MAX_HEIGHT];
        let mut asked = kinds.map(|kind| sys::ConfigAttrib { kind, value: sys::CONFIG_NOT_SUPPORTED });
        // SAFETY: a display that's started, and as many attributes as it's told.
        let status = unsafe {
            (self.lib.config_attributes)(
                self.display,
                profile,
                sys::ENTRYPOINT_VLD,
                asked.as_mut_ptr(),
                asked.len() as i32,
            )
        };
        let [formats, width, height] = asked.map(|a| a.value);
        if status != 0 || formats == sys::CONFIG_NOT_SUPPORTED || formats & format == 0 {
            return None;
        }
        // A driver that doesn't say how large hasn't said there's a limit.
        let most =
            |v: u32| if v == sys::CONFIG_NOT_SUPPORTED { LARGEST.into() } else { v.min(LARGEST.into()) };
        Some((most(width), most(height)))
    }

    fn check(&self, status: sys::Status, doing: &str) -> Result<(), String> {
        self.lib.check(status, doing)
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        // SAFETY: it's not used again.
        unsafe { (self.lib.terminate)(self.display) };
    }
}

/// The largest pictures the graphics decode, width and height, by kind of video.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Largest {
    pub h264: Option<(u32, u32)>,
    pub hevc: Option<(u32, u32)>,
    pub hevc_ten: Option<(u32, u32)>,
}

/// What this PC's graphics decode; or why nothing.
pub fn largest() -> Result<Largest, String> {
    Ok(all_largest(&Graphics::open()?))
}

fn all_largest(g: &Graphics) -> Largest {
    Largest {
        h264: g.largest(sys::PROFILE_H264_HIGH, sys::RT_FORMAT_YUV420),
        hevc: g.largest(sys::PROFILE_HEVC_MAIN, sys::RT_FORMAT_YUV420),
        hevc_ten: g.largest(sys::PROFILE_HEVC_MAIN10, sys::RT_FORMAT_YUV420_10),
    }
}

/// A picture to show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub index: u32,
    pub stamp: u64,
}

pub struct Decoder<C: Codec> {
    graphics: Graphics,
    config: Id,
    /// Made with the surfaces.
    context: Option<Id>,
    surfaces: Vec<Id>,
    /// The picture each surface was last given to.
    holds: Vec<Option<u64>>,
    free: VecDeque<u32>,
    /// Pictures with the graphics, and their surfaces, the oldest first.
    inside: VecDeque<(u64, u32)>,
    pictures: Pictures,
    stream: C,
    /// What it was set up for.
    shape: Shape,
    next_id: u64,
    stopping: bool,
    /// Pictures lost: those it couldn't read, and those the graphics failed on.
    pub errors: u32,
    /// Why, for the last of them.
    pub last_error: Option<String>,
    /// Pictures that referred to one that wasn't there.
    pub patched: u32,
}

impl<C: Codec> Decoder<C> {
    /// A decoder for `stream`, which has its parameter sets already.
    pub fn open(stream: C) -> Result<Decoder<C>, String> {
        let shape = Self::check(&stream)?;
        Decoder::with(Graphics::open()?, stream, shape)
    }

    fn check(stream: &C) -> Result<Shape, String> {
        stream.shape().map_err(|why| format!("the graphics can't decode this {} video: {why}", C::NAME))
    }

    fn with(graphics: Graphics, stream: C, shape: Shape) -> Result<Decoder<C>, String> {
        let format = if shape.ten { sys::RT_FORMAT_YUV420_10 } else { sys::RT_FORMAT_YUV420 };
        if let Some((w, h)) = graphics.largest(shape.profile, format)
            && (shape.width > w || shape.height > h)
        {
            let (width, height) = (shape.width, shape.height);
            return Err(format!("the graphics decode {} up to {w}x{h}, not {width}x{height}", C::NAME));
        }
        let mut config = sys::INVALID_ID;
        // SAFETY: a display that's started, no attributes, and a place for the answer.
        let made = unsafe {
            (graphics.lib.create_config)(
                graphics.display,
                shape.profile,
                sys::ENTRYPOINT_VLD,
                std::ptr::null_mut(),
                0,
                &mut config,
            )
        };
        graphics.check(made, &format!("the graphics don't decode {}", C::NAME))?;
        Ok(Decoder {
            graphics,
            config,
            context: None,
            surfaces: Vec::new(),
            holds: Vec::new(),
            free: VecDeque::new(),
            inside: VecDeque::new(),
            pictures: Pictures::default(),
            stream,
            shape,
            next_id: 1,
            stopping: false,
            errors: 0,
            last_error: None,
            patched: 0,
        })
    }

    /// The driver, by its own name.
    pub fn vendor(&self) -> String {
        self.graphics.vendor()
    }

    pub fn shape(&self) -> &Shape {
        &self.shape
    }

    /// Buffers it needs, besides those the caller holds on to.
    pub fn min_buffers(&self) -> u32 {
        // Those the stream keeps, the one being decoded, and one so that the next can be
        // queued before what this one let go of is free.
        self.shape.max_kept + 2
    }

    /// Start with `count` buffers for pictures: how they're laid out, and each as a dma-buf
    /// for the display to import.
    pub fn start(&mut self, count: u32) -> Result<(Layout, Vec<OwnedFd>), String> {
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        let (width, height) = (self.shape.width, self.shape.height);
        let (sampling, fourcc) = self.pixels();
        let mut pixels = sys::SurfaceAttrib {
            kind: sys::ATTRIB_PIXEL_FORMAT,
            flags: sys::ATTRIB_SETTABLE,
            value_kind: sys::VALUE_INTEGER,
            value: fourcc as usize,
        };
        let mut surfaces = vec![sys::INVALID_ID; count as usize];
        // SAFETY: room for `count` surfaces, and one attribute.
        let made = unsafe {
            (lib.create_surfaces)(
                display,
                sampling,
                width,
                height,
                surfaces.as_mut_ptr(),
                count,
                &mut pixels,
                1,
            )
        };
        self.graphics.check(made, "buffers for its pictures")?;
        self.surfaces = surfaces;
        self.holds = vec![None; count as usize];
        let mut context = sys::INVALID_ID;
        // SAFETY: the config and surfaces are this display's.
        let made = unsafe {
            (lib.create_context)(
                display,
                self.config,
                width as c_int,
                height as c_int,
                sys::PROGRESSIVE,
                self.surfaces.as_mut_ptr(),
                count as c_int,
                &mut context,
            )
        };
        self.graphics.check(made, "a decoder")?;
        self.context = Some(context);

        let mut fds = Vec::new();
        let mut layout = None;
        for &surface in &self.surfaces {
            let (l, fd) = self.export(surface)?;
            if *layout.get_or_insert(l) != l {
                return Err("the driver laid its buffers out in different ways".into());
            }
            fds.push(fd);
        }
        self.free = (0..count).collect();
        Ok((layout.ok_or("no buffers")?, fds))
    }

    /// What its pictures are made of: `VA_RT_FORMAT` and `VA_FOURCC`.
    fn pixels(&self) -> (u32, u32) {
        if self.shape.ten {
            (sys::RT_FORMAT_YUV420_10, sys::FOURCC_P010)
        } else {
            (sys::RT_FORMAT_YUV420, sys::FOURCC_NV12)
        }
    }

    /// `surface` as a dma-buf.
    fn export(&self, surface: Id) -> Result<(Layout, OwnedFd), String> {
        let mut e = sys::Exported::default();
        // SAFETY: the descriptor is the one this kind of memory is described by.
        let status = unsafe {
            (self.graphics.lib.export)(
                self.graphics.display,
                surface,
                sys::MEMORY_DRM_PRIME_2,
                sys::EXPORT_READ_ONLY | sys::EXPORT_COMPOSED,
                (&raw mut e).cast(),
            )
        };
        self.graphics.check(status, "sharing a picture")?;
        // SAFETY: the descriptors are ours now, each a different one.
        let fds: Vec<OwnedFd> = e.objects[..e.num_objects.min(4) as usize]
            .iter()
            .map(|o| unsafe { OwnedFd::from_raw_fd(o.fd) })
            .collect();
        let (l, object) = (&e.layers[0], &e.objects[0]);
        let simple = e.fourcc == self.pixels().1
            && (fds.len(), e.num_layers, l.num_planes) == (1, 1, 2)
            && l.offset[0] == 0
            && l.pitch[0] == l.pitch[1];
        if !simple || !matches!(object.modifier, LINEAR | Y_TILED) {
            return Err(format!(
                "a picture shared as {:#x} with modifier {:#x}, {} objects, {} layers, {} planes",
                e.fourcc, object.modifier, e.num_objects, e.num_layers, l.num_planes
            ));
        }
        let layout = Layout {
            visible: self.shape.visible,
            stride: l.pitch[0],
            chroma_offset: l.offset[1],
            tiled: object.modifier == Y_TILED,
            ten: self.shape.ten,
        };
        Ok((layout, fds.into_iter().next().ok_or("no buffer")?))
    }

    /// Give it one access unit, whose NAL units are at `units` in `data`, with `stamp`
    /// for its picture. Returns false, taking nothing, while it has no room.
    ///
    /// A picture that can't be read is counted in [`Decoder::errors`] and skipped.
    pub fn feed(&mut self, data: &[u8], units: &[Range<usize>], stamp: u64) -> Result<bool, String> {
        self.collect();
        if self.inside.len() >= INSIDE {
            return Ok(false);
        }
        let Some(&into) = self.free.front() else { return Ok(false) };
        let id = self.next_id;
        self.next_id += 1;
        let step = match self.stream.next(data, units, id) {
            Ok(step) => step,
            Err(e) => {
                self.lost(e);
                return Ok(true);
            }
        };
        let mut decoding = false;
        if let Some(picture) = &step.picture {
            self.patched += u32::from(C::missing(picture) > 0);
            let same = C::shape_of(picture).is_ok_and(|s| {
                (s.width, s.height, s.visible) == (self.shape.width, self.shape.height, self.shape.visible)
                    && s.profile == self.shape.profile
                    && s.max_kept <= self.shape.max_kept
            });
            if !same {
                return Err("the video changes size partway, which isn't supported".into());
            }
            let sent = self.submit(into, picture, data);
            match sent {
                Ok(()) => {
                    decoding = true;
                    self.free.pop_front();
                    self.holds[into as usize] = Some(id);
                    self.inside.push_back((id, into));
                }
                Err(e) => self.lost(e),
            }
        }
        let stream = &self.stream;
        self.pictures.fed_using(id, stamp, decoding, &step.show, |id| stream.needs(id));
        self.recycle();
        Ok(true)
    }

    fn lost(&mut self, why: String) {
        self.errors += 1;
        self.last_error = Some(why);
    }

    /// Queue a picture with the graphics.
    fn submit(&self, into: u32, picture: &C::Picture, data: &[u8]) -> Result<(), String> {
        let context = self.context.ok_or("the decoder isn't started")?;
        let mut buffers = Buffers { graphics: &self.graphics, context, ids: Vec::new() };
        let surface = |id| Some(self.surfaces[self.holds.iter().position(|&h| h == Some(id))?]);
        C::tell(picture, data, self.surfaces[into as usize], &surface, &mut buffers)?;
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        // SAFETY: the context, surface and buffers are this display's.
        unsafe {
            self.graphics.check((lib.begin)(display, context, self.surfaces[into as usize]), "a picture")?;
            let count = buffers.ids.len() as c_int;
            let rendered = (lib.render)(display, context, buffers.ids.as_mut_ptr(), count);
            // It's always ended, or the next can't begin.
            let ended = (lib.end)(display, context);
            self.graphics.check(rendered, "a picture's parameters")?;
            self.graphics.check(ended, "decoding a picture")
        }
    }

    /// Take in the pictures the graphics have finished.
    fn collect(&mut self) {
        while let Some(&(id, index)) = self.inside.front() {
            let status = self.sync(index, Duration::ZERO);
            if status == sys::TIMED_OUT {
                break;
            }
            self.inside.pop_front();
            let done = self.graphics.check(status, "the graphics failed on a picture");
            self.pictures.decoded(id, index, done.is_err());
            if let Err(e) = done {
                self.lost(e);
            }
        }
        self.recycle();
    }

    fn sync(&self, index: u32, limit: Duration) -> sys::Status {
        let limit = limit.as_nanos() as u64;
        // SAFETY: the surface is this display's.
        unsafe { (self.graphics.lib.sync)(self.graphics.display, self.surfaces[index as usize], limit) }
    }

    /// The buffers nothing needs can be written to again.
    fn recycle(&mut self) {
        self.free.extend(self.pictures.free());
    }

    /// Wait for the graphics to finish a picture, up to `limit`. Returns false at once if
    /// they have none.
    pub fn wait(&self, limit: Duration) -> bool {
        let Some(&(_, index)) = self.inside.front() else { return false };
        self.sync(index, limit);
        true
    }

    /// The next picture to show, if it's ready.
    pub fn frame(&mut self) -> Option<Frame> {
        self.collect();
        let next = self.pictures.next_to_show().map(|(index, stamp)| Frame { index, stamp });
        // One that failed may have been passed over, and be free now.
        self.recycle();
        next
    }

    /// The caller is done with a frame's buffer.
    pub fn requeue(&mut self, index: u32) {
        self.pictures.returned(index);
        self.recycle();
    }

    /// No more input: the pictures inside still come out.
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            let last = self.stream.finish();
            self.pictures.end(&last);
        }
    }

    /// Every picture has come out, after [`Decoder::stop`].
    pub fn finished(&self) -> bool {
        self.stopping && !self.pictures.waiting() && self.inside.is_empty()
    }

    /// Let the graphics finish what they have.
    fn drain(&mut self) {
        while let Some((_, index)) = self.inside.pop_front() {
            if self.sync(index, DRAIN) == sys::TIMED_OUT {
                log::warn!("the graphics didn't finish a picture in {DRAIN:?}");
            }
        }
    }

    /// Start over from a picture decoding can start at, elsewhere in the stream. Pictures
    /// not yet given out are dropped; those the caller holds stay as they are.
    pub fn seek(&mut self) {
        self.drain();
        self.stream.restart();
        self.pictures.restart();
        self.stopping = false;
        self.free = (0..self.surfaces.len() as u32).filter(|&i| !self.pictures.is_out(i)).collect();
    }
}

impl<C: Codec> Drop for Decoder<C> {
    fn drop(&mut self) {
        self.drain();
        let (lib, display) = (self.graphics.lib, self.graphics.display);
        // SAFETY: they're this display's, and not used again. The buffers shared stay until
        // whoever has them lets go.
        unsafe {
            if let Some(context) = self.context {
                (lib.destroy_context)(display, context);
            }
            if !self.surfaces.is_empty() {
                let count = self.surfaces.len() as c_int;
                (lib.destroy_surfaces)(display, self.surfaces.as_mut_ptr(), count);
            }
            (lib.destroy_config)(display, self.config);
        }
    }
}

/// What a picture's told with, destroyed when dropped.
pub struct Buffers<'a> {
    graphics: &'a Graphics,
    context: Id,
    ids: Vec<Id>,
}

impl Buffers<'_> {
    pub(crate) fn add<T>(&mut self, kind: c_int, value: &mut T) -> Result<(), String> {
        // SAFETY: `value` is that many bytes.
        unsafe { self.add_bytes(kind, (&raw mut *value).cast(), size_of::<T>()) }
    }

    /// A slice's parameters, then its unit.
    pub(crate) fn add_slice<T>(&mut self, parameters: &mut T, unit: &[u8]) -> Result<(), String> {
        self.add(sys::SLICE_PARAMETERS, parameters)?;
        // SAFETY: it's only copied from, whatever C's signature says.
        unsafe { self.add_bytes(sys::SLICE_DATA, unit.as_ptr().cast_mut().cast(), unit.len()) }
    }

    /// # Safety
    /// `data` is `size` bytes to read.
    unsafe fn add_bytes(&mut self, kind: c_int, data: *mut c_void, size: usize) -> Result<(), String> {
        let mut id = sys::INVALID_ID;
        let size = size.try_into().map_err(|_| "an enormous picture")?;
        let g = self.graphics;
        // SAFETY: as the caller says; the driver makes a copy.
        let made = unsafe { (g.lib.create_buffer)(g.display, self.context, kind, size, 1, data, &mut id) };
        g.check(made, "room for a picture's parameters")?;
        self.ids.push(id);
        Ok(())
    }
}

impl Drop for Buffers<'_> {
    fn drop(&mut self) {
        for &id in &self.ids {
            // SAFETY: the driver keeps what it still needs of them.
            unsafe { (self.graphics.lib.destroy_buffer)(self.graphics.display, id) };
        }
    }
}

#[cfg(test)]
mod tests;
