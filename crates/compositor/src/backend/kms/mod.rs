//! KMS backend: full-screen output straight to DRM/KMS, for the device images.
//!
//! Frames reach the display one of two ways (`--scanout`, see
//! [`crate::backend::Scanout`]), into one of three KMS dumb buffers that are
//! page-flipped on vblank:
//!
//! - **Direct (Spike B):** each dumb buffer is exported as a dma-buf and imported into
//!   the GPU as a linear texture ([`crate::headless::Offscreen::import_dmabuf`]), and
//!   the frame is drawn straight into it. No readback, no copy. On a Pi 4 (V3DV) at
//!   3440x1440 a frame went from 125 ms to 57 ms. The default wherever the GPU's driver
//!   can import dma-bufs.
//! - **Copy (Spike A):** wgpu renders into an offscreen texture, the pixels are read
//!   back and copied into the dumb buffer. Works with any Vulkan driver, lavapipe
//!   included (QEMU, the Pi 3), whose frames are in ordinary memory anyway.
//!
//! It can also render fewer rows than the display mode and have the display's primary
//! plane scale the frame up, in the display hardware (`--render-height`; see
//! [`crate::backend::RenderHeight`]). That's off by default: text comes out fuzzy.
//!
//! Input comes from libinput ([`input`]), with keymaps from xkbcommon, and feeds the
//! same [`crate::seat::Seat`] as the hosted backend. The pointer is drawn on the
//! display's cursor plane, so moving it costs no redraw, and a thread of its own moves it
//! ([`reader`]), so nothing the frame loop does holds it up. While it drags something,
//! the cursor moves with the frames instead of with input, so it stays on what it
//! drags ([`crate::follow`]), and each drag is logged as one `drag (…):` line:
//! refresh pacing, frame cost, input-to-screen time and how far the cursor was off. While it runs, the text
//! console's keyboard is off and the console doesn't draw ([`console`]), and SIGTERM
//! ends the frame loop normally so both come back ([`signals`]).
//!
//! Each frame redraws only what changed ([`crate::damage`]). Direct scanout cycles
//! through several buffers, so the tracker keeps a short history and each buffer gets
//! the damage of every frame since it was last drawn into. With direct scanout, a
//! partial frame is drawn through aliases of the back buffer, one per damaged
//! rectangle ([`crate::alias`], [`aliases`]): a pass on the whole buffer would load and
//! store every tile, ~12 ms at 3440x1440 on the Pi 4 however small the damage, where
//! an alias's pass touches only its own (~0.5 ms for 64x64). Where an alias can't be
//! imported, partial frames are drawn with scissors on the whole buffer instead.
//!
//! Where the GPU's driver makes a fence for a frame ([`crate::frame_fence`]) and the
//! display takes it (`IN_FENCE_FD`), a direct frame flips once it's submitted: the
//! kernel holds the flip until the fence says it's drawn, so the next
//! frame's CPU work overlaps its GPU work (the `display.gpu_overlap` setting, on by
//! default). Elsewhere, and while a viewer watches the shared screen, a frame
//! waits for the GPU first.
//!
//! While the user has screen sharing on, it also shares the screen, coded to H.264 by
//! the Pi 4's video hardware straight from the scanout buffers ([`share`]).
//!
//! While the desktop sleeps ([`crate::sleep`]) the display is turned off, and over
//! HDMI-CEC the TV is sent to standby, then turned back on when it wakes ([`cec`];
//! `--cec off` leaves the TV alone). While it's awake the GPU stays on too, so no frame
//! waits for it to power up ([`gpu_power`]).
//!
//! [`display`] is shared with `spikes/kms-probe`, which measures the same path, and
//! [`share`] with `spikes/share-probe`.

#[cfg(target_os = "linux")]
mod aliases;
#[cfg(target_os = "linux")]
pub mod canvas_plane;
#[cfg(target_os = "linux")]
mod cec;
#[cfg(target_os = "linux")]
mod console;
#[cfg(target_os = "linux")]
pub mod display;
/// The frame on an overlay plane, the background on the primary under it (#108).
mod frame_plane;
/// Keeping the GPU awake while the display is on (#1238).
#[cfg(any(target_os = "linux", test))]
mod gpu_power;
#[cfg(target_os = "linux")]
pub mod input;
#[cfg(target_os = "linux")]
mod plane;
#[cfg(target_os = "linux")]
mod reader;
#[cfg(target_os = "linux")]
mod recording;
#[cfg(target_os = "linux")]
mod run;
#[cfg(target_os = "linux")]
pub mod share;
#[cfg(target_os = "linux")]
mod signals;
#[cfg(target_os = "linux")]
pub mod window_plane;
#[cfg(target_os = "linux")]
pub mod writeback;

#[cfg(target_os = "linux")]
pub use run::run;

#[cfg(not(target_os = "linux"))]
pub fn run(_opts: crate::backend::Options) -> Result<(), Box<dyn std::error::Error>> {
    Err("the KMS backend drives DRM/KMS and only runs on Linux".into())
}
