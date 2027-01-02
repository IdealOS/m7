//! Just enough of V4L2 to drive a memory-to-memory device (the Pi's ISP, H.264
//! encoder and H.264 decoder in `bcm2835-codec`), with plain ioctls through libc.
//!
//! Callers speak of a device's two queues as [`BUF_TYPE_VIDEO_OUTPUT`] (the frames it
//! reads) and [`BUF_TYPE_VIDEO_CAPTURE`] (what it writes), with one plane per frame.
//! A [`Device`] maps them to the API its node speaks: the Raspberry Pi kernel's
//! `bcm2835-codec` has been multi-planar only since 6.1 (`V4L2_CAP_VIDEO_M2M_MPLANE`),
//! older ones single-planar. The formats used here (XRGB, YU12, NV12, H.264) are one
//! contiguous plane either way, so a frame is still one dma-buf.
//!
//! Structure layouts are the 64-bit ones (aarch64 and x86_64 agree); the tests check
//! every size, offset and ioctl number against values taken from `<linux/videodev2.h>`.

use std::fs::{File, OpenOptions};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;

// --- Constants ---------------------------------------------------------------------

pub const BUF_TYPE_VIDEO_CAPTURE: u32 = 1;
pub const BUF_TYPE_VIDEO_OUTPUT: u32 = 2;
const BUF_TYPE_VIDEO_CAPTURE_MPLANE: u32 = 9;
const BUF_TYPE_VIDEO_OUTPUT_MPLANE: u32 = 10;

pub const MEMORY_MMAP: u32 = 1;
pub const MEMORY_DMABUF: u32 = 4;

pub const CAP_VIDEO_M2M_MPLANE: u32 = 0x4000;
pub const CAP_VIDEO_M2M: u32 = 0x8000;
pub const CAP_STREAMING: u32 = 0x0400_0000;
pub const CAP_DEVICE_CAPS: u32 = 0x8000_0000;

pub const BUF_FLAG_KEYFRAME: u32 = 0x0008;
pub const BUF_FLAG_ERROR: u32 = 0x0040;
/// The last buffer a decoder fills after a stop command (`V4L2_BUF_FLAG_LAST`).
pub const BUF_FLAG_LAST: u32 = 0x0010_0000;
/// The buffer goes with a media request (`V4L2_BUF_FLAG_REQUEST_FD`).
const BUF_FLAG_REQUEST_FD: u32 = 0x0080_0000;

/// Events a decoder raises: the end of the stream after a stop, and a new coded
/// size or format, which the CAPTURE queue then has to be set up for.
pub const EVENT_EOS: u32 = 2;
pub const EVENT_SOURCE_CHANGE: u32 = 5;
/// In a source change's `changes`: the resolution changed.
pub const SRC_CH_RESOLUTION: u32 = 1;

/// The selection target for the part of a decoded frame that holds the picture
/// (the rest is padding to whole macroblocks).
pub const SEL_TGT_COMPOSE: u32 = 0x0100;
/// The selection target for the part of an encoder's input frame to code
/// (`V4L2_SEL_TGT_CROP`).
pub const SEL_TGT_CROP: u32 = 0;

pub const DEC_CMD_START: u32 = 0;
pub const DEC_CMD_STOP: u32 = 1;

pub const FIELD_NONE: u32 = 1;
pub const COLORSPACE_REC709: u32 = 3;
pub const COLORSPACE_JPEG: u32 = 7;
pub const COLORSPACE_SRGB: u32 = 8;

/// A fourcc code from its four characters, as `v4l2_fourcc` makes them.
pub const fn fourcc(code: &[u8; 4]) -> u32 {
    (code[0] as u32) | (code[1] as u32) << 8 | (code[2] as u32) << 16 | (code[3] as u32) << 24
}

pub const PIX_FMT_H264: u32 = fourcc(b"H264");
pub const PIX_FMT_YUV420: u32 = fourcc(b"YU12");
pub const PIX_FMT_NV12: u32 = fourcc(b"NV12");
/// R, G, B, A bytes in memory, by V4L2's naming (`V4L2_PIX_FMT_RGBA32`).
pub const PIX_FMT_RGBA32: u32 = fourcc(b"AB24");

/// The formats `bcm2835-codec` reads a scanout buffer (DRM's XRGB8888: B, G, R, X
/// bytes in memory) as, best first. Only `AB24`: the firmware reads the bytes of what
/// V4L2 calls RGBA as B, G, R, A, and those of `BGR4` ("BGRA/X", which by V4L2's
/// naming would be right) as R, G, B, X, swapping red and blue. Checked on a Pi 4
/// with the 6.12 kernel against the scanout buffer's own pixels.
pub const SCANOUT_FORMATS: [u32; 1] = [PIX_FMT_RGBA32];

/// B, G, R, X bytes in memory (`V4L2_PIX_FMT_XBGR32`): DRM's XRGB8888.
pub const PIX_FMT_XBGR32: u32 = fourcc(b"XR24");
/// R, G, B, X bytes in memory (`V4L2_PIX_FMT_RGBX32`).
pub const PIX_FMT_RGBX32: u32 = fourcc(b"XB24");

pub fn fourcc_name(code: u32) -> String {
    code.to_le_bytes().iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '?' }).collect()
}

const CID_CODEC_BASE: u32 = 0x0099_0900;
pub const CID_BITRATE_MODE: u32 = CID_CODEC_BASE + 206;
pub const CID_BITRATE: u32 = CID_CODEC_BASE + 207;
pub const CID_REPEAT_SEQ_HEADER: u32 = CID_CODEC_BASE + 226;
pub const CID_FORCE_KEY_FRAME: u32 = CID_CODEC_BASE + 229;
pub const CID_H264_I_PERIOD: u32 = CID_CODEC_BASE + 358;
pub const CID_H264_LEVEL: u32 = CID_CODEC_BASE + 359;
pub const CID_H264_PROFILE: u32 = CID_CODEC_BASE + 363;
/// How many CAPTURE buffers a decoder needs at least (its reference frames).
pub const CID_MIN_BUFFERS_FOR_CAPTURE: u32 = 0x0098_0900 + 39;

