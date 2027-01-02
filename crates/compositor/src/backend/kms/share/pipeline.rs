//! Scanout buffers to H.264 through the Pi's video hardware, zero-copy:
//!
//! ```text
//! scanout dma-buf (XRGB8888, display size)
//!   -> ISP (bcm2835-codec-isp):     scale + RGB to YUV420     [only if needed]
//!   -> encoder (bcm2835-codec-encode): H.264 Annex B
//! ```
//!
//! Each scanout buffer is one V4L2 buffer on the first stage's input queue, queued
//! as the same dma-buf the display shows. The ISP's output buffers are exported as
//! dma-bufs and queued on the encoder's input, so no pixel passes through the CPU.
//! The ISP step is skipped when the encoder can take the scanout buffers as they
//! are: the screen fits within the encoder's limit and it reads XRGB.
//!
//! For a part of the screen ([`Config::part`]) the first step is the camera's ISP
//! (bcm2835-isp) instead. It takes any rectangle of its input, which can change from one
//! frame to the next ([`Pipeline::show`]); `bcm2835-codec` only takes one from the top
//! left. It writes XRGB, which the encoder takes in any size: the rows YUV420 would need
//! between its planes, to fill the last macroblocks, aren't there.
//!
//! A frame carries its sequence number as its V4L2 timestamp, which both devices copy
//! from input to output, so each packet can be matched to when its frame was handed
//! over.
//!
//! The compositor must not draw into a scanout buffer the pipeline still holds:
//! [`Pipeline::holds`] says, and [`Pipeline::release`] waits.

use std::collections::HashMap;
use std::os::fd::{AsRawFd, OwnedFd};
use std::time::{Duration, Instant};

use h264_encoder::colour::{Colour, say};

use crate::film::Area;

use super::v4l2::{
    self, BUF_TYPE_VIDEO_CAPTURE as CAPTURE, BUF_TYPE_VIDEO_OUTPUT as OUTPUT, Device, PixFormat,
};

/// The encoder's largest frame (H.264 level 4.2 at 1080p: 8,160 macroblocks).
pub const ENCODER_MAX: (u32, u32) = (1920, 1080);
/// The least the camera's ISP takes of its input, each way.
pub const PART_MIN: u32 = 64;
const ISP_BUFFERS: u32 = 3;
const PACKET_BUFFERS: u32 = 4;
/// Room for one coded frame. A keyframe of a busy 1080p desktop at high quality fits.
const PACKET_BYTES: u32 = 2 << 20;

/// What the pixels are. `bcm2835-codec` makes BT.601 YUV whichever way the RGB is
/// converted, and says otherwise or nothing:
///
/// - The ISP writes full range (JFIF's), whatever colorimetry V4L2 asks it for, and the
///   encoder's SPS then has no video signal type. A player assumes limited range and shows
///   darks too dark and lights too bright.
/// - When the encoder reads RGB itself (a screen that fits, no ISP), it converts to
///   limited-range BT.601 but its SPS says BT.709, which shifts saturated colours.
///
/// Both were measured on a Pi 4 against the scanout buffer's own pixels. So: the BT.601
/// matrix, and sRGB's primaries (BT.709's) and transfer.
const BT601: Colour = Colour { full_range: false, primaries: 1, transfer: 13, matrix: 6 };

/// What to encode and how.
pub struct Config {
    /// The scanout buffers: size, row pitch, and one dma-buf each.
    pub source: (u32, u32),
    pub pitch: u32,
    /// The size of the coded stream.
    pub stream: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
    /// A keyframe every this many frames.
    pub keyframe_every: u32,
    /// Go through the ISP even when the encoder could read the buffers itself.
    pub force_isp: bool,
    /// The part of the buffers to code, at least [`PART_MIN`] each way; `None` for all.
    pub part: Option<Area>,
}

/// One coded frame.
pub struct Packet {
    pub data: Vec<u8>,
    /// What [`Pipeline::submit`] was given with the frame.
    pub seq: u64,
    pub keyframe: bool,
    /// From handing the scanout buffer over to the coded bytes coming back.
    pub latency: Duration,
    /// Of `latency`: until the ISP had finished (zero without it).
    pub isp: Duration,
}

