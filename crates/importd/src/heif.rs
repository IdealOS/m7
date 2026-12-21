//! HEIC pictures decoded with libheif, when the system has it.
//!
//! libheif (and libde265, its HEVC decoder) are in an image only when it's
//! built with `BR2_PACKAGE_IDEALOS_HEIC`, which is off by default: HEVC is
//! covered by patents, and whoever ships an image decides. So nothing links
//! libheif. [`Heif::system`] opens it at run time with `dlopen`, in
//! `import-reader` (whose sandbox may read `/usr`), and where it isn't there a
//! HEIC is imported as before: kept, with no thumbnail and no copy to show.
//!
//! libheif turns a picture upright as it decodes (its `irot` and `imir`
//! properties), so a HEIC's EXIF orientation is never applied on top. It decodes
//! with at most [`THREADS`] threads, inside the reader's memory limit
//! ([`crate::reader::READER_MEMORY`]): Spike J measured a 12 MP iPhone photo at
//! 2–4 s of one Pi 4 core and about 140 MB, 270 MB at 24 MP.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::OnceLock;

/// Where libheif is looked for, in order: the soname a system has (Buildroot,
/// Debian), then a Mac's Homebrew, for hosted sessions.
#[cfg(not(target_os = "macos"))]
const NAMES: &[&str] = &["libheif.so.1"];
#[cfg(target_os = "macos")]
const NAMES: &[&str] =
    &["libheif.1.dylib", "/opt/homebrew/lib/libheif.1.dylib", "/usr/local/lib/libheif.1.dylib"];

/// The most threads one picture is decoded with. An iPhone's HEIC is a grid of
/// tiles, which libheif can decode side by side; two keep a big import to two
/// of the Pi's four cores, and within the reader's one memory limit.
pub const THREADS: c_int = 2;

// libheif's C API (heif.h); the values are its enums'.
const COLORSPACE_RGB: c_int = 1;
const CHROMA_INTERLEAVED_RGB: c_int = 10;
const CHROMA_INTERLEAVED_RGBA: c_int = 11;
const CHANNEL_INTERLEAVED: c_int = 10;

#[repr(C)]
#[derive(Clone, Copy)]
struct HeifError {
    code: c_int,
    subcode: c_int,
    message: *const c_char,
}

type Ctx = c_void;
type Handle = c_void;
type Image = c_void;

/// libheif's functions, looked up once.
pub struct Heif {
    init: unsafe extern "C" fn(*mut c_void) -> HeifError,
    context_alloc: unsafe extern "C" fn() -> *mut Ctx,
    context_free: unsafe extern "C" fn(*mut Ctx),
    read_from_memory: unsafe extern "C" fn(*mut Ctx, *const c_void, usize, *const c_void) -> HeifError,
    set_threads: unsafe extern "C" fn(*mut Ctx, c_int),
    primary_handle: unsafe extern "C" fn(*mut Ctx, *mut *mut Handle) -> HeifError,
    handle_width: unsafe extern "C" fn(*const Handle) -> c_int,
    handle_height: unsafe extern "C" fn(*const Handle) -> c_int,
    handle_has_alpha: unsafe extern "C" fn(*const Handle) -> c_int,
    handle_release: unsafe extern "C" fn(*const Handle),
    decode: unsafe extern "C" fn(*const Handle, *mut *mut Image, c_int, c_int, *const c_void) -> HeifError,
    plane: unsafe extern "C" fn(*const Image, c_int, *mut c_int) -> *const u8,
    image_width: unsafe extern "C" fn(*const Image, c_int) -> c_int,
    image_height: unsafe extern "C" fn(*const Image, c_int) -> c_int,
    image_release: unsafe extern "C" fn(*const Image),
}

/// A HEIC decoded, upright: eight-bit RGB, or RGBA when it has alpha.
pub struct Decoded {
    pub width: u32,
    pub height: u32,
    pub alpha: bool,
    pub data: Vec<u8>,
}

