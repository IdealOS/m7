//! A rendering context on the GPU for Linux: GLES 3 through Mesa's surfaceless
//! EGL platform (a render node, no display), drawing into a framebuffer object of
//! its own.
//!
//! Why not surfman, which Servo uses for this: its surfaceless backend only asks
//! for desktop OpenGL, and Servo's renderer (WebRender) wants desktop GL 3.2 for
//! its shaders (`#version 150`). The Pi 4's GPU (V3D) offers desktop GL only up
//! to 3.1, so the context fails with `EGL_BAD_MATCH`; its real API is GLES 3.1,
//! which WebRender also speaks (it's what it uses on Android). So this asks EGL
//! directly for GLES. On the Mac, `gl.rs` (surfman) is used instead.
//!
//! There's no swap chain. Where the compositor can take dma-bufs, Servo draws into
//! one of a few framebuffers whose memory the compositor sees (`share.rs`), picked
//! before each frame ([`GpuContext::draw_into`]), and nothing is copied. Otherwise
//! it draws into a framebuffer of its own, which browser-host reads back with
//! `read_to_image` after each frame.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, CString, c_char, c_void};
use std::ptr;
use std::rc::Rc;
use std::sync::Arc;

use dpi::PhysicalSize;
use gleam::gl::{self, Gl};
use servo::{DeviceIntRect, RenderingContext, RgbaImage};
use surfman::Error;

use crate::share::Shared;
use crate::surface::GpuBuffers;

type EGLDisplay = *mut c_void;
type EGLConfig = *mut c_void;
type EGLContext = *mut c_void;
type EGLSurface = *mut c_void;
type EGLint = i32;
type EGLenum = u32;
type EGLBoolean = u32;
type EGLAttrib = isize;

const EGL_NONE: EGLint = 0x3038;
const EGL_RED_SIZE: EGLint = 0x3024;
const EGL_GREEN_SIZE: EGLint = 0x3023;
const EGL_BLUE_SIZE: EGLint = 0x3022;
const EGL_ALPHA_SIZE: EGLint = 0x3021;
const EGL_RENDERABLE_TYPE: EGLint = 0x3040;
const EGL_SURFACE_TYPE: EGLint = 0x3033;
const EGL_OPENGL_ES3_BIT: EGLint = 0x0040;
const EGL_OPENGL_ES_API: EGLenum = 0x30A0;
const EGL_CONTEXT_MAJOR_VERSION: EGLint = 0x3098;
const EGL_CONTEXT_MINOR_VERSION: EGLint = 0x30FB;
const EGL_EXTENSIONS: EGLint = 0x3055;
const EGL_PLATFORM_SURFACELESS_MESA: EGLenum = 0x31DD;

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetPlatformDisplay(platform: EGLenum, native: *mut c_void, attribs: *const EGLAttrib)
    -> EGLDisplay;
    fn eglInitialize(display: EGLDisplay, major: *mut EGLint, minor: *mut EGLint) -> EGLBoolean;
    fn eglQueryString(display: EGLDisplay, name: EGLint) -> *const c_char;
    fn eglBindAPI(api: EGLenum) -> EGLBoolean;
    fn eglChooseConfig(
        display: EGLDisplay,
        attribs: *const EGLint,
        configs: *mut EGLConfig,
        size: EGLint,
        count: *mut EGLint,
    ) -> EGLBoolean;
    fn eglCreateContext(
        display: EGLDisplay,
        config: EGLConfig,
        share: EGLContext,
        attribs: *const EGLint,
    ) -> EGLContext;
    fn eglDestroyContext(display: EGLDisplay, context: EGLContext) -> EGLBoolean;
    fn eglMakeCurrent(
        display: EGLDisplay,
        draw: EGLSurface,
        read: EGLSurface,
        context: EGLContext,
    ) -> EGLBoolean;
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
    fn eglGetError() -> EGLint;
}

/// What went wrong, for the log; Servo's trait only carries surfman's errors.
fn failed(what: &str) -> Error {
    // Safety: no arguments; reads this thread's EGL error.
    let code = unsafe { eglGetError() };
    log::warn!("browser-host: {what} failed (EGL error {code:#x})");
    Error::Failed
}

