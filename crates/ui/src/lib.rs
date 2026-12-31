//! The UI toolkit: the scene of nodes that apps send, its styles, layout and
//! text, and the draw list it becomes. Nothing here knows the window manager,
//! a display or the GPU; the compositor crate has those, and shows this
//! crate's modules under their old names.

pub mod anim;
pub mod canvas;
pub mod css_color;
pub mod css_gradient;
pub mod css_transition;
pub mod damage;
pub mod draw;
pub mod effects;
pub mod emoji;
pub mod export;
pub mod flow;
pub mod fonts;
pub mod groups;
pub mod html;
pub mod image;
pub mod input;
pub mod layout;
pub mod lens;
pub mod objects;
pub mod outlines;
pub mod paragraphs;
pub mod paths;
pub mod rich;
pub mod scene;
pub mod scroll_plane;
pub mod selection;
pub mod style;
pub mod surface;
pub mod syntax;
pub mod table;
pub mod terminal;
pub mod textedit;
pub mod texthistory;
pub mod theme;
pub mod transform;
pub mod under;
pub mod winanim;
pub mod work;
