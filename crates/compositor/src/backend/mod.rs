//! Display backends. Each owns its event loop and feeds the shared scene,
//! window manager and renderer.

#[cfg(feature = "hosted")]
pub mod hosted;
#[cfg(feature = "kms")]
pub mod kms;

#[derive(Debug, Clone)]
pub struct Options {
    /// Logical size of the hosted window.
    pub width: u32,
    pub height: u32,
    /// Windows in the demo scene.
    pub windows: usize,
    /// Redraw every vsync even when nothing changed, to measure frame time.
    pub continuous: bool,
    /// Let tools feed input in with `inspect_input` (`--inject`). Off by default
    /// in both backends; on a device only a dev `/data/session.conf` turns it on.
    pub inject: bool,
    /// DRM device for the KMS backend; `None` picks the first with a connected display.
    pub card: Option<String>,
    /// The KMS backend's display mode (`--mode WxH`); `None` takes the display's
    /// preferred one.
    pub mode: Option<(u32, u32)>,
    /// How many rows the KMS backend renders.
    pub render_height: RenderHeight,
    /// How finished frames reach the KMS backend's scanout buffers.
    pub scanout: Scanout,
    /// Start in the dark theme. The `appearance.theme` setting, once read, decides.
    pub dark: bool,
    /// The KMS backend's hardware cursor moves with the frames, not with input, while
    /// the pointer drags something, so it stays on what it drags (see
    /// [`crate::follow`]). On by default; `--cursor-sync off` turns it off to compare.
    pub cursor_sync: bool,
    /// With direct scanout, the KMS backend draws a partial frame through aliases of
    /// the back buffer, one per damaged rectangle, so the GPU touches only those
    /// tiles (see [`crate::alias`]). On by default; `--damage-alias off` draws it
    /// with scissors on the whole buffer, to compare.
    pub damage_alias: bool,
    /// The KMS backend shows a video nothing covers on an overlay plane rather than
    /// drawing it (see [`crate::overlay`]). On by default; `--video-plane off` draws
    /// every video on the GPU, to compare.
    pub video_plane: bool,
    /// The most the planes may take of the Pi 4's display controller clock, in Hz
    /// (`--plane-limit MHZ`): more than that is drawn on the GPU. `None`: what
    /// [`crate::plane_load`] works out for the display's mode.
    pub plane_limit: Option<f64>,
    /// The KMS backend shows the window being dragged, or one opening or closing, on
    /// an overlay plane while nothing covers it (see [`crate::overlay::take_window`]).
    /// On by default; `--overlay-windows off` draws it on the GPU, to compare.
    pub overlay_windows: bool,
    /// The KMS backend shows a canvas with many children on an overlay plane of its
    /// own while nothing covers it, panned by the plane's source rectangle (see
    /// [`crate::canvas_plane`], #97). On by default; `--canvas-plane off` draws it
    /// on the GPU, to compare.
    pub canvas_plane: bool,
    /// The KMS backend shows the scroll view or list scrolled last on that plane
    /// too, while nothing covers it (see [`crate::scroll_plane`], #1240). Off by
    /// default until it's been watched on the Pi; `--scroll-plane on` tries it.
    pub scroll_plane: bool,
    /// Start with the KMS backend flipping to a frame as soon as it's submitted,
    /// with a fence the kernel waits for, so the next frame's CPU work
    /// overlaps this one's GPU work (on by default; `--gpu-overlap off`). The
    /// `display.gpu_overlap` setting, once read, decides. Only where the GPU's driver
    /// exports fences ([`crate::frame_fence`]) and the display takes them, and not
    /// while a viewer watches the shared screen.
    pub gpu_overlap: bool,
    /// Start with the KMS backend waiting to draw a frame until just before its vblank,
    /// so it's drawn from newer input (off by default; `--late-input on`). The
    /// `display.late_input` setting, once read, decides (see [`crate::pacing`]).
    pub late_input: bool,
    /// Start with the KMS backend showing the frame on an overlay plane, over the
    /// background on the primary plane (on by default; `--background-plane off`).
    /// The `display.background_plane` setting, once read, decides (#108).
    pub background_plane: bool,
    /// Start with windows drawn into buffers of their own (see [`crate::buffered`]).
    /// The `display.buffered_windows` setting, once read, decides.
    pub buffered: bool,
    /// While buffered, copy opaque parts without blending (`--buffered-opaque on`);
    /// the `display.buffered_opaque` setting, once read, decides.
    pub buffered_opaque: bool,
    /// While buffered, draw a window being resized straight onto the screen
    /// (`--buffered-resize direct`); the `display.buffered_direct_resize` setting,
    /// once read, decides.
    pub buffered_direct_resize: bool,
    /// The KMS backend sends a TV on the HDMI port to standby over CEC when the
    /// desktop sleeps, and turns it back on when it wakes (`kms::cec`). On by
    /// default; `--cec off` leaves the TV alone.
    pub cec: bool,
    /// How to share the screen once the user turns sharing on (`--share-port`,
    /// `--share-fps`); KMS backend only, with direct scanout. See `kms::share`.
    pub share: ShareOptions,
}