/// The first stage: the ISP if there is one, else the encoder.
struct Isp {
    dev: Device,
    /// The camera's ISP has another node for what it makes.
    made: Option<Device>,
    /// Whether that's YUV, which is full range.
    yuv: bool,
    /// The part of its input it takes, if not all.
    part: Option<Area>,
    /// The ISP's output buffers, exported for the encoder, and their length.
    exported: Vec<OwnedFd>,
    length: u32,
    bytes: u32,
    /// Output buffers queued on the ISP and not yet filled.
    queued: usize,
}

impl Isp {
    /// The node whose CAPTURE queue has what it makes.
    fn out(&self) -> &Device {
        self.made.as_ref().unwrap_or(&self.dev)
    }

    fn take(&mut self, part: Area) -> Result<(), String> {
        if self.part != Some(part) {
            let want = v4l2::Rect { left: part.x as i32, top: part.y as i32, width: part.w, height: part.h };
            let got = self.dev.set_selection(OUTPUT, v4l2::SEL_TGT_CROP, want)?;
            if got != want {
                return Err(format!("{} took {got:?} of the screen, not {want:?}", self.dev.card));
            }
            self.part = Some(part);
        }
        Ok(())
    }
}

pub struct Pipeline {
    pub isp_card: Option<String>,
    pub encoder_card: String,
    pub input_format: u32,
    pub stream: (u32, u32),
    /// Controls the encoder refused, and why: findings, not failures.
    pub warnings: Vec<String>,
    isp: Option<Isp>,
    enc: Device,
    packets: Vec<v4l2::Mapped>,
    sources: Vec<OwnedFd>,
    source_length: u32,
    source_bytes: u32,
    /// For each scanout buffer, the frame it holds while the first stage reads it.
    held: Vec<Option<u64>>,
    /// Encoder input buffers in use (with the ISP; without it, `held` covers them).
    enc_busy: Vec<bool>,
    submitted: HashMap<u64, (Instant, Option<Instant>)>,
}

/// Pick the first of `wanted` that `offered` contains.
pub fn pick(offered: &[u32], wanted: &[u32]) -> Option<u32> {
    wanted.iter().copied().find(|w| offered.contains(w))
}

