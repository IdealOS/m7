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
pub mod anim;
pub mod apps;
pub mod backdrop;
pub mod backend;
pub mod background;
pub mod battery;
pub mod bg_plane;
pub mod buffered;
pub mod bus;
pub mod canvas;
pub mod canvas_plane;
pub mod css_color;
#[cfg(test)]
mod css_conformance;
pub mod css_gradient;
pub mod css_transition;
pub mod cursor;
pub mod curves;
pub mod damage;
pub mod decode;
pub mod demo;
pub mod desktop;
pub mod disk_space;
pub mod draw;
pub mod effects;
pub mod emoji;
pub mod export;
pub mod flow;
pub mod follow;
pub mod fonts;
#[cfg(target_os = "linux")]
pub mod frame_fence;
pub mod gpu_work;
pub mod group_draw;
pub mod groups;
pub mod headless;
pub mod html;
pub mod idle;
pub mod image;
pub mod injected;
pub mod input;
pub mod inspect;
pub mod key_repeat;
pub mod layout;
pub mod lens;
pub mod lid;
pub mod low_battery;
pub mod media;
pub mod memory;
pub mod monitor;
pub mod night;
pub mod node_drag;
pub mod objects;
pub mod occlusion;
pub mod outlines;
pub mod overlay;
pub mod pacing;
pub mod panel;
pub mod paragraphs;
pub mod paths;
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
pub mod rich;
pub mod scene;
pub mod scroll_plane;
pub mod scrub;
pub mod seat;
pub mod selection;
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
pub mod style;
pub mod sun;
pub mod surface;
pub mod syntax;
pub mod table;
pub mod terminal;
pub mod textedit;
pub mod texthistory;
pub mod theme;
pub mod transform;
pub mod turns;
pub mod under;
pub mod winanim;
pub mod wm;
pub mod work;
pub mod yuv;
pub mod zones;
