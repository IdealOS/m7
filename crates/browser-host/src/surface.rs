//! One page's surface: the buffers its frames go out in, and which of them the
//! compositor still holds. Shared memory, which each frame is copied into, or
//! where the compositor takes them, dma-bufs Servo draws into directly
//! ([`GpuBuffers`], made by the rendering context).

use std::fs::File;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;

use protocol::surface::{DmabufLayout, MAX_SIDE, SurfacePart};
use serde_json::Value;

use crate::shm;

/// Two in shared memory: one the compositor is copying out, one to draw the next
/// frame into.
pub const BUFFERS: usize = 2;
/// Three on the GPU: the compositor keeps the frame on screen until a newer one
/// has been drawn, so one is shown, one may be waiting to be, and one is drawn into.
pub const GPU_BUFFERS: usize = 3;

/// Dma-bufs the rendering context draws frames into, to send the compositor.
pub struct GpuBuffers {
    pub fds: Vec<OwnedFd>,
    pub stride: u32,
    pub layout: DmabufLayout,
}

pub struct Surface {
    /// The compositor's `attach` request, whose stream the parts go out on.
    pub req: u64,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    /// The compositor can take dma-bufs (it said so attaching).
    pub dmabuf: bool,
    /// Shared memory to copy frames into; empty when frames go out as dma-bufs.
    buffers: Vec<File>,
    /// Frames go out in dma-bufs the rendering context draws into.
    pub on_gpu: bool,
    /// The frame each buffer holds until the compositor releases it (None: free).
    holds: Vec<Option<u64>>,
    seq: u64,
    /// A frame should go out as soon as a buffer is free.
    pub want_frame: bool,
}

/// A size the compositor asked for, checked.
pub fn checked(width: u32, height: u32, scale: f32) -> Result<(u32, u32, f32), String> {
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!("a {width}x{height} surface"));
    }
    if !(0.25..=8.0).contains(&scale) {
        return Err(format!("scale {scale}"));
    }
    Ok((width, height, scale))
}

impl Surface {
    /// A surface for attachment `req`, with no buffers until [`Surface::resize`];
    /// `dmabuf` if the compositor takes dma-bufs.
    pub fn new(req: u64, dmabuf: bool) -> Surface {
        Surface {
            req,
            width: 0,
            height: 0,
            scale: 1.0,
            dmabuf,
            buffers: Vec::new(),
            on_gpu: false,
            holds: Vec::new(),
            seq: 0,
            want_frame: true,
        }
    }

    /// New buffers for a `width` by `height` surface: the part announcing them,
    /// and the descriptors to send with it.
    pub fn resize(&mut self, width: u32, height: u32, scale: f32) -> io::Result<(Value, Vec<OwnedFd>)> {
        let stride = width * 4;
        let buffers: Vec<File> = (0..BUFFERS)
            .map(|_| shm::buffer(u64::from(stride) * u64::from(height)))
            .collect::<io::Result<_>>()?;
        let fds = buffers.iter().map(|b| b.try_clone().map(OwnedFd::from)).collect::<io::Result<_>>()?;
        (self.width, self.height, self.scale) = (width, height, scale);
        self.buffers = buffers;
        self.on_gpu = false;
        self.holds = vec![None; BUFFERS];
        self.want_frame = true;
        let part = SurfacePart::Buffers { width, height, stride, count: BUFFERS as u32, dmabuf: None };
        Ok((serde_json::to_value(part).expect("serializes"), fds))
    }

    /// Dma-bufs `gpu` for a `width` by `height` surface, which frames are drawn
    /// straight into: the part announcing them, and their descriptors to send.
    pub fn resize_gpu(
        &mut self,
        width: u32,
        height: u32,
        scale: f32,
        gpu: GpuBuffers,
    ) -> (Value, Vec<OwnedFd>) {
        let count = gpu.fds.len();
        (self.width, self.height, self.scale) = (width, height, scale);
        self.buffers = Vec::new();
        self.on_gpu = true;
        self.holds = vec![None; count];
        self.want_frame = true;
        let part = SurfacePart::Buffers {
            width,
            height,
            stride: gpu.stride,
            count: count as u32,
            dmabuf: Some(gpu.layout),
        };
        (serde_json::to_value(part).expect("serializes"), gpu.fds)
    }

    /// A buffer the compositor doesn't hold, to draw the next frame into.
    pub fn free_buffer(&self) -> Option<usize> {
        self.holds.iter().position(Option::is_none)
    }

    /// A frame has been drawn into dma-buf `buffer`: the part that says so, and the
    /// buffer is the compositor's until it hands it back.
    pub fn drawn(&mut self, buffer: usize) -> Value {
        self.seq += 1;
        self.holds[buffer] = Some(self.seq);
        self.want_frame = false;
        serde_json::to_value(SurfacePart::Frame { buffer: buffer as u32, seq: self.seq }).expect("serializes")
    }

    /// The compositor has copied frame `seq` out of buffer `buffer`.
    pub fn release(&mut self, buffer: u32, seq: u64) {
        if let Some(h) = self.holds.get_mut(buffer as usize)
            && *h == Some(seq)
        {
            *h = None;
        }
    }

