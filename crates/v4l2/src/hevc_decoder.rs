//! The Pi 4's HEVC decoder (`rpi-hevc-dec`), a stateless V4L2 memory-to-memory device.
//!
//! It only does the pixels. For each picture it's told the parameter sets, every slice's
//! header and which decoded pictures it refers to ([`crate::hevc_controls`]), in a media
//! request that goes with the picture's data. What a stateful decoder would do is done
//! here: following the stream (the `hevc` crate), keeping reference pictures' buffers
//! from being written over, and giving pictures out in the order they're shown
//! ([`crate::pictures`]).
//!
//! From outside it works as the H.264 [`crate::decoder::Decoder`] does: feed it access
//! units, take [`Frame`]s, hand their buffers back.
//!
//! Frames come in columns 128 bytes wide, each its luma rows then its chroma rows
//! ([`Layout`]): the only way this decoder writes them.

use std::collections::VecDeque;
use std::ops::Range;
use std::os::fd::{OwnedFd, RawFd};
use std::time::{Duration, Instant};

use hevc::{Sequence, Sps};

use crate as v4l2;
use crate::columns::{COLUMN, Layout};
use crate::decoder::Frame;
use crate::hevc_controls::{self as controls, Controls};
use crate::pictures::Pictures;
use crate::{
    BUF_TYPE_VIDEO_CAPTURE as CAPTURE, BUF_TYPE_VIDEO_OUTPUT as OUTPUT, ControlValue, Device, MEMORY_MMAP,
    Mapped, Media, PixFormat, Request, fourcc,
};

pub const DECODER_CARD: &str = "rpi-hevc-dec";
/// `V4L2_PIX_FMT_HEVC_SLICE`.
pub const PIX_FMT_HEVC_SLICE: u32 = fourcc(b"S265");
/// `V4L2_PIX_FMT_NV12_COL128` and `V4L2_PIX_FMT_NV12_10_COL128`.
pub const PIX_FMT_NC12: u32 = fourcc(b"NC12");
pub const PIX_FMT_NC30: u32 = fourcc(b"NC30");

/// Coded pictures in the decoder at once. It works on two (their two phases overlap);
/// one more is ready behind them.
const INPUT_BUFFERS: u32 = 3;
/// A picture's data may take this much, or what the driver suggests if that's more.
const INPUT_BYTES: u32 = 1 << 20;

/// How long to let it finish what it has, when stopping it. A 4K picture takes about 16 ms,
/// and it may have those of another video to do as well.
const DRAIN: Duration = Duration::from_millis(500);
/// How long it gets, closing it, before buffers the caller holds are used for that.
const SOON: Duration = Duration::from_millis(100);

/// Why the Pi can't decode this stream, if it can't.
pub fn unsupported(sps: &Sps) -> Option<String> {
    let depth = (sps.depth_luma, sps.depth_chroma);
    if sps.chroma_format != 1 {
        Some("it isn't 4:2:0".into())
    } else if !matches!(depth, (8, 8) | (10, 10)) {
        Some(format!("it's {}-bit ({} for colour)", depth.0, depth.1))
    } else if !(16..=4096).contains(&sps.width) || !(16..=4096).contains(&sps.height) {
        Some(format!("it's {}x{}", sps.width, sps.height))
    } else {
        None
    }
}

pub struct HevcDecoder {
    dev: Device,
    media: Media,
    stream: Sequence,
    /// The parameters it was set up for.
    sps: Sps,
    layout: Layout,
    inputs: Vec<Mapped>,
    free_inputs: Vec<u32>,
    pictures: Pictures,
    captures: u32,
    next_id: u64,
    /// Every request made, the longest unused first. They're never dropped while
    /// decoding: see [`Request`].
    requests: VecDeque<Request>,
    stopping: bool,
    /// Pictures lost: those it couldn't read, and those the decoder failed on.
    pub errors: u32,
    /// Why, for the last of them.
    pub last_error: Option<String>,
    /// Pictures that referred to one that wasn't there.
    pub patched: u32,
}

