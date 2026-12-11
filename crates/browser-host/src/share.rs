//! Framebuffers whose memory the compositor can see: GBM buffer objects on the
//! GPU's render node, shared as dma-bufs (Linux only).
//!
//! Each buffer is made an EGLImage (`EGL_EXT_image_dma_buf_import`), that a GL
//! renderbuffer, and that the colour of a framebuffer Servo draws into. The
//! compositor imports the same dma-bufs into its Vulkan device and samples them
//! in place, so a frame is never read back or copied.
//!
//! The buffers are linear (`DRM_FORMAT_MOD_LINEAR`), the layout every driver on
//! both sides agrees on. V3D can also lay them out in its own tiles, which sample
//! faster; that's a later step.
//!
//! GBM is opened at run time (`dlopen`), so a system without it falls back to
//! shared memory rather than failing to start.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::fs::File;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use gleam::gl::{self, Gl};
use protocol::surface::{DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR, DmabufLayout};

use crate::surface::GpuBuffers;

type EGLDisplay = *mut c_void;
type EGLImage = *mut c_void;
type EGLDeviceEXT = *mut c_void;
type EGLint = i32;
type EGLAttrib = isize;
type EGLBoolean = u32;

const EGL_NONE: EGLint = 0x3038;
const EGL_WIDTH: EGLint = 0x3057;
const EGL_HEIGHT: EGLint = 0x3056;
const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
const EGL_LINUX_DRM_FOURCC_EXT: EGLint = 0x3271;
const EGL_DMA_BUF_PLANE0_FD_EXT: EGLint = 0x3272;
const EGL_DMA_BUF_PLANE0_OFFSET_EXT: EGLint = 0x3273;
const EGL_DMA_BUF_PLANE0_PITCH_EXT: EGLint = 0x3274;
const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: EGLint = 0x3443;
const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: EGLint = 0x3444;
const EGL_DEVICE_EXT: EGLint = 0x322C;
const EGL_DRM_RENDER_NODE_FILE_EXT: EGLint = 0x3377;
const EGL_EXTENSIONS: EGLint = 0x3055;

/// What GBM calls a buffer for drawing into, laid out in rows.
const GBM_BO_USE_RENDERING: u32 = 1 << 2;
const GBM_BO_USE_LINEAR: u32 = 1 << 4;
/// GBM's answer for "no modifier given": with `GBM_BO_USE_LINEAR`, linear.
const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

/// Where to find the GPU when EGL won't say: the first render node.
const RENDER_NODE: &str = "/dev/dri/renderD128";

#[link(name = "EGL")]
unsafe extern "C" {
    fn eglGetProcAddress(name: *const c_char) -> *const c_void;
    fn eglQueryString(display: EGLDisplay, name: EGLint) -> *const c_char;
    fn eglGetError() -> EGLint;
}

type CreateImage = unsafe extern "C" fn(EGLDisplay, *mut c_void, u32, *mut c_void, *const EGLint) -> EGLImage;
type DestroyImage = unsafe extern "C" fn(EGLDisplay, EGLImage) -> EGLBoolean;
type ImageToRenderbuffer = unsafe extern "C" fn(u32, EGLImage);
type QueryDisplayAttrib = unsafe extern "C" fn(EGLDisplay, EGLint, *mut EGLAttrib) -> EGLBoolean;
type QueryDeviceString = unsafe extern "C" fn(EGLDeviceEXT, EGLint) -> *const c_char;

/// libgbm's functions this uses, found at run time.
struct Gbm {
    create_device: unsafe extern "C" fn(c_int) -> *mut c_void,
    device_destroy: unsafe extern "C" fn(*mut c_void),
    bo_create: unsafe extern "C" fn(*mut c_void, u32, u32, u32, u32) -> *mut c_void,
    bo_destroy: unsafe extern "C" fn(*mut c_void),
    bo_get_fd: unsafe extern "C" fn(*mut c_void) -> c_int,
    bo_get_stride: unsafe extern "C" fn(*mut c_void) -> u32,
    bo_get_offset: unsafe extern "C" fn(*mut c_void, c_int) -> u32,
    bo_get_modifier: unsafe extern "C" fn(*mut c_void) -> u64,
}

