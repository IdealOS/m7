//! The Pi 4's H.264 decoder (`bcm2835-codec-decode`), a stateful V4L2
//! memory-to-memory device, driven in the order the kernel's stateful decoder
//! interface lays down:
//!
//! 1. The coded side (OUTPUT) is set to H.264, given buffers and started. Access
//!    units go in, one per buffer, and come back free once the decoder has read them.
//! 2. When it has parsed an SPS, the decoder raises a source change. Only then are the
//!    frame size, the padding and the number of reference frames known, so the
//!    caller reads them ([`Decoder::geometry`]), picks a raw format, and starts the
//!    raw side (CAPTURE) with buffers of the codec's own memory or of the caller's.
//! 3. Decoded frames come back on CAPTURE in display order, each with the timestamp
//!    of the access unit it came from. The caller hands each buffer back with
//!    [`Decoder::requeue`] once the display has let go of it.
//! 4. At the end, a stop command drains the frames still inside; the last CAPTURE
//!    buffer comes back flagged LAST.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use crate as v4l2;
use crate::{
    BUF_TYPE_VIDEO_CAPTURE as CAPTURE, BUF_TYPE_VIDEO_OUTPUT as OUTPUT, Device, DeviceEvent, MEMORY_DMABUF,
    MEMORY_MMAP, Mapped, PixFormat, Rect,
};

pub const DECODER_CARD: &str = "bcm2835-codec-decode";
/// Coded input buffers. Each holds one access unit.
const INPUT_BUFFERS: u32 = 8;
/// Room for one access unit: a 1080p keyframe at a high bitrate fits.
const INPUT_BYTES: u32 = 2 << 20;

/// The raw frames' layout, read after the source change.
#[derive(Clone, Copy, Debug)]
pub struct Geometry {
    /// The CAPTURE format the decoder proposes: coded (padded) size and layout.
    pub format: PixFormat,
    /// The part of each frame holding the picture.
    pub visible: Rect,
    /// CAPTURE buffers the decoder needs at least.
    pub min_buffers: u32,
}

/// A decoded frame: the CAPTURE buffer holding it, and its access unit's stamp.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub index: u32,
    pub stamp: u64,
}

pub struct Decoder {
    pub dev: Device,
    inputs: Vec<Mapped>,
    free_inputs: Vec<u32>,
    capture_memory: u32,
    /// For DMABUF capture: each buffer's fd and length, to queue it again.
    capture_fds: Vec<(OwnedFd, u32)>,
    pub capture_started: bool,
    stopping: bool,
    /// The LAST buffer has come back: every frame is out.
    pub finished: bool,
    /// Frames the decoder flagged as corrupt.
    pub errors: u32,
    /// CAPTURE buffers handed back after the end, to queue again if it starts over.
    parked: Vec<u32>,
}

impl Decoder {
    pub fn open() -> Result<Decoder, String> {
        let dev = v4l2::find(DECODER_CARD)?;
        if !dev.formats(OUTPUT).iter().any(|(f, _)| *f == v4l2::PIX_FMT_H264) {
            return Err(format!("{} ({}) doesn't read H.264", dev.path, dev.card));
        }
        // No size: bcm2835-codec copies a coded size given here to the raw side, and
        // raises a source change only if the stream turns out different. Given the
        // stream's own size (1920x1080 for a 1080p clip), it never says anything and
        // the raw side is never set up. With 0x0 ("unknown") the raw side stays at the
        // driver's 32x32 default, so every real stream raises the event.
        // sizeimage sizes the input buffers.
        dev.set_format(
            OUTPUT,
            PixFormat {
                width: 0,
                height: 0,
                pixelformat: v4l2::PIX_FMT_H264,
                sizeimage: INPUT_BYTES,
                ..Default::default()
            },
        )?;
        let count = dev.request_buffers(OUTPUT, MEMORY_MMAP, INPUT_BUFFERS)?;
        let inputs = (0..count).map(|i| dev.map(OUTPUT, i)).collect::<Result<Vec<_>, _>>()?;
        dev.subscribe_event(v4l2::EVENT_SOURCE_CHANGE)?;
        dev.subscribe_event(v4l2::EVENT_EOS)?;
        dev.stream_on(OUTPUT)?;
        Ok(Decoder {
            dev,
            inputs,
            free_inputs: (0..count).rev().collect(),
            capture_memory: MEMORY_MMAP,
            capture_fds: Vec::new(),
            capture_started: false,
            stopping: false,
            finished: false,
            errors: 0,
            parked: Vec::new(),
        })
    }