impl Options {
    /// Start `desktop` drawing buffered, and overlapping CPU and GPU work, as these
    /// options say.
    pub fn start_buffering(&self, desktop: &mut crate::desktop::Desktop) {
        desktop.set_buffered_windows(self.buffered);
        desktop.set_buffered_opaque(self.buffered_opaque);
        desktop.set_buffered_direct_resize(self.buffered_direct_resize);
        desktop.set_gpu_overlap(self.gpu_overlap);
        desktop.set_late_input(self.late_input);
        desktop.set_background_plane(self.background_plane);
    }
}

impl Default for Options {
    fn default() -> Self {
        Options {
            width: 1440,
            height: 900,
            // The Phase 0 demo's pretend windows: only when asked for (make hosted,
            // make bench), never on a device or with real apps.
            windows: 0,
            continuous: false,
            inject: false,
            card: None,
            mode: None,
            render_height: RenderHeight::Native,
            scanout: Scanout::Auto,
            dark: false,
            cursor_sync: true,
            damage_alias: true,
            video_plane: true,
            plane_limit: None,
            overlay_windows: true,
            canvas_plane: true,
            scroll_plane: false,
            gpu_overlap: true,
            late_input: false,
            background_plane: true,
            buffered: false,
            buffered_opaque: false,
            buffered_direct_resize: false,
            cec: true,
            share: ShareOptions { port: crate::sharing::DEFAULT_PORT, fps: None },
        }
    }
}

/// How to share the screen, as the command line says. Sharing itself is off
/// until the user turns it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShareOptions {
    /// The TCP port a viewer connects to for the H.264 stream.
    pub port: u16,
    /// Frames shared a second, at most; `None` picks by screen size (30 where the
    /// encoder reads the screen itself, 15 where the ISP has to scale it first).
    pub fps: Option<u32>,
}

/// How finished frames reach the display in the KMS backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scanout {
    /// Direct where the GPU can import the display's buffers, copy otherwise.
    Auto,
    /// Render offscreen, read the pixels back and copy them into the display's buffer.
    /// Works everywhere, lavapipe included; on a Pi 4 at 3440x1440 it costs ~70 ms a
    /// frame on top of drawing.
    Copy,
    /// The GPU renders straight into the display's buffers, shared as dma-bufs: no
    /// readback or copy. Fails if the driver can't import them.
    Direct,
}

impl Scanout {
    /// `auto`, `copy` or `direct`.
    pub fn parse(s: &str) -> Option<Scanout> {
        match s {
            "auto" => Some(Scanout::Auto),
            "copy" => Some(Scanout::Copy),
            "direct" => Some(Scanout::Direct),
            _ => None,
        }
    }
}

