//! Making a contact's picture small enough to pass on, with Apple's ImageIO.

use objc2_core_foundation::{CFBoolean, CFData, CFDictionary, CFMutableData, CFNumber, CFString, CFType};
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
            &[yes, yes, &CFNumber::new_i32(SIDE)],
        );
        let image =
            CGImageSource::with_data(&picture, None)?.thumbnail_at_index(0, Some(options.as_opaque()))?;
        let to = CGImageDestination::with_data(&made, &CFString::from_static_str("public.jpeg"), 1, None)?;
        let quality: &CFType = &CFNumber::new_f64(QUALITY);
        let options: &CFDictionary<CFString, CFType> =
            &CFDictionary::from_slices(&[kCGImageDestinationLossyCompressionQuality], &[quality]);
        to.add_image(&image, Some(options.as_opaque()));
        to.finalize().then(|| made.to_vec())
    }
}
