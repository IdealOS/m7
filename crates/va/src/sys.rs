//! libva's C API (va.h, va_dec_hevc.h, va_enc_h264.h, va_drm.h and va_drmcommon.h of 2.24), as much of it as is used.

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

/// `VADisplay`.
pub type Display = *mut c_void;
/// `VAStatus`: 0 is success.
pub type Status = c_int;
/// `VASurfaceID`, `VAConfigID`, `VAContextID` and `VABufferID`.
pub type Id = u32;

pub const INVALID_ID: Id = u32::MAX;
pub const TIMED_OUT: Status = 0x26;

pub const PROFILE_H264_MAIN: c_int = 6;
pub const PROFILE_H264_HIGH: c_int = 7;
pub const PROFILE_HEVC_MAIN: c_int = 17;
pub const PROFILE_HEVC_MAIN10: c_int = 18;
/// `VAEntrypointVLD`: the whole of decoding, from the slices' bits on.
pub const ENTRYPOINT_VLD: c_int = 1;
/// `VAEntrypointEncSlice`: coding, a slice at a time.
pub const ENTRYPOINT_ENCODE: c_int = 6;
pub const PROGRESSIVE: c_int = 1;
pub const RT_FORMAT_YUV420: c_uint = 1;
pub const RT_FORMAT_YUV420_10: c_uint = 0x100;
pub const FOURCC_NV12: u32 = 0x3231_564e;
pub const FOURCC_P010: u32 = 0x3031_3050;

// VABufferType.
pub const PICTURE_PARAMETERS: c_int = 0;
pub const SCALING_LISTS: c_int = 1;
pub const SLICE_PARAMETERS: c_int = 4;
pub const SLICE_DATA: c_int = 5;

// VASurfaceAttribType, and what their values are.
pub const ATTRIB_PIXEL_FORMAT: c_int = 1;
pub const ATTRIB_SETTABLE: u32 = 2;
pub const VALUE_INTEGER: c_int = 1;
/// `VAConfigAttribType`: the kinds of surface, and the largest picture.
pub const CONFIG_RT_FORMAT: c_int = 0;
pub const CONFIG_RATE_CONTROL: c_int = 5;
pub const CONFIG_PACKED_HEADERS: c_int = 10;
pub const CONFIG_MAX_WIDTH: c_int = 18;
pub const CONFIG_MAX_HEIGHT: c_int = 19;
pub const CONFIG_NOT_SUPPORTED: u32 = 0x8000_0000;

pub const MEMORY_DRM_PRIME_2: u32 = 0x4000_0000;
pub const EXPORT_READ_ONLY: u32 = 1;
/// One layer of two planes, rather than a layer for each.
pub const EXPORT_COMPOSED: u32 = 8;

/// `VA_RC_VBR`: a bit rate to keep to on average.
pub const RATE_VARIABLE: u32 = 4;
/// `VA_ENC_PACKED_HEADER_SEQUENCE` and `_SLICE`: headers that are ours to write.
pub const PACKED_SEQUENCE: u32 = 1;
pub const PACKED_SLICE: u32 = 4;

// VAPictureH264's flags.
pub const PICTURE_INVALID: u32 = 1;
pub const PICTURE_SHORT_TERM: u32 = 8;
pub const PICTURE_LONG_TERM: u32 = 16;

/// `VAConfigAttrib`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ConfigAttrib {
    pub kind: c_int,
    pub value: u32,
}

/// `VASurfaceAttrib`, its `VAGenericValue` written out.
#[repr(C)]
pub struct SurfaceAttrib {
    pub kind: c_int,
    pub flags: u32,
    pub value_kind: c_int,
    /// A union of an integer and pointers. The integer is at its start, which on a
    /// little-endian machine is a pointer's low bits.
    pub value: usize,
}