impl Heif {
    /// libheif from the system, opened the first time it's asked for (the
    /// reader asks only when it meets a HEIC). None when the image was built
    /// without it.
    pub fn system() -> Option<&'static Heif> {
        static SYSTEM: OnceLock<Option<Heif>> = OnceLock::new();
        SYSTEM
            .get_or_init(|| {
                let mut why = Vec::new();
                for name in NAMES {
                    match Heif::open(name) {
                        Ok(h) => return Some(h),
                        Err(e) => why.push(e),
                    }
                }
                // import-reader has no logger: its standard error is importd's,
                // which session logs. Once per reader, and only for a HEIC.
                eprintln!("import-reader: no HEIC decoder: {}", why.join("; "));
                None
            })
            .as_ref()
    }

    /// Open libheif from `name` (a soname or a path), and start it.
    pub fn open(name: &str) -> Result<Heif, String> {
        let c = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: dlopen takes a C string; the library is never closed, so the
        // functions looked up from it stay valid for the life of the process.
        let lib = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            // SAFETY: dlerror's string is valid until the next dl call, here.
            let e = unsafe { libc::dlerror() };
            let e =
                if e.is_null() { "not found".into() } else { unsafe { CStr::from_ptr(e) }.to_string_lossy() };
            return Err(format!("{name}: {e}"));
        }
        macro_rules! sym {
            ($n:literal, $t:ty) => {{
                // SAFETY: the name is NUL-terminated, and the symbol is the
                // libheif function of that name, whose C signature the field's
                // type repeats (heif.h).
                let p = unsafe { libc::dlsym(lib, concat!($n, "\0").as_ptr().cast()) };
                if p.is_null() {
                    return Err(format!("{name} has no {}", $n));
                }
                unsafe { std::mem::transmute::<*mut c_void, $t>(p) }
            }};
        }
        let h = Heif {
            init: sym!("heif_init", unsafe extern "C" fn(*mut c_void) -> HeifError),
            context_alloc: sym!("heif_context_alloc", unsafe extern "C" fn() -> *mut Ctx),
            context_free: sym!("heif_context_free", unsafe extern "C" fn(*mut Ctx)),
            read_from_memory: sym!(
                "heif_context_read_from_memory_without_copy",
                unsafe extern "C" fn(*mut Ctx, *const c_void, usize, *const c_void) -> HeifError
            ),
            set_threads: sym!("heif_context_set_max_decoding_threads", unsafe extern "C" fn(*mut Ctx, c_int)),
            primary_handle: sym!(
                "heif_context_get_primary_image_handle",
                unsafe extern "C" fn(*mut Ctx, *mut *mut Handle) -> HeifError
            ),
            handle_width: sym!("heif_image_handle_get_width", unsafe extern "C" fn(*const Handle) -> c_int),
            handle_height: sym!("heif_image_handle_get_height", unsafe extern "C" fn(*const Handle) -> c_int),
            handle_has_alpha: sym!(
                "heif_image_handle_has_alpha_channel",
                unsafe extern "C" fn(*const Handle) -> c_int
            ),
            handle_release: sym!("heif_image_handle_release", unsafe extern "C" fn(*const Handle)),
            decode: sym!(
                "heif_decode_image",
                unsafe extern "C" fn(
                    *const Handle,
                    *mut *mut Image,
                    c_int,
                    c_int,
                    *const c_void,
                ) -> HeifError
            ),
            plane: sym!(
                "heif_image_get_plane_readonly",
                unsafe extern "C" fn(*const Image, c_int, *mut c_int) -> *const u8
            ),
            image_width: sym!("heif_image_get_width", unsafe extern "C" fn(*const Image, c_int) -> c_int),
            image_height: sym!("heif_image_get_height", unsafe extern "C" fn(*const Image, c_int) -> c_int),
            image_release: sym!("heif_image_release", unsafe extern "C" fn(*const Image)),
        };
        // heif_init loads the decoder plugins of a libheif built with them
        // (Debian's); Buildroot's has libde265 built in.
        // SAFETY: NULL asks for the default parameters.
        check(unsafe { (h.init)(std::ptr::null_mut()) })?;
        Ok(h)
    }

    /// Decode the primary picture of the HEIC in `bytes`, upright. `fits` is
    /// asked about its size first, so a picture too big fails before decoding.
    pub fn decode(
        &self,
        bytes: &[u8],
        fits: impl Fn(u32, u32) -> Result<(), String>,
    ) -> Result<Decoded, String> {
        let ctx = OwnedCtx(self, unsafe { (self.context_alloc)() });
        if ctx.1.is_null() {
            return Err("out of memory".into());
        }
        // SAFETY: `bytes` outlives the context, which only reads them.
        check(unsafe {
            (self.read_from_memory)(ctx.1, bytes.as_ptr().cast(), bytes.len(), std::ptr::null())
        })
        .map_err(|e| format!("not a HEIC that can be read: {e}"))?;
        unsafe { (self.set_threads)(ctx.1, THREADS) };
        let mut handle = std::ptr::null_mut();
        check(unsafe { (self.primary_handle)(ctx.1, &mut handle) })
            .map_err(|e| format!("not a HEIC that can be read: {e}"))?;
        let handle = OwnedHandle(self, handle);
        let (w, h) = unsafe { ((self.handle_width)(handle.1), (self.handle_height)(handle.1)) };
        fits(u32::try_from(w).unwrap_or(0), u32::try_from(h).unwrap_or(0))?;
        let alpha = unsafe { (self.handle_has_alpha)(handle.1) } != 0;
        let chroma = if alpha { CHROMA_INTERLEAVED_RGBA } else { CHROMA_INTERLEAVED_RGB };
        let mut image = std::ptr::null_mut();
        // SAFETY: NULL options decode with the defaults, transformations applied.
        check(unsafe { (self.decode)(handle.1, &mut image, COLORSPACE_RGB, chroma, std::ptr::null()) })
            .map_err(|e| format!("decoding it: {e}"))?;
        let image = OwnedImage(self, image);
        let mut stride = 0;
        let plane = unsafe { (self.plane)(image.1, CHANNEL_INTERLEAVED, &mut stride) };
        let (w, h) = unsafe {
            (
                (self.image_width)(image.1, CHANNEL_INTERLEAVED),
                (self.image_height)(image.1, CHANNEL_INTERLEAVED),
            )
        };
        let (w, h, stride) = match (usize::try_from(w), usize::try_from(h), usize::try_from(stride)) {
            (Ok(w), Ok(h), Ok(s)) if w > 0 && h > 0 && !plane.is_null() => (w, h, s),
            _ => return Err("decoding it: libheif gave no pixels".into()),
        };
        let px = if alpha { 4 } else { 3 };
        if stride < w * px {
            return Err("decoding it: libheif gave rows too short".into());
        }
        let mut data = Vec::with_capacity(w * h * px);
        for y in 0..h {
            // SAFETY: libheif's plane is `h` rows of `stride` bytes, each
            // starting with `w` pixels of `px` bytes, alive until the image is
            // released (after this loop).
            let row = unsafe { std::slice::from_raw_parts(plane.add(y * stride), w * px) };
            data.extend_from_slice(row);
        }
        Ok(Decoded { width: w as u32, height: h as u32, alpha, data })
    }
}