    pub fn has_free_buffer(&self) -> bool {
        self.holds.iter().any(Option::is_none)
    }

    /// Put a `width` by `height` RGBA frame into a free buffer, returning the part
    /// that says so (None if every buffer is held). A frame of another size (drawn
    /// before a resize caught up) fills what overlaps.
    pub fn put(&mut self, width: u32, height: u32, rgba: &[u8]) -> io::Result<Option<Value>> {
        let Some(i) = self.free_buffer() else { return Ok(None) };
        let Some(file) = self.buffers.get(i) else { return Ok(None) };
        let stride = self.width as usize * 4;
        if width == self.width && height == self.height {
            file.write_all_at(&rgba[..stride * height as usize], 0)?;
        } else {
            let row = width.min(self.width) as usize * 4;
            for y in 0..height.min(self.height) as usize {
                file.write_all_at(&rgba[y * width as usize * 4..][..row], (y * stride) as u64)?;
            }
        }
        Ok(Some(self.drawn(i)))
    }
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
    fn frames_go_into_free_buffers_until_released() {
        let mut s = Surface::new(9, false);
        let (part, fds) = s.resize(2, 1, 2.0).unwrap();
        assert_eq!(part, json!({"part": "buffers", "width": 2, "height": 1, "stride": 8, "count": 2}));
        assert_eq!(fds.len(), BUFFERS);
        assert_eq!(s.put(2, 1, &[1; 8]).unwrap(), Some(json!({"part": "frame", "buffer": 0, "seq": 1})));
        assert_eq!(s.put(2, 1, &[2; 8]).unwrap(), Some(json!({"part": "frame", "buffer": 1, "seq": 2})));
        assert_eq!(read(&fds[0], 8), [1; 8]);
        assert_eq!(read(&fds[1], 8), [2; 8]);
        assert!(!s.has_free_buffer());
        assert_eq!(s.put(2, 1, &[3; 8]).unwrap(), None, "both held");
        // A release naming an older frame in that buffer frees nothing.
        s.release(0, 7);
        assert!(!s.has_free_buffer());
        s.release(0, 1);
        assert_eq!(s.put(2, 1, &[3; 8]).unwrap(), Some(json!({"part": "frame", "buffer": 0, "seq": 3})));
        assert_eq!(read(&fds[0], 8), [3; 8]);
    }

    #[test]
    fn a_frame_of_the_old_size_fills_what_overlaps() {
        let mut s = Surface::new(1, false);
        let (_, fds) = s.resize(2, 2, 1.0).unwrap();
        // 1x1, then 3x3: neither spills over the 2x2 buffer.
        s.put(1, 1, &[5; 4]).unwrap();
        assert_eq!(read(&fds[0], 16), [[5; 4], [0; 4], [0; 4], [0; 4]].concat());
        let big: Vec<u8> = (0..36).collect();
        s.put(3, 3, &big).unwrap();
        assert_eq!(read(&fds[1], 16), [&big[0..8], &big[12..20]].concat());
        assert!(checked(0, 5, 1.0).is_err() && checked(5, 5, 100.0).is_err() && checked(5, 5, 2.0).is_ok());
    }

    #[test]
    fn frames_drawn_into_dma_bufs_are_held_until_handed_back() {
        let mut s = Surface::new(4, true);
        let layout = DmabufLayout {
            fourcc: protocol::surface::DRM_FORMAT_ABGR8888,
            modifier: 0,
            offset: 0,
            ..DmabufLayout::default()
        };
        let fds: Vec<OwnedFd> = (0..GPU_BUFFERS).map(|_| crate::shm::buffer(64).unwrap().into()).collect();
        let (part, sent) = s.resize_gpu(4, 2, 1.0, GpuBuffers { fds, stride: 32, layout });
        assert_eq!(
            part,
            json!({"part": "buffers", "width": 4, "height": 2, "stride": 32, "count": 3,
                   "dmabuf": {"fourcc": layout.fourcc, "modifier": 0, "offset": 0}})
        );
        assert_eq!(sent.len(), GPU_BUFFERS);
        assert!(s.on_gpu);
        // Three frames fill the three buffers; nothing is copied anywhere.
        for i in 0..3 {
            assert_eq!(s.free_buffer(), Some(i));
            assert_eq!(s.drawn(i), json!({"part": "frame", "buffer": i, "seq": i + 1}));
        }
        assert_eq!(s.free_buffer(), None, "the compositor holds them all");
        assert_eq!(s.put(4, 2, &[0; 32]).unwrap(), None, "and there's no memory to copy into");
        s.release(1, 2);
        assert_eq!(s.free_buffer(), Some(1));
        // Back to shared memory (the GPU path failed): copies again.
        let (part, _) = s.resize(4, 2, 1.0).unwrap();
        assert!(!s.on_gpu && part.get("dmabuf").is_none());
        assert!(s.put(4, 2, &[0; 32]).unwrap().is_some());
    }
}
