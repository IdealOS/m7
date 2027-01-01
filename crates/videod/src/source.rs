//! Where decoded frames come from: the Pi 4's hardware decoders (`h264` and `h265`), a PC's
//! graphics (`graphics`) or processor (`software`), or in tests a stand-in that writes frames
//! itself ([`fake`]). Either way the frames are a fixed set of buffers, shared as dma-bufs
//! (or files, in tests), each handed out with [`Polled::Frame`] and given back with
//! [`Source::requeue`].

use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::Duration;

use protocol::surface::{Colour, Matrix};
use protocol::video::{DecodeLimits, Decodes};

use crate::stream::Demux;

/// How the frame buffers are laid out: NV12, luma rows `stride` bytes apart from
/// the start, chroma at `chroma_offset`, the picture `width` x `height` from the
/// top left. Or in columns, `stride` wide, each with its chroma at `chroma_offset`. Or
/// each plane in Intel's Y tiles ([`va::tiles`]), `stride` bytes across all of them.
/// Samples may be 10-bit: in columns three to a little-endian 32-bit word, otherwise each at
/// the top of a 16-bit one (P010).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub chroma_offset: u32,
    pub colour: Colour,
    pub columns: Option<Columns>,
    pub tiled: bool,
    pub ten: bool,
}

/// Frames in columns [`protocol::surface::COLUMN`] bytes wide, as the H.265 decoder
/// writes them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Columns {
    /// Rows from the start of one column to the next.
    pub rows: u32,
}

/// What [`Source::poll`] found.
pub enum Polled {
    /// The stream's headers are read: the buffers frames will come in.
    Ready { layout: Layout, buffers: Vec<OwnedFd> },
    /// Buffer `index` holds the next frame in display order.
    Frame { index: u32 },
    /// Every frame up to the end is out.
    Ended,
    /// Nothing yet.
    Idle,
}

/// A decoder for one stream. Made on its video's thread ([`MakeSource`]) and used only
/// there, so it needn't be `Send`: the decoder's mapped buffers aren't.
pub trait Source {
    /// Feed it what it'll take and take a frame if one is ready, waiting up to `wait`
    /// for something to happen.
    fn poll(&mut self, wait: Duration) -> Result<Polled, String>;
    /// Give buffer `index` back to decode into.
    fn requeue(&mut self, index: u32) -> Result<(), String>;
    /// Get ready to [`Source::seek`], which is to follow: whether it is, and if not, to be
    /// asked again. It may need buffers given back first.
    fn settle(&mut self) -> Result<bool, String> {
        Ok(true)
    }
    /// Go on from the keyframe at or before frame `frame`: frames decoded before
    /// never come out. The number of the frame it landed on.
    fn seek(&mut self, frame: u32) -> Result<u32, String>;
}

/// Makes the source for a stream: [`hardware`] on the device. An error means
/// there's no decoder to use.
pub type MakeSource = Arc<dyn Fn(Box<dyn Demux>) -> Result<Box<dyn Source>, String> + Send + Sync>;

/// The colour matrix and range V4L2 says a frame is in (`colorspace`,
/// `ycbcr_enc` and `quantization`, 0 meaning "the colourspace's default").
pub fn colour(colorspace: u32, ycbcr_enc: u32, quantization: u32) -> Colour {
    const SMPTE170M: u32 = 1;
    const JPEG: u32 = 7;
    const ENC_601: u32 = 1;
    const QUANT_FULL: u32 = 1;
    let bt601 = ycbcr_enc == ENC_601 || (ycbcr_enc == 0 && matches!(colorspace, SMPTE170M | JPEG));
    let full_range = quantization == QUANT_FULL || (quantization == 0 && colorspace == JPEG);
    Colour { matrix: if bt601 { Matrix::Bt601 } else { Matrix::Bt709 }, full_range }
}

/// The device's decoder for `demux`'s kind of video: a Pi's; or else a PC's graphics, or
/// its processor if they can't.
#[cfg(target_os = "linux")]
pub fn hardware(demux: Box<dyn Demux>) -> Result<Box<dyn Source>, String> {
    use crate::stream::Codec;
    match demux.codec() {
        Codec::H264 if v4l2::find(v4l2::decoder::DECODER_CARD).is_ok() => h264::Hardware::open(demux),
        Codec::H265 if v4l2::find(v4l2::hevc_decoder::DECODER_CARD).is_ok() => h265::Hevc::open(demux),
        Codec::H264 => pc::<::h264::Sequence>(demux),
        Codec::H265 => pc::<hevc::Sequence>(demux),
    }
}