    pub fn fd(&self) -> RawFd {
        self.dev.raw_fd()
    }

    /// Queue one access unit with `stamp`. Returns false, queuing nothing, while every
    /// input buffer is still with the decoder.
    pub fn feed(&mut self, unit: &[u8], stamp: u64) -> Result<bool, String> {
        while let Some(d) = self.dev.dequeue(OUTPUT, MEMORY_MMAP)? {
            self.free_inputs.push(d.index);
        }
        let Some(index) = self.free_inputs.pop() else { return Ok(false) };
        let buf = self.inputs[index as usize].bytes_mut();
        if unit.len() > buf.len() {
            return Err(format!(
                "an access unit of {} bytes doesn't fit a {}-byte buffer",
                unit.len(),
                buf.len()
            ));
        }
        buf[..unit.len()].copy_from_slice(unit);
        self.dev.queue_mmap(OUTPUT, index, unit.len() as u32, stamp)?;
        Ok(true)
    }

    /// Events waiting: source changes and the end of the stream.
    pub fn events(&self) -> Result<Vec<DeviceEvent>, String> {
        let mut out = Vec::new();
        while let Some(e) = self.dev.dequeue_event()? {
            out.push(e);
        }
        Ok(out)
    }

    /// The raw side's layout, after a source change.
    pub fn geometry(&self) -> Result<Geometry, String> {
        let format = self.dev.get_format(CAPTURE)?;
        let visible = self.dev.selection(CAPTURE, v4l2::SEL_TGT_COMPOSE).unwrap_or(Rect {
            left: 0,
            top: 0,
            width: format.width,
            height: format.height,
        });
        let min_buffers = self.dev.get_ctrl(v4l2::CID_MIN_BUFFERS_FOR_CAPTURE).unwrap_or(1).max(1) as u32;
        Ok(Geometry { format, visible, min_buffers })
    }

    /// Set the raw format (`fourcc`, at the decoder's coded size). Returns the format
    /// the decoder took, whose pitch and size the buffers must match.
    pub fn set_capture_format(&self, geometry: &Geometry, fourcc: u32) -> Result<PixFormat, String> {
        let f = self.dev.set_format(CAPTURE, PixFormat { pixelformat: fourcc, ..geometry.format })?;
        if f.pixelformat != fourcc {
            return Err(format!(
                "the decoder won't write {}; it offered {}",
                v4l2::fourcc_name(fourcc),
                v4l2::fourcc_name(f.pixelformat)
            ));
        }
        Ok(f)
    }

    /// Start the raw side with `count` buffers of the codec's own memory, and return
    /// each exported as a dma-buf, for the display to import.
    pub fn start_capture_mmap(&mut self, count: u32) -> Result<Vec<OwnedFd>, String> {
        let got = self.dev.request_buffers(CAPTURE, MEMORY_MMAP, count)?;
        let fds = (0..got).map(|i| self.dev.export(CAPTURE, i)).collect::<Result<Vec<_>, _>>()?;
        for i in 0..got {
            self.dev.queue_mmap(CAPTURE, i, 0, 0)?;
        }
        self.capture_memory = MEMORY_MMAP;
        self.dev.stream_on(CAPTURE)?;
        self.capture_started = true;
        Ok(fds)
    }

