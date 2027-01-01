//! The Pi 4's encoder (`bcm2835-codec-encode`), a stateful V4L2 memory-to-memory device.

use std::collections::VecDeque;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use v4l2::annexb;
use v4l2::{
    BUF_TYPE_VIDEO_CAPTURE as CAPTURE, BUF_TYPE_VIDEO_OUTPUT as OUTPUT, Device, MEMORY_DMABUF, MEMORY_MMAP,
    Mapped, PixFormat, Rect,
};

use super::nv12::{self, Layout};
use super::{Config, Frame, Packet, Profile};

const CARD: &str = "bcm2835-codec-encode";
const PACKET_BUFFERS: u32 = 4;
/// Room for one coded frame.
const PACKET_BYTES: u32 = 2 << 20;
/// How long it may take over a frame before it's taken to have stalled.
const PATIENCE: Duration = Duration::from_secs(2);

/// The side frames go in at, set up once the first says how they come.
enum Input {
    Memory(Mapped),
    DmaBuf,
}

/// Whether this is a Pi with its encoder.
pub fn available() -> bool {
    v4l2::find(CARD).is_ok()
}

pub struct Encoder {
    dev: Device,
    size: (usize, usize),
    /// How it wants its frames, and how many bytes each has.
    layout: Layout,
    bytes: u32,
    input: Option<Input>,
    packets: Vec<Mapped>,
    /// The frames whose packets are to come, oldest first.
    coding: VecDeque<u64>,
    /// Parameter sets that came by themselves, for the packet they belong to.
    ahead: Vec<u8>,
}

impl Encoder {
    pub fn open(config: &Config) -> Result<Encoder, String> {
        let dev = v4l2::find(CARD)?;
        let (width, height) = (config.width, config.height);
        // The coded side first, then the raw one: the order the interface lays down.
        dev.set_format(
            CAPTURE,
            PixFormat {
                width,
                height,
                pixelformat: v4l2::PIX_FMT_H264,
                sizeimage: PACKET_BYTES,
                ..Default::default()
            },
        )?;
        let (layout, bytes) = set_raw(&dev, width, height, 0)?;

        let profile = match config.profile {
            Profile::Main => v4l2::H264_PROFILE_MAIN,
            Profile::High => v4l2::H264_PROFILE_HIGH,
        };
        // What callers are promised: its failing is an error.
        dev.set_ctrl(v4l2::CID_H264_PROFILE, profile)?;
        dev.set_ctrl(v4l2::CID_H264_I_PERIOD, config.keyframe_every as i32)?;
        dev.set_ctrl(v4l2::CID_REPEAT_SEQ_HEADER, 1)?;
        dev.set_ctrl(v4l2::CID_BITRATE, config.bitrate as i32)?;
        for (id, value, name) in [
            (v4l2::CID_BITRATE_MODE, v4l2::BITRATE_MODE_VBR, "bitrate mode"),
            (v4l2::CID_H264_LEVEL, v4l2::H264_LEVEL_4_2, "level"),
        ] {
            if let Err(e) = dev.set_ctrl(id, value) {
                log::warn!("h264-encoder: {name}: {e}");
            }
        }
        if let Err(e) = dev.set_frame_rate(config.fps) {
            log::warn!("h264-encoder: frame rate: {e}");
        }

        let count = dev.request_buffers(CAPTURE, MEMORY_MMAP, PACKET_BUFFERS)?;
        let packets = (0..count).map(|i| dev.map(CAPTURE, i)).collect::<Result<Vec<_>, _>>()?;
        for i in 0..count {
            dev.queue_mmap(CAPTURE, i, 0, 0)?;
        }
        Ok(Encoder {
            dev,
            size: (width as usize, height as usize),
            layout,
            bytes,
            input: None,
            packets,
            coding: VecDeque::new(),
            ahead: Vec::new(),
        })
    }