/// `VADRMPRIMESurfaceDescriptor`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Exported {
    pub fourcc: u32,
    pub width: u32,
    pub height: u32,
    pub num_objects: u32,
    pub objects: [Object; 4],
    pub num_layers: u32,
    pub layers: [Layer; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Object {
    pub fd: c_int,
    pub size: u32,
    pub modifier: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Layer {
    pub format: u32,
    pub num_planes: u32,
    pub object: [u32; 4],
    pub offset: [u32; 4],
    pub pitch: [u32; 4],
}

/// `VAPictureH264`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Picture {
    pub surface: Id,
    pub frame_idx: u32,
    pub flags: u32,
    pub top_order: i32,
    pub bottom_order: i32,
    pub reserved: [u32; 4],
}

impl Picture {
    pub const NONE: Picture = Picture {
        surface: INVALID_ID,
        frame_idx: 0,
        flags: PICTURE_INVALID,
        top_order: 0,
        bottom_order: 0,
        reserved: [0; 4],
    };
}

/// `VAPictureParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Debug)]
pub struct PictureParameters {
    pub current: Picture,
    pub references: [Picture; 16],
    pub width_in_blocks_minus1: u16,
    pub height_in_blocks_minus1: u16,
    pub depth_luma_minus8: u8,
    pub depth_chroma_minus8: u8,
    pub num_ref_frames: u8,
    pub seq_fields: u32,
    /// Three fields about slice groups, which aren't used any more.
    pub slice_groups: [u8; 4],
    pub qp_minus26: i8,
    pub qs_minus26: i8,
    pub cb_qp_offset: i8,
    pub cr_qp_offset: i8,
    pub pic_fields: u32,
    pub frame_num: u16,
    pub reserved: [u32; 8],
}

/// `VAIQMatrixBufferH264`.
#[repr(C)]
#[derive(Clone, Debug)]
pub struct ScalingLists {
    pub small: [[u8; 16]; 6],
    pub large: [[u8; 64]; 2],
    pub reserved: [u32; 4],
}

/// One list's part of a slice's weights.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Weights {
    pub luma_given: u8,
    pub luma_weight: [i16; 32],
    pub luma_offset: [i16; 32],
    pub chroma_given: u8,
    pub chroma_weight: [[i16; 2]; 32],
    pub chroma_offset: [[i16; 2]; 32],
}

/// `VASliceParameterBufferH264`.
#[repr(C)]
#[derive(Clone, Debug)]
pub struct SliceParameters {
    pub data_size: u32,
    pub data_offset: u32,
    pub data_flag: u32,
    pub data_bit_offset: u16,
    pub first_block: u16,
    pub kind: u8,
    pub direct_spatial: u8,
    pub refs_minus1: [u8; 2],
    pub cabac_init: u8,
    pub qp_delta: i8,
    pub deblocking_off: u8,
    pub alpha_offset_div2: i8,
    pub beta_offset_div2: i8,
    pub lists: [[Picture; 32]; 2],
    pub log2_denominator_luma: u8,
    pub log2_denominator_chroma: u8,
    pub weights: [Weights; 2],
    pub reserved: [u32; 4],
}

/// H.265's structures.
pub mod hevc {
    use super::{INVALID_ID, Id};

    // VAPictureHEVC's flags. The last three are for the pictures the current one uses:
    // short-term ones shown before it, those shown after, and long-term ones.
    pub const PICTURE_INVALID: u32 = 1;
    pub const PICTURE_LONG_TERM: u32 = 8;
    pub const PICTURE_BEFORE: u32 = 0x10;
    pub const PICTURE_AFTER: u32 = 0x20;
    pub const PICTURE_LONG_TERM_USED: u32 = 0x40;