impl Pipeline {
    pub fn new(config: &Config, sources: Vec<OwnedFd>) -> Result<Pipeline, String> {
        let enc = v4l2::find("bcm2835-codec-encode")?;
        let enc_inputs: Vec<u32> = enc.formats(OUTPUT).into_iter().map(|(f, _)| f).collect();
        if !enc.formats(CAPTURE).iter().any(|(f, _)| *f == v4l2::PIX_FMT_H264) {
            return Err(format!("{} ({}) doesn't produce H.264", enc.path, enc.card));
        }
        let fits = config.stream == config.source;
        let rgb = pick(&enc_inputs, &v4l2::SCANOUT_FORMATS);
        let direct = rgb.filter(|_| fits && !config.force_isp && config.part.is_none());
        let source_length =
            sources.first().map(|fd| v4l2::dmabuf_size(fd.as_raw_fd())).transpose()?.unwrap_or(0);
        let (w, h) = config.source;
        let (sw, sh) = config.stream;
        let mut warnings = Vec::new();

        // The encoder's coded side first, then its raw side (the stateful encoder order).
        enc.set_format(
            CAPTURE,
            PixFormat {
                width: sw,
                height: sh,
                pixelformat: v4l2::PIX_FMT_H264,
                sizeimage: PACKET_BYTES,
                ..Default::default()
            },
        )?;

        let (isp, input_format, source_bytes) = match (direct, config.part) {
            (_, Some(part)) => {
                let mid = rgb.ok_or("the encoder doesn't take RGB")?;
                let isp = v4l2::named("bcm2835-isp-output0")?;
                let made = v4l2::named("bcm2835-isp-capture0")?;
                let format = v4l2::PIX_FMT_XBGR32;
                let got = isp.set_format(OUTPUT, raw(w, h, format, config.pitch, v4l2::COLORSPACE_SRGB))?;
                check_source(&got, config.pitch, source_length, &isp)?;
                let enc_in = enc.set_format(OUTPUT, raw(sw, sh, mid, 0, v4l2::COLORSPACE_SRGB))?;
                // Asked for the same as it reads, it swaps red and blue: checked on a Pi 4
                // with the 6.18 kernel, by `share-probe --part`.
                let want = PixFormat {
                    sizeimage: enc_in.sizeimage,
                    ..raw(sw, sh, v4l2::PIX_FMT_RGBX32, enc_in.bytesperline, v4l2::COLORSPACE_SRGB)
                };
                let out = made.set_format(CAPTURE, want)?;
                let enc_in =
                    enc.set_format(OUTPUT, raw(sw, sh, mid, out.bytesperline, v4l2::COLORSPACE_SRGB))?;
                if (out.width, out.height, out.bytesperline) != (sw, sh, enc_in.bytesperline)
                    || enc_in.sizeimage > out.sizeimage
                {
                    return Err(format!(
                        "the ISP makes {}x{}, {} bytes/row, {} bytes; the encoder takes {sw}x{sh}, {} and {}",
                        out.width,
                        out.height,
                        out.bytesperline,
                        out.sizeimage,
                        enc_in.bytesperline,
                        enc_in.sizeimage
                    ));
                }
                let n = made.request_buffers(CAPTURE, v4l2::MEMORY_MMAP, ISP_BUFFERS)?;
                let exported = (0..n).map(|i| made.export(CAPTURE, i)).collect::<Result<Vec<_>, _>>()?;
                let length = made.buffer_length(CAPTURE, 0)?;
                isp.request_buffers(OUTPUT, v4l2::MEMORY_DMABUF, sources.len() as u32)?;
                let mut stage = Isp {
                    dev: isp,
                    made: Some(made),
                    yuv: false,
                    part: None,
                    exported,
                    length,
                    bytes: enc_in.sizeimage,
                    queued: 0,
                };
                stage.take(part)?;
                (Some(stage), format, got.sizeimage)
            }
            (Some(format), None) => {
                let got = enc.set_format(OUTPUT, raw(w, h, format, config.pitch, v4l2::COLORSPACE_SRGB))?;
                check_source(&got, config.pitch, source_length, &enc)?;
                (None, format, got.sizeimage)
            }
            (None, None) => {
                let mid = pick(&enc_inputs, &[v4l2::PIX_FMT_YUV420, v4l2::PIX_FMT_NV12])
                    .ok_or("the encoder takes neither YUV420 nor NV12")?;
                let isp = v4l2::find("bcm2835-codec-isp")?;
                let isp_inputs: Vec<u32> = isp.formats(OUTPUT).into_iter().map(|(f, _)| f).collect();
                let format = pick(&isp_inputs, &v4l2::SCANOUT_FORMATS).ok_or_else(|| {
                    format!(
                        "the ISP reads none of the scanout formats; it reads {}",
                        isp_inputs.iter().map(|&f| v4l2::fourcc_name(f)).collect::<Vec<_>>().join(" ")
                    )
                })?;
                let got = isp.set_format(OUTPUT, raw(w, h, format, config.pitch, v4l2::COLORSPACE_SRGB))?;
                check_source(&got, config.pitch, source_length, &isp)?;
                let source_bytes = got.sizeimage;
                // The ISP writes full-range BT.601 (JFIF's) whatever is asked for here:
                // on the Pi 4 neither the colour space nor V4L2_PIX_FMT_FLAG_SET_CSC with
                // limited range changed a pixel. So say JPEG, which is what it is, and
                // let the stream say so too ([`BT601`]).
                let out = isp.set_format(CAPTURE, raw(sw, sh, mid, 0, v4l2::COLORSPACE_JPEG))?;
                if (out.width, out.height) != (sw, sh) {
                    return Err(format!("the ISP made {}x{}, not {sw}x{sh}", out.width, out.height));
                }
                let enc_in =
                    enc.set_format(OUTPUT, raw(sw, sh, mid, out.bytesperline, v4l2::COLORSPACE_JPEG))?;
                if enc_in.bytesperline != out.bytesperline || enc_in.sizeimage > out.sizeimage {
                    return Err(format!(
                        "ISP and encoder disagree on the frame: ISP {} bytes/row, {} bytes; encoder {} and {}",
                        out.bytesperline, out.sizeimage, enc_in.bytesperline, enc_in.sizeimage
                    ));
                }
                let n = isp.request_buffers(CAPTURE, v4l2::MEMORY_MMAP, ISP_BUFFERS)?;
                let exported = (0..n).map(|i| isp.export(CAPTURE, i)).collect::<Result<Vec<_>, _>>()?;
                let length = isp.buffer_length(CAPTURE, 0)?;
                isp.request_buffers(OUTPUT, v4l2::MEMORY_DMABUF, sources.len() as u32)?;
                let stage = Isp {
                    dev: isp,
                    made: None,
                    yuv: true,
                    part: None,
                    exported,
                    length,
                    bytes: enc_in.sizeimage,
                    queued: 0,
                };
                (Some(stage), format, source_bytes)
            }
        };

        // Rate control and stream shape. A refused control is reported, not fatal.
        let mut ctrl = |id, value, name: &str| {
            if let Err(e) = enc.set_ctrl(id, value) {
                warnings.push(format!("{name}: {e}"));
            }
        };
        ctrl(v4l2::CID_BITRATE_MODE, v4l2::BITRATE_MODE_VBR, "bitrate mode");
        ctrl(v4l2::CID_BITRATE, config.bitrate as i32, "bitrate");
        ctrl(v4l2::CID_H264_PROFILE, v4l2::H264_PROFILE_HIGH, "H.264 profile");
        ctrl(v4l2::CID_H264_LEVEL, v4l2::H264_LEVEL_4_2, "H.264 level");
        ctrl(v4l2::CID_H264_I_PERIOD, config.keyframe_every as i32, "keyframe period");
        // SPS and PPS before every keyframe, so a viewer can join at any keyframe.
        ctrl(v4l2::CID_REPEAT_SEQ_HEADER, 1, "repeat SPS/PPS");
        if let Err(e) = enc.set_frame_rate(config.fps) {
            warnings.push(format!("frame rate: {e}"));
        }

        let enc_inputs = match &isp {
            Some(s) => s.exported.len() as u32,
            None => sources.len() as u32,
        };
        enc.request_buffers(OUTPUT, v4l2::MEMORY_DMABUF, enc_inputs)?;
        let n = enc.request_buffers(CAPTURE, v4l2::MEMORY_MMAP, PACKET_BUFFERS)?;
        let packets = (0..n).map(|i| enc.map(CAPTURE, i)).collect::<Result<Vec<_>, _>>()?;
        for i in 0..n {
            enc.queue_mmap(CAPTURE, i, 0, 0)?;
        }
        enc.stream_on(OUTPUT)?;
        enc.stream_on(CAPTURE)?;
        let mut isp = isp;
        if let Some(s) = &mut isp {
            for i in 0..s.exported.len() as u32 {
                s.out().queue_mmap(CAPTURE, i, 0, 0)?;
            }
            s.queued = s.exported.len();
            s.dev.stream_on(OUTPUT)?;
            s.out().stream_on(CAPTURE)?;
        }

        Ok(Pipeline {
            isp_card: isp.as_ref().map(|s| format!("{} ({})", s.dev.card, s.dev.path)),
            encoder_card: format!("{} ({})", enc.card, enc.path),
            input_format,
            stream: config.stream,
            warnings,
            enc_busy: vec![false; enc_inputs as usize],
            held: vec![None; sources.len()],
            isp,
            enc,
            packets,
            sources,
            source_length,
            source_bytes,
            submitted: HashMap::new(),
        })
    }