    pub fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
        if self.input.is_none() {
            if let Frame::DmaBuf { stride, rows, .. } = frame {
                self.lay_out(stride, rows)?;
            }
            self.start(matches!(frame, Frame::DmaBuf { .. }))?;
        }
        let memory = match (&mut self.input, &frame) {
            (Some(Input::Memory(buffer)), Frame::Nv12 { .. } | Frame::Planar { .. }) => {
                nv12::fill(buffer.bytes_mut(), self.layout, self.size, &frame)?;
                MEMORY_MMAP
            }
            (Some(Input::DmaBuf), Frame::DmaBuf { stride, rows, .. }) => {
                let is = Layout { stride: *stride as usize, rows: *rows as usize };
                if is != self.layout {
                    return Err(format!(
                        "the encoder reads frames laid out as {:?}, not {is:?}",
                        self.layout
                    ));
                }
                MEMORY_DMABUF
            }
            _ => return Err("an encoder takes either dma-bufs or frames in memory, not both".into()),
        };
        if keyframe {
            self.dev.set_ctrl(v4l2::CID_FORCE_KEY_FRAME, 1)?;
        }
        match frame {
            Frame::DmaBuf { fd, .. } => {
                let length = v4l2::dmabuf_size(fd.as_raw_fd())?;
                if length < self.bytes {
                    return Err(format!("the dma-buf has {length} bytes; a frame is {}", self.bytes));
                }
                self.dev.queue_dmabuf(OUTPUT, 0, fd.as_raw_fd(), self.bytes, length, 0)?;
            }
            _ => self.dev.queue_mmap(OUTPUT, 0, self.bytes, 0)?,
        }
        self.coding.push_back(at);
        let started = Instant::now();
        let mut out = Vec::new();
        loop {
            self.collect(&mut out)?;
            if self.dev.dequeue(OUTPUT, memory)?.is_some() {
                return Ok(out);
            }
            self.wait(started, libc::POLLIN | libc::POLLOUT)?;
        }
    }

    pub fn finish(mut self) -> Result<Vec<Packet>, String> {
        let mut out = Vec::new();
        let mut last = Instant::now();
        loop {
            let had = out.len();
            self.collect(&mut out)?;
            if self.coding.is_empty() {
                return Ok(out);
            }
            if out.len() > had {
                last = Instant::now();
            }
            self.wait(last, libc::POLLIN)?;
        }
    }

    /// Have frames read as they're laid out in the caller's dma-bufs, whose padding may
    /// not be what the encoder would choose: the Pi's decoder writes 1080p in 1088 rows.
    fn lay_out(&mut self, stride: u32, rows: u32) -> Result<(), String> {
        let wanted = Layout { stride: stride as usize, rows: rows as usize };
        if self.layout == wanted {
            return Ok(());
        }
        let (w, h) = self.size;
        if wanted.stride < w || wanted.rows < h {
            return Err(format!("a {w}x{h} frame can't be laid out as {wanted:?}"));
        }
        let (layout, bytes) = set_raw(&self.dev, w as u32, rows, stride)?;
        if layout != wanted {
            return Err(format!("the encoder reads frames laid out as {layout:?}, not {wanted:?}"));
        }
        let picture = Rect { left: 0, top: 0, width: w as u32, height: h as u32 };
        let took = self.dev.set_selection(OUTPUT, v4l2::SEL_TGT_CROP, picture)?;
        if (took.left, took.top, took.width, took.height) != (0, 0, picture.width, picture.height) {
            return Err(format!("the encoder would code {took:?} of each frame, not {picture:?}"));
        }
        (self.layout, self.bytes) = (layout, bytes);
        Ok(())
    }

    fn start(&mut self, dma_bufs: bool) -> Result<(), String> {
        let memory = if dma_bufs { MEMORY_DMABUF } else { MEMORY_MMAP };
        if self.dev.request_buffers(OUTPUT, memory, 1)? == 0 {
            return Err(format!("{} gave no buffer for frames", self.dev.card));
        }
        self.input = Some(if dma_bufs { Input::DmaBuf } else { Input::Memory(self.dev.map(OUTPUT, 0)?) });
        // The firmware has little memory for video, and decoders take it from there too.
        self.dev
            .stream_on(OUTPUT)
            .map_err(|e| format!("the video chip has no room for it: close any other video ({e})"))?;
        self.dev.stream_on(CAPTURE)
    }

    /// Wait for the device to have something, though not past [`PATIENCE`] since `since`.
    fn wait(&self, since: Instant, events: libc::c_short) -> Result<(), String> {
        let left = PATIENCE.checked_sub(since.elapsed()).ok_or("the video encoder has stalled")?;
        let mut fd = libc::pollfd { fd: self.dev.raw_fd(), events, revents: 0 };
        // SAFETY: one live pollfd, as the count says.
        unsafe { libc::poll(&mut fd, 1, left.as_millis() as i32 + 1) };
        Ok(())
    }

    /// Take the packets that are ready.
    fn collect(&mut self, out: &mut Vec<Packet>) -> Result<(), String> {
        while let Some(d) = self.dev.dequeue(CAPTURE, MEMORY_MMAP)? {
            let data = self.packets[d.index as usize].bytes(d.bytesused as usize).to_vec();
            self.dev.queue_mmap(CAPTURE, d.index, 0, 0)?;
            if d.flags & v4l2::BUF_FLAG_ERROR != 0 {
                return Err("the video encoder couldn't code a frame".into());
            }
            if data.is_empty() {
                continue;
            }
            self.ahead.extend(&data);
            if !annexb::has_picture(&data) {
                continue;
            }
            let at = self.coding.pop_front().ok_or("the video encoder made more frames than it was given")?;
            let data = std::mem::take(&mut self.ahead);
            out.push(Packet { keyframe: annexb::is_keyframe(&data), data, at });
        }
        Ok(())
    }
}

/// Set the raw side to NV12, with rows of `stride` bytes or, for 0, what the encoder
/// likes. Returns how it takes frames, and the bytes in one.
fn set_raw(dev: &Device, width: u32, height: u32, stride: u32) -> Result<(Layout, u32), String> {
    let raw = dev.set_format(
        OUTPUT,
        PixFormat {
            width,
            height,
            pixelformat: v4l2::PIX_FMT_NV12,
            field: v4l2::FIELD_NONE,
            bytesperline: stride,
            colorspace: v4l2::COLORSPACE_REC709,
            ..Default::default()
        },
    )?;
    if raw.pixelformat != v4l2::PIX_FMT_NV12 {
        return Err(format!("{} ({}) doesn't read NV12", dev.path, dev.card));
    }
    // An NV12 frame is one and a half times its luma, padding and all.
    let rows = raw.sizeimage / raw.bytesperline.max(1) * 2 / 3;
    if raw.bytesperline < width || rows < height {
        return Err(format!("{}: {width}x{height} became {raw:?}", dev.card));
    }
    Ok((Layout { stride: raw.bytesperline as usize, rows: rows as usize }, raw.sizeimage))
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.dev.stream_off(OUTPUT);
        let _ = self.dev.stream_off(CAPTURE);
    }
}
