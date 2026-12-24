//! A video's stream: where a player's access units come from ([`Demux`]), and the
//! raw H.264 kind ([`Stream`]), the blob's bytes mapped read-only and cut into
//! access units. Containers are [`crate::container`]'s.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::{Deref, Range};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex};

/// A blob's bytes, mapped read-only for as long as it's played.
pub struct Blob {
    ptr: *const u8,
    len: usize,
}

// SAFETY: the mapping is read-only and private, and lives until the Blob drops.
unsafe impl Send for Blob {}
// SAFETY: as above; nothing writes through it.
unsafe impl Sync for Blob {}

impl Blob {
    /// Map `fd` (a blob dbd sent) in full.
    pub fn map(fd: &OwnedFd) -> Result<Blob, String> {
        // SAFETY: a zeroed stat for fstat to fill.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: a valid descriptor and a stat to fill.
        if unsafe { libc::fstat(fd.as_raw_fd(), &mut st) } != 0 {
            return Err(format!("its size: {}", std::io::Error::last_os_error()));
        }
        let len = usize::try_from(st.st_size).map_err(|_| "a negative size")?;
        if len == 0 {
            return Err("it's empty".into());
        }
        // SAFETY: a read-only private mapping of a valid descriptor, `len` bytes.
        let ptr = unsafe {
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_PRIVATE, fd.as_raw_fd(), 0)
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mapping it: {}", std::io::Error::last_os_error()));
        }
        Ok(Blob { ptr: ptr.cast(), len })
    }
}

/// A frame buffer's first `len` bytes, mapped shared and read-only (a dma-buf
/// can't be mapped private), for as long as it's looked at.
pub struct Mapped {
    ptr: *const u8,
    len: usize,
}

impl Mapped {
    pub fn map(fd: &OwnedFd, len: usize) -> Result<Mapped, String> {
        if len == 0 {
            return Err("nothing to map".into());
        }
        // SAFETY: a read-only shared mapping of a valid descriptor, `len` bytes.
        let ptr = unsafe {
            libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ, libc::MAP_SHARED, fd.as_raw_fd(), 0)
        };
        if ptr == libc::MAP_FAILED {
            return Err(format!("mapping it: {}", std::io::Error::last_os_error()));
        }
        Ok(Mapped { ptr: ptr.cast(), len })
    }
}

impl Deref for Mapped {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: `len` mapped bytes from `ptr`, alive until drop.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map`.
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}

impl Deref for Blob {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        // SAFETY: `len` mapped bytes from `ptr`, alive until drop.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Blob {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map`.
        unsafe { libc::munmap(self.ptr as *mut libc::c_void, self.len) };
    }
}

/// When the pictures given to the decoder are shown, in nanoseconds: a film's
/// needn't be a fixed time apart (one from a DVD is often 24 a second in parts
/// and 30 in others). They go in as they're decoded, B-frames out of order, and
/// the decoder gives a picture out only once it has all those shown before it: so
/// the earliest here is the time of the next picture out.
#[derive(Default)]
pub struct Times(Mutex<BinaryHeap<Reverse<u64>>>);

impl Times {
    pub fn push(&self, secs: f64) {
        self.0.lock().unwrap().push(Reverse((secs.max(0.0) * 1e9).round() as u64));
    }

    /// The time of the next picture out of the decoder, in seconds.
    pub fn pop(&self) -> Option<f64> {
        self.0.lock().unwrap().pop().map(|Reverse(ns)| ns as f64 / 1e9)
    }

    /// A seek: the pictures in the decoder never come out.
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// How many seconds of a film are here already, past what's been given; `None` if
/// that isn't known.
pub type Ahead = Box<dyn Fn() -> Option<f64> + Send>;

/// How a video is compressed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    H264,
    H265,
}

impl std::fmt::Display for Codec {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            Codec::H264 => "H.264",
            Codec::H265 => "H.265",
        })
    }
}

/// A video's access units (one picture each), in the order they're decoded.
pub trait Demux: Send {
    /// What its access units are.
    fn codec(&self) -> Codec {
        Codec::H264
    }
    /// How many frames it has.
    fn frames(&self) -> u32;
    /// Frames a second.
    fn frame_rate(&self) -> f64;
    /// When each picture given with [`Demux::next_unit`] is shown, if the file
    /// says so reliably; if not, they're [`Demux::frame_rate`] apart.
    fn times(&self) -> Option<Arc<Times>> {
        None
    }
    /// How much of it is read ahead, if it comes over the network.
    fn ahead(&self) -> Option<Ahead> {
        None
    }
    /// The next access unit as Annex B, with the parameter sets in front of the
    /// first and of the first after a seek; `None` at the end.
    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String>;
    /// Go on from the keyframe at or before frame `frame`: the frame it's at. (In H.265
    /// it can be a few after, where the pictures shown just before a keyframe can't be
    /// decoded from it.)
    fn seek(&mut self, frame: u32) -> Result<u32, String>;
}