    /// The pipeline is still reading scanout buffer `index`.
    pub fn holds(&self, index: usize) -> bool {
        self.held[index].is_some()
    }

    /// Scanout buffer `index` could be handed over now: the pipeline isn't reading it
    /// already, and the first stage has somewhere to put the result.
    pub fn has_room(&self, index: usize) -> bool {
        if self.holds(index) {
            return false;
        }
        // An ISP input with no output buffer to go to would sit in the queue,
        // keeping the scanout buffer from the compositor.
        let in_isp = self.in_isp();
        self.isp.as_ref().is_none_or(|s| s.queued > in_isp)
    }

    /// Frames the ISP has: it reads them, or hasn't handed over what it made.
    fn in_isp(&self) -> usize {
        let held = self.held.iter().filter(|h| h.is_some()).count();
        held.max(self.submitted.values().filter(|(_, made)| made.is_none()).count())
    }

    /// Code `part` of the frames handed over from now on, in a pipeline made for a part.
    pub fn show(&mut self, part: Area) -> Result<(), String> {
        self.isp.as_mut().filter(|s| s.made.is_some()).map_or(Ok(()), |s| s.take(part))
    }

    /// Hand over scanout buffer `index`, holding frame `seq`. Returns false, and
    /// drops the frame, if the next stage has no room (the encoder is behind).
    pub fn submit(&mut self, index: usize, seq: u64) -> Result<bool, String> {
        if !self.has_room(index) {
            return Ok(false);
        }
        let fd = self.sources[index].as_raw_fd();
        match &self.isp {
            Some(s) => {
                s.dev.queue_dmabuf(OUTPUT, index as u32, fd, self.source_bytes, self.source_length, seq)?
            }
            None => {
                self.enc.queue_dmabuf(OUTPUT, index as u32, fd, self.source_bytes, self.source_length, seq)?
            }
        }
        self.held[index] = Some(seq);
        self.submitted.insert(seq, (Instant::now(), None));
        Ok(true)
    }

