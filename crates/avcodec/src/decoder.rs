//! A stream decoded into libavcodec's own memory, and copied out as NV12 or P010.

use std::ffi::{CStr, c_int};
use std::ptr::null_mut;

use crate::sys::{self, Lib};

/// Threads to decode with, at most: past this they add little but memory and heat.
const MAX_THREADS: usize = 8;
/// How much the decoding threads give way to others: the desktop comes first.
const NICE: c_int = 5;
/// The largest picture there's any use in: 4K's, either way up.
const MAX_SIDE: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
}

impl Codec {
    fn name(self) -> &'static CStr {
        match self {
            Codec::H264 => c"h264",
            Codec::Hevc => c"hevc",
        }
    }
}

/// What [`Decoder::next_picture`] found.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// A picture, there until the next one is asked for.
    Picture(Picture),
    /// It needs more of the stream.
    Hungry,
    /// Every picture up to [`Decoder::finish`] is out.
    Ended,
}

/// A decoded picture's size, and whether its samples are 10-bit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub ten: bool,
}

impl Picture {
    /// Bytes to a row, whole pixels wide: chroma's rows are as long as luma's.
    fn row(&self) -> usize {
        self.width as usize * if self.ten { 2 } else { 1 }
    }

    /// How it's laid out to be shown: bytes from one row to the next, where chroma
    /// starts, and how many there are in all. The graphics want rows 256 bytes apart.
    pub fn layout(&self) -> (usize, usize, usize) {
        let stride = self.row().next_multiple_of(256);
        let chroma = (stride * self.height as usize).next_multiple_of(4096);
        (stride, chroma, chroma + stride * self.height as usize / 2)
    }
}

pub struct Decoder {
    lib: &'static Lib,
    context: *mut sys::Context,
    packet: *mut sys::Packet,
    frame: *mut sys::Frame,
    /// The picture in `frame`.
    picture: Option<Picture>,
}

