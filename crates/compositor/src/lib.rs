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

pub use desk::apps;
pub use renderer::alias;
pub use renderer::backdrop;
pub use ui::anim;
pub mod backend;
pub use desk::battery;
pub use desk::bus;
pub use desk::cursor;
pub use desk::desktop;
pub use desk::disk_space;
pub use desk::film;
pub use desk::follow;
pub use desk::idle;
pub use desk::injected;
pub use desk::inspect;
pub use desk::key_repeat;
pub use desk::lid;
pub use desk::low_battery;
pub use desk::media;
pub use desk::memory;
pub use desk::monitor;
pub use desk::node_drag;
pub use desk::options;
pub use desk::pacing;
pub use desk::panel;
pub use desk::pie;
pub use desk::plane_plan;
pub use desk::printing;
pub use desk::prompt;
pub use desk::recorder;
pub use desk::reorder;
pub use desk::scrub;
pub use desk::seat;
pub use desk::shake;
pub use desk::sharing;
pub use desk::shell;
pub use desk::sleep;
pub use desk::snowburst;
pub use desk::snowcap;
pub use desk::snowfall;
pub use desk::source;
pub use desk::stats;
pub use desk::turns;
pub use desk::wm;
pub use renderer::background;
pub use renderer::bg_plane;
pub use renderer::buffered;
pub use renderer::canvas_plane;
pub use renderer::curves;
pub use renderer::decode;
pub use renderer::demo;
#[cfg(target_os = "linux")]
pub use renderer::frame_fence;
pub use renderer::gpu_work;
pub use renderer::group_draw;
pub use renderer::headless;
pub use renderer::night;
pub use renderer::occlusion;
pub use renderer::overlay;
pub use renderer::pictures;
pub use renderer::plane_load;
pub use renderer::render;
pub use renderer::shader;
pub use renderer::stills;
pub use renderer::sun;
pub use renderer::yuv;
pub use renderer::zones;
pub use ui::canvas;
pub use ui::css_color;
pub use ui::css_gradient;
pub use ui::css_transition;
pub use ui::damage;
pub use ui::draw;
pub use ui::effects;
pub use ui::emoji;
pub use ui::export;
pub use ui::flow;
pub use ui::fonts;
pub use ui::groups;
pub use ui::html;
pub use ui::image;
pub use ui::input;
pub use ui::layout;
pub use ui::lens;
pub use ui::objects;
pub use ui::outlines;
pub use ui::paragraphs;
pub use ui::paths;
pub use ui::rich;
pub use ui::scene;
pub use ui::scroll_plane;
pub use ui::selection;
pub use ui::style;
pub use ui::surface;
pub use ui::syntax;
pub use ui::table;
pub use ui::terminal;
pub use ui::textedit;
pub use ui::texthistory;
pub use ui::theme;
pub use ui::transform;
pub use ui::under;
pub use ui::winanim;
pub use ui::work;