/// A context, freed when dropped.
struct OwnedCtx<'a>(&'a Heif, *mut Ctx);
impl Drop for OwnedCtx<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { (self.0.context_free)(self.1) }
        }
    }
}

/// An image handle, released when dropped.
struct OwnedHandle<'a>(&'a Heif, *mut Handle);
impl Drop for OwnedHandle<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { (self.0.handle_release)(self.1) }
        }
    }
}

/// A decoded image, released when dropped.
struct OwnedImage<'a>(&'a Heif, *mut Image);
impl Drop for OwnedImage<'_> {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { (self.0.image_release)(self.1) }
        }
    }
}

fn check(e: HeifError) -> Result<(), String> {
    if e.code == 0 {
        return Ok(());
    }
    let m = if e.message.is_null() {
        String::new()
    } else {
        // SAFETY: libheif's message is a C string, valid until the next call on
        // the object that returned it; it's copied before then.
        unsafe { CStr::from_ptr(e.message) }.to_string_lossy().into_owned()
    };
    Err(if m.is_empty() { format!("libheif error {}.{}", e.code, e.subcode) } else { m })
}

/// Whether `bytes` are a HEIC (or HEIF holding HEVC): an ISO media file whose
/// `ftyp` names one of HEIC's brands, as its major brand or, after `mif1`
/// (which AVIF uses too), among its compatible ones.
pub fn is_heic(bytes: &[u8]) -> bool {
    const HEVC: [&[u8; 4]; 6] = [b"heic", b"heix", b"heim", b"heis", b"hevc", b"hevx"];
    if bytes.get(4..8) != Some(b"ftyp") {
        return false;
    }
    let Some(major) = bytes.get(8..12) else { return false };
    if HEVC.iter().any(|b| b[..] == *major) {
        return true;
    }
    if major != b"mif1" && major != b"msf1" {
        return false;
    }
    let size = bytes.get(0..4).map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    let end = size.min(bytes.len()).min(256);
    // The compatible brands follow the major brand and its minor version.
    bytes.get(16..end).is_some_and(|c| c.as_chunks::<4>().0.iter().any(|b| HEVC.contains(&b)))
}

