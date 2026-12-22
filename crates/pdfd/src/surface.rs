//! One page's surface: a single shared-memory buffer (a still page needs no
//! more), the frame it holds, and whether the compositor still has it.

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::sync::Arc;

use protocol::surface::{MAX_SIDE, SurfacePart};
use serde_json::Value;

use crate::shm;

/// A page drawn to fill a surface: `width` × `height` RGBA, rows top first.
#[derive(Debug, PartialEq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    /// A page `width` × `height` pixels (RGBA in `page`), centred on white in a
    /// frame `frame_w` × `frame_h`. A page bigger than the frame is cut to it.
    pub fn centred(frame_w: u32, frame_h: u32, width: u32, height: u32, page: &[u8]) -> Frame {
        let (fw, fh) = (frame_w as usize, frame_h as usize);
        let mut rgba = vec![255u8; fw * fh * 4];
        let (w, h) = ((width as usize).min(fw), (height as usize).min(fh));
        let (x0, y0) = ((fw - w) / 2, (fh - h) / 2);
        for y in 0..h {
            let from = &page[y * width as usize * 4..][..w * 4];
            rgba[((y0 + y) * fw + x0) * 4..][..w * 4].copy_from_slice(from);
        }
        Frame { width: frame_w, height: frame_h, rgba }
    }

    /// How much memory it takes.
    pub fn bytes(&self) -> usize {
        self.rgba.len()
    }
}

/// A size the compositor asked for, checked.
pub fn checked(width: u32, height: u32) -> Result<(u32, u32), String> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("a {width}x{height} surface"));
    }
    Ok((width, height))
}

pub struct Surface {
    /// The compositor's `attach` request, whose stream the parts go out on.
    pub req: u64,
    pub width: u32,
    pub height: u32,
    buffer: File,
    /// The frame the compositor hasn't handed back yet, if any.
    held: Option<u64>,
    seq: u64,
    /// A frame to put in the buffer once the compositor hands it back.
    waiting: Option<Arc<Frame>>,
    /// Whether it has yet to show anything.
    blank: Blank,
}

/// How long a surface has had nothing in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Blank {
    /// Not long enough to say.
    Briefly,
    /// So long that the app was told its page is slow.
    Slow,
    /// It has shown a frame, or its page couldn't be drawn.
    Over,
}

impl Surface {
    /// A `width` × `height` surface for attachment `req`: it, the part announcing
    /// its buffer, and the buffer's descriptor to send with that part.
    pub fn new(req: u64, width: u32, height: u32) -> io::Result<(Surface, Value, OwnedFd)> {
        let (buffer, part, fd) = new_buffer(width, height)?;
        let s =
            Surface { req, width, height, buffer, held: None, seq: 0, waiting: None, blank: Blank::Briefly };
        Ok((s, part, fd))
    }

    /// A new buffer at a new size: the part announcing it, and its descriptor. A
    /// frame waiting for the old buffer is dropped (it's the old size).
    pub fn resize(&mut self, width: u32, height: u32) -> io::Result<(Value, OwnedFd)> {
        let (buffer, part, fd) = new_buffer(width, height)?;
        (self.width, self.height, self.buffer) = (width, height, buffer);
        self.held = None;
        self.waiting = None;
        Ok((part, fd))
    }

    /// Show `frame`, if it's this surface's size: the part saying so, or None if
    /// it waits for the compositor to hand the buffer back (or is the wrong size).
    pub fn show(&mut self, frame: Arc<Frame>) -> io::Result<Option<Value>> {
        if (frame.width, frame.height) != (self.width, self.height) {
            return Ok(None);
        }
        if self.held.is_some() {
            self.waiting = Some(frame);
            return Ok(None);
        }
        self.buffer.write_all_at(&frame.rgba, 0)?;
        self.seq += 1;
        self.held = Some(self.seq);
        Ok(Some(serde_json::to_value(SurfacePart::Frame { buffer: 0, seq: self.seq }).expect("serializes")))
    }

    /// It has been a moment: whether its page is only now slow, still waited for.
    pub fn slow(&mut self) -> bool {
        let slow = self.blank == Blank::Briefly;
        if slow {
            self.blank = Blank::Slow;
        }
        slow
    }

    /// Its page isn't waited for any more: whether it had been said to be slow.
    pub fn settle(&mut self) -> bool {
        std::mem::replace(&mut self.blank, Blank::Over) == Blank::Slow
    }