    /// `VAPictureHEVC`.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct Picture {
        pub surface: Id,
        pub order: i32,
        pub flags: u32,
        pub reserved: [u32; 4],
    }

    impl Picture {
        pub const NONE: Picture =
            Picture { surface: INVALID_ID, order: 0, flags: PICTURE_INVALID, reserved: [0; 4] };
    }

    /// `VAPictureParameterBufferHEVC`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct PictureParameters {
        pub current: Picture,
        pub references: [Picture; 15],
        pub width: u16,
        pub height: u16,
        pub pic_fields: u32,
        pub max_kept_minus1: u8,
        pub depth_luma_minus8: u8,
        pub depth_chroma_minus8: u8,
        pub pcm_depth_luma_minus1: u8,
        pub pcm_depth_chroma_minus1: u8,
        pub log2_min_coding_minus3: u8,
        pub log2_coding_range: u8,
        pub log2_min_transform_minus2: u8,
        pub log2_transform_range: u8,
        pub log2_min_pcm_minus3: u8,
        pub log2_pcm_range: u8,
        pub max_transform_depth_intra: u8,
        pub max_transform_depth_inter: u8,
        pub init_qp_minus26: i8,
        pub qp_delta_depth: u8,
        pub cb_qp_offset: i8,
        pub cr_qp_offset: i8,
        pub log2_parallel_merge_minus2: u8,
        pub tile_columns_minus1: u8,
        pub tile_rows_minus1: u8,
        pub column_width_minus1: [u16; 19],
        pub row_height_minus1: [u16; 21],
        pub slice_fields: u32,
        pub log2_max_order_lsb_minus4: u8,
        pub num_short_term_sets: u8,
        pub num_long_term_sets: u8,
        pub default_refs_minus1: [u8; 2],
        pub beta_offset_div2: i8,
        pub tc_offset_div2: i8,
        pub extra_slice_bits: u8,
        pub short_term_bits: u32,
        pub reserved: [u32; 8],
    }

    /// One list's part of a slice's weights.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default, PartialEq)]
    pub struct Weights {
        pub delta_luma: [i8; 15],
        pub luma_offset: [i8; 15],
        pub delta_chroma: [[i8; 2]; 15],
        pub chroma_offset: [[i8; 2]; 15],
    }

    /// `VASliceParameterBufferHEVC`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct SliceParameters {
        pub data_size: u32,
        pub data_offset: u32,
        pub data_flag: u32,
        pub data_byte_offset: u32,
        pub address: u32,
        /// Places in [`PictureParameters::references`], or 0xff.
        pub lists: [[u8; 15]; 2],
        pub fields: u32,
        pub collocated: u8,
        pub refs_minus1: [u8; 2],
        pub qp_delta: i8,
        pub cb_qp_offset: i8,
        pub cr_qp_offset: i8,
        pub beta_offset_div2: i8,
        pub tc_offset_div2: i8,
        pub log2_denominator_luma: u8,
        pub delta_log2_denominator_chroma: i8,
        pub weights: [Weights; 2],
        pub five_minus_max_merge: u8,
        pub num_entry_points: u16,
        pub entry_points_at: u16,
        pub emulation_bytes: u16,
        pub reserved: [u32; 2],
    }

    /// `VAIQMatrixBufferHEVC`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct ScalingLists {
        pub s4: [[u8; 16]; 6],
        pub s8: [[u8; 64]; 6],
        pub s16: [[u8; 64]; 6],
        pub s32: [[u8; 64]; 2],
        pub dc16: [u8; 6],
        pub dc32: [u8; 2],
        pub reserved: [u32; 4],
    }
}

/// Coding H.264.
pub mod encode {
    use std::ffi::{c_int, c_void};

    use super::{Id, Picture};

    // VABufferType.
    pub const CODED: c_int = 21;
    pub const SEQUENCE: c_int = 22;
    pub const PICTURE: c_int = 23;
    pub const SLICE: c_int = 24;
    pub const HEADER: c_int = 25;
    pub const HEADER_DATA: c_int = 26;
    pub const SETTING: c_int = 27;

    // VAEncPackedHeaderType.
    pub const HEADER_SEQUENCE: u32 = 1;
    pub const HEADER_SLICE: u32 = 3;

    // VAEncMiscParameterType.
    pub const FRAME_RATE: u32 = 0;
    pub const RATE_CONTROL: u32 = 1;
    pub const DECODER_BUFFER: u32 = 5;