#[cfg(target_os = "linux")]
fn pc<C: va::fill::Codec + Send + 'static>(mut demux: Box<dyn Demux>) -> Result<Box<dyn Source>, String> {
    // The parameters come with the first picture.
    let first = demux.next_unit()?.ok_or("its video has no pictures")?;
    stream_colour(demux.codec(), &first)?;
    let why = match graphics::Graphics::<C>::decoder(&first) {
        Ok(dec) => return Ok(Box::new(graphics::Graphics::new(demux, first, dec))),
        Err(why) => why,
    };
    match software::Software::open(demux, first) {
        Ok(s) => {
            log::info!("videod: decoding with the processor: {why}");
            Ok(Box::new(s))
        }
        Err(e) => {
            log::debug!("videod: nor does the processor decode: {e}");
            Err(why)
        }
    }
}

/// The processor's decoder, whatever else there is: for tests.
pub fn processor(mut demux: Box<dyn Demux>) -> Result<Box<dyn Source>, String> {
    let first = demux.next_unit()?.ok_or("its video has no pictures")?;
    Ok(Box::new(software::Software::open(demux, first)?))
}

/// What that decoder takes.
#[cfg(target_os = "linux")]
pub fn decodes() -> Decodes {
    let pi = |card: &str| v4l2::find(card).is_ok();
    let (h264, hevc) = (pi(v4l2::decoder::DECODER_CARD), pi(v4l2::hevc_decoder::DECODER_CARD));
    let pc = if h264 && hevc { Err("a Pi has its own".into()) } else { va::decoder::largest() };
    let mut out = match pc {
        Ok(largest) => of_graphics(largest),
        Err(why) => {
            log::debug!("videod: no graphics to decode with: {why}");
            Decodes::default()
        }
    };
    if h264 {
        out.h264 = Decodes::PI_4.h264;
    }
    if hevc {
        out.hevc = Decodes::PI_4.hevc;
    }
    if (out.h264.is_none() || out.hevc.is_none()) && software::available().is_ok() {
        out.h264 = out.h264.or(Some(PROCESSOR));
        out.hevc = out.hevc.or(Some(PROCESSOR));
    }
    out
}

/// What's asked of a PC's processor: 1080p, which small ones keep up with. A larger video
/// from a file is still tried.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PROCESSOR: DecodeLimits = DecodeLimits { width: 1920, height: 1088, ten_bit: true, large_rate: 31.0 };

/// What a PC's graphics take, given the largest pictures they decode.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn of_graphics(l: va::decoder::Largest) -> Decodes {
    /// At 1080p a Celeron N4000's decode about 400 pictures a second, so about 100 at 4K.
    const LARGE_RATE: f64 = 61.0;
    let limits = |(width, height), ten_bit| DecodeLimits { width, height, ten_bit, large_rate: LARGE_RATE };
    // The size said is for both depths, so the smaller.
    let hevc = l.hevc.map(|(w, h)| match l.hevc_ten {
        Some((tw, th)) => limits((w.min(tw), h.min(th)), true),
        None => limits((w, h), false),
    });
    Decodes { h264: l.h264.map(|size| limits(size, false)), hevc }
}

#[cfg(target_os = "linux")]
mod h264 {
    use std::time::Duration;

    use v4l2::DeviceEvent;
    use v4l2::decoder::Decoder;

    use super::{Layout, Polled, Source, colour};
    use crate::stream::Demux;

    /// CAPTURE buffers beyond the decoder's minimum: one on screen, one the
    /// compositor may still be reading, and two decoded ahead.
    const EXTRA_BUFFERS: u32 = 4;

    /// The Pi 4's `bcm2835-codec` H.264 decoder, fed one access unit a buffer.
    ///
    /// Each access unit's stamp carries a generation in its top half, bumped by
    /// every seek, so frames decoded before a seek are told apart and dropped.
    pub struct Hardware {
        demux: Box<dyn Demux>,
        dec: Decoder,
        /// An access unit the decoder had no room for yet.
        pending: Option<Vec<u8>>,
        /// Access units fed since the last seek (the stamp's low half).
        fed: u32,
        /// The demuxer has given its last.
        drained: bool,
        generation: u64,
        ready: bool,
    }