impl Gbm {
    fn open() -> Result<Gbm, String> {
        // Safety: dlopen with a constant name; each symbol is checked for null and
        // given the type libgbm's header declares for it. The library stays loaded.
        unsafe {
            let lib = libc::dlopen(c"libgbm.so.1".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
            if lib.is_null() {
                return Err("no libgbm.so.1".into());
            }
            let sym = |name: &CStr| {
                let f = libc::dlsym(lib, name.as_ptr());
                if f.is_null() { Err(format!("libgbm has no {}", name.to_string_lossy())) } else { Ok(f) }
            };
            Ok(Gbm {
                create_device: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_create_device")?),
                device_destroy: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_device_destroy")?),
                bo_create: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_bo_create")?),
                bo_destroy: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_bo_destroy")?),
                bo_get_fd: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_bo_get_fd")?),
                bo_get_stride: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_bo_get_stride")?),
                bo_get_offset: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_bo_get_offset")?),
                bo_get_modifier: std::mem::transmute::<*mut c_void, _>(sym(c"gbm_bo_get_modifier")?),
            })
        }
    }
}

/// One buffer: the GBM object, its dma-buf, and the framebuffer drawing into it.
struct Target {
    bo: *mut c_void,
    fd: OwnedFd,
    image: EGLImage,
    colour: u32,
    framebuffer: u32,
}

/// A context's shared framebuffers. The context must be current for every call.
pub struct Shared {
    gbm: Gbm,
    /// The render node GBM allocates on, kept open while the device lives.
    _node: File,
    device: *mut c_void,
    display: EGLDisplay,
    create_image: CreateImage,
    destroy_image: DestroyImage,
    image_to_renderbuffer: ImageToRenderbuffer,
    targets: Vec<Target>,
    layout: Option<(u32, DmabufLayout)>,
}

/// An EGL or GL function by name, or why not.
fn proc<T>(name: &CStr) -> Result<T, String> {
    // Safety: eglGetProcAddress takes any NUL-terminated name; null means missing.
    let f = unsafe { eglGetProcAddress(name.as_ptr()) };
    if f.is_null() {
        return Err(format!("no {}", name.to_string_lossy()));
    }
    // Safety: `T` is the function pointer type the extension declares for `name`.
    Ok(unsafe { std::mem::transmute_copy::<*const c_void, T>(&f) })
}

impl Shared {
    /// Shared framebuffers for contexts on EGL `display`, or why they can't be had
    /// (then frames are read back into shared memory instead).
    pub fn new(display: EGLDisplay) -> Result<Shared, String> {
        // Safety: a live display; the string is EGL's, NUL-terminated.
        let extensions = unsafe {
            let e = eglQueryString(display, EGL_EXTENSIONS);
            if e.is_null() { String::new() } else { CStr::from_ptr(e).to_string_lossy().into_owned() }
        };
        if !extensions.split(' ').any(|e| e == "EGL_EXT_image_dma_buf_import") {
            return Err("EGL can't import dma-bufs (EGL_EXT_image_dma_buf_import)".into());
        }
        let node = render_node(display, &extensions);
        let gbm = Gbm::open()?;
        let node = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&node)
            .map_err(|e| format!("{node}: {e}"))?;
        // Safety: an open render node, which GBM uses but doesn't own.
        let device = unsafe { (gbm.create_device)(node.as_raw_fd()) };
        if device.is_null() {
            return Err("gbm_create_device failed".into());
        }
        Ok(Shared {
            create_image: proc(c"eglCreateImageKHR")?,
            destroy_image: proc(c"eglDestroyImageKHR")?,
            image_to_renderbuffer: proc(c"glEGLImageTargetRenderbufferStorageOES")?,
            gbm,
            _node: node,
            device,
            display,
            targets: Vec::new(),
            layout: None,
        })
    }

