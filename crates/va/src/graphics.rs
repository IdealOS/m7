//! The graphics as libva has them, and the buffers it's told about a picture in.

use std::ffi::{c_int, c_void};
use std::fs::File;
use std::os::fd::AsRawFd;

use crate::fill::LARGEST;
use crate::sys::{self, Id, Lib};

/// The graphics, opened.
pub struct Graphics {
    pub(crate) lib: &'static Lib,
    pub(crate) display: sys::Display,
    /// The display is of this device: closed after it.
    _node: File,
}

// SAFETY: libva's functions can be called from any thread, and `Graphics` is the only one
// with this display.
unsafe impl Send for Graphics {}

impl Graphics {
    /// The first graphics device libva has a driver for.
    pub(crate) fn open() -> Result<Graphics, String> {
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

    pub(crate) fn start(lib: &'static Lib, node: File) -> Result<Graphics, String> {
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

    pub(crate) fn vendor(&self) -> String {
        // SAFETY: a display that's started; the string is the driver's own.
        unsafe { sys::text((self.lib.vendor)(self.display)) }
    }

    /// The largest picture it decodes in `profile` into surfaces of `format`, if it does.
    pub(crate) fn largest(&self, profile: i32, format: u32) -> Option<(u32, u32)> {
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

    pub(crate) fn check(&self, status: sys::Status, doing: &str) -> Result<(), String> {
        self.lib.check(status, doing)
    }
}

impl Drop for Graphics {
    fn drop(&mut self) {
        // SAFETY: it's not used again.
        unsafe { (self.lib.terminate)(self.display) };
    }
}

/// What a picture's told with, destroyed when dropped.
pub struct Buffers<'a> {
    pub(crate) graphics: &'a Graphics,
    pub(crate) context: Id,
    pub(crate) ids: Vec<Id>,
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
    pub(crate) unsafe fn add_bytes(
        &mut self,
        kind: c_int,
        data: *mut c_void,
        size: usize,
    ) -> Result<(), String> {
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