    impl Hardware {
        pub fn open(demux: Box<dyn Demux>) -> Result<Box<dyn Source>, String> {
            let dec = Decoder::open()?;
            Ok(Box::new(Hardware {
                demux,
                dec,
                pending: None,
                fed: 0,
                drained: false,
                generation: 0,
                ready: false,
            }))
        }

        fn feed(&mut self) -> Result<(), String> {
            while !self.drained {
                let unit = match self.pending.take() {
                    Some(u) => u,
                    None => match self.demux.next_unit()? {
                        Some(u) => u,
                        None => {
                            self.drained = true;
                            break;
                        }
                    },
                };
                let stamp = (self.generation << 32) | u64::from(self.fed);
                if !self.dec.feed(&unit, stamp)? {
                    self.pending = Some(unit);
                    return Ok(());
                }
                self.fed += 1;
            }
            self.dec.stop()
        }

        fn setup(&mut self) -> Result<Polled, String> {
            let g = self.dec.geometry()?;
            if (g.visible.left, g.visible.top) != (0, 0) {
                return Err(format!("a picture at ({}, {}), not the corner", g.visible.left, g.visible.top));
            }
            let count = g.min_buffers + EXTRA_BUFFERS;
            if count > protocol::surface::MAX_BUFFERS {
                return Err(format!("the decoder wants {} buffers, more than a surface has", g.min_buffers));
            }
            let f = self.dec.set_capture_format(&g, v4l2::PIX_FMT_NV12)?;
            let buffers = self.dec.start_capture_mmap(count)?;
            self.ready = true;
            let layout = Layout {
                // NV12 halves each side for chroma: an odd edge row or column isn't shown.
                width: g.visible.width & !1,
                height: g.visible.height & !1,
                stride: f.bytesperline,
                chroma_offset: f.bytesperline * f.height,
                colour: colour(f.colorspace, f.ycbcr_enc, f.quantization),
                columns: None,
                tiled: false,
                ten: false,
            };
            log::info!(
                "videod: decoding {}x{} (coded {}x{}, pitch {}) into {} buffers",
                layout.width,
                layout.height,
                f.width,
                f.height,
                f.bytesperline,
                buffers.len()
            );
            Ok(Polled::Ready { layout, buffers })
        }
    }

    impl Source for Hardware {
        fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
            self.feed()?;
            for e in self.dec.events()? {
                if let DeviceEvent::SourceChange { changes } = e {
                    if self.ready {
                        return Err(format!("the stream changed size partway (changes {changes:#x})"));
                    }
                    return self.setup();
                }
            }
            while let Some(f) = self.dec.frame()? {
                if f.stamp >> 32 == self.generation {
                    return Ok(Polled::Frame { index: f.index });
                }
                self.dec.requeue(f.index)?;
            }
            if self.dec.finished {
                return Ok(Polled::Ended);
            }
            let mut p = libc::pollfd { fd: self.dec.fd(), events: libc::POLLIN | libc::POLLPRI, revents: 0 };
            let ms = wait.as_millis().clamp(1, 100) as i32;
            // SAFETY: one valid pollfd.
            let r = unsafe { libc::poll(&mut p, 1, ms) };
            // A queue that isn't streaming yet reports POLLERR at once; don't spin on it.
            if r > 0 && p.revents & libc::POLLERR != 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Polled::Idle)
        }

        fn requeue(&mut self, index: u32) -> Result<(), String> {
            self.dec.requeue(index)
        }

        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            let at = self.demux.seek(frame)?;
            self.dec.seek()?;
            self.generation += 1;
            self.pending = None;
            self.fed = 0;
            self.drained = false;
            Ok(at)
        }
    }
}

/// The transfer characteristics of HDR (H.273): HDR10's, and broadcasts'.
pub(crate) const PQ: u8 = 16;
pub(crate) const HLG: u8 = 18;

/// The colour matrix and range a stream's own codes name (H.273), or why it can't be
/// shown: high dynamic range needs its brightness mapped to the display's.
pub(crate) fn coded_colour(transfer: u8, matrix: u8, full_range: bool) -> Result<Colour, String> {
    if matches!(transfer, PQ | HLG) {
        return Err("HDR video can't be shown yet".into());
    }
    let matrix = if matches!(matrix, 5 | 6) { Matrix::Bt601 } else { Matrix::Bt709 };
    Ok(Colour { matrix, full_range })
}