    /// The compositor has copied frame `seq` out of buffer `buffer`: a frame that
    /// was waiting goes in now (the part saying so).
    pub fn release(&mut self, buffer: u32, seq: u64) -> io::Result<Option<Value>> {
        if buffer != 0 || self.held != Some(seq) {
            return Ok(None);
        }
        self.held = None;
        match self.waiting.take() {
            Some(frame) => self.show(frame),
            None => Ok(None),
        }
    }
}

fn new_buffer(width: u32, height: u32) -> io::Result<(File, Value, OwnedFd)> {
    let stride = width * 4;
    let buffer = shm::buffer(u64::from(stride) * u64::from(height))?;
    let fd = OwnedFd::from(buffer.try_clone()?);
    let part = SurfacePart::Buffers { width, height, stride, count: 1, dmabuf: None };
    Ok((buffer, serde_json::to_value(part).expect("serializes"), fd))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(fd: &OwnedFd, len: usize) -> Vec<u8> {
        let f = File::from(fd.try_clone().unwrap());
        let mut out = vec![0; len];
        f.read_exact_at(&mut out, 0).unwrap();
        out
    }

    #[test]
    fn a_page_is_centred_on_white() {
        // A 1x2 page in a 3x2 frame: one white column either side.
        let f = Frame::centred(3, 2, 1, 2, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let w = [255u8; 4];
        assert_eq!(f.rgba, [w, [1, 2, 3, 4], w, w, [5, 6, 7, 8], w].concat());
        // Too big: cut to the frame, from the top left.
        let f = Frame::centred(1, 1, 2, 2, &[9; 16]);
        assert_eq!(f.rgba, [9; 4]);
        assert!(checked(0, 5).is_err() && checked(5, MAX_SIDE + 1).is_err() && checked(5, 5).is_ok());
    }

    #[test]
    fn a_frame_waits_for_its_buffer() {
        let (mut s, part, fd) = Surface::new(7, 2, 1).unwrap();
        assert_eq!(part, json!({"part": "buffers", "width": 2, "height": 1, "stride": 8, "count": 1}));
        let frame = |v: u8| Arc::new(Frame { width: 2, height: 1, rgba: vec![v; 8] });
        assert_eq!(s.show(frame(1)).unwrap(), Some(json!({"part": "frame", "buffer": 0, "seq": 1})));
        assert_eq!(read(&fd, 8), [1; 8]);
        // Held: the next waits, and only the newest waits.
        assert_eq!(s.show(frame(2)).unwrap(), None);
        assert_eq!(s.show(frame(3)).unwrap(), None);
        assert_eq!(read(&fd, 8), [1; 8], "the compositor may still be copying it");
        assert_eq!(s.release(0, 9).unwrap(), None, "not the frame it holds");
        assert_eq!(s.release(0, 1).unwrap(), Some(json!({"part": "frame", "buffer": 0, "seq": 2})));
        assert_eq!(read(&fd, 8), [3; 8]);
        // A frame of another size isn't shown.
        assert_eq!(s.show(Arc::new(Frame { width: 1, height: 1, rgba: vec![0; 4] })).unwrap(), None);
    }

    #[test]
    fn a_page_is_slow_once_and_only_while_its_waited_for() {
        let (mut s, _, _) = Surface::new(7, 2, 1).unwrap();
        assert!(s.slow());
        assert!(!s.slow(), "said once");
        assert!(s.settle());
        assert!(!s.settle() && !s.slow(), "over");
        // One drawn in good time was never slow.
        let (mut s, _, _) = Surface::new(8, 2, 1).unwrap();
        assert!(!s.settle() && !s.slow());
    }

    #[test]
    fn a_resize_brings_a_new_buffer_and_forgets_the_old() {
        let (mut s, _, _) = Surface::new(7, 2, 1).unwrap();
        s.show(Arc::new(Frame { width: 2, height: 1, rgba: vec![1; 8] })).unwrap();
        s.show(Arc::new(Frame { width: 2, height: 1, rgba: vec![2; 8] })).unwrap();
        let (part, fd) = s.resize(1, 1).unwrap();
        assert_eq!(part["width"], 1);
        // A release from before the resize frees nothing; the new buffer is free.
        assert_eq!(s.release(0, 1).unwrap(), None);
        let shown = s.show(Arc::new(Frame { width: 1, height: 1, rgba: vec![5; 4] })).unwrap();
        assert_eq!(shown, Some(json!({"part": "frame", "buffer": 0, "seq": 2})));
        assert_eq!(read(&fd, 4), [5; 4]);
    }
}
