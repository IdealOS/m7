//! A PC's graphics, through libva. Each frame is coded before the next is taken.

use va::encoder::{self, Settings};
use va::headers::Shape;

use super::{Config, Frame, Packet, Profile, nv12};

pub struct Encoder {
    va: encoder::Encoder,
    size: (usize, usize),
}

/// Whether there may be one: graphics, and a libva to reach them. Whether they code video
/// takes loading their driver, tens of megabytes of it, so that's left until it's used.
pub fn available() -> bool {
    std::path::Path::new("/dev/dri/renderD128").exists() && va::sys::Lib::system().is_ok()
}

impl Encoder {
    pub fn open(config: &Config) -> Result<Encoder, String> {
        let shape = Shape {
            width: config.width,
            height: config.height,
            fps: config.fps,
            high: config.profile == Profile::High,
        };
        let settings = Settings { shape, bitrate: config.bitrate, keyframe_every: config.keyframe_every };
        let size = (config.width as usize, config.height as usize);
        Ok(Encoder { va: encoder::Encoder::open(settings)?, size })
    }

    pub fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
        let size = self.size;
        let (data, keyframe) =
            self.va.encode(keyframe, |(luma, chroma)| nv12::fill_planes(luma, chroma, size, &frame))?;
        Ok(vec![Packet { data, at, keyframe }])
    }
}