/// What an H.265 stream says of its colours.
pub fn hevc_colour(c: &hevc::params::Colour) -> Result<Colour, String> {
    coded_colour(c.transfer, c.matrix, c.full_range)
}

/// What an H.264 stream starting with `first` (Annex B) says of itself.
pub(crate) fn sps(first: &[u8]) -> Option<Arc<::h264::Sps>> {
    let mut stream = ::h264::Sequence::new();
    for unit in hevc::nal::in_stream(first) {
        stream.parameters(&first[unit]).ok()?;
    }
    stream.sps().cloned()
}

/// What the stream starting with the access unit `first` says of its colours.
fn stream_colour(codec: crate::stream::Codec, first: &[u8]) -> Result<Colour, String> {
    let missing = "the stream's parameters are missing";
    let units = hevc::nal::in_stream(first);
    match codec {
        crate::stream::Codec::H264 => {
            let mut stream = ::h264::Sequence::new();
            for unit in units {
                stream.parameters(&first[unit]).map_err(|e| e.to_string())?;
            }
            let c = stream.sps().ok_or(missing)?.vui.colour;
            coded_colour(c.transfer, c.matrix, c.full_range)
        }
        crate::stream::Codec::H265 => {
            let mut stream = hevc::Sequence::new();
            for unit in units {
                stream.parameters(&first[unit]).map_err(|e| e.to_string())?;
            }
            hevc_colour(&stream.sps().ok_or(missing)?.colour)
        }
    }
}

mod software {
    use std::collections::VecDeque;
    use std::time::{Duration, Instant};

    use avcodec::shared::{self, Shared};
    use avcodec::{Codec, Decoder, Next, Picture};
    use protocol::surface::Colour;

    use super::{Layout, Polled, Source, stream_colour};
    use crate::stream::Demux;

    /// One on screen, one the compositor may still be reading, and three decoded ahead. The
    /// decoder keeps the pictures it refers to itself.
    const BUFFERS: usize = 5;

    /// H.264 or H.265 decoded by the processor, fed one access unit a picture, and each
    /// picture copied to memory the graphics can read.
    pub struct Software {
        demux: Box<dyn Demux>,
        dec: Decoder,
        colour: Colour,
        /// An access unit the decoder had no room for yet.
        pending: Option<Vec<u8>>,
        /// The demuxer has given its last.
        drained: bool,
        /// A picture decoded and not copied out yet.
        waiting: Option<Picture>,
        buffers: Vec<Shared>,
        free: VecDeque<u32>,
        /// What the buffers were made for.
        shape: Option<Picture>,
        errors: u32,
    }

