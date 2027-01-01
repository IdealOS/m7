//! A Mac's encoder, through VideoToolbox: its video hardware, or Apple's own code where
//! that's busy or missing.

use std::ffi::c_void;
use std::ptr::{NonNull, null, null_mut};
use std::sync::Mutex;

use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, kCFBooleanFalse, kCFBooleanTrue,
};
use objc2_core_media::{
    CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetH264ParameterSetAtIndex, kCMTimeInvalid,
    kCMVideoCodecType_H264,
};
use objc2_core_video::{
    CVPixelBuffer, CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
    CVPixelBufferGetHeightOfPlane, CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferPool,
    CVPixelBufferUnlockBaseAddress, kCVImageBufferColorPrimaries_ITU_R_709_2,
    kCVImageBufferTransferFunction_ITU_R_709_2, kCVImageBufferYCbCrMatrix_ITU_R_709_2,
    kCVPixelBufferPixelFormatTypeKey, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_video_toolbox::{
    VTCompressionSession, VTEncodeInfoFlags, VTSessionSetProperty,
    kVTCompressionPropertyKey_AllowFrameReordering, kVTCompressionPropertyKey_AverageBitRate,
    kVTCompressionPropertyKey_ColorPrimaries, kVTCompressionPropertyKey_ExpectedFrameRate,
    kVTCompressionPropertyKey_MaxKeyFrameInterval, kVTCompressionPropertyKey_ProfileLevel,
    kVTCompressionPropertyKey_TransferFunction, kVTCompressionPropertyKey_YCbCrMatrix,
    kVTEncodeFrameOptionKey_ForceKeyFrame, kVTProfileLevel_H264_High_AutoLevel,
    kVTProfileLevel_H264_Main_AutoLevel,
};

use super::{Config, Frame, Packet, Profile, nv12};

/// What VideoToolbox's own thread has handed over, or the first thing that went wrong.
type Coded = Mutex<Result<Vec<Packet>, String>>;

pub struct Encoder {
    session: CFRetained<VTCompressionSession>,
    /// The session's callback has a pointer to it: it goes after the session does.
    coded: Box<Coded>,
    size: (usize, usize),
    fps: i32,
    next: i64,
}

// SAFETY: VideoToolbox's sessions can be used from any thread, one at a time, and `coded`
// is behind a lock.
unsafe impl Send for Encoder {}

/// Every Mac there's a Moxon for has one.
pub fn available() -> bool {
    true
}

fn check(status: i32, doing: &str) -> Result<(), String> {
    if status == 0 { Ok(()) } else { Err(format!("VideoToolbox: {doing}: error {status}")) }
}

impl Encoder {
    pub fn open(config: &Config) -> Result<Encoder, String> {
        let coded = Box::new(Mutex::new(Ok(Vec::new())));
        let format = CFNumber::new_i32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange as i32);
        // SAFETY: the framework's own constants, which are never written.
        let key = unsafe { kCVPixelBufferPixelFormatTypeKey };
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&[key], &[format.as_ref()]);
        let mut session = null_mut();
        // SAFETY: the callback's pointer lives until the session is invalidated, on drop.
        let status = unsafe {
            VTCompressionSession::create(
                None,
                config.width as i32,
                config.height as i32,
                kCMVideoCodecType_H264,
                None,
                Some(attributes.as_opaque()),
                None,
                Some(coded_one),
                (&raw const *coded).cast_mut().cast(),
                NonNull::from(&mut session),
            )
        };
        check(status, "opening an encoder")?;
        let session = NonNull::new(session).ok_or("VideoToolbox gave no encoder")?;
        // SAFETY: it's made for this caller, who has the one reference to it.
        let session = unsafe { CFRetained::from_raw(session) };
        let encoder = Encoder {
            session,
            coded,
            size: (config.width as usize, config.height as usize),
            fps: config.fps as i32,
            next: 0,
        };
        let number = |n: u32| CFNumber::new_i32(n.min(i32::MAX as u32) as i32);
        // SAFETY: as above; each property is given a value of its type.
        unsafe {
            let profile = match config.profile {
                Profile::Main => kVTProfileLevel_H264_Main_AutoLevel,
                Profile::High => kVTProfileLevel_H264_High_AutoLevel,
            };
            let off: &CFBoolean = kCFBooleanFalse.ok_or("no CFBoolean")?;
            encoder.set(kVTCompressionPropertyKey_ProfileLevel, profile)?;
            encoder.set(kVTCompressionPropertyKey_AllowFrameReordering, off)?;
            encoder.set(kVTCompressionPropertyKey_AverageBitRate, &number(config.bitrate))?;
            encoder.set(kVTCompressionPropertyKey_ExpectedFrameRate, &number(config.fps))?;
            encoder.set(kVTCompressionPropertyKey_MaxKeyFrameInterval, &number(config.keyframe_every))?;
            encoder
                .set(kVTCompressionPropertyKey_ColorPrimaries, kCVImageBufferColorPrimaries_ITU_R_709_2)?;
            encoder.set(
                kVTCompressionPropertyKey_TransferFunction,
                kCVImageBufferTransferFunction_ITU_R_709_2,
            )?;
            encoder.set(kVTCompressionPropertyKey_YCbCrMatrix, kCVImageBufferYCbCrMatrix_ITU_R_709_2)?;
            check(encoder.session.prepare_to_encode_frames(), "getting ready")?;
        }
        Ok(encoder)
    }

    /// # Safety
    /// `value` is of the type `key` takes.
    unsafe fn set(&self, key: &CFString, value: &CFType) -> Result<(), String> {
        // SAFETY: a compression session is a VTSession; the rest is the caller's promise.
        let status = unsafe { VTSessionSetProperty(self.session.as_ref(), key, Some(value)) };
        check(status, &key.to_string())
    }

    pub fn takes_dma_bufs(&self) -> bool {
        false
    }

    pub fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
        let picture = self.picture(&frame)?;
        // SAFETY: constants, as in `open`.
        let force = unsafe {
            let yes: &CFBoolean = kCFBooleanTrue.ok_or("no CFBoolean")?;
            CFDictionary::<CFString, CFType>::from_slices(
                &[kVTEncodeFrameOptionKey_ForceKeyFrame],
                &[yes.as_ref()],
            )
        };
        // The bitrate is by these times, not by `at`, which may be no time.
        // SAFETY: `picture` is retained for as long as it's needed, and `at` goes through
        // as a pointer that nothing follows.
        let status = unsafe {
            self.session.encode_frame(
                &picture,
                CMTime::new(self.next, self.fps),
                CMTime::new(1, self.fps),
                keyframe.then(|| force.as_opaque()),
                at as usize as *mut c_void,
                null_mut(),
            )
        };
        check(status, "coding a frame")?;
        self.next += 1;
        self.take()
    }

    pub fn finish(self) -> Result<Vec<Packet>, String> {
        // SAFETY: a plain call; an invalid time means all the frames.
        check(unsafe { self.session.complete_frames(kCMTimeInvalid) }, "finishing")?;
        self.take()
    }

    fn take(&self) -> Result<Vec<Packet>, String> {
        let mut coded = self.coded.lock().map_err(|_| "the encoder's thread failed")?;
        std::mem::replace(&mut *coded, Ok(Vec::new()))
    }

    /// `frame` in a buffer of the session's own.
    fn picture(&self, frame: &Frame) -> Result<CFRetained<CVPixelBuffer>, String> {
        let mut made = null_mut();
        // SAFETY: `made` is written once, with a reference that's ours.
        let picture = unsafe {
            let pool = self.session.pixel_buffer_pool().ok_or("VideoToolbox has no buffers")?;
            check(CVPixelBufferPool::create_pixel_buffer(None, &pool, NonNull::from(&mut made)), "a buffer")?;
            CFRetained::from_raw(NonNull::new(made).ok_or("VideoToolbox gave no buffer")?)
        };
        let how = CVPixelBufferLockFlags(0);
        // SAFETY: nothing else has the buffer. While it's locked each plane has its rows
        // times its stride of memory.
        unsafe {
            check(CVPixelBufferLockBaseAddress(&picture, how), "opening a buffer")?;
            let plane = |i| {
                let (stride, rows) = (
                    CVPixelBufferGetBytesPerRowOfPlane(&picture, i),
                    CVPixelBufferGetHeightOfPlane(&picture, i),
                );
                let start = CVPixelBufferGetBaseAddressOfPlane(&picture, i).cast::<u8>();
                (!start.is_null()).then(|| (std::slice::from_raw_parts_mut(start, stride * rows), stride))
            };
            let filled = match (plane(0), plane(1)) {
                (Some(luma), Some(chroma)) => nv12::fill_planes(luma, chroma, self.size, frame),
                _ => Err("the encoder's buffer has no memory".into()),
            };
            CVPixelBufferUnlockBaseAddress(&picture, how);
            filled?;
        }
        Ok(picture)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: once it returns the callback isn't called any more.
        unsafe { self.session.invalidate() };
    }
}

