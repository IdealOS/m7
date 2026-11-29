//! Reading a finished frame back from the GPU, for both rendering contexts.

use gleam::gl::{self, Gl};
use servo::{DeviceIntRect, RgbaImage};

/// `rect` of `framebuffer`, top row first.
pub fn read(gl: &dyn Gl, framebuffer: u32, rect: DeviceIntRect) -> Option<RgbaImage> {
    gl.bind_framebuffer(gl::FRAMEBUFFER, framebuffer);
    gl.bind_vertex_array(0);
    let (w, h) = (rect.width(), rect.height());
    let mut pixels = gl.read_pixels(rect.min.x, rect.min.y, w, h, gl::RGBA, gl::UNSIGNED_BYTE);
    flip(&mut pixels, w as usize * 4);
    RgbaImage::from_raw(w as u32, h as u32, pixels)
}

/// Turns rows of `stride` bytes upside down: GL's go bottom up.
fn flip(pixels: &mut [u8], stride: usize) {
    if stride == 0 {
        return;
    }
    let h = pixels.len() / stride;
    for y in 0..h / 2 {
        let (top, bottom) = pixels.split_at_mut((h - y - 1) * stride);
        top[y * stride..(y + 1) * stride].swap_with_slice(&mut bottom[..stride]);
    }
}

#[cfg(test)]
mod tests {
    use super::flip;

    #[test]
    fn rows_turn_upside_down() {
        let mut odd = vec![1, 1, 2, 2, 3, 3];
        flip(&mut odd, 2);
        assert_eq!(odd, [3, 3, 2, 2, 1, 1]);
        let mut even = vec![1, 2, 3, 4];
        flip(&mut even, 1);
        assert_eq!(even, [4, 3, 2, 1]);
    }
}