pub struct GpuContext {
    size: Cell<PhysicalSize<u32>>,
    gleam: Rc<dyn Gl>,
    glow: Arc<glow::Context>,
    display: EGLDisplay,
    context: EGLContext,
    framebuffer: u32,
    colour: u32,
    depth: u32,
    /// Framebuffers shared with the compositor, once asked for.
    shared: RefCell<Option<Shared>>,
    /// The framebuffer the next frame is drawn into.
    current: Cell<u32>,
}

impl GpuContext {
    /// A `size` GLES 3 context on the GPU, with a framebuffer that size.
    pub fn new(size: PhysicalSize<u32>) -> Result<GpuContext, Error> {
        if size.width == 0 || size.height == 0 {
            return Err(Error::Failed);
        }
        // Safety: plain EGL calls with valid, NONE-terminated attribute lists;
        // every handle is checked before it's used, and released on failure.
        unsafe {
            let display = eglGetPlatformDisplay(EGL_PLATFORM_SURFACELESS_MESA, ptr::null_mut(), ptr::null());
            if display.is_null() {
                return Err(failed("eglGetPlatformDisplay(surfaceless)"));
            }
            let (mut major, mut minor) = (0, 0);
            if eglInitialize(display, &mut major, &mut minor) == 0 {
                return Err(failed("eglInitialize"));
            }
            // The display is never terminated: every page shares it, and Mesa
            // doesn't count references to it.
            let context = GpuContext::context(display)?;
            let loader = |name: &str| {
                let name = CString::new(name).unwrap_or_default();
                eglGetProcAddress(name.as_ptr())
            };
            let gleam = gl::GlesFns::load_with(loader);
            let glow = glow::Context::from_loader_function(loader);
            let (framebuffer, colour, depth) =
                (gleam.gen_framebuffers(1)[0], gleam.gen_renderbuffers(1)[0], gleam.gen_renderbuffers(1)[0]);
            let c = GpuContext {
                size: Cell::new(size),
                gleam,
                glow: Arc::new(glow),
                display,
                context,
                framebuffer,
                colour,
                depth,
                shared: RefCell::new(None),
                current: Cell::new(framebuffer),
            };
            c.storage(size);
            c.gleam.bind_framebuffer(gl::FRAMEBUFFER, framebuffer);
            c.gleam.framebuffer_renderbuffer(
                gl::FRAMEBUFFER,
                gl::COLOR_ATTACHMENT0,
                gl::RENDERBUFFER,
                colour,
            );
            c.gleam.framebuffer_renderbuffer(
                gl::FRAMEBUFFER,
                gl::DEPTH_STENCIL_ATTACHMENT,
                gl::RENDERBUFFER,
                depth,
            );
            let status = c.gleam.check_frame_buffer_status(gl::FRAMEBUFFER);
            if status != gl::FRAMEBUFFER_COMPLETE {
                log::warn!("browser-host: page framebuffer incomplete ({status:#x})");
                return Err(Error::Failed);
            }
            log::info!(
                "browser-host: drawing pages with {} ({}), EGL {major}.{minor}",
                c.gleam.get_string(gl::RENDERER),
                c.gleam.get_string(gl::VERSION)
            );
            Ok(c)
        }
    }

