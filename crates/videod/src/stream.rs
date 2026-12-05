//! A video's stream: the blob's bytes, mapped read-only, cut into access units.

use std::ops::{Deref, Range};
use std::os::fd::{AsRawFd, OwnedFd};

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

/// A video to play: its bytes, its access units (one picture each) and which are
/// keyframes, its parameter sets, and its frame rate.
pub struct Stream {
    pub data: Box<dyn Deref<Target = [u8]> + Send + Sync>,
    pub units: Vec<Range<usize>>,
    keyframes: Vec<usize>,
    pub parameter_sets: Vec<u8>,
    pub frame_rate: f64,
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
        Ok(Stream { data, units, keyframes, parameter_sets, frame_rate })
    }

    /// Access unit `i`'s bytes.
    pub fn unit(&self, i: usize) -> &[u8] {
        &self.data[self.units[i].clone()]
    }

    /// The keyframe at or before frame `frame`: where a seek to it starts.
    pub fn keyframe_before(&self, frame: usize) -> usize {
        let i = self.keyframes.partition_point(|&k| k <= frame);
        self.keyframes[i.saturating_sub(1)]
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
        let s = Stream::new(Box::new(data), 24.0).unwrap();
        assert_eq!(s.units.len(), 5);
        assert_eq!(s.parameter_sets, sps);
        assert_eq!([0, 2, 3, 4, 9].map(|f| s.keyframe_before(f)), [0, 0, 3, 3, 3]);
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