    /// Start the raw side writing into the caller's dma-bufs (the display's memory).
    pub fn start_capture_dmabuf(&mut self, fds: Vec<OwnedFd>) -> Result<(), String> {
        let got = self.dev.request_buffers(CAPTURE, MEMORY_DMABUF, fds.len() as u32)?;
        if (got as usize) < fds.len() {
            return Err(format!("the decoder took {got} of {} dma-bufs", fds.len()));
        }
        self.capture_fds = fds
            .into_iter()
            .map(|fd| {
                let len = v4l2::dmabuf_size(fd.as_raw_fd())?;
                Ok((fd, len))
            })
            .collect::<Result<_, String>>()?;
        self.capture_memory = MEMORY_DMABUF;
        for i in 0..self.capture_fds.len() as u32 {
            self.requeue(i)?;
        }
        self.dev.stream_on(CAPTURE)?;
        self.capture_started = true;
        Ok(())
    }

    /// The next decoded frame, if one is ready. Corrupt frames are counted and handed
    /// back; the LAST buffer after a stop sets [`Decoder::finished`].
    pub fn frame(&mut self) -> Result<Option<Frame>, String> {
        // After the LAST buffer, DQBUF fails with EPIPE: there is nothing more to take.
        if !self.capture_started || self.finished {
            return Ok(None);
        }
        loop {
            let Some(d) = self.dev.dequeue(CAPTURE, self.capture_memory)? else { return Ok(None) };
            if d.flags & v4l2::BUF_FLAG_LAST != 0 {
                self.finished = true;
            }
            // An empty LAST buffer, or a corrupt frame: back to the decoder (or parked,
            // after the end), and on to the next.
            if d.flags & v4l2::BUF_FLAG_ERROR != 0 || d.bytesused == 0 {
                self.errors += u32::from(d.flags & v4l2::BUF_FLAG_ERROR != 0);
                self.requeue(d.index)?;
                if self.finished {
                    return Ok(None);
                }
                continue;
            }
            return Ok(Some(Frame { index: d.index, stamp: d.stamp }));
        }
    }

    /// Give a CAPTURE buffer back to fill again. After the end it waits, in case
    /// the stream is played again ([`Decoder::seek`]).
    pub fn requeue(&mut self, index: u32) -> Result<(), String> {
        if self.finished {
            self.parked.push(index);
            return Ok(());
        }
        match self.capture_memory {
            MEMORY_DMABUF => {
                let (fd, len) = &self.capture_fds[index as usize];
                self.dev.queue_dmabuf(CAPTURE, index, fd.as_raw_fd(), 0, *len, 0)
            }
            _ => self.dev.queue_mmap(CAPTURE, index, 0, 0),
        }
    }

    /// No more input: drain what's inside.
    pub fn stop(&mut self) -> Result<(), String> {
        if !self.stopping {
            self.stopping = true;
            self.dev.decoder_cmd(v4l2::DEC_CMD_STOP)?;
        }
        Ok(())
    }

    /// Start the coded side over, to feed from a keyframe elsewhere in the stream:
    /// the access units queued are dropped, every input buffer comes back free, and
    /// a decoder that had drained to its end is started again. Frames decoded before
    /// may still come out on CAPTURE; the caller tells them by their stamps. CAPTURE
    /// buffers keep their places: the caller still requeues those it holds.
    pub fn seek(&mut self) -> Result<(), String> {
        self.dev.stream_off(OUTPUT)?;
        self.free_inputs = (0..self.inputs.len() as u32).rev().collect();
        if self.stopping || self.finished {
            self.dev.decoder_cmd(v4l2::DEC_CMD_START)?;
            self.stopping = false;
            self.finished = false;
            for index in std::mem::take(&mut self.parked) {
                self.requeue(index)?;
            }
        }
        self.dev.stream_on(OUTPUT)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        let _ = self.dev.stream_off(CAPTURE);
        let _ = self.dev.stream_off(OUTPUT);
    }
}