    /// A GLES 3 context on `display`, made current with no surface.
    unsafe fn context(display: EGLDisplay) -> Result<EGLContext, Error> {
        unsafe {
            let extensions = eglQueryString(display, EGL_EXTENSIONS);
            let extensions =
                if extensions.is_null() { "" } else { CStr::from_ptr(extensions).to_str().unwrap_or("") };
            if !extensions.split(' ').any(|e| e == "EGL_KHR_surfaceless_context") {
                log::warn!("browser-host: EGL has no EGL_KHR_surfaceless_context");
                return Err(Error::Failed);
            }
            if eglBindAPI(EGL_OPENGL_ES_API) == 0 {
                return Err(failed("eglBindAPI(GLES)"));
            }
            // Any surface type: there are no surfaces here, and the default
            // (windows) matches no config on the surfaceless platform.
            #[rustfmt::skip]
            let wanted = [
                EGL_SURFACE_TYPE, 0,
                EGL_RENDERABLE_TYPE, EGL_OPENGL_ES3_BIT,
                EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8,
                EGL_NONE,
            ];
            let mut config: EGLConfig = ptr::null_mut();
            let mut count = 0;
            if eglChooseConfig(display, wanted.as_ptr(), &mut config, 1, &mut count) == 0 || count == 0 {
                return Err(failed("eglChooseConfig(GLES 3, RGBA8)"));
            }
            let attribs = [EGL_CONTEXT_MAJOR_VERSION, 3, EGL_CONTEXT_MINOR_VERSION, 0, EGL_NONE];
            let context = eglCreateContext(display, config, ptr::null_mut(), attribs.as_ptr());
            if context.is_null() {
                return Err(failed("eglCreateContext(GLES 3.0)"));
            }
            if eglMakeCurrent(display, ptr::null_mut(), ptr::null_mut(), context) == 0 {
                let e = failed("eglMakeCurrent");
                eglDestroyContext(display, context);
                return Err(e);
            }
            Ok(context)
        }
    }

    /// `count` framebuffers of the context's size whose memory the compositor can
    /// see, replacing any before: their dma-bufs, to send it. An error means frames
    /// must be read back instead (no GBM, or a driver that won't share).
    pub fn share(&self, count: usize) -> Result<GpuBuffers, String> {
        self.make_current().map_err(|e| format!("{e:?}"))?;
        let mut shared = self.shared.borrow_mut();
        if shared.is_none() {
            *shared = Some(Shared::new(self.display)?);
        }
        let size = self.size.get();
        let buffers =
            shared.as_mut().expect("made").allocate(&*self.gleam, size.width, size.height, count, self.depth);
        self.current.set(self.framebuffer);
        buffers
    }

    /// Back to drawing into the context's own framebuffer, to be read back.
    pub fn unshare(&self) {
        if let Some(shared) = self.shared.borrow_mut().as_mut()
            && self.make_current().is_ok()
        {
            shared.free(&*self.gleam);
        }
        self.current.set(self.framebuffer);
    }

    /// Draw the next frame into shared buffer `buffer`, or with None into the
    /// context's own framebuffer.
    pub fn draw_into(&self, buffer: Option<usize>) {
        let shared = self.shared.borrow();
        let fb = buffer.and_then(|i| shared.as_ref()?.framebuffer(i));
        self.current.set(fb.unwrap_or(self.framebuffer));
    }

    /// Wait until the GPU has finished drawing: then a shared buffer holds the
    /// whole frame, and the compositor can be told.
    pub fn finish(&self) {
        self.gleam.finish();
    }

    /// Hand what's been drawn to the GPU without waiting for it. Shared buffer
    /// `buffer` then holds the whole frame once its [`GpuContext::fence`] is
    /// readable: the kernel fences a dma-buf until every job drawing into it is done.
    pub fn flush(&self) {
        self.gleam.flush();
    }

    /// Shared buffer `buffer`'s dma-buf, to poll for the frame being finished.
    pub fn fence(&self, buffer: usize) -> Option<std::os::fd::OwnedFd> {
        self.shared.borrow().as_ref()?.fence(buffer)
    }

    /// Gives the colour and depth buffers `size` storage. The context must be current.
    fn storage(&self, size: PhysicalSize<u32>) {
        let (w, h) = (size.width as i32, size.height as i32);
        self.gleam.bind_renderbuffer(gl::RENDERBUFFER, self.colour);
        self.gleam.renderbuffer_storage(gl::RENDERBUFFER, gl::RGBA8, w, h);
        self.gleam.bind_renderbuffer(gl::RENDERBUFFER, self.depth);
        self.gleam.renderbuffer_storage(gl::RENDERBUFFER, gl::DEPTH24_STENCIL8, w, h);
        self.gleam.bind_renderbuffer(gl::RENDERBUFFER, 0);
    }
}