    /// Whether this machine can.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub fn available() -> Result<(), String> {
        avcodec::sys::Lib::system()?;
        shared::available()
    }

    impl Software {
        /// `first` is the access unit `demux` starts with, already taken from it.
        pub fn open(demux: Box<dyn Demux>, first: Vec<u8>) -> Result<Software, String> {
            shared::available()?;
            let codec = match demux.codec() {
                crate::stream::Codec::H264 => Codec::H264,
                crate::stream::Codec::H265 => Codec::Hevc,
            };
            Ok(Software {
                dec: Decoder::open(codec)?,
                colour: stream_colour(demux.codec(), &first)?,
                demux,
                pending: Some(first),
                drained: false,
                waiting: None,
                buffers: Vec::new(),
                free: VecDeque::new(),
                shape: None,
                errors: 0,
            })
        }

        fn setup(&mut self, p: Picture) -> Result<Polled, String> {
            let (stride, chroma, len) = p.layout();
            let made = (0..BUFFERS).map(|_| Shared::new(len)).collect::<Result<Vec<_>, _>>()?;
            let (buffers, fds) = made.into_iter().unzip();
            self.buffers = buffers;
            self.free = (0..BUFFERS as u32).collect();
            self.shape = Some(p);
            log::info!(
                "videod: decoding{} {}x{} with the processor into {BUFFERS} buffers",
                if p.ten { " 10-bit" } else { "" },
                p.width,
                p.height
            );
            let layout = Layout {
                width: p.width,
                height: p.height,
                stride: stride as u32,
                chroma_offset: chroma as u32,
                colour: self.colour,
                columns: None,
                tiled: false,
                ten: p.ten,
            };
            Ok(Polled::Ready { layout, buffers: fds })
        }

        fn lost(&mut self, why: &str) {
            self.errors += 1;
            // Every one of a broken file's would fill the log.
            if self.errors.is_power_of_two() {
                log::warn!("videod: {} pictures lost: {why}", self.errors);
            }
        }

        fn feed(&mut self) -> Result<(), String> {
            let unit = match self.pending.take() {
                Some(u) => Some(u),
                None if self.drained => None,
                None => self.demux.next_unit()?,
            };
            let Some(unit) = unit else {
                self.drained = true;
                self.dec.finish();
                return Ok(());
            };
            match self.dec.feed(&unit) {
                Ok(true) => {}
                Ok(false) => self.pending = Some(unit),
                Err(why) => self.lost(&why),
            }
            Ok(())
        }
    }

    impl Source for Software {
        fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
            let until = Instant::now() + wait;
            loop {
                if let Some(p) = self.waiting {
                    match self.shape {
                        None => return self.setup(p),
                        Some(shape) if shape != p => {
                            return Err("its picture changes size partway".into());
                        }
                        Some(_) => {}
                    }
                    let Some(index) = self.free.pop_front() else {
                        std::thread::sleep(wait.min(Duration::from_millis(5)));
                        return Ok(Polled::Idle);
                    };
                    self.waiting = None;
                    let dec = &self.dec;
                    self.buffers[index as usize].write(|out| dec.copy(out))?;
                    return Ok(Polled::Frame { index });
                }
                match self.dec.next_picture() {
                    Ok(Next::Picture(p)) => self.waiting = Some(p),
                    Ok(Next::Ended) if self.shape.is_none() => {
                        return Err("none of its pictures could be decoded".into());
                    }
                    Ok(Next::Ended) => return Ok(Polled::Ended),
                    Ok(Next::Hungry) => self.feed()?,
                    Err(why) => self.lost(&why),
                }
                if self.waiting.is_none() && Instant::now() >= until {
                    return Ok(Polled::Idle);
                }
            }
        }

        fn requeue(&mut self, index: u32) -> Result<(), String> {
            if self.free.contains(&index) || index as usize >= self.buffers.len() {
                return Err(format!("buffer {index} given back twice, or never handed out"));
            }
            self.free.push_back(index);
            Ok(())
        }

        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            let at = self.demux.seek(frame)?;
            self.dec.restart();
            self.pending = None;
            self.waiting = None;
            self.drained = false;
            Ok(at)
        }
    }
}

#[cfg(target_os = "linux")]
mod graphics {
    use std::time::Duration;

    use protocol::surface::MAX_BUFFERS;
    use va::decoder::Decoder;
    use va::fill::Codec;

    use super::{Layout, Polled, Source, coded_colour};
    use crate::stream::Demux;

    /// Buffers beyond what the decoder needs: one on screen, one the compositor may
    /// still be reading, and two decoded ahead.
    const EXTRA_BUFFERS: u32 = 4;

    /// H.264 or H.265 decoded by a PC's graphics, fed one access unit a picture.
    pub struct Graphics<C: Codec> {
        demux: Box<dyn Demux>,
        dec: Decoder<C>,
        /// An access unit the decoder had no room for yet.
        pending: Option<Vec<u8>>,
        fed: u64,
        /// The demuxer has given its last.
        drained: bool,
        ready: bool,
        errors: u32,
    }

    impl<C: Codec + Send + 'static> Graphics<C> {
        /// A decoder for the stream that starts with the access unit `first`; or why the
        /// graphics can't.
        pub fn decoder(first: &[u8]) -> Result<Decoder<C>, String> {
            let mut stream = C::new();
            for unit in hevc::nal::in_stream(first) {
                stream.parameters(&first[unit])?;
            }
            Decoder::open(stream)
        }

        /// `first` is the access unit `demux` starts with, already taken from it.
        pub fn new(demux: Box<dyn Demux>, first: Vec<u8>, dec: Decoder<C>) -> Graphics<C> {
            Graphics { demux, dec, pending: Some(first), fed: 0, drained: false, ready: false, errors: 0 }
        }

