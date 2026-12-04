//! Theme tokens the style sheets don't cover: spacing, type sizes and radii.
//! Colours and fonts come from the style sheets ([`crate::style`]); a colour prop can
//! name one of their variables as `$accent` or `var(--accent)`.

/// Spacing steps, in logical pixels.
pub mod space {
    pub const XS: f32 = 4.0;
    pub const S: f32 = 8.0;
    pub const M: f32 = 12.0;
    pub const L: f32 = 16.0;
    pub const XL: f32 = 24.0;
}

/// Type sizes, in logical pixels.
pub mod size {
    pub const SMALL: f32 = 12.0;
    pub const BODY: f32 = 14.0;
    pub const TITLE: f32 = 18.0;
    pub const HEADING: f32 = 22.0;
    /// The range of text sizes an app may ask for. Glyphs are rasterized at their
    /// size, so an unbounded one would let an app ask for a gigabyte glyph.
    pub const MIN: f32 = 4.0;
    pub const MAX: f32 = 200.0;

    /// A text size from an app, kept within [`MIN`, `MAX`].
    pub fn clamp(size: f32) -> f32 {
        size.clamp(MIN, MAX)
    }
}

/// Corner radii.
pub mod radius {
    pub const S: f32 = 4.0;
    pub const M: f32 = 6.0;
    pub const L: f32 = 10.0;
}

/// The soft shadow under app windows and the compositor's menus (see [`crate::scene::Scene::draw_list`]).
pub mod shadow {
    use crate::scene::Rgba;

    /// How far the shadow's edge fades out each side of the window's, logical px.
    pub const BLUR: f32 = 24.0;
    /// How far down it's cast, logical px: light from a little above.
    pub const OFFSET_Y: f32 = 8.0;
    /// A menu's: tighter and nearer, as it sits just above the window it opened over.
    pub const MENU_BLUR: f32 = 10.0;
    pub const MENU_OFFSET_Y: f32 = 3.0;
    /// Its colour in the light theme: black, faint.
    pub const LIGHT: Rgba = Rgba([0, 0, 0, 56]);
    /// And in the dark theme, darker, or it wouldn't show against dark windows.
    pub const DARK: Rgba = Rgba([0, 0, 0, 128]);

    /// The colour for the theme.
    pub fn color(dark: bool) -> Rgba {
        if dark { DARK } else { LIGHT }
    }
}