/// A frame came out, on a thread of VideoToolbox's.
unsafe extern "C-unwind" fn coded_one(
    coded: *mut c_void,
    at: *mut c_void,
    status: i32,
    _: VTEncodeInfoFlags,
    sample: *mut CMSampleBuffer,
) {
    // SAFETY: what `open` gave, which outlives the session.
    let coded = unsafe { &*coded.cast::<Coded>() };
    // SAFETY: VideoToolbox's, for as long as this runs.
    let sample = unsafe { sample.as_ref() };
    let packet = check(status, "coding a frame")
        .and_then(|()| annex_b(sample.ok_or("the encoder dropped a frame")?))
        .map(|(data, keyframe)| Packet { data, at: at as usize as u64, keyframe });
    let Ok(mut coded) = coded.lock() else { return };
    match (&mut *coded, packet) {
        (Ok(packets), Ok(p)) => packets.push(p),
        (Err(_), _) => {}
        (so_far, Err(e)) => *so_far = Err(e),
    }
}

/// `sample`'s units, a start code before each, and the parameter sets first if it's a
/// keyframe. VideoToolbox puts each unit's length before it instead, and keeps the
/// parameter sets apart.
fn annex_b(sample: &CMSampleBuffer) -> Result<(Vec<u8>, bool), String> {
    // SAFETY: getters, and a copy into as many bytes as there are.
    let (format, data) = unsafe {
        let block = sample.data_buffer().ok_or("a coded frame without data")?;
        let mut data = vec![0u8; block.data_length()];
        if let Some(to) = NonNull::new(data.as_mut_ptr()) {
            check(block.copy_data_bytes(0, data.len(), to.cast()), "reading a coded frame")?;
        }
        (sample.format_description().ok_or("a coded frame without a format")?, data)
    };
    let set = |i: usize| {
        let (mut start, mut size, mut length) = (null(), 0, 0);
        // SAFETY: the set belongs to `format`, and is copied before that goes.
        unsafe {
            let status = CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
                &format,
                i,
                &mut start,
                &mut size,
                null_mut(),
                &mut length,
            );
            check(status, "the parameter sets")?;
            Ok::<_, String>((std::slice::from_raw_parts(start, size).to_vec(), length))
        }
    };
    let ((sps, length), (pps, _)) = (set(0)?, set(1)?);
    let units = units(&data, length as usize)?;
    let keyframe = units.iter().any(|u| u.first().is_some_and(|b| b & 0x1f == 5));
    let mut out = Vec::with_capacity(data.len() + sps.len() + pps.len() + 16);
    let sets = [&sps[..], &pps[..]];
    for unit in sets.into_iter().filter(|_| keyframe).chain(units) {
        out.extend([0, 0, 0, 1]);
        out.extend(unit);
    }
    Ok((out, keyframe))
}