// SAFETY: libavcodec's objects may be used from any thread, one at a time, and `&mut self`
// is needed to use them.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn open(codec: Codec) -> Result<Decoder, String> {
        // One core is left to everything else, when there's more than one.
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Decoder::with_threads(codec, cores.saturating_sub(1).clamp(1, MAX_THREADS))
    }

    fn with_threads(codec: Codec, threads: usize) -> Result<Decoder, String> {
        let lib = Lib::system()?;
        // SAFETY: a C string.
        let found = unsafe { (lib.find_decoder)(codec.name().as_ptr()) };
        if found.is_null() {
            return Err(format!("this libavcodec has no {} decoder", codec.name().to_string_lossy()));
        }
        // SAFETY: a codec it has; and it's asked for one of each. Dropped if this fails.
        let mut d = unsafe {
            Decoder {
                lib,
                context: (lib.alloc_context)(found),
                packet: (lib.alloc_packet)(),
                frame: (lib.alloc_frame)(),
                picture: None,
            }
        };
        if d.context.is_null() || d.packet.is_null() || d.frame.is_null() {
            return Err("no memory for a decoder".into());
        }
        // SAFETY: an object with options, and a C string.
        let set = unsafe { (lib.set_int)(d.context, c"threads".as_ptr(), threads as i64, 0) };
        lib.check(set, "setting its threads")?;
        // Its threads are started here, and are as nice as the one that starts them. So
        // that's one of its own, as a thread can't take being nice back.
        std::thread::scope(|s| {
            let d = &mut d;
            let started = s.spawn(move || {
                // On Linux it's this thread's alone.
                #[cfg(target_os = "linux")]
                // SAFETY: plain numbers.
                unsafe {
                    libc::setpriority(libc::PRIO_PROCESS, 0, NICE)
                };
                #[cfg(not(target_os = "linux"))]
                let _ = NICE;
                // SAFETY: a context made for this codec, and no more options.
                d.lib.check(unsafe { (d.lib.open)(d.context, null_mut(), null_mut()) }, "starting it")
            });
            started.join().map_err(|_| "starting it failed".to_string())?
        })?;
        Ok(d)
    }

    /// Give it one access unit, with start codes. False if it has no room yet: take its
    /// pictures first. An error is about this unit alone.
    pub fn feed(&mut self, unit: &[u8]) -> Result<bool, String> {
        let size = c_int::try_from(unit.len()).map_err(|_| "a picture too large")?;
        if size == 0 {
            return Ok(true); // Nothing would tell it the stream is over.
        }
        // SAFETY: the packet is ours and empty; it's given room for `size` bytes, which are
        // written before it's sent, and emptied after.
        let sent = unsafe {
            self.lib.check((self.lib.new_packet)(self.packet, size), "making room for a picture")?;
            std::ptr::copy_nonoverlapping(unit.as_ptr(), (*self.packet).data, unit.len());
            let sent = (self.lib.send)(self.context, self.packet);
            (self.lib.unref_packet)(self.packet);
            sent
        };
        if sent == sys::AGAIN {
            return Ok(false);
        }
        self.lib.check(sent, "decoding a picture").map(|()| true)
    }

    /// There's no more: have it give out what it's keeping.
    pub fn finish(&mut self) {
        // SAFETY: a context that's open; no packet says it's over. Said twice is harmless.
        unsafe { (self.lib.send)(self.context, std::ptr::null()) };
    }

    /// Go on from somewhere else in the stream.
    pub fn restart(&mut self) {
        self.picture = None;
        // SAFETY: a context that's open.
        unsafe { (self.lib.flush)(self.context) };
    }

    /// The next picture to show, if it's done. An error is about one picture alone, or it's
    /// of a kind that can't be shown.
    pub fn next_picture(&mut self) -> Result<Next, String> {
        self.picture = None;
        // SAFETY: a context that's open and a frame of ours, which it empties first.
        match unsafe { (self.lib.receive)(self.context, self.frame) } {
            sys::AGAIN => return Ok(Next::Hungry),
            sys::END => return Ok(Next::Ended),
            other => self.lib.check(other, "decoding a picture")?,
        }
        // SAFETY: a frame it has just filled, read up to the last field declared.
        let (width, height, format) =
            unsafe { ((*self.frame).width, (*self.frame).height, (*self.frame).format) };
        // SAFETY: it returns a string that's always there, or null.
        let ten = match unsafe { va::sys::text((self.lib.format_name)(format)) }.as_str() {
            "yuv420p" | "yuvj420p" => false,
            "yuv420p10le" => true,
            other => return Err(format!("pictures in {other} can't be shown")),
        };
        // An odd edge row or column isn't shown: chroma is half of each side.
        let (width, height) = (width as u32 & !1, height as u32 & !1);
        if !(2..=MAX_SIDE).contains(&width) || !(2..=MAX_SIDE).contains(&height) {
            return Err(format!("it's {width}x{height}"));
        }
        let picture = Picture { width, height, ten };
        self.picture = Some(picture);
        Ok(Next::Picture(picture))
    }

    /// Write the picture [`Decoder::next_picture`] found to `out`, laid out as [`Picture::layout`]
    /// says: luma, then its two colours in turns. 10-bit samples go at the top of 16 bits.
    pub fn copy(&self, out: &mut [u8]) -> Result<(), String> {
        let p = self.picture.ok_or("there's no picture")?;
        let (stride, chroma, len) = p.layout();
        let out = out.get_mut(..len).ok_or("too little room for a picture")?;
        let (luma, colours) = out.split_at_mut(chroma);
        for (y, to) in luma.chunks_exact_mut(stride).take(p.height as usize).enumerate() {
            let from = self.row(0, y, p.row());
            let to = &mut to[..p.row()];
            if p.ten {
                for (to, from) in to.as_chunks_mut::<2>().0.iter_mut().zip(from.as_chunks::<2>().0) {
                    *to = top(*from);
                }
            } else {
                to.copy_from_slice(from);
            }
        }
        for (y, to) in colours.chunks_exact_mut(stride).take(p.height as usize / 2).enumerate() {
            let (blue, red) = (self.row(1, y, p.row() / 2), self.row(2, y, p.row() / 2));
            let to = &mut to[..p.row()];
            if p.ten {
                let from = blue.as_chunks::<2>().0.iter().zip(red.as_chunks::<2>().0);
                for (to, (b, r)) in to.as_chunks_mut::<4>().0.iter_mut().zip(from) {
                    let (b, r) = (top(*b), top(*r));
                    *to = [b[0], b[1], r[0], r[1]];
                }
            } else {
                for (to, (b, r)) in to.as_chunks_mut::<2>().0.iter_mut().zip(blue.iter().zip(red)) {
                    *to = [*b, *r];
                }
            }
        }
        Ok(())
    }

    /// Row `y` of plane `n` of the picture, `len` bytes.
    fn row(&self, n: usize, y: usize, len: usize) -> &[u8] {
        // SAFETY: `picture` is set only while the frame holds one, of a format with three
        // planes, whose rows are `linesize` apart (maybe backwards) and at least as long as
        // the picture is wide. `y` and `len` are within the size it gave, halved for chroma.
        unsafe {
            let f = &*self.frame;
            std::slice::from_raw_parts(f.data[n].offset(y as isize * f.linesize[n] as isize), len)
        }
    }
}

/// A 10-bit sample at the bottom of 16 bits, moved to their top.
fn top(sample: [u8; 2]) -> [u8; 2] {
    (u16::from_le_bytes(sample) << 6).to_le_bytes()
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: each is null or ours, and not used again.
        unsafe {
            (self.lib.free_context)(&mut self.context);
            (self.lib.free_packet)(&mut self.packet);
            (self.lib.free_frame)(&mut self.frame);
        }
    }
}
