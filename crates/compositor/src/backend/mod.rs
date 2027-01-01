//! Display backends. Each owns its event loop and feeds the shared scene,
//! window manager and renderer.

#[cfg(feature = "hosted")]
pub mod hosted;
#[cfg(feature = "kms")]
pub mod kms;

pub use crate::options::{CPU_RENDER_HEIGHT, Options, RenderHeight, Scanout, ShareOptions};