pub const BITRATE_MODE_VBR: i32 = 0;
pub const H264_PROFILE_MAIN: i32 = 2;
pub const H264_PROFILE_HIGH: i32 = 4;
pub const H264_LEVEL_4_2: i32 = 13;

// --- Structures --------------------------------------------------------------------

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Capability {
    pub driver: [u8; 16],
    pub card: [u8; 32],
    pub bus_info: [u8; 32],
    pub version: u32,
    pub capabilities: u32,
    pub device_caps: u32,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct FmtDesc {
    pub index: u32,
    pub type_: u32,
    pub flags: u32,
    pub description: [u8; 32],
    pub pixelformat: u32,
    pub mbus_code: u32,
    pub reserved: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PixFormat {
    pub width: u32,
    pub height: u32,
    pub pixelformat: u32,
    pub field: u32,
    pub bytesperline: u32,
    pub sizeimage: u32,
    pub colorspace: u32,
    pub priv_: u32,
    pub flags: u32,
    pub ycbcr_enc: u32,
    pub quantization: u32,
    pub xfer_func: u32,
}

/// `v4l2_plane_pix_format`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PlanePixFormat {
    pub sizeimage: u32,
    pub bytesperline: u32,
    pub reserved: [u16; 6],
}

/// `v4l2_pix_format_mplane`. Packed in C, but every field already sits at its
/// natural alignment, so `repr(C)` gives the same layout (the tests check).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct PixFormatMplane {
    pub width: u32,
    pub height: u32,
    pub pixelformat: u32,
    pub field: u32,
    pub colorspace: u32,
    pub plane_fmt: [PlanePixFormat; 8],
    pub num_planes: u8,
    pub flags: u8,
    pub ycbcr_enc: u8,
    pub quantization: u8,
    pub xfer_func: u8,
    pub reserved: [u8; 7],
}

impl PixFormatMplane {
    fn from_single(p: PixFormat) -> PixFormatMplane {
        let mut plane_fmt = [PlanePixFormat::default(); 8];
        plane_fmt[0] =
            PlanePixFormat { sizeimage: p.sizeimage, bytesperline: p.bytesperline, reserved: [0; 6] };
        PixFormatMplane {
            width: p.width,
            height: p.height,
            pixelformat: p.pixelformat,
            field: p.field,
            colorspace: p.colorspace,
            plane_fmt,
            num_planes: 1,
            flags: p.flags as u8,
            ycbcr_enc: p.ycbcr_enc as u8,
            quantization: p.quantization as u8,
            xfer_func: p.xfer_func as u8,
            reserved: [0; 7],
        }
    }

    fn to_single(self) -> PixFormat {
        PixFormat {
            width: self.width,
            height: self.height,
            pixelformat: self.pixelformat,
            field: self.field,
            bytesperline: self.plane_fmt[0].bytesperline,
            sizeimage: self.plane_fmt[0].sizeimage,
            colorspace: self.colorspace,
            priv_: 0,
            flags: self.flags as u32,
            ycbcr_enc: self.ycbcr_enc as u32,
            quantization: self.quantization as u32,
            xfer_func: self.xfer_func as u32,
        }
    }
}

/// The `fmt` union of `v4l2_format`: 200 bytes, 8-aligned (some members hold pointers).
#[repr(C)]
#[derive(Clone, Copy)]
pub union FormatUnion {
    pub pix: PixFormat,
    pub pix_mp: PixFormatMplane,
    _raw: [u64; 25],
}