    /// `count` new `width` by `height` buffers, replacing any before, each a
    /// framebuffer with `depth` as its depth and stencil: their dma-bufs to send.
    pub fn allocate(
        &mut self,
        gl: &dyn Gl,
        width: u32,
        height: u32,
        count: usize,
        depth: u32,
    ) -> Result<GpuBuffers, String> {
        self.free(gl);
        let mut layout = None;
        for _ in 0..count {
            let target = self.target(gl, width, height, depth)?;
            let this = target_layout(&self.gbm, target.bo);
            match layout {
                None => layout = Some(this),
                // One layout per surface: buffers made alike come out alike.
                Some(l) if l != this => {
                    self.targets.push(target);
                    self.free(gl);
                    return Err("GBM laid out buffers of one size differently".into());
                }
                Some(_) => {}
            }
            self.targets.push(target);
        }
        let (stride, layout) = layout.ok_or("no buffers")?;
        self.layout = Some((stride, layout));
        let fds = self
            .targets
            .iter()
            .map(|t| t.fd.try_clone())
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?;
        Ok(GpuBuffers { fds, stride, layout })
    }

    /// Buffer `i`'s dma-buf, again: polled for reading, it's ready once the GPU
    /// has finished every draw into it that has been flushed.
    pub fn fence(&self, i: usize) -> Option<OwnedFd> {
        self.targets.get(i)?.fd.try_clone().ok()
    }

    /// Buffer `i`'s framebuffer, to draw into.
    pub fn framebuffer(&self, i: usize) -> Option<u32> {
        self.targets.get(i).map(|t| t.framebuffer)
    }

    /// One linear RGBA buffer, made a framebuffer.
    fn target(&self, gl: &dyn Gl, width: u32, height: u32, depth: u32) -> Result<Target, String> {
        // Safety: a live GBM device; the result is checked.
        let bo = unsafe {
            (self.gbm.bo_create)(
                self.device,
                width,
                height,
                DRM_FORMAT_ABGR8888,
                GBM_BO_USE_RENDERING | GBM_BO_USE_LINEAR,
            )
        };
        if bo.is_null() {
            return Err(format!("gbm_bo_create({width}x{height}, AB24, linear) failed"));
        }
        // Safety: a live buffer object; a negative descriptor is an error.
        let raw = unsafe { (self.gbm.bo_get_fd)(bo) };
        if raw < 0 {
            // Safety: made above and not used again.
            unsafe { (self.gbm.bo_destroy)(bo) };
            return Err("gbm_bo_get_fd failed".into());
        }
        // Safety: a descriptor gbm_bo_get_fd made for us to own.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        let (stride, layout) = target_layout(&self.gbm, bo);
        let modifier = layout.modifier;
        #[rustfmt::skip]
        let attribs = [
            EGL_WIDTH, width as EGLint,
            EGL_HEIGHT, height as EGLint,
            EGL_LINUX_DRM_FOURCC_EXT, DRM_FORMAT_ABGR8888 as EGLint,
            EGL_DMA_BUF_PLANE0_FD_EXT, fd.as_raw_fd(),
            EGL_DMA_BUF_PLANE0_OFFSET_EXT, layout.offset as EGLint,
            EGL_DMA_BUF_PLANE0_PITCH_EXT, stride as EGLint,
            EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT, (modifier & 0xffff_ffff) as EGLint,
            EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT, (modifier >> 32) as EGLint,
            EGL_NONE,
        ];
        // Safety: a live display, no context (as dma-buf import requires), and a
        // NONE-terminated list describing the buffer GBM just made. EGL takes its
        // own reference to the dma-buf.
        let image = unsafe {
            (self.create_image)(
                self.display,
                std::ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                std::ptr::null_mut(),
                attribs.as_ptr(),
            )
        };
        if image.is_null() {
            // Safety: as above.
            let code = unsafe { eglGetError() };
            unsafe { (self.gbm.bo_destroy)(bo) };
            return Err(format!("eglCreateImage(dma-buf) failed (EGL error {code:#x})"));
        }
        let colour = gl.gen_renderbuffers(1)[0];
        gl.bind_renderbuffer(gl::RENDERBUFFER, colour);
        // Safety: a renderbuffer is bound and `image` is a live EGLImage.
        unsafe { (self.image_to_renderbuffer)(gl::RENDERBUFFER, image) };
        gl.bind_renderbuffer(gl::RENDERBUFFER, 0);
        let framebuffer = gl.gen_framebuffers(1)[0];
        gl.bind_framebuffer(gl::FRAMEBUFFER, framebuffer);
        gl.framebuffer_renderbuffer(gl::FRAMEBUFFER, gl::COLOR_ATTACHMENT0, gl::RENDERBUFFER, colour);
        gl.framebuffer_renderbuffer(gl::FRAMEBUFFER, gl::DEPTH_STENCIL_ATTACHMENT, gl::RENDERBUFFER, depth);
        let status = gl.check_frame_buffer_status(gl::FRAMEBUFFER);
        let target = Target { bo, fd, image, colour, framebuffer };
        if status != gl::FRAMEBUFFER_COMPLETE {
            self.release(gl, target);
            return Err(format!("a dma-buf framebuffer is incomplete ({status:#x})"));
        }
        Ok(target)
    }