        fn setup(&mut self) -> Result<Polled, String> {
            let count = (self.dec.min_buffers() + EXTRA_BUFFERS).min(MAX_BUFFERS);
            let (l, buffers) = self.dec.start(count)?;
            let (left, top, width, height) = l.visible;
            if (left, top) != (0, 0) {
                return Err(format!("a picture at ({left}, {top}), not the corner"));
            }
            self.ready = true;
            log::info!(
                "videod: decoding{} {} {width}x{height} into {} buffers{}, with {}",
                if l.ten { " 10-bit" } else { "" },
                C::NAME,
                buffers.len(),
                if l.tiled { " in tiles" } else { "" },
                self.dec.vendor()
            );
            let c = self.dec.shape().colour;
            let layout = Layout {
                // An odd edge row or column isn't shown: chroma is half of each side.
                width: width & !1,
                height: height & !1,
                stride: l.stride,
                chroma_offset: l.chroma_offset,
                colour: coded_colour(c.transfer, c.matrix, c.full_range)?,
                columns: None,
                tiled: l.tiled,
                ten: l.ten,
            };
            Ok(Polled::Ready { layout, buffers })
        }

        fn feed(&mut self) -> Result<(), String> {
            while !self.drained {
                let unit = match self.pending.take() {
                    Some(u) => u,
                    None => match self.demux.next_unit()? {
                        Some(u) => u,
                        None => {
                            self.drained = true;
                            break;
                        }
                    },
                };
                if !self.dec.feed(&unit, &hevc::nal::in_stream(&unit), self.fed)? {
                    self.pending = Some(unit);
                    return Ok(());
                }
                self.fed += 1;
            }
            self.dec.stop();
            Ok(())
        }
    }

    impl<C: Codec + Send + 'static> Source for Graphics<C> {
        fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
            if !self.ready {
                return self.setup();
            }
            self.feed()?;
            let frame = self.dec.frame();
            if self.dec.errors > self.errors {
                self.errors = self.dec.errors;
                let why = self.dec.last_error.as_deref().unwrap_or_default();
                log::warn!("videod: {} {} pictures lost: {why}", self.errors, C::NAME);
            }
            if let Some(f) = frame {
                return Ok(Polled::Frame { index: f.index });
            }
            if self.dec.finished() {
                return Ok(Polled::Ended);
            }
            // With nothing being decoded, every buffer is out: there's nothing to wait on.
            if !self.dec.wait(wait) {
                std::thread::sleep(wait.min(Duration::from_millis(5)));
            }
            Ok(Polled::Idle)
        }

        fn requeue(&mut self, index: u32) -> Result<(), String> {
            self.dec.requeue(index);
            Ok(())
        }

        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            let at = self.demux.seek(frame)?;
            self.dec.seek();
            self.pending = None;
            self.drained = false;
            Ok(at)
        }
    }
}

#[cfg(target_os = "linux")]
mod h265 {
    use std::time::Duration;

    use protocol::surface::{COLUMN, MAX_BUFFERS};
    use v4l2::hevc_decoder::HevcDecoder;

    use super::{Columns, Layout, Polled, Source, hevc_colour};
    use crate::stream::Demux;

    /// Buffers beyond what the decoder needs: one on screen, one the compositor may
    /// still be reading, and two decoded ahead.
    const EXTRA_BUFFERS: u32 = 4;

    /// The Pi 4's `rpi-hevc-dec` H.265 decoder, fed one access unit a picture.
    pub struct Hevc {
        demux: Box<dyn Demux>,
        dec: HevcDecoder,
        /// An access unit the decoder had no room for yet.
        pending: Option<Vec<u8>>,
        fed: u64,
        /// The demuxer has given its last.
        drained: bool,
        ready: bool,
        errors: u32,
    }

    impl Hevc {
        pub fn open(mut demux: Box<dyn Demux>) -> Result<Box<dyn Source>, String> {
            // The parameters come with the first picture.
            let first = demux.next_unit()?.ok_or("its video has no pictures")?;
            let mut stream = hevc::Sequence::new();
            for unit in hevc::nal::in_stream(&first) {
                stream.parameters(&first[unit]).map_err(|e| e.to_string())?;
            }
            let dec = HevcDecoder::open(stream)?;
            hevc_colour(&dec.sps().colour)?;
            Ok(Box::new(Hevc {
                demux,
                dec,
                pending: Some(first),
                fed: 0,
                drained: false,
                ready: false,
                errors: 0,
            }))
        }