impl HevcDecoder {
    /// A decoder for `stream`, which has its parameter sets already.
    pub fn open(stream: Sequence) -> Result<HevcDecoder, String> {
        let sps = stream.sps().ok_or("the stream's parameters are missing")?.as_ref().clone();
        if let Some(why) = unsupported(&sps) {
            return Err(format!("the Pi can't decode this H.265 video: {why}"));
        }
        let dev = v4l2::find(DECODER_CARD)?;
        let media = Media::find(DECODER_CARD)?;
        let (width, height) = (u32::from(sps.width), u32::from(sps.height));
        let coded = PixFormat { width, height, pixelformat: PIX_FMT_HEVC_SLICE, ..Default::default() };
        let got = dev.set_format(OUTPUT, coded)?;
        if got.sizeimage < INPUT_BYTES {
            dev.set_format(OUTPUT, PixFormat { sizeimage: INPUT_BYTES, ..coded })?;
        }
        // The driver works out which formats it can write from the parameters.
        let first = [controls::SpsControl::from(&sps)];
        dev.set_controls(&[ControlValue::new(controls::CID_SPS, &first)], None)?;
        let ten = sps.depth_luma == 10;
        let pixelformat = if ten { PIX_FMT_NC30 } else { PIX_FMT_NC12 };
        let f = dev.set_format(CAPTURE, PixFormat { pixelformat, ..coded })?;
        if f.pixelformat != pixelformat || f.width < width || f.height < height || f.bytesperline == 0 {
            return Err(format!(
                "the decoder won't write {width}x{height} {}; it offered {}x{} {}",
                v4l2::fourcc_name(pixelformat),
                f.width,
                f.height,
                v4l2::fourcc_name(f.pixelformat)
            ));
        }
        let (left, top, w, h) = sps.visible();
        let layout = Layout {
            width,
            height,
            visible: (left.into(), top.into(), w.into(), h.into()),
            ten,
            // Its bytesperline is a column's rows.
            columns: f.sizeimage / (f.bytesperline * COLUMN),
            column_rows: f.bytesperline,
            luma_rows: f.height,
            bytes: f.sizeimage,
        };
        let count = dev.request_buffers(OUTPUT, MEMORY_MMAP, INPUT_BUFFERS)?;
        let inputs = (0..count).map(|i| dev.map(OUTPUT, i)).collect::<Result<Vec<_>, _>>()?;
        dev.stream_on(OUTPUT)?;
        Ok(HevcDecoder {
            dev,
            media,
            stream,
            sps,
            layout,
            inputs,
            free_inputs: (0..count).rev().collect(),
            pictures: Pictures::default(),
            captures: 0,
            next_id: 1,
            requests: VecDeque::new(),
            stopping: false,
            errors: 0,
            last_error: None,
            patched: 0,
        })
    }