    // seq_fields and pic_fields.
    pub const SEQ_420: u32 = 1;
    pub const SEQ_FRAMES_ONLY: u32 = 1 << 2;
    pub const SEQ_DIRECT_8X8: u32 = 1 << 5;
    pub const SEQ_FRAME_NUM_SHIFT: u32 = 6;
    pub const SEQ_ORDER_SHIFT: u32 = 12;
    pub const PIC_IDR: u32 = 1;
    pub const PIC_REFERENCE: u32 = 1 << 1;
    pub const PIC_CABAC: u32 = 1 << 3;
    pub const PIC_TRANSFORM_8X8: u32 = 1 << 8;
    pub const PIC_DEBLOCKING_CONTROL: u32 = 1 << 9;
    /// vui_fields: timing, a fixed rate, and `bitstream_restriction` with its values.
    pub const VUI: u32 = 1 << 1 | 1 << 2 | 15 << 3 | 15 << 8 | 1 << 13 | 1 << 15;

    // VACodedBufferSegment's status: what's in it isn't the whole picture.
    pub const CODED_CUT: u32 = 0x200 | 0x1000 | 0x8000;

    /// `VAEncSequenceParameterBufferH264`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct Sequence {
        pub id: u8,
        pub level: u8,
        pub intra_period: u32,
        pub idr_period: u32,
        pub ip_period: u32,
        pub bits_per_second: u32,
        pub max_refs: u32,
        pub width_in_blocks: u16,
        pub height_in_blocks: u16,
        pub seq_fields: u32,
        pub depth_luma_minus8: u8,
        pub depth_chroma_minus8: u8,
        /// About an order that's told as a cycle.
        pub cycle_refs: u8,
        pub cycle: [i32; 258],
        pub cropped: u8,
        /// From the left, right, top and bottom.
        pub crop: [u32; 4],
        pub vui_present: u8,
        pub vui_fields: u32,
        pub aspect_ratio: u8,
        pub sample_width: u32,
        pub sample_height: u32,
        pub units_in_tick: u32,
        pub time_scale: u32,
        pub reserved: [u32; 4],
    }

    /// `VAEncPictureParameterBufferH264`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct PictureParameters {
        pub current: Picture,
        pub references: [Picture; 16],
        pub coded: Id,
        pub pps_id: u8,
        pub sps_id: u8,
        pub last: u8,
        pub frame_num: u16,
        pub qp: u8,
        pub num_refs_minus1: [u8; 2],
        pub cb_qp_offset: i8,
        pub cr_qp_offset: i8,
        pub pic_fields: u32,
        pub reserved: [u32; 4],
    }

    /// `VAEncSliceParameterBufferH264`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct SliceParameters {
        pub first_block: u32,
        pub num_blocks: u32,
        pub block_info: Id,
        pub kind: u8,
        pub pps_id: u8,
        pub idr_id: u16,
        pub order_lsb: u16,
        pub order_delta: [i32; 3],
        pub direct_spatial: u8,
        pub override_refs: u8,
        pub num_refs_minus1: [u8; 2],
        pub lists: [[Picture; 32]; 2],
        pub log2_denominator_luma: u8,
        pub log2_denominator_chroma: u8,
        /// Weights aren't used. For each list: a flag, 32 weights and as many offsets for
        /// the luma, then the same for the two of the chroma.
        pub weights: [Weights; 2],
        pub cabac_init: u8,
        pub qp_delta: i8,
        pub deblocking_off: u8,
        pub alpha_offset_div2: i8,
        pub beta_offset_div2: i8,
        pub reserved: [u32; 4],
    }

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    pub struct Weights {
        pub luma_flag: u8,
        pub luma: [[i16; 32]; 2],
        pub chroma_flag: u8,
        pub chroma: [[[i16; 2]; 32]; 2],
    }

    impl Weights {
        pub const NONE: Weights =
            Weights { luma_flag: 0, luma: [[0; 32]; 2], chroma_flag: 0, chroma: [[[0; 2]; 32]; 2] };
    }

    /// `VAEncPackedHeaderParameterBuffer`.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct Header {
        pub kind: u32,
        pub bits: u32,
        /// The bytes that hide start codes are in it already.
        pub hidden: u8,
        pub reserved: [u32; 4],
    }

    /// `VAEncMiscParameterBuffer`, with what's in it.
    #[repr(C)]
    #[derive(Clone, Debug)]
    pub struct Setting<T> {
        pub kind: u32,
        pub value: T,
    }

    /// `VAEncMiscParameterRateControl`.
    #[repr(C)]
    #[derive(Clone, Debug, Default)]
    pub struct RateControl {
        /// The most, and what to aim for as a percentage of that.
        pub bits_per_second: u32,
        pub target_percentage: u32,
        /// Milliseconds.
        pub window: u32,
        pub initial_qp: u32,
        pub min_qp: u32,
        pub basic_unit: u32,
        pub flags: u32,
        pub icq_quality: u32,
        pub max_qp: u32,
        pub quality: u32,
        pub target_frame_size: u32,
        pub reserved: [u32; 4],
    }

    /// `VAEncMiscParameterHRD`: the buffer a decoder has for what's coming, in bits.
    #[repr(C)]
    #[derive(Clone, Debug, Default)]
    pub struct DecoderBuffer {
        pub fullness: u32,
        pub size: u32,
        pub reserved: [u32; 4],
    }

    /// `VAEncMiscParameterFrameRate`.
    #[repr(C)]
    #[derive(Clone, Debug, Default)]
    pub struct FrameRate {
        pub rate: u32,
        pub flags: u32,
        pub reserved: [u32; 4],
    }

    /// `VACodedBufferSegment`.
    #[repr(C)]
    pub struct Coded {
        pub size: u32,
        pub bit_offset: u32,
        pub status: u32,
        pub reserved1: u32,
        pub data: *const u8,
        pub next: *const c_void,
        pub reserved: [u32; 4],
    }

    /// `VAImageFormat`.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct ImageFormat {
        pub fourcc: u32,
        pub byte_order: u32,
        pub bits_per_pixel: u32,
        /// Of RGB.
        pub depth_and_masks: [u32; 5],
        pub reserved: [u32; 4],
    }

    /// `VAImage`: memory laid out as rows, to copy into a surface.
    #[repr(C)]
    #[derive(Clone, Copy, Debug, Default)]
    pub struct Image {
        pub id: Id,
        pub format: ImageFormat,
        pub buffer: Id,
        pub width: u16,
        pub height: u16,
        pub data_size: u32,
        pub num_planes: u32,
        pub pitches: [u32; 3],
        pub offsets: [u32; 3],
        pub palette: [u32; 3],
        pub reserved: [u32; 4],
    }
}