    /// Ask for the next frame to be a keyframe (a viewer joined).
    pub fn force_keyframe(&self) -> Result<(), String> {
        self.enc.set_ctrl(v4l2::CID_FORCE_KEY_FRAME, 1)
    }

    /// Wait up to `timeout` for either device, then move every finished buffer on.
    /// Returns the coded frames that came out.
    pub fn pump(&mut self, timeout: Duration) -> Result<Vec<Packet>, String> {
        let mut fds =
            vec![libc::pollfd { fd: self.enc.raw_fd(), events: libc::POLLIN | libc::POLLOUT, revents: 0 }];
        if let Some(s) = &self.isp {
            fds.push(libc::pollfd { fd: s.dev.raw_fd(), events: libc::POLLIN | libc::POLLOUT, revents: 0 });
            if let Some(made) = &s.made {
                fds.push(libc::pollfd { fd: made.raw_fd(), events: libc::POLLIN, revents: 0 });
            }
        }
        if self.in_flight() {
            let ms = timeout.as_millis().min(i32::MAX as u128) as i32;
            // SAFETY: `fds` is a live array of pollfds of the length given.
            unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        }
        let mut out = Vec::new();
        // ISP: a finished input frees a scanout buffer; a finished output feeds the encoder.
        if let Some(s) = &mut self.isp {
            while let Some(d) = s.dev.dequeue(OUTPUT, v4l2::MEMORY_DMABUF)? {
                self.held[d.index as usize] = None;
            }
            while let Some(d) = s.out().dequeue(CAPTURE, v4l2::MEMORY_MMAP)? {
                s.queued -= 1;
                if let Some(t) = self.submitted.get_mut(&d.stamp) {
                    t.1 = Some(Instant::now());
                }
                let i = d.index as usize;
                let fd = s.exported[i].as_raw_fd();
                self.enc.queue_dmabuf(OUTPUT, d.index, fd, s.bytes, s.length, d.stamp)?;
                self.enc_busy[i] = true;
            }
        }
        // Encoder: a finished input goes back to the ISP (or frees a scanout buffer).
        while let Some(d) = self.enc.dequeue(OUTPUT, v4l2::MEMORY_DMABUF)? {
            match &mut self.isp {
                Some(s) => {
                    self.enc_busy[d.index as usize] = false;
                    s.out().queue_mmap(CAPTURE, d.index, 0, 0)?;
                    s.queued += 1;
                }
                None => self.held[d.index as usize] = None,
            }
        }
        while let Some(d) = self.enc.dequeue(CAPTURE, v4l2::MEMORY_MMAP)? {
            let now = Instant::now();
            let (sent, isp_done) = self.submitted.remove(&d.stamp).unwrap_or((now, None));
            if d.bytesused > 0 && d.flags & v4l2::BUF_FLAG_ERROR == 0 {
                let data = self.packets[d.index as usize].bytes(d.bytesused as usize);
                out.push(Packet {
                    seq: d.stamp,
                    // Full range from the ISP, limited from the encoder's own conversion.
                    data: say(data, Colour { full_range: self.isp.as_ref().is_some_and(|s| s.yuv), ..BT601 })
                        .unwrap_or_else(|| data.to_vec()),
                    keyframe: d.flags & v4l2::BUF_FLAG_KEYFRAME != 0,
                    latency: now - sent,
                    isp: isp_done.map_or(Duration::ZERO, |t| t - sent),
                });
            }
            self.enc.queue_mmap(CAPTURE, d.index, 0, 0)?;
        }
        Ok(out)
    }

