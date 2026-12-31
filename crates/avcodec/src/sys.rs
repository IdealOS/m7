//! The part of libavcodec and libavutil that's used.
//!
//! Their structures change from one major version to the next, so only the fields at the
//! start of two of them are read, which are the same in every version [`VERSIONS`]
//! names, and everything else is asked for or set through functions.

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

use va::sys::Opened;

/// libavcodec's major versions these declarations are right for, with libavutil's:
/// FFmpeg 6 to 9.
pub const VERSIONS: [(u32, u32); 4] = [(60, 58), (61, 59), (62, 60), (63, 61)];

/// `AVCodec` and `AVCodecContext`, never looked into.
pub type Codec = c_void;
pub type Context = c_void;

/// `AVERROR(EAGAIN)`: it needs more, or something taken from it, first.
pub const AGAIN: c_int = -libc::EAGAIN;
/// `AVERROR_EOF`: every picture is out.
pub const END: c_int = -0x2046_4f45;
/// `AV_LOG_QUIET`: what goes wrong is said here instead.
pub const LOG_QUIET: c_int = -8;

/// The start of `AVPacket`.
#[repr(C)]
pub struct Packet {
    pub buf: *mut c_void,
    pub pts: i64,
    pub dts: i64,
    pub data: *mut u8,
    pub size: c_int,
}

/// The start of `AVFrame`.
#[repr(C)]
pub struct Frame {
    pub data: [*mut u8; 8],
    pub linesize: [c_int; 8],
    pub extended_data: *mut *mut u8,
    pub width: c_int,
    pub height: c_int,
    pub nb_samples: c_int,
    /// `AVPixelFormat`, whose numbers change: ask for its name.
    pub format: c_int,
}

/// The functions used, looked up once.
pub struct Lib {
    pub version: unsafe extern "C" fn() -> c_uint,
    pub find_decoder: unsafe extern "C" fn(*const c_char) -> *const Codec,
    pub alloc_context: unsafe extern "C" fn(*const Codec) -> *mut Context,
    pub free_context: unsafe extern "C" fn(*mut *mut Context),
    pub open: unsafe extern "C" fn(*mut Context, *const Codec, *mut *mut c_void) -> c_int,
    pub send: unsafe extern "C" fn(*mut Context, *const Packet) -> c_int,
    pub receive: unsafe extern "C" fn(*mut Context, *mut Frame) -> c_int,
    pub flush: unsafe extern "C" fn(*mut Context),
    pub alloc_packet: unsafe extern "C" fn() -> *mut Packet,
    pub free_packet: unsafe extern "C" fn(*mut *mut Packet),
    /// Room for this many bytes, and the zeros after them the decoder reads into.
    pub new_packet: unsafe extern "C" fn(*mut Packet, c_int) -> c_int,
    pub unref_packet: unsafe extern "C" fn(*mut Packet),
    pub alloc_frame: unsafe extern "C" fn() -> *mut Frame,
    pub free_frame: unsafe extern "C" fn(*mut *mut Frame),
    pub set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64, c_int) -> c_int,
    pub format_name: unsafe extern "C" fn(c_int) -> *const c_char,
    pub error: unsafe extern "C" fn(c_int, *mut c_char, usize) -> c_int,
}

impl Lib {
    /// libavcodec from the system, opened the first time it's asked for; why not, if the
    /// image was built without it.
    pub fn system() -> Result<&'static Lib, String> {
        static SYSTEM: OnceLock<Result<Lib, String>> = OnceLock::new();
        SYSTEM.get_or_init(Lib::find).as_ref().map_err(Clone::clone)
    }

    fn find() -> Result<Lib, String> {
        let mut why = String::new();
        for (codec, util) in VERSIONS {
            let name = |lib: &str, version: u32| {
                if cfg!(target_os = "macos") {
                    format!("/opt/homebrew/lib/lib{lib}.{version}.dylib")
                } else {
                    format!("lib{lib}.so.{version}")
                }
            };
            match Lib::open(&name("avcodec", codec), &name("avutil", util)) {
                Ok(lib) => {
                    // SAFETY: it takes nothing.
                    let is = unsafe { (lib.version)() } >> 16;
                    return if is == codec {
                        Ok(lib)
                    } else {
                        Err(format!("libavcodec {codec} says it's {is}"))
                    };
                }
                Err(e) => why = e,
            }
        }
        Err(why)
    }

    /// Open both, by soname or path.
    fn open(codec: &str, util: &str) -> Result<Lib, String> {
        let (codec, util) = (Opened::new(codec)?, Opened::new(util)?);
        // SAFETY: each field's type repeats the C signature of the function it's given, in
        // avcodec.h, packet.h, frame.h, opt.h, pixdesc.h, error.h or log.h.
        unsafe {
            let log_level: unsafe extern "C" fn(c_int) = util.symbol("av_log_set_level")?;
            log_level(LOG_QUIET);
            Ok(Lib {
                version: codec.symbol("avcodec_version")?,
                find_decoder: codec.symbol("avcodec_find_decoder_by_name")?,
                alloc_context: codec.symbol("avcodec_alloc_context3")?,
                free_context: codec.symbol("avcodec_free_context")?,
                open: codec.symbol("avcodec_open2")?,
                send: codec.symbol("avcodec_send_packet")?,
                receive: codec.symbol("avcodec_receive_frame")?,
                flush: codec.symbol("avcodec_flush_buffers")?,
                alloc_packet: codec.symbol("av_packet_alloc")?,
                free_packet: codec.symbol("av_packet_free")?,
                new_packet: codec.symbol("av_new_packet")?,
                unref_packet: codec.symbol("av_packet_unref")?,
                alloc_frame: util.symbol("av_frame_alloc")?,
                free_frame: util.symbol("av_frame_free")?,
                set_int: util.symbol("av_opt_set_int")?,
                format_name: util.symbol("av_get_pix_fmt_name")?,
                error: util.symbol("av_strerror")?,
            })
        }
    }

    /// `code` as an error, if it is one, of `doing`.
    pub fn check(&self, code: c_int, doing: &str) -> Result<(), String> {
        if code >= 0 {
            return Ok(());
        }
        let mut text = [0 as c_char; 128];
        // SAFETY: room for as many bytes as it's told; it ends them with a zero.
        let why = unsafe {
            (self.error)(code, text.as_mut_ptr(), text.len());
            va::sys::text(text.as_ptr())
        };
        Err(format!("{doing}: {why}"))
    }
}
