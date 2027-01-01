//! Scene-graph compositor.
//!
//! - [`scene`]: the retained node tree apps mutate with protocol ops.
//! - [`apps`]: app windows: frames, per-window node ids, commits and clicks.
//! - [`render`]: wgpu renderer for SDF rects and shaped text.
//! - [`damage`]: what changed between frames, to redraw only that.
//! - [`decode`]: images decoded on worker threads, and shown a few a frame.
//! - [`fonts`]: the built-in UI font (Inter).
//! - [`wm`]: window stacking and dragging, handled without app round trips.
//! - [`input`]: the pointer and keyboard both backends feed into the window manager.
//! - [`reorder`]: dragging a virtual list's rows to reorder them.
//! - [`media`]: the top bar's media control and the media keys, as audiod requests.
//! - [`backend`]: hosted (winit) and KMS display backends.
//! - [`headless`]: offscreen rendering for screenshots and golden-image tests.

pub use renderer::alias;
pub use ui::anim;
pub mod apps;
pub use renderer::backdrop;
pub mod backend;
pub use renderer::background;
pub mod battery;
pub use renderer::bg_plane;
pub use renderer::buffered;
pub mod bus;
pub use renderer::canvas_plane;
pub use ui::canvas;
pub use ui::css_color;
#[cfg(test)]
mod css_conformance;
pub use ui::css_gradient;
pub use ui::css_transition;
pub mod cursor;
pub use renderer::curves;
pub use renderer::decode;
pub use renderer::demo;
pub use ui::damage;
pub mod desktop;
pub mod disk_space;
pub use ui::draw;
pub use ui::effects;
pub use ui::emoji;
pub use ui::export;
pub use ui::flow;
pub mod film;
pub mod follow;
pub mod recorder;
#[cfg(target_os = "linux")]
pub use renderer::frame_fence;
pub use renderer::gpu_work;
pub use renderer::group_draw;
pub use renderer::headless;
pub use ui::fonts;
pub use ui::groups;
pub use ui::html;
pub mod idle;
pub use ui::image;
pub mod injected;
pub use ui::input;
pub mod inspect;
pub mod key_repeat;
pub use ui::layout;
pub use ui::lens;
pub mod lid;
pub mod low_battery;
pub mod media;
pub mod memory;
pub mod monitor;
pub use renderer::night;
pub mod node_drag;
pub use renderer::occlusion;
pub use renderer::overlay;
pub use ui::objects;
pub use ui::outlines;
pub mod options;
pub mod pacing;
pub mod panel;
pub use renderer::pictures;
pub use ui::paragraphs;
pub use ui::paths;
pub mod pie;
pub use renderer::plane_load;
pub mod plane_plan;
pub mod printing;
pub mod prompt;
pub use renderer::render;
pub mod reorder;
pub use ui::rich;
pub use ui::scene;
pub use ui::scroll_plane;
pub mod scrub;
pub mod seat;
pub use renderer::shader;
pub use ui::selection;
pub mod shake;
pub mod sharing;
pub mod shell;
pub mod sleep;
pub mod snowburst;
pub mod snowcap;
pub mod snowfall;
pub mod source;
pub mod stats;
pub use renderer::stills;
pub use renderer::sun;
pub use ui::style;
pub use ui::surface;
pub use ui::syntax;
pub use ui::table;
pub use ui::terminal;
pub use ui::textedit;
pub use ui::texthistory;
pub use ui::theme;
pub use ui::transform;
pub mod turns;
pub use ui::under;
pub use ui::winanim;
pub mod wm;
pub use renderer::yuv;
pub use renderer::zones;
pub use ui::work;