/// How many rows the KMS backend renders. A frame smaller than the display mode is
/// scaled up to fill it by the display hardware, for free, but text comes out fuzzy:
/// 720 rows on a 1080p display spreads each pixel over one and a half. The default is
/// [`RenderHeight::Native`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderHeight {
    /// At most [`CPU_RENDER_HEIGHT`] rows when rendering on the CPU (lavapipe, as on a
    /// Pi 3), whose cost grows with the pixel count; the display's own size on a GPU.
    Auto,
    /// The display's own size.
    Native,
    /// At most this many rows.
    AtMost(u32),
}

/// 720p: a 1080p display then renders 44% of its pixels. On a Pi 3B+ that made text
/// fuzzy without a visible speed-up, so it is opt-in.
pub const CPU_RENDER_HEIGHT: u32 = 720;

impl RenderHeight {
    /// `auto`, `native`, or a number of rows.
    pub fn parse(s: &str) -> Option<RenderHeight> {
        match s {
            "auto" => Some(RenderHeight::Auto),
            "native" => Some(RenderHeight::Native),
            n => n.parse().ok().filter(|&n| n > 0).map(RenderHeight::AtMost),
        }
    }

    /// The size to render for a display `mode` (width, height), with the shape of the
    /// mode. `cpu` says the renderer runs on the CPU.
    pub fn size(self, mode: (u32, u32), cpu: bool) -> (u32, u32) {
        let limit = match self {
            RenderHeight::Auto if cpu => CPU_RENDER_HEIGHT,
            RenderHeight::Auto | RenderHeight::Native => return mode,
            RenderHeight::AtMost(rows) => rows,
        };
        let (w, h) = mode;
        if h <= limit {
            return mode;
        }
        // Round to the nearest column, so 1920x1080 at 720 rows is exactly 1280x720.
        let width = (u64::from(w) * u64::from(limit) + u64::from(h) / 2) / u64::from(h);
        (width.max(1) as u32, limit)
    }
}

#[cfg(test)]
mod tests {
    use super::RenderHeight::{self, *};

    #[test]
    fn parses_scanout_modes() {
        use super::Scanout;
        assert_eq!(Scanout::parse("auto"), Some(Scanout::Auto));
        assert_eq!(Scanout::parse("copy"), Some(Scanout::Copy));
        assert_eq!(Scanout::parse("direct"), Some(Scanout::Direct));
        assert_eq!(Scanout::parse("zero-copy"), None);
        assert_eq!(super::Options::default().scanout, Scanout::Auto);
    }

    #[test]
    fn frames_overlap_by_default() {
        assert!(super::Options::default().gpu_overlap);
    }

    #[test]
    fn parses_render_heights() {
        assert_eq!(RenderHeight::parse("auto"), Some(Auto));
        assert_eq!(RenderHeight::parse("native"), Some(Native));
        assert_eq!(RenderHeight::parse("720"), Some(AtMost(720)));
        assert_eq!(RenderHeight::parse("0"), None);
        assert_eq!(RenderHeight::parse("720p"), None);
    }

    #[test]
    fn renders_at_the_display_size_by_default() {
        let default = super::Options::default().render_height;
        assert_eq!(default, Native);
        assert_eq!(default.size((1920, 1080), true), (1920, 1080));
    }

    #[test]
    fn auto_renders_720p_only_on_the_cpu() {
        assert_eq!(Auto.size((1920, 1080), true), (1280, 720));
        assert_eq!(Auto.size((1920, 1080), false), (1920, 1080));
        assert_eq!(Native.size((1920, 1080), true), (1920, 1080));
    }

    #[test]
    fn keeps_the_mode_shape_and_never_grows() {
        assert_eq!(AtMost(720).size((3840, 2160), false), (1280, 720));
        assert_eq!(AtMost(720).size((1280, 1024), false), (900, 720));
        assert_eq!(AtMost(720).size((1280, 800), false), (1152, 720));
        // Already small enough: render at the mode, unscaled.
        assert_eq!(AtMost(720).size((1024, 600), false), (1024, 600));
        assert_eq!(AtMost(720).size((1280, 720), false), (1280, 720));
    }
}