        fn setup(&mut self) -> Result<Polled, String> {
            let l = self.dec.layout();
            let (left, top, width, height) = l.visible;
            if (left, top) != (0, 0) {
                return Err(format!("a picture at ({left}, {top}), not the corner"));
            }
            let count = (self.dec.min_buffers() + EXTRA_BUFFERS).min(MAX_BUFFERS);
            let buffers = self.dec.start_capture(count)?;
            self.ready = true;
            log::info!(
                "videod: decoding H.265 {width}x{height}{} into {} buffers of {} bytes",
                if l.ten { " 10-bit" } else { "" },
                buffers.len(),
                l.bytes
            );
            let layout = Layout {
                // An odd edge row or column isn't shown: chroma is half of each side.
                width: width & !1,
                height: height & !1,
                stride: COLUMN,
                chroma_offset: l.luma_rows * COLUMN,
                colour: hevc_colour(&self.dec.sps().colour)?,
                columns: Some(Columns { rows: l.column_rows }),
                tiled: false,
                ten: l.ten,
            };
            Ok(Polled::Ready { layout, buffers })
        }

        fn feed(&mut self) -> Result<(), String> {
            while !self.drained {
                let unit = match self.pending.take() {
                    Some(u) => u,
                    None => match self.demux.next_unit()? {
                        Some(u) => u,
                        None => {
                            self.drained = true;
                            break;
                        }
                    },
                };
                if !self.dec.feed(&unit, &hevc::nal::in_stream(&unit), self.fed)? {
                    self.pending = Some(unit);
                    return Ok(());
                }
                self.fed += 1;
            }
            self.dec.stop();
            Ok(())
        }
    }

    impl Source for Hevc {
        fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
            if !self.ready {
                return self.setup();
            }
            self.feed()?;
            let frame = self.dec.frame()?;
            if self.dec.errors > self.errors {
                self.errors = self.dec.errors;
                let why = self.dec.last_error.as_deref().unwrap_or_default();
                log::warn!("videod: {} H.265 pictures lost: {why}", self.errors);
            }
            if let Some(f) = frame {
                return Ok(Polled::Frame { index: f.index });
            }
            if self.dec.finished() {
                return Ok(Polled::Ended);
            }
            // Writable once there's room, which is only of interest with a unit waiting.
            let events = if self.pending.is_some() { libc::POLLIN | libc::POLLOUT } else { libc::POLLIN };
            let mut p = libc::pollfd { fd: self.dec.fd(), events, revents: 0 };
            let ms = wait.as_millis().clamp(1, 100) as i32;
            // SAFETY: one valid pollfd.
            let r = unsafe { libc::poll(&mut p, 1, ms) };
            // Nothing queued (every buffer is out) is POLLERR at once; don't spin on it.
            if r > 0 && p.revents & libc::POLLERR != 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            Ok(Polled::Idle)
        }

        fn requeue(&mut self, index: u32) -> Result<(), String> {
            self.dec.requeue(index)
        }

        fn settle(&mut self) -> Result<bool, String> {
            if self.ready { self.dec.settle() } else { Ok(true) }
        }

        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            let at = self.demux.seek(frame)?;
            self.dec.seek()?;
            self.pending = None;
            self.drained = false;
            Ok(at)
        }
    }
}

/// A stand-in decoder for tests off the device: `count` buffers in files, frame
/// `n` written as luma `n % 256` (and chroma 128), as fast as buffers are free.
/// It reads the demuxer's units (but not what's in them): a frame each.
pub mod fake {
    use std::collections::VecDeque;
    use std::fs::File;
    use std::os::fd::OwnedFd;
    use std::os::unix::fs::FileExt;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    use protocol::surface::Colour;

    use super::{Layout, MakeSource, Polled, Source};
    use crate::stream::Demux;

    /// Frames of this size.
    pub const WIDTH: u32 = 16;
    pub const HEIGHT: u32 = 8;

    pub struct Fake {
        demux: Box<dyn Demux>,
        buffers: Vec<File>,
        free: VecDeque<u32>,
        /// The frame the next unit is.
        next: u32,
        drained: bool,
        ready: bool,
        layout: Layout,
    }

    fn rows() -> Layout {
        Layout {
            width: WIDTH,
            height: HEIGHT,
            stride: WIDTH,
            chroma_offset: WIDTH * HEIGHT,
            colour: Colour::default(),
            columns: None,
            tiled: false,
            ten: false,
        }
    }

    /// Fakes with `count` buffers, a frame for each of a stream's access units.
    pub fn make(count: u32) -> MakeSource {
        with(count, rows())
    }