/// `v4l2_format`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Format {
    pub type_: u32,
    pub fmt: FormatUnion,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RequestBuffers {
    pub count: u32,
    pub type_: u32,
    pub memory: u32,
    pub capabilities: u32,
    pub flags: u8,
    pub reserved: [u8; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Timeval {
    pub tv_sec: i64,
    pub tv_usec: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Timecode {
    pub type_: u32,
    pub flags: u32,
    pub frames: u8,
    pub seconds: u8,
    pub minutes: u8,
    pub hours: u8,
    pub userbits: [u8; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Buffer {
    pub index: u32,
    pub type_: u32,
    pub bytesused: u32,
    pub flags: u32,
    pub field: u32,
    _pad: u32,
    pub timestamp: Timeval,
    pub timecode: Timecode,
    pub sequence: u32,
    pub memory: u32,
    /// The `m` union: `offset` for MMAP (low 32 bits), `fd` for DMABUF (low 32 bits);
    /// in the multi-planar API, a pointer to the planes.
    pub m: u64,
    /// Bytes; in the multi-planar API, how many planes `m` points to.
    pub length: u32,
    pub reserved2: u32,
    pub request_fd: i32,
    _pad2: u32,
}

/// `v4l2_plane`: one plane of a multi-planar buffer.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Plane {
    pub bytesused: u32,
    pub length: u32,
    /// `mem_offset` for MMAP, `fd` for DMABUF (low 32 bits).
    pub m: u64,
    pub data_offset: u32,
    pub reserved: [u32; 11],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ExportBuffer {
    pub type_: u32,
    pub index: u32,
    pub plane: u32,
    pub flags: u32,
    pub fd: i32,
    pub reserved: [u32; 11],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Fract {
    pub numerator: u32,
    pub denominator: u32,
}

/// `v4l2_streamparm` with the `output` member of its union (an encoder's frame rate).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct StreamParm {
    pub type_: u32,
    pub capability: u32,
    pub outputmode: u32,
    pub timeperframe: Fract,
    pub extendedmode: u32,
    pub writebuffers: u32,
    pub reserved: [u32; 4],
    _rest: [u8; 200 - 40],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Control {
    pub id: u32,
    pub value: i32,
}

/// `v4l2_ext_control`, one that points to its value.
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct ExtControl {
    pub id: u32,
    pub size: u32,
    pub reserved: u32,
    pub ptr: u64,
}

/// `v4l2_ext_controls`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct ExtControls {
    /// `CTRL_WHICH_CUR_VAL` or `CTRL_WHICH_REQUEST_VAL`.
    pub which: u32,
    pub count: u32,
    pub error_idx: u32,
    pub request_fd: i32,
    pub reserved: u32,
    pub controls: u64,
}

const CTRL_WHICH_CUR_VAL: u32 = 0;
const CTRL_WHICH_REQUEST_VAL: u32 = 0x0f01_0000;

/// `media_device_info`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MediaDeviceInfo {
    pub driver: [u8; 16],
    pub model: [u8; 32],
    pub serial: [u8; 40],
    pub bus_info: [u8; 32],
    pub media_version: u32,
    pub hw_revision: u32,
    pub driver_version: u32,
    pub reserved: [u32; 31],
}

/// `v4l2_event_subscription`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct EventSubscription {
    pub type_: u32,
    pub id: u32,
    pub flags: u32,
    pub reserved: [u32; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Timespec {
    pub tv_sec: i64,
    pub tv_nsec: i64,
}

/// `v4l2_event`. Its `u` union holds an `__s64` in one member, so it is 8-aligned;
/// a source change puts its `changes` bitmask in the first four bytes.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Event {
    pub type_: u32,
    _pad: u32,
    pub u: [u64; 8],
    pub pending: u32,
    pub sequence: u32,
    pub timestamp: Timespec,
    pub id: u32,
    pub reserved: [u32; 8],
    _pad2: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

/// `v4l2_selection`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Selection {
    pub type_: u32,
    pub target: u32,
    pub flags: u32,
    pub r: Rect,
    pub reserved: [u32; 9],
}

/// `v4l2_decoder_cmd`, with its union as raw words (stop and start take no
/// arguments the decoders here use).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct DecoderCmd {
    pub cmd: u32,
    pub flags: u32,
    pub raw: [u32; 16],
}

/// What [`Device::dequeue_event`] took off the event queue.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DeviceEvent {
    /// The coded stream's size or format changed (`changes` from the event).
    SourceChange {
        changes: u32,
    },
    Eos,
    Other(u32),
}

macro_rules! zeroed {
    ($t:ty) => {
        // SAFETY: plain C structs of integers and byte arrays: all zeroes is valid.
        unsafe { std::mem::zeroed::<$t>() }
    };
}

// --- ioctl numbers -----------------------------------------------------------------

const IOC_WRITE: u64 = 1;
const IOC_READ: u64 = 2;

/// `_IOC(dir, 'V', nr, size)`.
const fn ioc(dir: u64, nr: u64, size: usize) -> u64 {
    dir << 30 | (size as u64) << 16 | (b'V' as u64) << 8 | nr
}
/// `_IOC(dir, '|', nr, size)`: a media device's.
const fn media_ioc(dir: u64, nr: u64, size: usize) -> u64 {
    dir << 30 | (size as u64) << 16 | (b'|' as u64) << 8 | nr
}
const fn ior<T>(nr: u64) -> u64 {
    ioc(IOC_READ, nr, size_of::<T>())
}
const fn iow<T>(nr: u64) -> u64 {
    ioc(IOC_WRITE, nr, size_of::<T>())
}
const fn iowr<T>(nr: u64) -> u64 {
    ioc(IOC_READ | IOC_WRITE, nr, size_of::<T>())
}

pub const VIDIOC_QUERYCAP: u64 = ior::<Capability>(0);
pub const VIDIOC_ENUM_FMT: u64 = iowr::<FmtDesc>(2);
pub const VIDIOC_G_FMT: u64 = iowr::<Format>(4);
pub const VIDIOC_S_FMT: u64 = iowr::<Format>(5);
pub const VIDIOC_REQBUFS: u64 = iowr::<RequestBuffers>(8);
pub const VIDIOC_QUERYBUF: u64 = iowr::<Buffer>(9);
pub const VIDIOC_QBUF: u64 = iowr::<Buffer>(15);
pub const VIDIOC_EXPBUF: u64 = iowr::<ExportBuffer>(16);
pub const VIDIOC_DQBUF: u64 = iowr::<Buffer>(17);
pub const VIDIOC_STREAMON: u64 = iow::<i32>(18);
pub const VIDIOC_STREAMOFF: u64 = iow::<i32>(19);
pub const VIDIOC_S_PARM: u64 = iowr::<StreamParm>(22);
pub const VIDIOC_G_CTRL: u64 = iowr::<Control>(27);
pub const VIDIOC_S_CTRL: u64 = iowr::<Control>(28);
pub const VIDIOC_S_EXT_CTRLS: u64 = iowr::<ExtControls>(72);
pub const VIDIOC_DQEVENT: u64 = ior::<Event>(89);
pub const VIDIOC_SUBSCRIBE_EVENT: u64 = iow::<EventSubscription>(90);
pub const VIDIOC_G_SELECTION: u64 = iowr::<Selection>(94);
pub const VIDIOC_S_SELECTION: u64 = iowr::<Selection>(95);
pub const VIDIOC_DECODER_CMD: u64 = iowr::<DecoderCmd>(96);
pub const MEDIA_IOC_DEVICE_INFO: u64 = media_ioc(IOC_READ | IOC_WRITE, 0, size_of::<MediaDeviceInfo>());
pub const MEDIA_IOC_REQUEST_ALLOC: u64 = media_ioc(IOC_READ, 5, size_of::<i32>());
pub const MEDIA_REQUEST_IOC_QUEUE: u64 = media_ioc(0, 0x80, 0);
pub const MEDIA_REQUEST_IOC_REINIT: u64 = media_ioc(0, 0x81, 0);

// --- Device ------------------------------------------------------------------------

fn c_str(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn raw_ioctl<T>(fd: RawFd, request: u64, arg: &mut T) -> std::io::Result<()> {
    loop {
        // SAFETY: `request` encodes `size_of::<T>()`, and `arg` is a live `T`.
        let r = unsafe { libc::ioctl(fd, request as _, arg as *mut T) };
        if r >= 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// The bytes of a control's value: one of the kernel's structures, or an array of them.
#[derive(Clone, Copy)]
pub struct ControlValue<'a> {
    id: u32,
    ptr: *const u8,
    size: usize,
    value: std::marker::PhantomData<&'a ()>,
}

impl<'a> ControlValue<'a> {
    /// `value` as control `id`'s. The kernel checks that the size is what `id` takes.
    pub fn new<T: Copy>(id: u32, value: &'a [T]) -> ControlValue<'a> {
        ControlValue { id, ptr: value.as_ptr().cast(), size: size_of_val(value), value: Default::default() }
    }
}

/// A media device: what allocates requests for a decoder that has to be told about
/// each frame (its controls and its data travel together, in a request).
pub struct Media {
    file: File,
    path: String,
}

/// A request: controls set in it and the buffer queued with it take effect together,
/// once it's queued itself.
///
/// Keep it until the decoder has stopped, and use it again with [`Request::reinit`].
/// Dropping one that's still in the decoder can hang the whole machine: the Pi's driver
/// then frees it in its interrupt handler, which waits for a mutex that a thread setting
/// the next picture's controls may hold (`phase2_done`, `media_request_manual_complete`,
/// `v4l2_ctrl_request_unbind`; seen in 6.18.65).
pub struct Request(OwnedFd);

impl Media {
    /// The first media device whose model is `model`.
    pub fn find(model: &str) -> Result<Media, String> {
        let names = std::fs::read_dir("/dev")
            .into_iter()
            .flatten()
            .filter_map(|e| e.ok()?.file_name().into_string().ok());
        let mut paths: Vec<String> =
            names.filter(|n| n.starts_with("media")).map(|n| format!("/dev/{n}")).collect();
        paths.sort();
        for path in paths {
            let open = OpenOptions::new().read(true).write(true).custom_flags(libc::O_CLOEXEC).open(&path);
            let Ok(file) = open else { continue };
            let mut info = zeroed!(MediaDeviceInfo);
            let known = raw_ioctl(file.as_raw_fd(), MEDIA_IOC_DEVICE_INFO, &mut info).is_ok();
            if known && c_str(&info.model) == model {
                return Ok(Media { file, path });
            }
        }
        Err(format!("no media device named {model}"))
    }

    pub fn request(&self) -> Result<Request, String> {
        let mut fd = -1i32;
        raw_ioctl(self.file.as_raw_fd(), MEDIA_IOC_REQUEST_ALLOC, &mut fd)
            .map_err(|e| format!("{}: MEDIA_IOC_REQUEST_ALLOC: {e}", self.path))?;
        // SAFETY: the kernel just created this fd for us.
        Ok(Request(unsafe { OwnedFd::from_raw_fd(fd) }))
    }
}

impl Request {
    /// Hand it to the decoder.
    pub fn queue(&self) -> Result<(), String> {
        self.ioctl(MEDIA_REQUEST_IOC_QUEUE).map_err(|e| format!("MEDIA_REQUEST_IOC_QUEUE: {e}"))
    }

    /// Empty it, to use again. Returns false while the decoder still has it.
    pub fn reinit(&self) -> Result<bool, String> {
        match self.ioctl(MEDIA_REQUEST_IOC_REINIT) {
            Ok(()) => Ok(true),
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) => Ok(false),
            Err(e) => Err(format!("MEDIA_REQUEST_IOC_REINIT: {e}")),
        }
    }

    fn ioctl(&self, request: u64) -> std::io::Result<()> {
        // SAFETY: these ioctls take no argument.
        let r = unsafe { libc::ioctl(self.0.as_raw_fd(), request as _) };
        if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }
}

/// An open V4L2 device node, non-blocking.
pub struct Device {
    file: File,
    pub path: String,
    pub driver: String,
    pub card: String,
    /// The node's own capabilities (`device_caps` where the driver reports them).
    pub caps: u32,
    /// It speaks the multi-planar API.
    pub mplane: bool,
}

/// A buffer taken back from a queue with [`Device::dqbuf`].
#[derive(Clone, Copy, Debug)]
pub struct Dequeued {
    pub index: u32,
    pub bytesused: u32,
    pub flags: u32,
    /// The timestamp it was queued with (M2M devices copy it from input to output).
    pub stamp: u64,
}

/// A buffer of the device's own memory, mapped into this process.
pub struct Mapped {
    ptr: *mut libc::c_void,
    pub len: usize,
}

// SAFETY: the mapping is the process's, not a thread's, and only `Mapped` has the pointer.
unsafe impl Send for Mapped {}

impl Mapped {
    pub fn bytes(&self, n: usize) -> &[u8] {
        // SAFETY: `ptr` maps `len` readable bytes for as long as `self` lives.
        unsafe { std::slice::from_raw_parts(self.ptr as *const u8, n.min(self.len)) }
    }

    /// The whole buffer, to write into (a decoder's coded input, say). Only while the
    /// buffer isn't queued: the device owns it then.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: `ptr` maps `len` writable bytes (PROT_WRITE) for as long as `self`
        // lives, and `&mut self` keeps this the only slice of it.
        unsafe { std::slice::from_raw_parts_mut(self.ptr as *mut u8, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: unmapping exactly what mmap returned.
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

/// A stamp as a `timeval`, so it survives the trip through the device unchanged.
fn stamp_to_timeval(stamp: u64) -> Timeval {
    Timeval { tv_sec: (stamp / 1_000_000) as i64, tv_usec: (stamp % 1_000_000) as i64 }
}

fn timeval_to_stamp(t: Timeval) -> u64 {
    t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64
}

impl Device {
    pub fn open(path: &str) -> Result<Device, String> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(path)
            .map_err(|e| format!("{path}: {e}"))?;
        let mut cap = zeroed!(Capability);
        let mut dev = Device {
            file,
            path: path.into(),
            driver: String::new(),
            card: String::new(),
            caps: 0,
            mplane: false,
        };
        dev.ioctl(VIDIOC_QUERYCAP, &mut cap, "VIDIOC_QUERYCAP")?;
        dev.driver = c_str(&cap.driver);
        dev.card = c_str(&cap.card);
        dev.caps = if cap.capabilities & CAP_DEVICE_CAPS != 0 { cap.device_caps } else { cap.capabilities };
        dev.mplane = dev.caps & CAP_VIDEO_M2M_MPLANE != 0 && dev.caps & CAP_VIDEO_M2M == 0;
        Ok(dev)
    }

    fn raw_ioctl<T>(&self, request: u64, arg: &mut T) -> std::io::Result<()> {
        raw_ioctl(self.file.as_raw_fd(), request, arg)
    }

    fn ioctl<T>(&self, request: u64, arg: &mut T, name: &str) -> Result<(), String> {
        self.raw_ioctl(request, arg).map_err(|e| format!("{}: {name}: {e}", self.path))
    }

    /// The buffer type this node uses for a queue (`BUF_TYPE_VIDEO_OUTPUT` or
    /// `BUF_TYPE_VIDEO_CAPTURE`).
    fn queue_type(&self, type_: u32) -> u32 {
        match (self.mplane, type_) {
            (true, BUF_TYPE_VIDEO_CAPTURE) => BUF_TYPE_VIDEO_CAPTURE_MPLANE,
            (true, BUF_TYPE_VIDEO_OUTPUT) => BUF_TYPE_VIDEO_OUTPUT_MPLANE,
            _ => type_,
        }
    }

    /// A buffer ioctl (QUERYBUF, QBUF, DQBUF) with `b` in the single-planar form:
    /// on a multi-planar node, its `bytesused`, `length` and `m` go through a
    /// one-plane array and come back the same way.
    fn buffer_ioctl(&self, request: u64, b: &mut Buffer) -> std::io::Result<()> {
        let type_ = b.type_;
        b.type_ = self.queue_type(type_);
        if !self.mplane {
            let r = self.raw_ioctl(request, b);
            b.type_ = type_;
            return r;
        }
        let mut plane = Plane { bytesused: b.bytesused, length: b.length, m: b.m, ..Default::default() };
        let mut mb = Buffer { m: &raw mut plane as u64, length: 1, ..*b };
        let r = self.raw_ioctl(request, &mut mb);
        *b = Buffer { type_, bytesused: plane.bytesused, length: plane.length, m: plane.m, ..mb };
        r
    }

    fn buffer(&self, request: u64, b: &mut Buffer, name: &str) -> Result<(), String> {
        self.buffer_ioctl(request, b).map_err(|e| format!("{}: {name}: {e}", self.path))
    }

    pub fn raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    /// The node is a memory-to-memory device with streaming I/O.
    pub fn is_m2m(&self) -> bool {
        self.caps & (CAP_VIDEO_M2M | CAP_VIDEO_M2M_MPLANE) != 0 && self.caps & CAP_STREAMING != 0
    }

    /// The pixel formats a queue takes, with the driver's description of each.
    pub fn formats(&self, type_: u32) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        for index in 0..64 {
            let mut d = zeroed!(FmtDesc);
            d.index = index;
            d.type_ = self.queue_type(type_);
            if self.ioctl(VIDIOC_ENUM_FMT, &mut d, "VIDIOC_ENUM_FMT").is_err() {
                break;
            }
            out.push((d.pixelformat, c_str(&d.description)));
        }
        out
    }

    /// Set a queue's format. The driver may change any field, so check what comes back.
    pub fn set_format(&self, type_: u32, want: PixFormat) -> Result<PixFormat, String> {
        let mut f = zeroed!(Format);
        f.type_ = self.queue_type(type_);
        if self.mplane {
            f.fmt.pix_mp = PixFormatMplane::from_single(want);
        } else {
            f.fmt.pix = want;
        }
        self.ioctl(VIDIOC_S_FMT, &mut f, "VIDIOC_S_FMT")?;
        if !self.mplane {
            // SAFETY: the driver filled in the member for this buffer type.
            return Ok(unsafe { f.fmt.pix });
        }
        // SAFETY: as above.
        let mp = unsafe { f.fmt.pix_mp };
        if mp.num_planes != 1 {
            return Err(format!(
                "{}: {} in {} planes; only one-plane formats are handled",
                self.path,
                fourcc_name(mp.pixelformat),
                mp.num_planes
            ));
        }
        Ok(mp.to_single())
    }

    /// A queue's current format (a decoder's CAPTURE side after a source change).
    pub fn get_format(&self, type_: u32) -> Result<PixFormat, String> {
        let mut f = zeroed!(Format);
        f.type_ = self.queue_type(type_);
        self.ioctl(VIDIOC_G_FMT, &mut f, "VIDIOC_G_FMT")?;
        if !self.mplane {
            // SAFETY: the driver filled in the member for this buffer type.
            return Ok(unsafe { f.fmt.pix });
        }
        // SAFETY: as above.
        let mp = unsafe { f.fmt.pix_mp };
        if mp.num_planes != 1 {
            return Err(format!(
                "{}: {} in {} planes; only one-plane formats are handled",
                self.path,
                fourcc_name(mp.pixelformat),
                mp.num_planes
            ));
        }
        Ok(mp.to_single())
    }

    /// A selection rectangle of a queue, e.g. [`SEL_TGT_COMPOSE`] on a decoder's
    /// CAPTURE queue for the visible picture. The selection API takes the
    /// single-planar buffer types on either kind of node.
    pub fn selection(&self, type_: u32, target: u32) -> Result<Rect, String> {
        let mut s = Selection { type_, target, ..Default::default() };
        self.ioctl(VIDIOC_G_SELECTION, &mut s, "VIDIOC_G_SELECTION")?;
        Ok(s.r)
    }

    /// Set a selection rectangle, e.g. [`SEL_TGT_CROP`] on an encoder's OUTPUT queue for
    /// the picture inside padded frames. Returns the one the driver took.
    pub fn set_selection(&self, type_: u32, target: u32, r: Rect) -> Result<Rect, String> {
        let mut s = Selection { type_, target, r, ..Default::default() };
        self.ioctl(VIDIOC_S_SELECTION, &mut s, "VIDIOC_S_SELECTION")?;
        Ok(s.r)
    }

    pub fn get_ctrl(&self, id: u32) -> Result<i32, String> {
        let mut c = Control { id, value: 0 };
        self.ioctl(VIDIOC_G_CTRL, &mut c, &format!("VIDIOC_G_CTRL {id:#x}"))?;
        Ok(c.value)
    }

    /// Have events of `type_` ([`EVENT_SOURCE_CHANGE`], [`EVENT_EOS`]) queued for
    /// [`Device::dequeue_event`]; `poll()` reports them as `POLLPRI`.
    pub fn subscribe_event(&self, type_: u32) -> Result<(), String> {
        let mut s = EventSubscription { type_, ..Default::default() };
        self.ioctl(VIDIOC_SUBSCRIBE_EVENT, &mut s, &format!("VIDIOC_SUBSCRIBE_EVENT {type_}"))
    }

    /// The next queued event, or `None` if there is none.
    pub fn dequeue_event(&self) -> Result<Option<DeviceEvent>, String> {
        let mut e = zeroed!(Event);
        match self.raw_ioctl(VIDIOC_DQEVENT, &mut e) {
            Ok(()) => Ok(Some(match e.type_ {
                EVENT_SOURCE_CHANGE => DeviceEvent::SourceChange { changes: e.u[0] as u32 },
                EVENT_EOS => DeviceEvent::Eos,
                other => DeviceEvent::Other(other),
            })),
            // No event waiting is ENOENT, not EAGAIN.
            Err(err) if err.raw_os_error() == Some(libc::ENOENT) => Ok(None),
            Err(err) => Err(format!("{}: VIDIOC_DQEVENT: {err}", self.path)),
        }
    }

    /// A decoder command such as [`DEC_CMD_STOP`]: finish the frames already queued,
    /// then mark the last CAPTURE buffer with [`BUF_FLAG_LAST`].
    pub fn decoder_cmd(&self, cmd: u32) -> Result<(), String> {
        let mut c = DecoderCmd { cmd, ..Default::default() };
        self.ioctl(VIDIOC_DECODER_CMD, &mut c, &format!("VIDIOC_DECODER_CMD {cmd}"))
    }

    pub fn set_ctrl(&self, id: u32, value: i32) -> Result<(), String> {
        let mut c = Control { id, value };
        self.ioctl(VIDIOC_S_CTRL, &mut c, &format!("VIDIOC_S_CTRL {id:#x}"))
    }

    /// Set structured controls, all or none: at once, or in `request`.
    pub fn set_controls(&self, values: &[ControlValue], request: Option<&Request>) -> Result<(), String> {
        let mut list: Vec<ExtControl> = values
            .iter()
            .map(|v| ExtControl { id: v.id, size: v.size as u32, reserved: 0, ptr: v.ptr as u64 })
            .collect();
        let mut c = ExtControls {
            which: if request.is_some() { CTRL_WHICH_REQUEST_VAL } else { CTRL_WHICH_CUR_VAL },
            count: list.len() as u32,
            request_fd: request.map_or(0, |r| r.0.as_raw_fd()),
            controls: list.as_mut_ptr() as u64,
            ..Default::default()
        };
        self.raw_ioctl(VIDIOC_S_EXT_CTRLS, &mut c).map_err(|e| {
            // Which one, if the kernel got as far as looking at them.
            let which =
                values.get(c.error_idx as usize).map_or(String::new(), |v| format!(" (control {:#x})", v.id));
            format!("{}: VIDIOC_S_EXT_CTRLS{which}: {e}", self.path)
        })
    }

    /// The frame rate an encoder's rate control assumes (on its OUTPUT queue).
    pub fn set_frame_rate(&self, fps: u32) -> Result<(), String> {
        let mut p = zeroed!(StreamParm);
        p.type_ = self.queue_type(BUF_TYPE_VIDEO_OUTPUT);
        p.timeperframe = Fract { numerator: 1, denominator: fps };
        self.ioctl(VIDIOC_S_PARM, &mut p, "VIDIOC_S_PARM")
    }

    /// Ask for `count` buffers; returns how many the driver gave.
    pub fn request_buffers(&self, type_: u32, memory: u32, count: u32) -> Result<u32, String> {
        let mut r = RequestBuffers { count, type_: self.queue_type(type_), memory, ..Default::default() };
        self.ioctl(VIDIOC_REQBUFS, &mut r, "VIDIOC_REQBUFS")?;
        Ok(r.count)
    }

    /// Map an MMAP buffer of this device.
    pub fn map(&self, type_: u32, index: u32) -> Result<Mapped, String> {
        let mut b = Buffer { index, type_, memory: MEMORY_MMAP, ..Default::default() };
        self.buffer(VIDIOC_QUERYBUF, &mut b, "VIDIOC_QUERYBUF")?;
        let len = b.length as usize;
        // SAFETY: mapping a buffer the driver just described, at its offset.
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                self.file.as_raw_fd(),
                (b.m & 0xffff_ffff) as libc::off_t,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("{}: mmap buffer {index}: {}", self.path, std::io::Error::last_os_error()));
        }
        Ok(Mapped { ptr, len })
    }

    /// The length in bytes of an MMAP buffer.
    pub fn buffer_length(&self, type_: u32, index: u32) -> Result<u32, String> {
        let mut b = Buffer { index, type_, memory: MEMORY_MMAP, ..Default::default() };
        self.buffer(VIDIOC_QUERYBUF, &mut b, "VIDIOC_QUERYBUF")?;
        Ok(b.length)
    }

    /// Export an MMAP buffer as a dma-buf, for another device to read.
    pub fn export(&self, type_: u32, index: u32) -> Result<OwnedFd, String> {
        let mut e = ExportBuffer {
            type_: self.queue_type(type_),
            index,
            flags: (libc::O_CLOEXEC | libc::O_RDWR) as u32,
            ..Default::default()
        };
        self.ioctl(VIDIOC_EXPBUF, &mut e, "VIDIOC_EXPBUF")?;
        // SAFETY: the driver just created this fd for us.
        Ok(unsafe { OwnedFd::from_raw_fd(e.fd) })
    }

    /// Queue an MMAP buffer (empty for capture; `bytesused` of data for output).
    pub fn queue_mmap(&self, type_: u32, index: u32, bytesused: u32, stamp: u64) -> Result<(), String> {
        let mut b = Buffer {
            index,
            type_,
            memory: MEMORY_MMAP,
            bytesused,
            field: FIELD_NONE,
            timestamp: stamp_to_timeval(stamp),
            ..Default::default()
        };
        self.buffer(VIDIOC_QBUF, &mut b, "VIDIOC_QBUF")
    }

    /// Queue an MMAP buffer of data as part of `request`.
    pub fn queue_in_request(
        &self,
        type_: u32,
        index: u32,
        bytesused: u32,
        stamp: u64,
        request: &Request,
    ) -> Result<(), String> {
        let mut b = Buffer {
            index,
            type_,
            memory: MEMORY_MMAP,
            bytesused,
            flags: BUF_FLAG_REQUEST_FD,
            field: FIELD_NONE,
            timestamp: stamp_to_timeval(stamp),
            request_fd: request.0.as_raw_fd(),
            ..Default::default()
        };
        self.buffer(VIDIOC_QBUF, &mut b, "VIDIOC_QBUF")
    }

    /// Queue a dma-buf of `length` bytes holding `bytesused` bytes of a frame.
    pub fn queue_dmabuf(
        &self,
        type_: u32,
        index: u32,
        fd: RawFd,
        bytesused: u32,
        length: u32,
        stamp: u64,
    ) -> Result<(), String> {
        let mut b = Buffer {
            index,
            type_,
            memory: MEMORY_DMABUF,
            bytesused,
            length,
            field: FIELD_NONE,
            m: fd as u32 as u64,
            timestamp: stamp_to_timeval(stamp),
            ..Default::default()
        };
        self.buffer(VIDIOC_QBUF, &mut b, "VIDIOC_QBUF")
    }

    /// Take back a finished buffer, or `None` if none is ready.
    pub fn dequeue(&self, type_: u32, memory: u32) -> Result<Option<Dequeued>, String> {
        let mut b = Buffer { type_, memory, ..Default::default() };
        match self.buffer_ioctl(VIDIOC_DQBUF, &mut b) {
            Ok(()) => Ok(Some(Dequeued {
                index: b.index,
                bytesused: b.bytesused,
                flags: b.flags,
                stamp: timeval_to_stamp(b.timestamp),
            })),
            Err(e) if e.raw_os_error() == Some(libc::EAGAIN) => Ok(None),
            Err(e) => Err(format!("{}: VIDIOC_DQBUF: {e}", self.path)),
        }
    }

    pub fn stream_on(&self, type_: u32) -> Result<(), String> {
        let mut t = self.queue_type(type_) as i32;
        self.ioctl(VIDIOC_STREAMON, &mut t, "VIDIOC_STREAMON")
    }

    pub fn stream_off(&self, type_: u32) -> Result<(), String> {
        let mut t = self.queue_type(type_) as i32;
        self.ioctl(VIDIOC_STREAMOFF, &mut t, "VIDIOC_STREAMOFF")
    }
}

/// Every `/dev/videoN` that opens, in number order.
pub fn nodes() -> Vec<Result<Device, String>> {
    let mut paths: Vec<(u32, String)> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter_map(|n| Some((n.strip_prefix("video")?.parse().ok()?, format!("/dev/{n}"))))
        .collect();
    paths.sort();
    paths.into_iter().map(|(_, p)| Device::open(&p)).collect()
}

/// The first memory-to-memory node whose card name is `card` (e.g.
/// `bcm2835-codec-encode`), searched rather than assumed: numbering depends on
/// probe order.
pub fn find(card: &str) -> Result<Device, String> {
    nodes()
        .into_iter()
        .flatten()
        .find(|d| d.card == card && d.is_m2m())
        .ok_or_else(|| format!("no V4L2 memory-to-memory device named {card} (is its driver loaded?)"))
}

/// The first node the kernel calls `name` (e.g. `bcm2835-isp-output0`): for devices with a
/// node for each queue, which all say they are the same card.
pub fn named(name: &str) -> Result<Device, String> {
    nodes()
        .into_iter()
        .flatten()
        .find(|d| {
            let node = d.path.trim_start_matches("/dev/");
            std::fs::read_to_string(format!("/sys/class/video4linux/{node}/name"))
                .is_ok_and(|n| n.trim() == name)
        })
        .ok_or_else(|| format!("no V4L2 node named {name} (is its driver loaded?)"))
}

/// The size in bytes of a dma-buf.
pub fn dmabuf_size(fd: RawFd) -> Result<u32, String> {
    // SAFETY: lseek on an fd we own; dma-bufs report their size at SEEK_END.
    let end = unsafe { libc::lseek(fd, 0, libc::SEEK_END) };
    // SAFETY: as above, back to the start.
    unsafe { libc::lseek(fd, 0, libc::SEEK_SET) };
    u32::try_from(end).map_err(|_| format!("dma-buf {fd}: can't tell its size"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    // Values printed by a C program built against <linux/videodev2.h> (kernel 6.18
    // headers on x86_64; aarch64 lays these out the same).
    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        assert_eq!(VIDIOC_QUERYCAP, 0x8068_5600);
        assert_eq!(VIDIOC_ENUM_FMT, 0xc040_5602);
        assert_eq!(VIDIOC_S_FMT, 0xc0d0_5605);
        assert_eq!(VIDIOC_REQBUFS, 0xc014_5608);
        assert_eq!(VIDIOC_QUERYBUF, 0xc058_5609);
        assert_eq!(VIDIOC_QBUF, 0xc058_560f);
        assert_eq!(VIDIOC_EXPBUF, 0xc040_5610);
        assert_eq!(VIDIOC_DQBUF, 0xc058_5611);
        assert_eq!(VIDIOC_STREAMON, 0x4004_5612);
        assert_eq!(VIDIOC_STREAMOFF, 0x4004_5613);
        assert_eq!(VIDIOC_S_PARM, 0xc0cc_5616);
        assert_eq!(VIDIOC_S_CTRL, 0xc008_561c);
        assert_eq!(VIDIOC_G_FMT, 0xc0d0_5604);
        assert_eq!(VIDIOC_G_CTRL, 0xc008_561b);
        assert_eq!(VIDIOC_DQEVENT, 0x8088_5659);
        assert_eq!(VIDIOC_SUBSCRIBE_EVENT, 0x4020_565a);
        assert_eq!(VIDIOC_G_SELECTION, 0xc040_565e);
        assert_eq!(VIDIOC_S_SELECTION, 0xc040_565f);
        assert_eq!(VIDIOC_DECODER_CMD, 0xc048_5660);
        assert_eq!(VIDIOC_S_EXT_CTRLS, 0xc020_5648);
        assert_eq!(MEDIA_IOC_DEVICE_INFO, 0xc100_7c00);
        assert_eq!(MEDIA_IOC_REQUEST_ALLOC, 0x8004_7c05);
        assert_eq!(MEDIA_REQUEST_IOC_QUEUE, 0x7c80);
    }

    #[test]
    fn layouts_match_the_kernel_headers() {
        assert_eq!(size_of::<Capability>(), 0x68);
        assert_eq!(size_of::<FmtDesc>(), 0x40);
        assert_eq!(size_of::<Format>(), 0xd0);
        assert_eq!(offset_of!(Format, fmt), 8);
        assert_eq!(size_of::<PixFormat>(), 0x30);
        assert_eq!(size_of::<PlanePixFormat>(), 20);
        assert_eq!(size_of::<PixFormatMplane>(), 192);
        assert_eq!(offset_of!(PixFormatMplane, plane_fmt), 20);
        assert_eq!(offset_of!(PixFormatMplane, num_planes), 180);
        assert_eq!(offset_of!(PixFormatMplane, xfer_func), 184);
        assert_eq!(size_of::<Plane>(), 64);
        assert_eq!(offset_of!(Plane, m), 8);
        assert_eq!(offset_of!(Plane, data_offset), 16);
        assert_eq!(size_of::<RequestBuffers>(), 0x14);
        assert_eq!(size_of::<Buffer>(), 0x58);
        assert_eq!(offset_of!(Buffer, timestamp), 0x18);
        assert_eq!(offset_of!(Buffer, sequence), 0x38);
        assert_eq!(offset_of!(Buffer, memory), 0x3c);
        assert_eq!(offset_of!(Buffer, m), 0x40);
        assert_eq!(offset_of!(Buffer, length), 0x48);
        assert_eq!(size_of::<ExportBuffer>(), 0x40);
        assert_eq!(size_of::<StreamParm>(), 0xcc);
        assert_eq!(size_of::<Control>(), 8);
        assert_eq!(size_of::<EventSubscription>(), 0x20);
        assert_eq!(size_of::<Event>(), 0x88);
        assert_eq!(offset_of!(Event, u), 8);
        assert_eq!(offset_of!(Event, pending), 0x48);
        assert_eq!(offset_of!(Event, timestamp), 0x50);
        assert_eq!(offset_of!(Event, id), 0x60);
        assert_eq!(size_of::<Selection>(), 0x40);
        assert_eq!(offset_of!(Selection, r), 12);
        assert_eq!(size_of::<DecoderCmd>(), 0x48);
        assert_eq!(offset_of!(Buffer, request_fd), 80);
        assert_eq!(size_of::<ExtControl>(), 20);
        assert_eq!(offset_of!(ExtControl, ptr), 12);
        assert_eq!(size_of::<ExtControls>(), 32);
        assert_eq!(offset_of!(ExtControls, request_fd), 12);
        assert_eq!(offset_of!(ExtControls, controls), 24);
        assert_eq!(size_of::<MediaDeviceInfo>(), 256);
        assert_eq!(offset_of!(MediaDeviceInfo, model), 16);
    }

    #[test]
    fn constants_match_the_kernel_headers() {
        assert_eq!(CID_BITRATE, 0x9909cf);
        assert_eq!(CID_BITRATE_MODE, 0x9909ce);
        assert_eq!(CID_H264_I_PERIOD, 0x990a66);
        assert_eq!(CID_H264_PROFILE, 0x990a6b);
        assert_eq!(CID_H264_LEVEL, 0x990a67);
        assert_eq!(CID_REPEAT_SEQ_HEADER, 0x9909e2);
        assert_eq!(CID_FORCE_KEY_FRAME, 0x9909e5);
        assert_eq!(PIX_FMT_H264, 0x3436_3248);
        assert_eq!(PIX_FMT_YUV420, 0x3231_5559);
        assert_eq!(PIX_FMT_NV12, 0x3231_564e);
        assert_eq!(PIX_FMT_RGBA32, 0x3432_4241);
        assert_eq!(fourcc_name(PIX_FMT_H264), "H264");
        assert_eq!(CID_MIN_BUFFERS_FOR_CAPTURE, 0x980927);
        assert_eq!(BUF_FLAG_LAST, 0x0010_0000);
        assert_eq!((EVENT_EOS, EVENT_SOURCE_CHANGE, SRC_CH_RESOLUTION), (2, 5, 1));
        assert_eq!((SEL_TGT_COMPOSE, DEC_CMD_START, DEC_CMD_STOP), (0x100, 0, 1));
    }

    #[test]
    fn stamps_survive_a_timeval() {
        for s in [0, 1, 999_999, 1_000_000, 123_456_789] {
            assert_eq!(timeval_to_stamp(stamp_to_timeval(s)), s);
        }
    }
}
