//! Whichever encoder a Linux machine has: the Pi's, or else a PC's graphics.

use super::{Config, Frame, Packet, pc, pi};

pub enum Encoder {
    Pi(pi::Encoder),
    Pc(pc::Encoder),
}

pub fn available() -> bool {
    pi::available() || pc::available()
}

impl Encoder {
    pub fn open(config: &Config) -> Result<Encoder, String> {
        if pi::available() {
            pi::Encoder::open(config).map(Encoder::Pi)
        } else if pc::available() {
            pc::Encoder::open(config).map(Encoder::Pc)
        } else {
            Err("there's no video encoder for this machine".into())
        }
    }

    pub fn takes_dma_bufs(&self) -> bool {
        matches!(self, Encoder::Pi(_))
    }

    pub fn encode(&mut self, frame: Frame, at: u64, keyframe: bool) -> Result<Vec<Packet>, String> {
        match self {
            Encoder::Pi(e) => e.encode(frame, at, keyframe),
            Encoder::Pc(e) => e.encode(frame, at, keyframe),
        }
    }

    pub fn finish(self) -> Result<Vec<Packet>, String> {
        match self {
            Encoder::Pi(e) => e.finish(),
            Encoder::Pc(_) => Ok(Vec::new()),
        }
    }
}