    /// The same, their frames in Intel's tiles: one of luma, and one of chroma.
    pub fn make_tiled(count: u32) -> MakeSource {
        with(count, Layout { stride: 128, chroma_offset: 4096, tiled: true, ..rows() })
    }

    fn with(count: u32, layout: Layout) -> MakeSource {
        Arc::new(move |demux: Box<dyn Demux>| {
            let buffers = (0..count)
                .map(|i| buffer(i, &layout).map_err(|e| e.to_string()))
                .collect::<Result<_, _>>()?;
            Ok(Box::new(Fake {
                demux,
                buffers,
                free: (0..count).collect(),
                next: 0,
                drained: false,
                ready: false,
                layout,
            }) as Box<dyn Source>)
        })
    }

    fn buffer(i: u32, layout: &Layout) -> std::io::Result<File> {
        // Tests make buffers at the same moment: a count keeps their names apart.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("videod-fake-{}-{n}-{i}", std::process::id()));
        let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
        std::fs::remove_file(&path)?;
        f.set_len(u64::from(layout.chroma_offset + chroma_bytes(layout)))?;
        Ok(f)
    }

    fn chroma_bytes(layout: &Layout) -> u32 {
        if layout.tiled { 4096 } else { layout.stride * layout.height / 2 }
    }

    /// The frame number a buffer's first byte says it holds (mod 256).
    pub fn frame_in(fd: &OwnedFd) -> u8 {
        let mut b = [0];
        File::from(fd.try_clone().unwrap()).read_exact_at(&mut b, 0).unwrap();
        b[0]
    }

    impl Source for Fake {
        fn poll(&mut self, wait: Duration) -> Result<Polled, String> {
            if !self.ready {
                self.ready = true;
                let buffers = self.buffers.iter().map(|f| f.try_clone().map(OwnedFd::from));
                return Ok(Polled::Ready {
                    layout: self.layout,
                    buffers: buffers.collect::<Result<_, _>>().map_err(|e| e.to_string())?,
                });
            }
            if !self.drained && !self.free.is_empty() {
                if self.demux.next_unit()?.is_none() {
                    self.drained = true;
                    return Ok(Polled::Ended);
                }
                let index = self.free.pop_front().expect("not empty");
                let luma = vec![(self.next % 256) as u8; self.layout.chroma_offset as usize];
                let chroma = vec![128; chroma_bytes(&self.layout) as usize];
                let f = &self.buffers[index as usize];
                f.write_all_at(&[luma, chroma].concat(), 0).map_err(|e| e.to_string())?;
                self.next += 1;
                return Ok(Polled::Frame { index });
            }
            if self.drained {
                return Ok(Polled::Ended);
            }
            std::thread::sleep(wait.min(Duration::from_millis(5)));
            Ok(Polled::Idle)
        }

        fn requeue(&mut self, index: u32) -> Result<(), String> {
            if self.free.contains(&index) || index as usize >= self.buffers.len() {
                return Err(format!("buffer {index} given back twice, or never handed out"));
            }
            self.free.push_back(index);
            Ok(())
        }

        fn seek(&mut self, frame: u32) -> Result<u32, String> {
            self.next = self.demux.seek(frame)?;
            self.drained = false;
            Ok(self.next)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn v4l2_colour_fields_name_a_matrix_and_range() {
        let c = |m, full_range| Colour { matrix: m, full_range };
        assert_eq!(colour(0, 0, 0), c(Matrix::Bt709, false), "unsaid: HD's");
        assert_eq!(colour(3, 0, 0), c(Matrix::Bt709, false), "REC709");
        assert_eq!(colour(1, 0, 0), c(Matrix::Bt601, false), "SMPTE170M");
        assert_eq!(colour(7, 0, 0), c(Matrix::Bt601, true), "JPEG");
        assert_eq!(colour(3, 1, 1), c(Matrix::Bt601, true), "said outright");
    }

    #[test]
    fn an_h265_streams_colours_are_read_and_hdr_refused() {
        let c = |transfer, matrix| {
            hevc_colour(&hevc::params::Colour { full_range: false, primaries: 2, transfer, matrix })
        };
        assert_eq!(c(2, 2).map(|c| c.matrix), Ok(Matrix::Bt709), "unsaid: HD's");
        assert_eq!(c(6, 6).map(|c| c.matrix), Ok(Matrix::Bt601));
        assert!(c(16, 9).is_err() && c(18, 9).is_err(), "PQ and HLG");
    }
}