    /// The devices to `poll()` for finished buffers, each only while it has work:
    /// a memory-to-memory device with nothing queued on either side reports an error
    /// at once, which would spin a poll loop. The encoder always has packet buffers
    /// queued, so it's safe whenever frames are in flight; the ISP only while it
    /// reads a scanout buffer. Readable or writable both mean "call [`Pipeline::pump`]".
    pub fn poll_fds(&self) -> Vec<libc::pollfd> {
        let entry = |fd| libc::pollfd { fd, events: libc::POLLIN | libc::POLLOUT, revents: 0 };
        let mut fds = Vec::new();
        if self.in_flight() {
            fds.push(entry(self.enc.raw_fd()));
        }
        if let Some(s) = &self.isp
            && self.held.iter().any(Option::is_some)
        {
            fds.push(entry(s.dev.raw_fd()));
        }
        if let Some(made) = self.isp.as_ref().and_then(|s| s.made.as_ref())
            && self.in_isp() > 0
        {
            fds.push(libc::pollfd { fd: made.raw_fd(), events: libc::POLLIN, revents: 0 });
        }
        fds
    }

    /// Scanout buffer `index`'s dma-buf.
    pub fn source_fd(&self, index: usize) -> std::os::fd::RawFd {
        self.sources[index].as_raw_fd()
    }

    /// Frames handed over that haven't come out coded yet.
    pub fn in_flight(&self) -> bool {
        !self.submitted.is_empty() || self.held.iter().any(Option::is_some) || self.enc_busy.contains(&true)
    }

    /// Wait until scanout buffer `index` is free to draw into, collecting any
    /// packets meanwhile. Gives up after a second: the hardware has stalled.
    pub fn release(&mut self, index: usize, packets: &mut Vec<Packet>) -> Result<Duration, String> {
        let start = Instant::now();
        while self.holds(index) {
            if start.elapsed() > Duration::from_secs(1) {
                return Err(format!("scanout buffer {index} still held by the video hardware after 1 s"));
            }
            packets.extend(self.pump(Duration::from_millis(5))?);
        }
        Ok(start.elapsed())
    }

    /// Collect what's still in flight, for up to `limit`.
    pub fn drain(&mut self, limit: Duration) -> Result<Vec<Packet>, String> {
        let start = Instant::now();
        let mut out = Vec::new();
        while self.in_flight() && start.elapsed() < limit {
            out.extend(self.pump(Duration::from_millis(10))?);
        }
        Ok(out)
    }
}

impl Drop for Pipeline {
    fn drop(&mut self) {
        if let Some(s) = &self.isp {
            let _ = s.dev.stream_off(OUTPUT);
            let _ = s.out().stream_off(CAPTURE);
        }
        let _ = self.enc.stream_off(OUTPUT);
        let _ = self.enc.stream_off(CAPTURE);
    }
}

fn raw(width: u32, height: u32, pixelformat: u32, bytesperline: u32, colorspace: u32) -> PixFormat {
    PixFormat {
        width,
        height,
        pixelformat,
        bytesperline,
        colorspace,
        field: v4l2::FIELD_NONE,
        ..Default::default()
    }
}

/// The device must read the scanout buffers as they are: their pitch, and no more
/// bytes than a buffer has.
fn check_source(got: &PixFormat, pitch: u32, length: u32, dev: &Device) -> Result<(), String> {
    if got.bytesperline != pitch {
        return Err(format!(
            "{} wants {} bytes per row; the scanout buffers have {pitch}",
            dev.card, got.bytesperline
        ));
    }
    if got.sizeimage > length {
        return Err(format!(
            "{} wants {} bytes per frame ({} rows, padded); a scanout buffer has {length}",
            dev.card, got.sizeimage, got.height
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_first_wanted_format_offered() {
        let offered = [v4l2::PIX_FMT_YUV420, v4l2::PIX_FMT_RGBA32];
        assert_eq!(pick(&offered, &v4l2::SCANOUT_FORMATS), Some(v4l2::PIX_FMT_RGBA32));
        assert_eq!(pick(&[v4l2::PIX_FMT_NV12], &v4l2::SCANOUT_FORMATS), None);
    }
}