/// The functions used, looked up once.
pub struct Lib {
    pub get_display: unsafe extern "C" fn(c_int) -> Display,
    pub initialize: unsafe extern "C" fn(Display, *mut c_int, *mut c_int) -> Status,
    pub terminate: unsafe extern "C" fn(Display) -> Status,
    pub error: unsafe extern "C" fn(Status) -> *const c_char,
    pub vendor: unsafe extern "C" fn(Display) -> *const c_char,
    pub create_config: unsafe extern "C" fn(Display, c_int, c_int, *mut c_void, c_int, *mut Id) -> Status,
    pub config_attributes: unsafe extern "C" fn(Display, c_int, c_int, *mut ConfigAttrib, c_int) -> Status,
    pub destroy_config: unsafe extern "C" fn(Display, Id) -> Status,
    pub create_surfaces: unsafe extern "C" fn(
        Display,
        c_uint,
        c_uint,
        c_uint,
        *mut Id,
        c_uint,
        *mut SurfaceAttrib,
        c_uint,
    ) -> Status,
    pub destroy_surfaces: unsafe extern "C" fn(Display, *mut Id, c_int) -> Status,
    pub export: unsafe extern "C" fn(Display, Id, u32, u32, *mut c_void) -> Status,
    pub create_context:
        unsafe extern "C" fn(Display, Id, c_int, c_int, c_int, *mut Id, c_int, *mut Id) -> Status,
    pub destroy_context: unsafe extern "C" fn(Display, Id) -> Status,
    pub create_buffer:
        unsafe extern "C" fn(Display, Id, c_int, c_uint, c_uint, *mut c_void, *mut Id) -> Status,
    pub destroy_buffer: unsafe extern "C" fn(Display, Id) -> Status,
    pub begin: unsafe extern "C" fn(Display, Id, Id) -> Status,
    pub render: unsafe extern "C" fn(Display, Id, *mut Id, c_int) -> Status,
    pub end: unsafe extern "C" fn(Display, Id) -> Status,
    pub map: unsafe extern "C" fn(Display, Id, *mut *mut c_void) -> Status,
    pub unmap: unsafe extern "C" fn(Display, Id) -> Status,
    pub create_image:
        unsafe extern "C" fn(Display, *mut encode::ImageFormat, c_int, c_int, *mut encode::Image) -> Status,
    pub destroy_image: unsafe extern "C" fn(Display, Id) -> Status,
    /// The surface, the image, and x, y, width and height in the image and then the surface.
    pub put_image: unsafe extern "C" fn(
        Display,
        Id,
        Id,
        c_int,
        c_int,
        c_uint,
        c_uint,
        c_int,
        c_int,
        c_uint,
        c_uint,
    ) -> Status,
    /// Wait for a surface, at most this many nanoseconds.
    pub sync: unsafe extern "C" fn(Display, Id, u64) -> Status,
}

