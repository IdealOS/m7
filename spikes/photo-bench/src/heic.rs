//! HEIC through libheif (which decodes HEVC with libde265): the few calls a decode
//! needs, declared by hand rather than through bindgen.

use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr;

use crate::thumb::Rgb;

#[repr(C)]
struct HeifError {
    code: c_int,
    subcode: c_int,
    message: *const c_char,
}

#[repr(C)]
struct Context(c_void);
#[repr(C)]
struct Handle(c_void);
#[repr(C)]
struct Image(c_void);

const COLORSPACE_RGB: c_int = 1;
const CHROMA_INTERLEAVED_RGB: c_int = 10;
const CHANNEL_INTERLEAVED: c_int = 10;

#[link(name = "heif")]
unsafe extern "C" {
    fn heif_init(params: *const c_void) -> HeifError;
    fn heif_get_version() -> *const c_char;
    fn heif_context_alloc() -> *mut Context;
    fn heif_context_free(ctx: *mut Context);
    fn heif_context_set_max_decoding_threads(ctx: *mut Context, threads: c_int);
    fn heif_context_read_from_memory_without_copy(
        ctx: *mut Context,
        mem: *const c_void,
        size: usize,
        options: *const c_void,
    ) -> HeifError;
    fn heif_context_get_primary_image_handle(ctx: *mut Context, out: *mut *mut Handle) -> HeifError;
    fn heif_image_handle_release(h: *mut Handle);
    fn heif_image_handle_get_width(h: *const Handle) -> c_int;
    fn heif_image_handle_get_height(h: *const Handle) -> c_int;
    fn heif_image_handle_get_number_of_thumbnails(h: *const Handle) -> c_int;
    fn heif_image_handle_get_list_of_thumbnail_IDs(h: *const Handle, ids: *mut u32, count: c_int) -> c_int;
    fn heif_image_handle_get_thumbnail(h: *const Handle, id: u32, out: *mut *mut Handle) -> HeifError;
    fn heif_decode_image(
        h: *const Handle,
        out: *mut *mut Image,
        colorspace: c_int,
        chroma: c_int,
        options: *const c_void,
    ) -> HeifError;
    fn heif_image_release(img: *mut Image);
    fn heif_image_get_primary_width(img: *const Image) -> c_int;
    fn heif_image_get_primary_height(img: *const Image) -> c_int;
    fn heif_image_get_plane_readonly2(img: *const Image, channel: c_int, stride: *mut usize) -> *const u8;
}

fn check(e: HeifError) -> Result<(), String> {
    if e.code == 0 {
        return Ok(());
    }
    let msg = if e.message.is_null() {
        String::new()
    } else {
        // SAFETY: libheif's messages are static NUL-terminated strings.
        unsafe { CStr::from_ptr(e.message) }.to_string_lossy().into_owned()
    };
    Err(format!("libheif {}/{}: {msg}", e.code, e.subcode))
}

pub fn init() -> String {
    // SAFETY: plain library calls; the version string is static.
    unsafe {
        let _ = check(heif_init(ptr::null()));
        CStr::from_ptr(heif_get_version()).to_string_lossy().into_owned()
    }
}

/// An opened HEIC file. It borrows `bytes` (libheif reads them in place).
pub struct Heic<'a> {
    ctx: *mut Context,
    primary: *mut Handle,
    _bytes: &'a [u8],
}

impl Drop for Heic<'_> {
    fn drop(&mut self) {
        // SAFETY: both came from libheif and are released once.
        unsafe {
            heif_image_handle_release(self.primary);
            heif_context_free(self.ctx);
        }
    }
}

impl<'a> Heic<'a> {
    /// Open `bytes`, decoding tiles on up to `threads` threads (0: on this one).
    pub fn open(bytes: &'a [u8], threads: i32) -> Result<Heic<'a>, String> {
        // SAFETY: the context outlives the handle (dropped in that order), and
        // `bytes` outlives both (the lifetime).
        unsafe {
            let ctx = heif_context_alloc();
            heif_context_set_max_decoding_threads(ctx, threads);
            let mut heic = Heic { ctx, primary: ptr::null_mut(), _bytes: bytes };
            check(heif_context_read_from_memory_without_copy(
                ctx,
                bytes.as_ptr().cast(),
                bytes.len(),
                ptr::null(),
            ))?;
            check(heif_context_get_primary_image_handle(ctx, &mut heic.primary))?;
            Ok(heic)
        }
    }

    /// The primary image's size as stored (before any rotation).
    pub fn size(&self) -> (u32, u32) {
        // SAFETY: a valid handle.
        unsafe {
            (
                heif_image_handle_get_width(self.primary) as u32,
                heif_image_handle_get_height(self.primary) as u32,
            )
        }
    }

    /// Decode the primary image to RGB, turned upright as its `irot`/`imir` say.
    pub fn decode(&self) -> Result<Rgb, String> {
        decode_handle(self.primary)
    }

    /// The first embedded thumbnail, decoded, if there is one.
    pub fn thumbnail(&self) -> Result<Option<Rgb>, String> {
        // SAFETY: a valid handle; the thumbnail's is released after decoding.
        unsafe {
            if heif_image_handle_get_number_of_thumbnails(self.primary) == 0 {
                return Ok(None);
            }
            let mut id = 0u32;
            heif_image_handle_get_list_of_thumbnail_IDs(self.primary, &mut id, 1);
            let mut h = ptr::null_mut();
            check(heif_image_handle_get_thumbnail(self.primary, id, &mut h))?;
            let img = decode_handle(h);
            heif_image_handle_release(h);
            img.map(Some)
        }
    }
}

fn decode_handle(h: *const Handle) -> Result<Rgb, String> {
    // SAFETY: a valid handle; the plane is copied out before the image is released,
    // reading only `width * 3` bytes of each row within the stride libheif gives.
    unsafe {
        let mut img = ptr::null_mut();
        check(heif_decode_image(h, &mut img, COLORSPACE_RGB, CHROMA_INTERLEAVED_RGB, ptr::null()))?;
        let (w, hgt) =
            (heif_image_get_primary_width(img) as usize, heif_image_get_primary_height(img) as usize);
        let mut stride = 0usize;
        let plane = heif_image_get_plane_readonly2(img, CHANNEL_INTERLEAVED, &mut stride);
        if plane.is_null() || stride < w * 3 {
            heif_image_release(img);
            return Err("no interleaved RGB plane".into());
        }
        let mut data = Vec::with_capacity(w * hgt * 3);
        for y in 0..hgt {
            data.extend_from_slice(std::slice::from_raw_parts(plane.add(y * stride), w * 3));
        }
        heif_image_release(img);
        Ok(Rgb { width: w as u32, height: hgt as u32, data })
    }
}