/// Two small HEICs for tests, made with `heif-enc -q 80` from a 96 x 64 PNG
/// whose top-left quarter is red and the rest blue: `UPRIGHT` as it is, and
/// `TURNED` with `--rotate-cw 90`, which libheif writes as an `irot` property.
#[cfg(test)]
pub mod sample {
    pub const UPRIGHT: &[u8] = include_bytes!("../testdata/upright.heic");
    pub const TURNED: &[u8] = include_bytes!("../testdata/turned.heic");

    /// The system's libheif, for a test that needs it. None (the test does
    /// nothing) where there's none, unless `IDEALOS_REQUIRE_HEIF` is set, as CI
    /// sets it, after installing libheif: then a missing libheif fails.
    pub fn heif() -> Option<&'static super::Heif> {
        let h = super::Heif::system();
        if h.is_none() {
            assert!(
                std::env::var_os("IDEALOS_REQUIRE_HEIF").is_none(),
                "IDEALOS_REQUIRE_HEIF, but no libheif"
            );
            eprintln!("no libheif here: not testing HEIC decoding");
        }
        h
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ftyp(major: &[u8; 4], compatible: &[&[u8; 4]]) -> Vec<u8> {
        let mut b = ((16 + 4 * compatible.len()) as u32).to_be_bytes().to_vec();
        b.extend(b"ftyp");
        b.extend(major);
        b.extend([0; 4]);
        for c in compatible {
            b.extend(*c);
        }
        b
    }

    #[test]
    fn heic_is_known_by_its_brands() {
        assert!(is_heic(&ftyp(b"heic", &[b"mif1", b"heic"])));
        assert!(is_heic(&ftyp(b"mif1", &[b"mif1", b"heic"])));
        assert!(!is_heic(&ftyp(b"avif", &[b"mif1", b"avif"])));
        assert!(!is_heic(&ftyp(b"mif1", &[b"mif1", b"avif"])));
        assert!(!is_heic(&ftyp(b"isom", &[b"isom", b"mp41"])));
        assert!(!is_heic(b"\xff\xd8\xff\xe0"));
    }

    #[test]
    fn a_missing_libheif_is_an_error_not_a_crash() {
        let e = Heif::open("libheif-that-is-not-here.so.9").err().expect("no such library");
        assert!(e.starts_with("libheif-that-is-not-here.so.9"), "{e}");
    }

    #[test]
    fn the_samples_are_heics() {
        assert!(is_heic(sample::UPRIGHT) && is_heic(sample::TURNED));
    }

    #[test]
    fn a_heic_decodes_upright_and_refuses_a_size_too_big() {
        let Some(h) = sample::heif() else { return };
        let d = h.decode(sample::TURNED, |_, _| Ok(())).unwrap();
        assert_eq!((d.width, d.height, d.alpha, d.data.len()), (64, 96, false, 64 * 96 * 3));
        let e = h.decode(sample::UPRIGHT, |w, h| Err(format!("{w} x {h} is too big"))).err().unwrap();
        assert_eq!(e, "96 x 64 is too big");
        assert!(h.decode(&sample::UPRIGHT[..200], |_, _| Ok(())).is_err(), "cut short");
    }
}