impl Lib {
    /// libva from the system, opened the first time it's asked for; why not, if the image
    /// was built without it.
    pub fn system() -> Result<&'static Lib, String> {
        static SYSTEM: OnceLock<Result<Lib, String>> = OnceLock::new();
        SYSTEM.get_or_init(|| Lib::open("libva.so.2", "libva-drm.so.2")).as_ref().map_err(Clone::clone)
    }

    /// Open libva, and the part of it that needs no window system, by soname or path.
    pub fn open(va: &str, drm: &str) -> Result<Lib, String> {
        let (va, drm) = (Opened::new(va)?, Opened::new(drm)?);
        // SAFETY: each field's type repeats the C signature of the function it's given, in
        // va.h or va_drm.h.
        unsafe {
            Ok(Lib {
                get_display: drm.symbol("vaGetDisplayDRM")?,
                initialize: va.symbol("vaInitialize")?,
                terminate: va.symbol("vaTerminate")?,
                error: va.symbol("vaErrorStr")?,
                vendor: va.symbol("vaQueryVendorString")?,
                create_config: va.symbol("vaCreateConfig")?,
                config_attributes: va.symbol("vaGetConfigAttributes")?,
                destroy_config: va.symbol("vaDestroyConfig")?,
                create_surfaces: va.symbol("vaCreateSurfaces")?,
                destroy_surfaces: va.symbol("vaDestroySurfaces")?,
                export: va.symbol("vaExportSurfaceHandle")?,
                create_context: va.symbol("vaCreateContext")?,
                destroy_context: va.symbol("vaDestroyContext")?,
                create_buffer: va.symbol("vaCreateBuffer")?,
                destroy_buffer: va.symbol("vaDestroyBuffer")?,
                begin: va.symbol("vaBeginPicture")?,
                render: va.symbol("vaRenderPicture")?,
                end: va.symbol("vaEndPicture")?,
                map: va.symbol("vaMapBuffer")?,
                unmap: va.symbol("vaUnmapBuffer")?,
                create_image: va.symbol("vaCreateImage")?,
                destroy_image: va.symbol("vaDestroyImage")?,
                put_image: va.symbol("vaPutImage")?,
                sync: va.symbol("vaSyncSurface2")?,
            })
        }
    }

    /// `status` as an error, if it is one, of `doing`.
    pub fn check(&self, status: Status, doing: &str) -> Result<(), String> {
        if status == 0 {
            return Ok(());
        }
        // SAFETY: it returns a string that's always there, or null.
        let why = unsafe { text((self.error)(status)) };
        Err(format!("{doing}: {why} ({status:#x})"))
    }
}

