//! Where decoded frames come from: the Pi 4's hardware decoder ([`Hardware`]), or in
//! tests a stand-in that writes frames itself ([`fake`]). Either way the frames are
//! a fixed set of buffers, shared as dma-bufs (or files, in tests), each handed out
//! with [`Polled::Frame`] and given back with [`Source::requeue`].

use std::os::fd::OwnedFd;
use std::sync::Arc;
use std::time::Duration;

use protocol::surface::{Colour, Matrix};

use crate::stream::Demux;

/// How the frame buffers are laid out: NV12, luma rows `stride` bytes apart from
/// the start, chroma at `chroma_offset`, the picture `width` x `height` from the
/// top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub chroma_offset: u32,
    pub colour: Colour,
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
    /// Go on from the keyframe at or before frame `frame`: frames decoded before
    /// never come out. The number of the frame it landed on.
    fn seek(&mut self, frame: u32) -> Result<u32, String>;
}

/// Makes the source for a stream: [`Hardware::open`] on the device. An error means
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

#[cfg(target_os = "linux")]
pub use hardware::Hardware;

#[cfg(target_os = "linux")]
mod hardware {
    use std::time::Duration;

    use v4l2::DeviceEvent;
    use v4l2::decoder::Decoder;

    use super::{Layout, Polled, Source, colour};
    use crate::stream::{Codec, Demux};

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
            if demux.codec() != Codec::H264 {
                return Err(format!("{} video can't be decoded yet", demux.codec()));
            }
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
    }

    /// Fakes with `count` buffers, a frame for each of a stream's access units.
    pub fn make(count: u32) -> MakeSource {
        Arc::new(move |demux: Box<dyn Demux>| {
            let buffers =
                (0..count).map(|i| buffer(i).map_err(|e| e.to_string())).collect::<Result<_, _>>()?;
            Ok(Box::new(Fake {
                demux,
                buffers,
                free: (0..count).collect(),
                next: 0,
                drained: false,
                ready: false,
            }) as Box<dyn Source>)
        })
    }

    fn buffer(i: u32) -> std::io::Result<File> {
        // Tests make buffers at the same moment: a count keeps their names apart.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("videod-fake-{}-{n}-{i}", std::process::id()));
        let f = std::fs::OpenOptions::new().read(true).write(true).create_new(true).open(&path)?;
        std::fs::remove_file(&path)?;
        f.set_len(u64::from(WIDTH * HEIGHT * 3 / 2))?;
        Ok(f)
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
                let layout = Layout {
                    width: WIDTH,
                    height: HEIGHT,
                    stride: WIDTH,
                    chroma_offset: WIDTH * HEIGHT,
                    colour: Colour::default(),
                };
                let buffers = self.buffers.iter().map(|f| f.try_clone().map(OwnedFd::from));
                return Ok(Polled::Ready {
                    layout,
                    buffers: buffers.collect::<Result<_, _>>().map_err(|e| e.to_string())?,
                });
            }
            if !self.drained && !self.free.is_empty() {
                if self.demux.next_unit()?.is_none() {
                    self.drained = true;
                    return Ok(Polled::Ended);
                }
                let index = self.free.pop_front().expect("not empty");
                let luma = vec![(self.next % 256) as u8; (WIDTH * HEIGHT) as usize];
                let chroma = vec![128; (WIDTH * HEIGHT / 2) as usize];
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
}
