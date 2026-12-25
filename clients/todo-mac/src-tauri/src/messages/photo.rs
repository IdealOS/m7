//! Making a contact's picture small enough to pass on, with Apple's ImageIO.

use std::ptr::null_mut;

use objc2_core_foundation::{
    CFBoolean, CFData, CFDictionary, CFMutableData, CFNumber, CFRetained, CFString, CFType, CGPoint, CGRect,
    CGSize,
};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    kCGColorSpaceSRGB,
};
use objc2_image_io::{
    CGImageDestination, CGImageSource, kCGImageDestinationLossyCompressionQuality,
    kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform,
    kCGImageSourceThumbnailMaxPixelSize,
};

/// How wide and high it may be: it's shown at 40 at most, on a screen with twice the pixels.
const SIDE: i32 = 96;
const QUALITY: f64 = 0.7;

/// `picture`, in any format macOS reads, as a small JPEG. None if it can't be read.
pub fn small(picture: &[u8]) -> Option<Vec<u8>> {
    within(picture, SIDE)
}

fn within(picture: &[u8], side: i32) -> Option<Vec<u8>> {
    let picture = CFData::from_bytes(picture);
    let made = CFMutableData::new(None, 0)?;
    // SAFETY: the keys are ImageIO's own, with values of the types it documents for them.
    unsafe {
        let yes: &CFType = CFBoolean::new(true);
        let options: &CFDictionary<CFString, CFType> = &CFDictionary::from_slices(
            &[
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceThumbnailMaxPixelSize,
            ],
            &[yes, yes, &CFNumber::new_i32(side)],
        );
        let image =
            CGImageSource::with_data(&picture, None)?.thumbnail_at_index(0, Some(options.as_opaque()))?;
        let image = plain(&image)?;
        let to = CGImageDestination::with_data(&made, &CFString::from_static_str("public.jpeg"), 1, None)?;
        let quality: &CFType = &CFNumber::new_f64(QUALITY);
        let options: &CFDictionary<CFString, CFType> =
            &CFDictionary::from_slices(&[kCGImageDestinationLossyCompressionQuality], &[quality]);
        to.add_image(&image, Some(options.as_opaque()));
        to.finalize().then(|| made.to_vec())
    }
}

/// `image` in sRGB, on white where it's see-through. In other colours a JPEG comes with a
/// description of them, which can be longer than the picture, and not all that show it heed it.
fn plain(image: &CGImage) -> Option<CFRetained<CGImage>> {
    let (w, h) = (CGImage::width(Some(image)), CGImage::height(Some(image)));
    // SAFETY: with no memory given, it makes its own, as long as the size and format need.
    let on = unsafe {
        let srgb = CGColorSpace::with_name(Some(kCGColorSpaceSRGB))?;
        CGBitmapContextCreate(null_mut(), w, h, 8, 0, Some(&srgb), CGImageAlphaInfo::NoneSkipLast.0)?
    };
    let all = CGRect::new(CGPoint::ZERO, CGSize::new(w as f64, h as f64));
    CGContext::set_rgb_fill_color(Some(&on), 1.0, 1.0, 1.0, 1.0);
    CGContext::fill_rect(Some(&on), all);
    CGContext::draw_image(Some(&on), all, Some(image));
    CGBitmapContextCreateImage(Some(&on))
}

#[cfg(test)]
mod tests {
    use computer_link::messages::MAX_PHOTO;

    use super::*;

    /// A PNG in colour, each pixel as `at` has it.
    fn picture(w: u32, h: u32, at: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut made = Vec::new();
        let mut to = png::Encoder::new(&mut made, w, h);
        to.set_color(png::ColorType::Rgb);
        let mut to = to.write_header().unwrap();
        let pixels: Vec<u8> =
            (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| at(x, y)).collect();
        to.write_image_data(&pixels).unwrap();
        to.finish().unwrap();
        made
    }

    /// How wide and high a JPEG says it is.
    fn sides(jpeg: &[u8]) -> (u16, u16) {
        assert!(jpeg.starts_with(&[0xff, 0xd8]));
        let mut at = 2;
        loop {
            let (kind, long) = (jpeg[at + 1], u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            if (0xc0..=0xc2).contains(&kind) {
                let side = |i: usize| u16::from_be_bytes([jpeg[at + i], jpeg[at + i + 1]]);
                return (side(7), side(5));
            }
            at += 2 + usize::from(long);
        }
    }

    #[test]
    fn a_picture_is_made_small_in_its_own_shape() {
        let soft = |x: u32, y: u32| [(x / 3) as u8, (y / 3) as u8, 120];
        let square = small(&picture(640, 640, soft)).unwrap();
        assert_eq!(sides(&square), (96, 96));
        assert_eq!(sides(&small(&picture(640, 320, soft)).unwrap()), (96, 48));
        assert_eq!(sides(&small(&square).unwrap()), (96, 96), "a JPEG will do as well");
        // Nothing takes more bytes than noise.
        let noise = |x: u32, y: u32| (x * 7919 + y * 104_729 + 1).wrapping_mul(2_654_435_761).to_le_bytes();
        let noise = small(&picture(96, 96, |x, y| noise(x, y)[1..].try_into().unwrap())).unwrap();
        assert!(noise.len() <= MAX_PHOTO, "{}", noise.len());
        println!("bytes: {} usual, {} noise", square.len(), noise.len());
    }

    #[test]
    fn one_in_other_colours_comes_without_a_description_of_them() {
        // As a phone's, and one in shades of grey.
        let wide = std::fs::read("/System/Library/ColorSync/Profiles/Display P3.icc").unwrap();
        for (color, profile) in [(png::ColorType::Rgb, Some(wide)), (png::ColorType::Grayscale, None)] {
            let mut info = png::Info::with_size(640, 640);
            info.color_type = color;
            info.icc_profile = profile.map(Into::into);
            let mut made = Vec::new();
            let mut to = png::Encoder::with_info(&mut made, info).unwrap().write_header().unwrap();
            to.write_image_data(&vec![90; 640 * 640 * color.samples()]).unwrap();
            to.finish().unwrap();
            let jpeg = small(&made).unwrap();
            assert!(jpeg.len() < 2048 && !jpeg.windows(11).any(|w| w == b"ICC_PROFILE"), "{}", jpeg.len());
        }
    }

    #[test]
    fn what_isnt_a_picture_is_none() {
        assert_eq!(small(b""), None);
        assert_eq!(small(b"not a picture"), None);
        assert_eq!(small(&picture(640, 640, |_, _| [9; 3])[..60]), None, "cut short");
    }

    #[test]
    #[ignore = "measures"]
    fn how_long_it_takes() {
        let whole = picture(640, 640, |x, y| [(x ^ y) as u8, (x / 3) as u8, (y / 3) as u8]);
        // Contacts keeps JPEGs.
        let whole = within(&whole, 640).unwrap();
        let mut took: Vec<_> = (0..200)
            .map(|_| {
                let start = std::time::Instant::now();
                small(&whole).unwrap();
                start.elapsed()
            })
            .collect();
        let first = took[0];
        took.sort();
        println!(
            "{} KB: first {first:?}, median {:?}, 90% {:?}, longest {:?}",
            whole.len() / 1024,
            took[100],
            took[180],
            took[199]
        );
    }
}