/// Split `data` into its units, each after its length in `length` bytes.
fn units(mut data: &[u8], length: usize) -> Result<Vec<&[u8]>, String> {
    let mut units = Vec::new();
    while !data.is_empty() {
        let (size, rest) = data.split_at_checked(length).filter(|_| length > 0).ok_or("a cut-off frame")?;
        let size = size.iter().fold(0, |n, &b| n << 8 | usize::from(b));
        let (unit, rest) = rest.split_at_checked(size).ok_or("a cut-off frame")?;
        units.push(unit);
        data = rest;
    }
    Ok(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_told_apart_by_their_lengths() {
        assert_eq!(units(&[0, 2, 7, 8, 0, 1, 9], 2).unwrap(), [&[7, 8][..], &[9]]);
        assert!(units(&[], 4).unwrap().is_empty());
        units(&[0, 3, 7, 8], 2).unwrap_err();
        units(&[0], 2).unwrap_err();
        units(&[1], 0).unwrap_err();
    }

    #[test]
    fn frames_come_out_in_order_with_keyframes_where_they_should_be() {
        let config = Config {
            width: 320,
            height: 180,
            fps: 30,
            bitrate: 1_000_000,
            keyframe_every: 10,
            profile: Profile::High,
        };
        let mut encoder = Encoder::open(&config).unwrap();
        let mut packets = Vec::new();
        for n in 0..25u64 {
            let y: Vec<u8> = (0..320 * 180).map(|i| (i as u64 * 7 / 5 + n * 3) as u8).collect();
            let uv = vec![128; 320 * 90];
            let frame = Frame::Nv12 { y: &y, y_stride: 320, uv: &uv, uv_stride: 320 };
            packets.extend(encoder.encode(frame, 100 + n * 2, n == 4).unwrap());
        }
        packets.extend(encoder.finish().unwrap());
        assert_eq!(
            packets.iter().map(|p| p.at).collect::<Vec<_>>(),
            Vec::from_iter((0..25).map(|n| 100 + n * 2))
        );
        let keyframes: Vec<_> = packets.iter().filter(|p| p.keyframe).map(|p| (p.at - 100) / 2).collect();
        assert_eq!(keyframes, [0, 4, 14, 24]);
        for p in &packets {
            assert_eq!(p.data[..4], [0, 0, 0, 1]);
            assert_eq!(p.data[4] & 0x1f == 7, p.keyframe, "its SPS first");
        }
    }
}