/// A C string that stays valid, copied. Empty for null.
///
/// # Safety
/// `s` is null or a C string.
pub unsafe fn text(s: *const c_char) -> String {
    if s.is_null() { String::new() } else { unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned() }
}

/// A library opened, and never closed: its functions stay valid.
pub struct Opened(*mut c_void, String);

impl Opened {
    /// By soname or path.
    pub fn new(name: &str) -> Result<Opened, String> {
        let c = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: a C string.
        let lib = unsafe { libc::dlopen(c.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) };
        if lib.is_null() {
            // SAFETY: dlerror's string is valid until the next dl call.
            let why = unsafe { text(libc::dlerror()) };
            return Err(format!("{name} can't be opened: {why}"));
        }
        Ok(Opened(lib, name.into()))
    }

    /// Its function called `name`.
    ///
    /// # Safety
    /// `F` is the type of a pointer to the function called `name`.
    pub unsafe fn symbol<F: Copy>(&self, name: &str) -> Result<F, String> {
        const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
        let c = CString::new(name).map_err(|e| e.to_string())?;
        // SAFETY: an open library and a C string.
        let p = unsafe { libc::dlsym(self.0, c.as_ptr()) };
        if p.is_null() {
            return Err(format!("{} has no {name}", self.1));
        }
        // SAFETY: as the caller says; and it's the size of a pointer, checked above.
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&p) })
    }
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    /// Where C puts the fields, worked out by hand from va.h.
    #[test]
    fn structures_are_laid_out_as_c_has_them() {
        assert_eq!(size_of::<SurfaceAttrib>(), 24);
        assert_eq!(offset_of!(SurfaceAttrib, value), 16);
        assert_eq!((offset_of!(Exported, objects), offset_of!(Exported, num_layers)), (16, 80));
        assert_eq!((size_of::<Object>(), size_of::<Layer>(), size_of::<Exported>()), (16, 56, 312));
        assert_eq!(size_of::<Picture>(), 36);
        type P = PictureParameters;
        assert_eq!((offset_of!(P, width_in_blocks_minus1), offset_of!(P, seq_fields)), (612, 620));
        assert_eq!((offset_of!(P, qp_minus26), offset_of!(P, pic_fields)), (628, 632));
        assert_eq!((offset_of!(P, frame_num), offset_of!(P, reserved), size_of::<P>()), (636, 640, 672));
        assert_eq!(size_of::<ScalingLists>(), 240);
        type S = SliceParameters;
        assert_eq!((offset_of!(S, kind), offset_of!(S, lists)), (16, 28));
        assert_eq!((offset_of!(S, log2_denominator_luma), offset_of!(S, weights)), (2332, 2334));
        assert_eq!((offset_of!(S, reserved), size_of::<S>()), (3112, 3128));
    }

    /// The same for H.265, as a C compiler has them.
    #[test]
    fn h265_structures_are_laid_out_as_c_has_them() {
        use super::hevc::*;
        type P = PictureParameters;
        assert_eq!((size_of::<Picture>(), size_of::<P>()), (28, 604));
        assert_eq!((offset_of!(P, pic_fields), offset_of!(P, column_width_minus1)), (452, 476));
        assert_eq!((offset_of!(P, slice_fields), offset_of!(P, short_term_bits)), (556, 568));
        type S = SliceParameters;
        assert_eq!((offset_of!(S, lists), offset_of!(S, fields), size_of::<S>()), (20, 52, 264));
        assert_eq!((offset_of!(S, weights), size_of::<Weights>()), (66, 90));
        assert_eq!((offset_of!(S, five_minus_max_merge), offset_of!(S, num_entry_points)), (246, 248));
        assert_eq!((offset_of!(ScalingLists, dc16), size_of::<ScalingLists>()), (992, 1016));
    }

    /// Those for coding, as a C compiler has them.
    #[test]
    fn encoding_structures_are_laid_out_as_c_has_them() {
        use super::encode::*;
        type Q = Sequence;
        assert_eq!((offset_of!(Q, intra_period), offset_of!(Q, width_in_blocks)), (4, 24));
        assert_eq!((offset_of!(Q, seq_fields), offset_of!(Q, cycle)), (28, 36));
        assert_eq!((offset_of!(Q, cropped), offset_of!(Q, crop)), (1068, 1072));
        assert_eq!((offset_of!(Q, vui_fields), offset_of!(Q, sample_width)), (1092, 1100));
        assert_eq!((offset_of!(Q, time_scale), size_of::<Q>()), (1112, 1132));
        type P = super::encode::PictureParameters;
        assert_eq!((offset_of!(P, coded), offset_of!(P, frame_num), offset_of!(P, qp)), (612, 620, 622));
        assert_eq!((offset_of!(P, cb_qp_offset), offset_of!(P, pic_fields), size_of::<P>()), (625, 628, 648));
        type S = super::encode::SliceParameters;
        assert_eq!((offset_of!(S, kind), offset_of!(S, idr_id), offset_of!(S, order_lsb)), (12, 14, 16));
        assert_eq!((offset_of!(S, order_delta), offset_of!(S, direct_spatial)), (20, 32));
        assert_eq!((offset_of!(S, lists), offset_of!(S, log2_denominator_luma)), (36, 2340));
        type W = super::encode::Weights;
        let first = offset_of!(S, weights);
        assert_eq!((first + offset_of!(W, luma), first + offset_of!(W, chroma)), (2344, 2474));
        assert_eq!((first + size_of::<W>(), offset_of!(S, cabac_init)), (2730, 3118));
        assert_eq!((offset_of!(S, beta_offset_div2), offset_of!(S, reserved)), (3122, 3124));
        assert_eq!(size_of::<S>(), 3140);
        assert_eq!((offset_of!(Header, reserved), size_of::<Header>()), (12, 28));
        assert_eq!(offset_of!(Setting<RateControl>, value), 4);
        assert_eq!((offset_of!(RateControl, flags), offset_of!(RateControl, max_qp)), (24, 32));
        assert_eq!((size_of::<RateControl>(), size_of::<DecoderBuffer>()), (60, 24));
        assert_eq!(size_of::<FrameRate>(), 24);
        assert_eq!((offset_of!(Coded, data), offset_of!(Coded, next), size_of::<Coded>()), (16, 24, 48));
        assert_eq!((size_of::<ImageFormat>(), offset_of!(Image, buffer)), (48, 52));
        assert_eq!((offset_of!(Image, width), offset_of!(Image, data_size)), (56, 60));
        assert_eq!((offset_of!(Image, pitches), offset_of!(Image, offsets)), (68, 80));
        assert_eq!(size_of::<Image>(), 120);
        // Bits, set by their names in C.
        let seq =
            SEQ_420 | SEQ_FRAMES_ONLY | SEQ_DIRECT_8X8 | 4 << SEQ_FRAME_NUM_SHIFT | 4 << SEQ_ORDER_SHIFT;
        let pic = PIC_IDR | PIC_REFERENCE | PIC_CABAC | PIC_TRANSFORM_8X8 | PIC_DEBLOCKING_CONTROL;
        assert_eq!((seq, VUI, pic, CODED_CUT), (0x4125, 0xaf7e, 0x30b, 0x9200));
    }

    #[test]
    fn a_system_without_it_says_so() {
        let e = Lib::open("libva-not-there.so.2", "libva-drm.so.2").err().unwrap();
        assert!(e.contains("libva-not-there.so.2"), "{e}");
    }
}
