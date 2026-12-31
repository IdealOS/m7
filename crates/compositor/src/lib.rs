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

pub mod alias;
pub use ui::anim;
pub mod apps;
pub mod backdrop;
pub mod backend;
pub mod background;
pub mod battery;
pub mod bg_plane;
pub mod buffered;
pub mod bus;
pub use ui::canvas;
pub mod canvas_plane;
pub use ui::css_color;
#[cfg(test)]
mod css_conformance;
pub use ui::css_gradient;
pub use ui::css_transition;
pub mod cursor;
pub mod curves;
pub use ui::damage;
pub mod decode;
pub mod demo;
pub mod desktop;
pub mod disk_space;
pub use ui::draw;
pub use ui::effects;
pub use ui::emoji;
pub use ui::export;
pub use ui::flow;
pub mod follow;
pub use ui::fonts;
#[cfg(target_os = "linux")]
pub mod frame_fence;
pub mod gpu_work;
pub mod group_draw;
pub use ui::groups;
pub mod headless;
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
pub mod night;
pub mod node_drag;
pub use ui::objects;
pub mod occlusion;
pub use ui::outlines;
pub mod overlay;
pub mod pacing;
pub mod panel;
pub use ui::paragraphs;
pub use ui::paths;
pub mod pictures;
pub mod pie;
pub mod plane_load;
pub mod plane_plan;
pub mod printing;
pub mod prompt;
pub mod render;
#[cfg(test)]
mod render_tests;
pub mod reorder;
pub use ui::rich;
pub use ui::scene;
pub use ui::scroll_plane;
pub mod scrub;
pub mod seat;
pub use ui::selection;
pub mod shader;
pub mod shake;
pub mod sharing;
pub mod shell;
pub mod sleep;
pub mod snowburst;
pub mod snowcap;
pub mod snowfall;
pub mod source;
pub mod stats;
mod stills;
pub use ui::style;
pub mod sun;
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
pub use ui::work;
pub mod yuv;
pub mod zones;