    fn release(&self, gl: &dyn Gl, t: Target) {
        gl.delete_framebuffers(&[t.framebuffer]);
        gl.delete_renderbuffers(&[t.colour]);
        // Safety: made by this display and device, and not used after this.
        unsafe {
            (self.destroy_image)(self.display, t.image);
            (self.gbm.bo_destroy)(t.bo);
        }
    }

    /// Let every buffer go (the compositor keeps its own references to the
    /// dma-bufs until it lets them go too).
    pub fn free(&mut self, gl: &dyn Gl) {
        for t in std::mem::take(&mut self.targets) {
            self.release(gl, t);
        }
        self.layout = None;
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // The context may be gone, and its GL objects with it: let the buffer
        // objects and images go, then the device.
        for t in std::mem::take(&mut self.targets) {
            // Safety: made by this display and device; not used after this.
            unsafe {
                (self.destroy_image)(self.display, t.image);
                (self.gbm.bo_destroy)(t.bo);
            }
        }
        // Safety: made in `new`; every buffer object on it is destroyed above.
        unsafe { (self.gbm.device_destroy)(self.device) };
    }
}

/// Buffer `bo`'s stride and layout, as the compositor needs them.
fn target_layout(gbm: &Gbm, bo: *mut c_void) -> (u32, DmabufLayout) {
    // Safety: a live buffer object.
    let (stride, offset, modifier) =
        unsafe { ((gbm.bo_get_stride)(bo), (gbm.bo_get_offset)(bo, 0), (gbm.bo_get_modifier)(bo)) };
    // Asked for linear, an unnamed modifier is linear.
    let modifier = if modifier == DRM_FORMAT_MOD_INVALID { DRM_FORMAT_MOD_LINEAR } else { modifier };
    (stride, DmabufLayout { fourcc: DRM_FORMAT_ABGR8888, modifier, offset, ..DmabufLayout::default() })
}

/// The render node EGL's `display` draws with (`EGL_EXT_device_query` and
/// `EGL_EXT_device_drm_render_node`), so GBM allocates on the same GPU; the first
/// render node if EGL won't say.
fn render_node(display: EGLDisplay, extensions: &str) -> String {
    let fallback = || RENDER_NODE.to_owned();
    if !extensions.split(' ').any(|e| e == "EGL_EXT_device_query" || e == "EGL_EXT_device_base") {
        return fallback();
    }
    let (Ok(attrib), Ok(string)) = (
        proc::<QueryDisplayAttrib>(c"eglQueryDisplayAttribEXT"),
        proc::<QueryDeviceString>(c"eglQueryDeviceStringEXT"),
    ) else {
        return fallback();
    };
    let mut device: EGLAttrib = 0;
    // Safety: a live display; EGL writes the device handle into `device`, and the
    // string it returns is its own, NUL-terminated.
    unsafe {
        if attrib(display, EGL_DEVICE_EXT, &mut device) == 0 || device == 0 {
            return fallback();
        }
        let node = string(device as EGLDeviceEXT, EGL_DRM_RENDER_NODE_FILE_EXT);
        if node.is_null() { fallback() } else { CStr::from_ptr(node).to_string_lossy().into_owned() }
    }
}