impl Drop for GpuContext {
    fn drop(&mut self) {
        if self.make_current().is_ok() {
            if let Some(shared) = self.shared.borrow_mut().as_mut() {
                shared.free(&*self.gleam);
            }
            self.gleam.delete_framebuffers(&[self.framebuffer]);
            self.gleam.delete_renderbuffers(&[self.colour, self.depth]);
        }
        // Safety: the handles were made in `new` and aren't used after this.
        unsafe {
            eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
            eglDestroyContext(self.display, self.context);
        }
    }
}

impl RenderingContext for GpuContext {
    fn prepare_for_rendering(&self) {
        self.gleam.bind_framebuffer(gl::FRAMEBUFFER, self.current.get());
    }

    fn read_to_image(&self, rect: DeviceIntRect) -> Option<RgbaImage> {
        crate::readback::read(&*self.gleam, self.framebuffer, rect)
    }

    fn size(&self) -> PhysicalSize<u32> {
        self.size.get()
    }

    fn resize(&self, size: PhysicalSize<u32>) {
        if size.width == 0 || size.height == 0 || self.size.get() == size || self.make_current().is_err() {
            return;
        }
        self.size.set(size);
        self.storage(size);
    }

    fn present(&self) {
        // Nothing to swap: the frame stays in the framebuffer until it's read.
    }

    fn make_current(&self) -> Result<(), Error> {
        // Safety: the display and context are live for as long as `self` is.
        if unsafe { eglMakeCurrent(self.display, ptr::null_mut(), ptr::null_mut(), self.context) } == 0 {
            return Err(failed("eglMakeCurrent"));
        }
        Ok(())
    }

    fn gleam_gl_api(&self) -> Rc<dyn Gl> {
        self.gleam.clone()
    }

    fn glow_gl_api(&self) -> Arc<glow::Context> {
        self.glow.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use euclid::default::Size2D;

    /// Fills `c`'s framebuffer with one colour and reads back the top-left and
    /// bottom-right pixels.
    fn fill(c: &GpuContext, rgba: [f32; 4]) -> ([u8; 4], [u8; 4]) {
        c.make_current().unwrap();
        c.prepare_for_rendering();
        c.gleam.clear_color(rgba[0], rgba[1], rgba[2], rgba[3]);
        c.gleam.clear(gl::COLOR_BUFFER_BIT | gl::DEPTH_BUFFER_BIT | gl::STENCIL_BUFFER_BIT);
        let size = c.size();
        let image = c
            .read_to_image(DeviceIntRect::from_size(
                Size2D::new(size.width as i32, size.height as i32).cast_unit(),
            ))
            .unwrap();
        assert_eq!((image.width(), image.height()), (size.width, size.height));
        let at = |x, y| image.get_pixel(x, y).0;
        (at(0, 0), at(size.width - 1, size.height - 1))
    }

    // Needs EGL with a GLES 3 driver: the GPU's, or Mesa's software one.
    #[test]
    fn pages_draw_resize_and_outlive_each_other() {
        let _ = env_logger::builder().is_test(true).filter_level(log::LevelFilter::Info).try_init();
        let a = GpuContext::new(PhysicalSize::new(64, 48)).unwrap();
        let b = GpuContext::new(PhysicalSize::new(20, 10)).unwrap();
        let red = [255, 0, 0, 255];
        assert_eq!(fill(&a, [1.0, 0.0, 0.0, 1.0]), (red, red));
        let blue = [0, 0, 255, 255];
        assert_eq!(fill(&b, [0.0, 0.0, 1.0, 1.0]), (blue, blue));

        a.resize(PhysicalSize::new(32, 100));
        assert_eq!(a.size(), PhysicalSize::new(32, 100));
        let green = [0, 255, 0, 255];
        assert_eq!(fill(&a, [0.0, 1.0, 0.0, 1.0]), (green, green));

        // One page closing leaves the others drawing.
        drop(a);
        assert_eq!(fill(&b, [1.0, 0.0, 0.0, 1.0]), (red, red));
    }

    #[test]
    fn an_empty_page_has_no_context() {
        assert!(GpuContext::new(PhysicalSize::new(0, 10)).is_err());
    }
}