    /// To wait on: readable when a picture may be done, writable when there may be room
    /// for more.
    pub fn fd(&self) -> RawFd {
        self.dev.raw_fd()
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    pub fn sps(&self) -> &Sps {
        &self.sps
    }

    /// Buffers it needs, besides those the caller holds on to.
    pub fn min_buffers(&self) -> u32 {
        // The pictures the stream keeps, the one being decoded included, and one so that
        // two can be decoded at once.
        u32::from(self.sps.max_kept) + 1
    }

    /// Start with `count` buffers for pictures, each exported as a dma-buf for the
    /// display to import. It may be given fewer; too few is an error.
    pub fn start_capture(&mut self, count: u32) -> Result<Vec<OwnedFd>, String> {
        let got = self.dev.request_buffers(CAPTURE, MEMORY_MMAP, count)?;
        // At least one for the caller.
        if got < u32::from(self.sps.max_kept) + 1 {
            return Err(format!("there's memory for only {got} pictures of this video"));
        }
        let fds = (0..got).map(|i| self.dev.export(CAPTURE, i)).collect::<Result<Vec<_>, _>>()?;
        for i in 0..got {
            self.dev.queue_mmap(CAPTURE, i, 0, 0)?;
        }
        self.dev.stream_on(CAPTURE)?;
        self.captures = got;
        Ok(fds)
    }

    /// Give it one access unit, whose NAL units are at `units` in `data`, with `stamp`
    /// for its picture. Returns false, taking nothing, while it has no room.
    ///
    /// A picture that can't be read is counted in [`HevcDecoder::errors`] and skipped.
    pub fn feed(&mut self, data: &[u8], units: &[Range<usize>], stamp: u64) -> Result<bool, String> {
        while let Some(d) = self.dev.dequeue(OUTPUT, MEMORY_MMAP)? {
            self.free_inputs.push(d.index);
        }
        let Some(&input) = self.free_inputs.last() else { return Ok(false) };
        let id = self.next_id;
        self.next_id += 1;
        let step = match self.stream.next(data, units, id) {
            Ok(step) => step,
            Err(e) => {
                self.lost(e.to_string());
                return Ok(true);
            }
        };
        let mut decoding = false;
        if let Some(picture) = &step.picture {
            self.patched += u32::from(picture.missing > 0);
            let sps = &picture.sps;
            let same = |a: &Sps, b: &Sps| {
                (a.width, a.height, a.depth_luma, a.chroma_format)
                    == (b.width, b.height, b.depth_luma, b.chroma_format)
                    && b.max_kept <= a.max_kept
            };
            if !same(&self.sps, sps) {
                return Err("the video changes size partway, which isn't supported".into());
            }
            let room = self.inputs[input as usize].bytes_mut();
            let sent = controls::prepare(picture, data, room).map_err(|e| e.to_string());
            match sent.and_then(|(len, c)| self.submit(input, id, len as u32, &c)) {
                Ok(()) => {
                    decoding = true;
                    self.free_inputs.pop();
                }
                Err(e) => self.lost(e),
            }
        }
        let stream = &self.stream;
        self.pictures.fed(id, stamp, decoding, &step.show, |id| stream.needs(id));
        self.recycle()?;
        Ok(true)
    }

    fn lost(&mut self, why: String) {
        self.errors += 1;
        self.last_error = Some(why);
    }

    /// Queue input buffer `input` and what to do with it, as one request.
    fn submit(&mut self, input: u32, id: u64, len: u32, c: &Controls) -> Result<(), String> {
        c.check(len).map_err(|e| e.to_string())?;
        let request = self.request()?;
        let sent = self.submit_in(&request, input, id, len, c);
        if sent.is_err() {
            // Take back what was put in it, the input buffer above all.
            let _ = request.reinit();
        }
        self.requests.push_back(request);
        sent
    }

    /// A request to use: one the decoder is done with, or else a new one.
    fn request(&mut self) -> Result<Request, String> {
        if let Some(oldest) = self.requests.front()
            && oldest.reinit()?
            && let Some(request) = self.requests.pop_front()
        {
            return Ok(request);
        }
        self.media.request()
    }

    fn submit_in(
        &self,
        request: &Request,
        input: u32,
        id: u64,
        len: u32,
        c: &Controls,
    ) -> Result<(), String> {
        let (sps, pps, decode) = ([c.sps], [c.pps], [c.decode]);
        let mut values = vec![
            ControlValue::new(controls::CID_SPS, &sps),
            ControlValue::new(controls::CID_PPS, &pps),
            ControlValue::new(controls::CID_DECODE_PARAMS, &decode),
            ControlValue::new(controls::CID_SLICE_PARAMS, &c.slices),
        ];
        if let Some(s) = &c.scaling {
            values.push(ControlValue::new(controls::CID_SCALING_MATRIX, std::slice::from_ref(s)));
        }
        self.dev.set_controls(&values, Some(request))?;
        self.dev.queue_in_request(OUTPUT, input, len, id, request)?;
        request.queue()
    }

    /// Take in the pictures it has finished.
    fn collect(&mut self) -> Result<(), String> {
        while self.captures > 0
            && let Some(d) = self.dev.dequeue(CAPTURE, MEMORY_MMAP)?
        {
            let failed = d.flags & v4l2::BUF_FLAG_ERROR != 0;
            if failed {
                self.lost("the decoder failed on a picture".into());
            }
            self.pictures.decoded(d.stamp, d.index, failed);
        }
        self.recycle()
    }

    /// Give it back the buffers nothing needs.
    fn recycle(&mut self) -> Result<(), String> {
        for index in self.pictures.free() {
            self.dev.queue_mmap(CAPTURE, index, 0, 0)?;
        }
        Ok(())
    }

    /// The next picture to show, if it's ready.
    pub fn frame(&mut self) -> Result<Option<Frame>, String> {
        self.collect()?;
        let next = self.pictures.next_to_show().map(|(index, stamp)| Frame { index, stamp });
        // One that failed may have been passed over, and be free now.
        self.recycle()?;
        Ok(next)
    }

    /// A frame's bytes, laid out as [`HevcDecoder::layout`] says. The memory isn't
    /// cached, so reading it is slow.
    pub fn map(&self, index: u32) -> Result<Mapped, String> {
        self.dev.map(CAPTURE, index)
    }

    /// The caller is done with a frame's buffer.
    pub fn requeue(&mut self, index: u32) -> Result<(), String> {
        self.pictures.returned(index);
        self.recycle()
    }

    /// No more input: the pictures inside still come out.
    pub fn stop(&mut self) {
        if !self.stopping {
            self.stopping = true;
            let last = self.stream.finish();
            self.pictures.end(&last);
        }
    }

    /// Every picture has come out, after [`HevcDecoder::stop`].
    pub fn finished(&self) -> bool {
        self.stopping && !self.pictures.waiting() && self.pictures.in_decoder() == 0
    }

    /// Have it finish what's queued with it, to be thrown away: whether it has, so far.
    /// To be called until it has, before a [`HevcDecoder::seek`] (only that may follow).
    /// It may need buffers the caller holds for that.
    ///
    /// The driver only half cancels a request that's queued when the stream stops: it
    /// never reads as done, can't be used again, and closing the device then logs a kernel
    /// warning for each and loses the memory it took. So none may be left.
    pub fn settle(&mut self) -> Result<bool, String> {
        self.pictures.abandon();
        self.recycle()?;
        self.collect()?;
        for r in &self.requests {
            if !r.reinit()? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// [`HevcDecoder::settle`], waiting up to `limit`. Returns whether it did.
    fn drain(&mut self, limit: Duration) -> bool {
        let give_up = Instant::now() + limit;
        loop {
            match self.settle() {
                Ok(true) => return true,
                Ok(false) if Instant::now() < give_up => std::thread::sleep(Duration::from_millis(1)),
                Ok(false) => break,
                Err(e) => {
                    self.last_error = Some(e);
                    return false;
                }
            }
        }
        self.last_error = Some("it didn't finish what it had before it was stopped".into());
        false
    }

    /// Start over from a random access point elsewhere in the stream. Pictures not yet
    /// given out are dropped; those the caller holds stay as they are.
    pub fn seek(&mut self) -> Result<(), String> {
        let drained = self.drain(DRAIN);
        self.dev.stream_off(OUTPUT)?;
        if !drained {
            // Stopped, it has none of them. Those it hadn't begun would never read as done.
            self.requests.clear();
        }
        self.free_inputs = (0..self.inputs.len() as u32).rev().collect();
        self.stream.restart();
        self.pictures.restart();
        self.stopping = false;
        if self.captures > 0 {
            self.dev.stream_off(CAPTURE)?;
            for i in (0..self.captures).filter(|&i| !self.pictures.is_out(i)) {
                self.dev.queue_mmap(CAPTURE, i, 0, 0)?;
            }
            self.dev.stream_on(CAPTURE)?;
        }
        self.dev.stream_on(OUTPUT)
    }
}

impl Drop for HevcDecoder {
    fn drop(&mut self) {
        // Whoever shows the pictures may be holding every buffer there is to write to (the
        // compositor, busy with something slow), and nothing comes back any more.
        if !self.drain(SOON) {
            self.pictures.take_back();
            if !self.drain(DRAIN) {
                let why = self.last_error.as_deref().unwrap_or_default();
                log::warn!("the H.265 decoder was closed with pictures still in it: {why}");
            }
        }
        // Stopping waits for what's in the decoder even so, so the requests, dropped after
        // this, aren't in use.
        let _ = self.dev.stream_off(OUTPUT);
        let _ = self.dev.stream_off(CAPTURE);
    }
}
