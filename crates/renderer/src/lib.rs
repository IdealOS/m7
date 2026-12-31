//! The renderer: draws the toolkit's draw list ([`ui::scene::DrawList`]) with
//! the GPU, to a window, a display's buffers or a picture in memory, and
//! decides what can go on a display plane of its own. Nothing here knows
//! the window manager, the bus or a back end; the compositor crate has
//! those, and shows this crate's modules under their old names.

// The toolkit's modules under the names this crate's code has always used.
pub use ui::anim;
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

pub mod alias;
pub mod backdrop;
pub mod background;
pub mod bg_plane;
pub mod buffered;
pub mod canvas_plane;
pub mod curves;
pub mod decode;
pub mod demo;
#[cfg(target_os = "linux")]
pub mod frame_fence;
pub mod gpu_work;
pub mod grab;
pub mod group_draw;
pub mod headless;
pub mod night;
pub mod occlusion;
pub mod overlay;
pub mod pictures;
pub mod plane_load;
pub mod render;
#[cfg(test)]
mod render_tests;
pub mod shader;
pub mod stills;
pub mod sun;
pub mod yuv;
pub mod zones;