/// A raw H.264 stream to play: its bytes, its access units and which are
/// keyframes, its parameter sets, and its frame rate (which it doesn't say itself).
pub struct Stream {
    data: Box<dyn Deref<Target = [u8]> + Send + Sync>,
    units: Vec<Range<usize>>,
    keyframes: Vec<usize>,
    parameter_sets: Vec<u8>,
    frame_rate: f64,
    /// The next access unit to give.
    next: usize,
    /// It follows a seek: the parameter sets go in front.
    params_first: bool,
}

impl Stream {
    /// `data`, an H.264 Annex B stream, played at `frame_rate`.
    pub fn new(data: Box<dyn Deref<Target = [u8]> + Send + Sync>, frame_rate: f64) -> Result<Stream, String> {
        let units = v4l2::annexb::access_units(&data);
        if units.is_empty() {
            return Err("not an H.264 stream (no start codes)".into());
        }
        let keyframes: Vec<usize> =
            (0..units.len()).filter(|&i| v4l2::annexb::is_keyframe(&data[units[i].clone()])).collect();
        if keyframes.first() != Some(&0) {
            return Err("an H.264 stream that doesn't start with a keyframe".into());
        }
        let parameter_sets = v4l2::annexb::parameter_sets(&data);
        Ok(Stream { data, units, keyframes, parameter_sets, frame_rate, next: 0, params_first: false })
    }
}

impl Demux for Stream {
    fn frames(&self) -> u32 {
        self.units.len() as u32
    }

    fn frame_rate(&self) -> f64 {
        self.frame_rate
    }

    fn next_unit(&mut self) -> Result<Option<Vec<u8>>, String> {
        let Some(range) = self.units.get(self.next).cloned() else { return Ok(None) };
        self.next += 1;
        // The stream starts with its parameter sets: only a seek needs them again.
        let params: &[u8] = if std::mem::take(&mut self.params_first) { &self.parameter_sets } else { &[] };
        Ok(Some([params, &self.data[range]].concat()))
    }

    fn seek(&mut self, frame: u32) -> Result<u32, String> {
        let i = self.keyframes.partition_point(|&k| k <= frame as usize);
        let at = self.keyframes[i.saturating_sub(1)];
        self.next = at;
        self.params_first = at != 0;
        Ok(at as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nal(header: u8, payload: &[u8]) -> Vec<u8> {
        [&[0, 0, 0, 1, header][..], payload].concat()
    }

    #[test]
    fn a_stream_is_cut_into_units_and_seeks_to_keyframes() {
        let (sps, idr, p) = (nal(0x67, &[0x64]), nal(0x65, &[0x88]), nal(0x41, &[0x9a]));
        let data = [&sps[..], &idr, &p, &p, &idr, &p].concat();
        let mut s = Stream::new(Box::new(data), 24.0).unwrap();
        assert_eq!((s.frames(), s.frame_rate()), (5, 24.0));
        assert_eq!(s.parameter_sets, sps);
        assert_eq!(s.next_unit().unwrap(), Some([&sps[..], &idr].concat()), "the first, as it is");
        assert_eq!(s.next_unit().unwrap(), Some(p.clone()));
        assert_eq!([0, 2, 3, 4, 9].map(|f| s.seek(f).unwrap()), [0, 0, 3, 3, 3]);
        assert_eq!(s.next_unit().unwrap(), Some([&sps[..], &idr].concat()), "after a seek, with the SPS");
        assert_eq!(s.next_unit().unwrap(), Some(p.clone()));
        assert_eq!(s.next_unit().unwrap(), None);
        s.seek(0).unwrap();
        assert_eq!(
            s.next_unit().unwrap(),
            Some([&sps[..], &idr].concat()),
            "from the top: in the stream already"
        );
        assert!(Stream::new(Box::new(vec![1, 2, 3]), 30.0).is_err(), "no start codes");
        assert!(Stream::new(Box::new([&p[..], &idr].concat()), 30.0).is_err(), "no keyframe first");
    }

    #[test]
    fn a_blob_is_mapped_whole() {
        let path = std::env::temp_dir().join(format!("videod-blob-{}", std::process::id()));
        std::fs::write(&path, b"hello").unwrap();
        let fd = OwnedFd::from(std::fs::File::open(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&*Blob::map(&fd).unwrap(), b"hello");
    }
}
