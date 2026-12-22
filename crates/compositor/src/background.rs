//! The desktop background, as the `desktop.background` setting chooses it: the
//! theme's gradient (with no setting), a colour, a gradient, a photo, a gradient
//! that slowly drifts through a palette, snow falling over a night sky, or the
//! Earth as the sun lights it now.
//!
//! The still kinds are props on the desktop's rect (and, for a photo, an image node
//! over it): once drawn they cost nothing, as damage leaves them alone. The animated
//! kinds have a [`Clock`] that ticks at their own rate, far below the refresh rate,
//! and stops while it's paused (the desktop decides when: asleep, covered, during a
//! window drag or resize, with reduce motion on) and carries on without a jump. What
//! they change damages only where the desktop shows
//! ([`crate::scene::DrawList::backdrop_damage`]).
//!
//! Snow is drawn by `particles.wgsl`: each flake's place is a formula of the time and
//! its number, worked out in the vertex shader, so nothing but the time is uploaded
//! per frame and there is no state to keep.
//!
//! The globe is the desktop's built-in `globe` effect (`globe.wgsl`) on a shader
//! node over the desktop's rect, with a day map as its source and a night-lights
//! map as its backdrop. Its clock only says when to look at the time again: the
//! sun's place comes from the wall clock ([`crate::sun`]), so the globe is right
//! after a pause without catching up.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::anim::{hex, mix};
use crate::scene::{MAX_STOPS, Rgba};

/// The setting's key. Its value is an object with a `kind` and that kind's choices
/// (see [`Background::parse`]).
pub const KEY: &str = "desktop.background";

/// The grain setting's key: how much still, film-like noise goes over the desktop's
/// gradient (or colour), a number from 0 (none, without the setting) to 1.
pub const GRAIN_KEY: &str = "desktop.grain";

/// The grain a `desktop.grain` setting's `value` asks for: 0 to 1, and 0 for no
/// value or one that isn't a number.
pub fn grain_from(value: Option<&Value>) -> f32 {
    value.and_then(Value::as_f64).filter(|v| v.is_finite()).map_or(0.0, |v| v.clamp(0.0, 1.0) as f32)
}

/// How often a drifting gradient changes: slow enough to cost little, often enough
/// that, with the backdrop's dither, its steps don't show.
pub const DRIFT_RATE: Duration = Duration::from_millis(250);
/// How often snow moves.
pub const SNOW_RATE: Duration = Duration::from_millis(33);
/// How often the globe turns: the Earth turns a quarter of a degree a minute,
/// so every 10 s its middle moves about half a pixel on a 1440-pixel globe.
pub const GLOBE_RATE: Duration = Duration::from_secs(10);
/// The slowest a budget (see [`within_budget`]) makes an animated background go:
/// slower, falling snow stops looking like it falls.
pub const SLOWEST: Duration = Duration::from_millis(100);
/// How many pixels a second a Raspberry Pi 4's GPU (V3D) may spend redrawing an
/// animated background. Redrawing a 3440x1440 desktop (5 megapixels, the gradient
/// and the snow over it) takes it 26 to 31 ms, so snow at 30 fps kept it 80% busy
/// or more; within this budget it's 15 fps there, about 40% busy, and still 30 at
/// 1080p (14 ms a frame).
pub const V3D_BUDGET: f64 = 75_000_000.0;

/// The pixel budget for animated backgrounds on the GPU named `adapter`: the Pi's
/// V3D has one, faster GPUs none.
pub fn budget_for(adapter: &str) -> Option<f64> {
    adapter.contains("V3D").then_some(V3D_BUDGET)
}

/// How often a background that changes every `rate` changes when each change
/// redraws `pixels`, at most `budget` pixels a second: every `rate` if that's
/// within it, else as often as is, but no less often than [`SLOWEST`] (nor more
/// often than `rate`).
pub fn within_budget(rate: Duration, pixels: f64, budget: Option<f64>) -> Duration {
    let Some(budget) = budget.filter(|b| *b > 0.0) else { return rate };
    let need = Duration::from_secs_f64((pixels / budget).max(0.0)).min(SLOWEST);
    rate.max(need)
}

/// The direction of the theme's gradient, in CSS degrees: down and a little right.
pub const THEME_ANGLE: f32 = 160.0;

/// How fast an animated background moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Speed {
    Slow,
    #[default]
    Medium,
    Fast,
}

impl Speed {
    fn parse(v: Option<&Value>) -> Speed {
        match v.and_then(Value::as_str) {
            Some("slow") => Speed::Slow,
            Some("fast") => Speed::Fast,
            _ => Speed::Medium,
        }
    }

    /// Animation time passes this many times as fast as real time.
    pub fn factor(self) -> f32 {
        match self {
            Speed::Slow => 0.5,
            Speed::Medium => 1.0,
            Speed::Fast => 2.0,
        }
    }
}

/// How much snow falls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Density {
    Light,
    #[default]
    Medium,
    Heavy,
}

impl Density {
    fn parse(v: Option<&Value>) -> Density {
        match v.and_then(Value::as_str) {
            Some("light") => Density::Light,
            Some("heavy") => Density::Heavy,
            _ => Density::Medium,
        }
    }

    /// Flakes per million logical pixels of screen.
    pub fn per_megapixel(self) -> f32 {
        match self {
            Density::Light => 120.0,
            Density::Medium => 260.0,
            Density::Heavy => 520.0,
        }
    }
}

/// The shape of a gradient background's colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    /// Straight bands, at the gradient's angle.
    #[default]
    Linear,
    /// Circles round the middle of the screen, out to its farthest corner.
    Circle,
    /// Ellipses the screen's shape, round its middle, out to its corners.
    Ellipse,
}

impl Shape {
    fn parse(v: Option<&Value>) -> Shape {
        match v.and_then(Value::as_str) {
            Some("circle") => Shape::Circle,
            Some("ellipse") => Shape::Ellipse,
            _ => Shape::Linear,
        }
    }

    /// The desktop rect's `gradient_shape` prop: none for straight bands.
    fn prop(self) -> Value {
        match self {
            Shape::Linear => Value::Null,
            Shape::Circle => json!("circle"),
            Shape::Ellipse => json!("ellipse"),
        }
    }
}

/// How a photo fills a screen of another shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// Fills the screen, cropping what overflows.
    #[default]
    Cover,
    /// All of it shows, centred, on the fill colour.
    Contain,
}

impl Fit {
    pub fn name(self) -> &'static str {
        match self {
            Fit::Cover => "cover",
            Fit::Contain => "contain",
        }
    }
}

/// One moment of a drifting palette: three colours from top to bottom (turned by
/// `angle`, in CSS degrees).
#[derive(Debug, Clone, Copy)]
struct Frame {
    colors: [&'static str; 3],
    angle: f32,
}

/// A drifting gradient's palette: the frames it moves through in a loop.
#[derive(Debug, Clone, Copy)]
struct Palette {
    name: &'static str,
    frames: &'static [Frame],
}

const fn frame(colors: [&'static str; 3], angle: f32) -> Frame {
    Frame { colors, angle }
}

/// The palettes a drifting gradient can choose, the first by default.
const PALETTES: [Palette; 4] = [
    Palette {
        name: "sunset",
        frames: &[
            frame(["#2b1055", "#d53369", "#f8b26a"], 170.0),
            frame(["#3a1c71", "#d76d77", "#ffaf7b"], 180.0),
            frame(["#0f2027", "#c0392b", "#f39c12"], 195.0),
            frame(["#41295a", "#e96443", "#fbd786"], 160.0),
        ],
    },
    Palette {
        name: "ocean",
        frames: &[
            frame(["#0f2027", "#203a43", "#2c5364"], 160.0),
            frame(["#1a2980", "#26d0ce", "#a8edea"], 175.0),
            frame(["#000428", "#004e92", "#1cb5e0"], 190.0),
            frame(["#02344f", "#0f6c8c", "#5fc3e4"], 150.0),
        ],
    },
    Palette {
        name: "aurora",
        frames: &[
            frame(["#0b1d2a", "#1d976c", "#93f9b9"], 160.0),
            frame(["#141e30", "#5b2a86", "#2ce0a6"], 200.0),
            frame(["#0f0c29", "#302b63", "#24c6dc"], 180.0),
            frame(["#06141b", "#11998e", "#a3e9a4"], 145.0),
        ],
    },
    Palette {
        name: "meadow",
        frames: &[
            frame(["#a8e063", "#56ab2f", "#2f5d1c"], 180.0),
            frame(["#f0f2c3", "#9bc53d", "#3e7b27"], 165.0),
            frame(["#e3ffe7", "#a1c4fd", "#5e8f5b"], 195.0),
            frame(["#fdfc47", "#8bc34a", "#24693d"], 175.0),
        ],
    },
];

/// The names of the drifting palettes, as the setting gives them.
pub fn palette_names() -> impl Iterator<Item = &'static str> {
    PALETTES.iter().map(|p| p.name)
}

/// How long a drifting gradient takes from one frame of its palette to the next,
/// at [`Speed::Medium`], in seconds.
const DRIFT_FRAME_SECS: f32 = 30.0;

/// The colours under the snow: a night sky, darkest at the top.
const NIGHT: [&str; 3] = ["#070b1a", "#16244a", "#3b4f78"];

/// Round the globe: space, nearly black.
const SPACE: &str = "#02040a";
/// How much of the screen's shorter side the globe spans.
const GLOBE_SIZE: f32 = 0.84;
/// How much of its node the globe's disc spans: all but a sliver round it, for
/// its edge's smoothing.
const GLOBE_FILL: f32 = 0.99;

/// Where the globe's node goes on a desktop `w` by `h` (logical px): a square in
/// its middle, [`GLOBE_SIZE`] of the shorter side. Only that square is shaded
/// (the desktop's rect is space round it): at 3440x1440 a fifth of the screen.
pub fn globe_square(w: f32, h: f32) -> Value {
    let side = (w.min(h) * GLOBE_SIZE).round().max(1.0);
    json!({"x": ((w - side) / 2.0).round(), "y": ((h - side) / 2.0).round(), "w": side, "h": side})
}
/// The latitude the globe is seen from when all it knows is the clock's offset:
/// a little north, where most land is.
const GLOBE_LAT: f32 = 20.0;
/// The farthest north or south the globe tilts to face its user: from over a
/// pole, little but ice would show.
const GLOBE_TILT: f32 = 60.0;

/// What the desktop knows of where its user is, for the globe to face: the
/// first it has of these.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Home {
    /// The `location.place` setting's latitude and longitude (Settings >
    /// Location, which the weather uses too).
    pub place: Option<(f32, f32)>,
    /// The `time.zone` setting's main city ([`crate::zones::city_of`]).
    pub zone_city: Option<(f32, f32)>,
    /// The clock's offset from UTC, seconds: 15° of longitude an hour, seen
    /// from [`GLOBE_LAT`].
    pub utc_offset: i64,
}

impl Home {
    /// Where the globe faces, degrees north and east: the place, or the zone's
    /// city, tilted no further than [`GLOBE_TILT`]; or the offset's longitude.
    pub fn facing(&self) -> (f32, f32) {
        match self.place.or(self.zone_city) {
            Some((lat, lon)) => (lat.clamp(-GLOBE_TILT, GLOBE_TILT), lon),
            None => (GLOBE_LAT, ((self.utc_offset as f32 / 240.0) + 180.0).rem_euclid(360.0) - 180.0),
        }
    }
}

/// What the desktop shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Background {
    /// The theme's gradient, from `--desktop` to `--desktop-end`.
    #[default]
    Theme,
    Color(Rgba),
    Gradient {
        /// Two to [`MAX_STOPS`] colours, in order along it.
        colors: Vec<Rgba>,
        /// Where each colour sits, 0 to 1; spread evenly without.
        stops: Option<Vec<f32>>,
        /// CSS degrees: 0 up, 90 right, 180 down; for straight bands only.
        angle: f32,
        /// Straight bands, or rings round the middle of the screen.
        shape: Shape,
    },
    /// A gradient moving through palette [`PALETTES`]`[palette]`.
    Drift {
        palette: usize,
        speed: Speed,
    },
    /// Snow falling over a night sky.
    Snow {
        density: Density,
        speed: Speed,
        /// Whether it settles on windows' tops (epic #285): on unless the setting
        /// says `"settle": false`.
        settle: bool,
    },
    /// A photo from the library, by its blob's SHA-256.
    Photo {
        blob: String,
        fit: Fit,
        fill: Rgba,
    },
    /// The Earth lit as it is now, from two whole-world maps (blob SHA-256s):
    /// the day side and the night side's lights.
    Globe {
        day: String,
        night: String,
        /// The latitude and longitude it's seen from: without one, where its
        /// user is ([`Home`]).
        view: Option<(f32, f32)>,
    },
}

impl Background {
    /// The background a setting's `value` describes, or the theme's for no value or
    /// one that doesn't make sense (an unknown kind, a colour that isn't one).
    ///
    /// ```json
    /// {"kind": "color", "color": "#336699"}
    /// {"kind": "gradient", "colors": ["#ff7e5f", "#feb47b"], "stops": [0, 1], "angle": 160}
    /// {"kind": "gradient", "colors": ["#ff7e5f", "#feb47b"], "shape": "ellipse"}
    /// {"kind": "drift", "palette": "sunset", "speed": "slow"}
    /// {"kind": "snow", "density": "medium", "speed": "medium"}
    /// {"kind": "photo", "blob": {"$blob": "<sha-256>"}, "fit": "cover", "fill": "#000000"}
    /// {"kind": "globe", "day": {"$blob": "<sha-256>"}, "night": {"$blob": "<sha-256>"}, "lat": 37.8, "lon": -122.4}
    /// ```
    pub fn parse(value: Option<&Value>) -> Background {
        let Some(v) = value.filter(|v| v.is_object()) else { return Background::Theme };
        let color = |key: &str| v.get(key).and_then(Value::as_str).and_then(Rgba::parse);
        let hash = |key: &str| {
            // `{"$blob": hash}`, which keeps the file, or the bare hash of older settings.
            let field = v.get(key);
            let blob = field.and_then(|f| f.get("$blob").or(Some(f))).and_then(Value::as_str).unwrap_or("");
            (blob.len() == 64 && blob.bytes().all(|b| b.is_ascii_hexdigit()))
                .then(|| blob.to_ascii_lowercase())
        };
        match v.get("kind").and_then(Value::as_str) {
            Some("color") => color("color").map_or(Background::Theme, Background::Color),
            Some("gradient") => {
                let colors: Option<Vec<Rgba>> = v.get("colors").and_then(Value::as_array).map(|a| {
                    a.iter().filter_map(|c| c.as_str().and_then(Rgba::parse)).take(MAX_STOPS).collect()
                });
                let Some(colors) = colors.filter(|c| c.len() >= 2) else { return Background::Theme };
                let stops: Option<Vec<f32>> = v
                    .get("stops")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().filter_map(Value::as_f64).map(|s| s.clamp(0.0, 1.0) as f32).collect())
                    .filter(|s: &Vec<f32>| s.len() == colors.len());
                let angle = v.get("angle").and_then(Value::as_f64).filter(|a| a.is_finite()).unwrap_or(180.0);
                let shape = Shape::parse(v.get("shape"));
                Background::Gradient { colors, stops, angle: angle.rem_euclid(360.0) as f32, shape }
            }
            Some("drift") => {
                let name = v.get("palette").and_then(Value::as_str);
                let palette = PALETTES.iter().position(|p| Some(p.name) == name).unwrap_or(0);
                Background::Drift { palette, speed: Speed::parse(v.get("speed")) }
            }
            Some("snow") => Background::Snow {
                density: Density::parse(v.get("density")),
                speed: Speed::parse(v.get("speed")),
                settle: v.get("settle").and_then(Value::as_bool).unwrap_or(true),
            },
            Some("photo") => {
                let Some(blob) = hash("blob") else { return Background::Theme };
                let fit = match v.get("fit").and_then(Value::as_str) {
                    Some("contain") => Fit::Contain,
                    _ => Fit::Cover,
                };
                let fill = color("fill").unwrap_or(Rgba::BLACK);
                Background::Photo { blob, fit, fill }
            }
            Some("globe") => {
                let (Some(day), Some(night)) = (hash("day"), hash("night")) else { return Background::Theme };
                let degrees = |key: &str, max: f64| {
                    v.get(key)
                        .and_then(Value::as_f64)
                        .filter(|d| d.is_finite() && d.abs() <= max)
                        .map(|d| d as f32)
                };
                let view = degrees("lat", 90.0).zip(degrees("lon", 180.0));
                Background::Globe { day, night, view }
            }
            _ => Background::Theme,
        }
    }

    /// Its kind, as the setting names it.
    pub fn kind(&self) -> &'static str {
        match self {
            Background::Theme => "theme",
            Background::Color(_) => "color",
            Background::Gradient { .. } => "gradient",
            Background::Drift { .. } => "drift",
            Background::Snow { .. } => "snow",
            Background::Photo { .. } => "photo",
            Background::Globe { .. } => "globe",
        }
    }

    /// How often it changes, for the animated kinds.
    pub fn rate(&self) -> Option<Duration> {
        match self {
            Background::Drift { .. } => Some(DRIFT_RATE),
            Background::Snow { .. } => Some(SNOW_RATE),
            Background::Globe { .. } => Some(GLOBE_RATE),
            _ => None,
        }
    }

    /// The desktop rect's props for it, `t` seconds of animation in, with `grain`
    /// (0 to 1) over it. Every prop the kinds use is given, `null` where unused, so
    /// switching kinds leaves nothing of the last one behind.
    ///
    /// Grain is the backdrop's, which draws only gradients, so with grain a flat
    /// colour is a gradient from it to itself. A photo or the globe has none: it
    /// covers the rect.
    pub fn desktop_props(&self, t: f32, grain: f32) -> Value {
        let mut props = self.plain_props(t);
        let covered = matches!(self, Background::Photo { .. } | Background::Globe { .. });
        let grain = if covered { 0.0 } else { grain.clamp(0.0, 1.0) };
        if grain > 0.0 && props["gradient"].is_null() {
            props["gradient"] = json!([props["color"], props["color"]]);
        }
        props["gradient_grain"] = if grain > 0.0 { json!(grain) } else { Value::Null };
        props
    }

    /// [`Background::desktop_props`] without grain.
    fn plain_props(&self, t: f32) -> Value {
        let shaped = |colors: &[Rgba], stops: Option<&[f32]>, angle: f32, shape: Shape| {
            json!({
                "color": hex(colors[0]),
                "gradient": colors.iter().map(|&c| hex(c)).collect::<Vec<_>>(),
                "gradient_stops": stops,
                "gradient_angle": angle,
                "gradient_shape": shape.prop(),
            })
        };
        let gradient =
            |colors: &[Rgba], stops: Option<&[f32]>, angle: f32| shaped(colors, stops, angle, Shape::Linear);
        let flat = |c: Rgba| json!({"color": hex(c), "gradient": null, "gradient_stops": null, "gradient_angle": null, "gradient_shape": null});
        match self {
            Background::Theme => json!({
                "color": "$desktop",
                "gradient": "$desktop-end",
                "gradient_stops": null,
                "gradient_angle": THEME_ANGLE,
                "gradient_shape": null,
            }),
            Background::Color(c) => flat(*c),
            Background::Gradient { colors, stops, angle, shape } => {
                shaped(colors, stops.as_deref(), *angle, *shape)
            }
            Background::Drift { palette, speed } => {
                let (colors, angle) = drift(&PALETTES[*palette], t * speed.factor());
                gradient(&colors, None, angle)
            }
            Background::Snow { .. } => {
                let colors = NIGHT.map(|c| Rgba::parse(c).expect("a colour"));
                gradient(&colors, None, 180.0)
            }
            Background::Photo { fill, .. } => flat(*fill),
            Background::Globe { .. } => flat(Rgba::parse(SPACE).expect("a colour")),
        }
    }

    /// Whether snow settles on windows' tops.
    pub fn settles(&self) -> bool {
        matches!(self, Background::Snow { settle: true, .. })
    }

    /// Whether `other` is this but for whether snow settles: the same snow falls.
    pub fn same_but_settling(&self, other: &Background) -> bool {
        match (self, other) {
            (Background::Snow { density, speed, .. }, Background::Snow { density: d, speed: s, .. }) => {
                density == d && speed == s
            }
            _ => false,
        }
    }

    /// The snow to draw over the desktop, `t` seconds of animation in.
    pub fn particles(&self, t: f32) -> Option<Particles> {
        match self {
            Background::Snow { density, speed, .. } => {
                Some(Particles { time: t * speed.factor(), per_megapixel: density.per_megapixel() })
            }
            _ => None,
        }
    }

    /// The globe's maps, day then night, for the shader node over the desktop rect.
    pub fn globe_maps(&self) -> Option<(&str, &str)> {
        match self {
            Background::Globe { day, night, .. } => Some((day, night)),
            _ => None,
        }
    }

    /// The `globe` effect's parameters at `now`, its user at `home` (which it
    /// faces unless the setting gives a place to be seen from).
    pub fn globe_params(&self, now: std::time::SystemTime, home: Home) -> Option<Value> {
        let Background::Globe { view, .. } = self else { return None };
        let (sun_lat, sun_lon) = crate::sun::subsolar_at(now);
        let (view_lat, view_lon) = view.unwrap_or_else(|| home.facing());
        Some(json!({
            "sun_lat": sun_lat,
            "sun_lon": sun_lon,
            "view_lat": view_lat,
            "view_lon": view_lon,
            "size": GLOBE_FILL,
            "space": SPACE,
        }))
    }

    /// The photo to show over the desktop rect, and how it fits.
    pub fn photo(&self) -> Option<(&str, Fit)> {
        match self {
            Background::Photo { blob, fit, .. } => Some((blob, *fit)),
            _ => None,
        }
    }
}

/// Snow over the desktop, for the renderer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Particles {
    /// Animation seconds, already scaled by the speed.
    pub time: f32,
    /// Flakes per million logical pixels.
    pub per_megapixel: f32,
}

impl Particles {
    /// How many flakes cover a screen of `w` by `h` logical pixels.
    pub fn count(&self, w: f32, h: f32) -> u32 {
        (self.per_megapixel * w * h / 1e6).round().clamp(0.0, 20_000.0) as u32
    }
}

/// Snow's time wraps round at this many seconds before it reaches the shader, so
/// its f32 sums keep their precision: the flakes take new places once every
/// period, which in falling snow doesn't show.
pub const PARTICLE_PERIOD: f32 = 2048.0;

/// One flake's own numbers, as `particles.wgsl` works them out from its number,
/// at a scale: physical pixels and seconds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flake {
    pub radius: f32,
    /// Falling speed, physical pixels a second.
    pub fall: f32,
    sway: f32,
    freq: f32,
    phase: f32,
    /// Where it starts down and across its loop, 0 to 1.
    start_y: f32,
    start_x: f32,
    /// Physical pixels a logical one.
    scale: f32,
}

impl Flake {
    /// Flake `i` at `scale`.
    pub fn new(i: u32, scale: f32) -> Flake {
        let mix = |a: f32, b: f32, k: f32| a + (b - a) * k;
        let seed = i.wrapping_mul(6);
        let depth = flake_hash(seed);
        Flake {
            radius: mix(1.0, 3.6, depth * depth) * scale,
            fall: mix(16.0, 72.0, depth) * scale,
            sway: mix(4.0, 26.0, depth) * scale,
            freq: mix(0.25, 0.8, flake_hash(seed.wrapping_add(1))),
            phase: flake_hash(seed.wrapping_add(2)) * std::f32::consts::TAU,
            start_y: flake_hash(seed.wrapping_add(3)),
            start_x: flake_hash(seed.wrapping_add(4)),
            scale,
        }
    }

    /// How far past the frame's edges it goes before wrapping round: in
    /// proportion to the scale, so the flake is in the same place on the screen
    /// at any scale.
    fn room(&self) -> f32 {
        2.0 * self.radius + 2.0 * self.scale
    }

    /// Its centre's distance down a frame `vh` physical pixels tall at `time`
    /// (wrapped, as the renderer passes it).
    pub fn y(&self, time: f32, vh: f32) -> f32 {
        let room = self.room();
        let sy = vh + 2.0 * room;
        fract(self.start_y + time * self.fall / sy) * sy - room
    }

    /// Its fall down a frame `vh` physical pixels tall, worked out once to find
    /// its place at many times: [`Flake::y`] without the division (so the last
    /// bit can differ).
    pub fn descent(&self, vh: f32) -> Descent {
        let room = self.room();
        let length = vh + 2.0 * room;
        Descent { start: self.start_y, rate: self.fall / length, length, room }
    }

    /// Its centre's distance across a frame `vw` physical pixels wide at `time`.
    pub fn x(&self, time: f32, vw: f32) -> f32 {
        let room = self.room();
        let sx = vw + 2.0 * room;
        let drift = (time * self.freq + self.phase).sin() * self.sway;
        fract(self.start_x + drift / sx) * sx - room
    }
}

/// A flake's fall down a frame ([`Flake::descent`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Descent {
    start: f32,
    /// Loops a second.
    rate: f32,
    length: f32,
    room: f32,
}

impl Descent {
    /// Its centre's distance down the frame at `time`.
    pub fn y(&self, time: f32) -> f32 {
        fract(self.start + time * self.rate) * self.length - self.room
    }
}

/// WGSL's fract: the part above the floor, for negative numbers too.
fn fract(v: f32) -> f32 {
    v - v.floor()
}

/// The square `particles.wgsl` draws flake `i` in, at `time` (wrapped, as the
/// renderer passes it) and `scale`, on a frame of `viewport` physical pixels: left,
/// top, right, bottom, physical pixels. The renderer draws only the flakes whose
/// square meets what a frame redraws, so this works the place out as the shader
/// does, step by step; a rounding apart (sin on the GPU) is covered by a margin.
pub fn flake_box(i: u32, time: f32, scale: f32, (vw, vh): (f32, f32)) -> [f32; 4] {
    let f = Flake::new(i, scale);
    let (x, y) = (f.x(time, vw), f.y(time, vh));
    let half = f.radius + 1.0;
    [x - half, y - half, x + half, y + half]
}

/// Where each of a frame's flakes is ([`flake_box`]), sorted by top edge, to find
/// those meeting a rectangle without looking at every one: a frame drawn around
/// windows asks for each of dozens of small pieces of the desktop.
#[derive(Debug, Clone, PartialEq)]
pub struct FlakeIndex {
    /// What it was worked out for: flakes, time, scale and frame size.
    pub key: (u32, f32, f32, (u32, u32)),
    boxes: Vec<[f32; 4]>,
    /// Flake numbers by top edge.
    by_top: Vec<u32>,
    /// The tallest square.
    tallest: f32,
}

impl FlakeIndex {
    /// The `n` flakes at `time` and `scale` on a frame of `size` physical pixels.
    pub fn new(n: u32, time: f32, scale: f32, size: (u32, u32)) -> FlakeIndex {
        let viewport = (size.0 as f32, size.1 as f32);
        let boxes: Vec<[f32; 4]> = (0..n).map(|i| flake_box(i, time, scale, viewport)).collect();
        let mut by_top: Vec<u32> = (0..n).collect();
        by_top.sort_by(|a, b| boxes[*a as usize][1].total_cmp(&boxes[*b as usize][1]));
        let tallest = boxes.iter().map(|[_, t, _, b]| b - t).fold(0.0, f32::max);
        FlakeIndex { key: (n, time, scale, size), boxes, by_top, tallest }
    }

    /// Add to `out` the flakes whose square comes within `margin` of `rect`
    /// (physical pixels, x, y, w, h), in flake order, the order they're drawn in a
    /// whole frame: overlapping flakes blend in that order.
    pub fn meeting(&self, [x, y, w, h]: [f32; 4], margin: f32, out: &mut Vec<u32>) {
        let top = |i: &u32| self.boxes[*i as usize][1];
        // Squares starting above this end above the rectangle.
        let from = self.by_top.partition_point(|i| top(i) < y - margin - self.tallest);
        let to = self.by_top.partition_point(|i| top(i) < y + h + margin);
        let start = out.len();
        out.extend(self.by_top[from..to.max(from)].iter().copied().filter(|&i| {
            let [l, t, r, b] = self.boxes[i as usize];
            r + margin > x && b + margin > y && l - margin < x + w && t - margin < y + h
        }));
        out[start..].sort_unstable();
    }
}

/// `particles.wgsl`'s `hash`: PCG's output function, `n` to [0, 1).
fn flake_hash(n: u32) -> f32 {
    let mut x = n.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
    x = ((x >> ((x >> 28) + 4)) ^ x).wrapping_mul(277_803_737);
    x ^= x >> 22;
    (x >> 8) as f32 / 16_777_216.0
}

/// Palette `p`'s colours and angle `t` seconds in: frame to frame, eased so it
/// lingers at each, in Oklab so the blend between colours stays even.
fn drift(p: &Palette, t: f32) -> ([Rgba; 3], f32) {
    let n = p.frames.len();
    let pos = (t / DRIFT_FRAME_SECS).rem_euclid(n as f32);
    let i = (pos.floor() as usize) % n;
    let (a, b) = (p.frames[i], p.frames[(i + 1) % n]);
    let k = pos.fract();
    // Smoothstep: no sudden change of pace at a frame.
    let k = k * k * (3.0 - 2.0 * k);
    let parse = |c: &str| Rgba::parse(c).expect("palettes are colours");
    let colors = std::array::from_fn(|j| mix(parse(a.colors[j]), parse(b.colors[j]), k));
    (colors, a.angle + (b.angle - a.angle) * k)
}

/// Animation time for a background: it passes only while running, so a pause
/// (and the time asleep) is skipped, not caught up on.
#[derive(Debug, Default, Clone)]
pub struct Clock {
    /// Animation time so far.
    elapsed: Duration,
    /// When it was last moved on, while running.
    last: Option<Instant>,
    /// When it's next due, while running.
    next: Option<Instant>,
}

/// The most one tick moves the clock: a frame loop held up (a slow frame, the
/// debugger) shows a small step, not a leap.
const MAX_STEP: Duration = Duration::from_millis(250);

impl Clock {
    /// Move the clock to `now` if it's `running` and due at `rate`. Returns whether
    /// it moved, so the background is to be drawn again.
    pub fn tick(&mut self, now: Instant, running: bool, rate: Duration) -> bool {
        if !running {
            self.last = None;
            self.next = None;
            return false;
        }
        let Some(last) = self.last else {
            // Starting, or carrying on after a pause, from where it stopped.
            self.last = Some(now);
            self.next = Some(now + rate);
            return false;
        };
        if self.next.is_some_and(|n| now < n) {
            return false;
        }
        self.elapsed += now.saturating_duration_since(last).min(MAX_STEP);
        self.last = Some(now);
        // Due again a period on, or now if it fell a period behind.
        let next = self.next.map_or(now, |n| n + rate);
        self.next = Some(if next <= now { now + rate } else { next });
        true
    }

    /// When it's next due, while running.
    pub fn next_wake(&self) -> Option<Instant> {
        self.next
    }

    /// Animation seconds so far.
    pub fn seconds(&self) -> f32 {
        self.elapsed.as_secs_f32()
    }

    /// Stand still at `seconds` of animation time, whatever the time is (see
    /// [`crate::desktop::Desktop::hold_time`]). Returns whether it moved.
    pub fn hold(&mut self, seconds: f32) -> bool {
        let at = Duration::from_secs_f32(seconds.max(0.0));
        let moved = self.elapsed != at;
        *self = Clock { elapsed: at, last: None, next: None };
        moved
    }

    /// Back to the start: for a new background.
    pub fn reset(&mut self) {
        *self = Clock::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn a_held_clock_stands_where_its_put_whatever_the_time() {
        let mut c = Clock::default();
        assert!(c.hold(30.0), "it moved there");
        assert!(!c.hold(30.0), "and stays");
        assert_eq!(c.seconds(), 30.0);
        let t0 = Instant::now();
        c.tick(t0, true, ms(33));
        c.tick(t0 + ms(100), true, ms(33));
        assert!(c.seconds() > 30.0, "ticking moves it on from there");
    }

    #[test]
    fn no_setting_or_nonsense_is_the_theme() {
        assert_eq!(Background::parse(None), Background::Theme);
        assert_eq!(Background::parse(Some(&json!(true))), Background::Theme);
        assert_eq!(Background::parse(Some(&json!({"kind": "lava"}))), Background::Theme);
        assert_eq!(Background::parse(Some(&json!({"kind": "color", "color": "blue"}))), Background::Theme);
        assert_eq!(
            Background::parse(Some(&json!({"kind": "gradient", "colors": ["#ffffff"]}))),
            Background::Theme,
            "one colour isn't a gradient"
        );
        assert_eq!(
            Background::parse(Some(&json!({"kind": "photo", "blob": "../../etc/passwd"}))),
            Background::Theme,
            "a blob is a hash"
        );
    }

    #[test]
    fn each_kind_parses_with_its_choices() {
        assert_eq!(
            Background::parse(Some(&json!({"kind": "color", "color": "#336699"}))),
            Background::Color(Rgba([0x33, 0x66, 0x99, 255]))
        );
        let g = Background::parse(Some(&json!({
            "kind": "gradient", "colors": ["#000000", "#ff0000", "#ffffff"], "stops": [0, 0.25, 2], "angle": -90
        })));
        assert_eq!(
            g,
            Background::Gradient {
                colors: vec![Rgba::BLACK, Rgba([255, 0, 0, 255]), Rgba([255, 255, 255, 255])],
                stops: Some(vec![0.0, 0.25, 1.0]),
                angle: 270.0,
                shape: Shape::Linear,
            }
        );
        // Rings: the angle is kept for going back to straight bands.
        let rings = |shape: &str| {
            Background::parse(Some(
                &json!({"kind": "gradient", "colors": ["#000000", "#ffffff"], "shape": shape}),
            ))
        };
        assert!(matches!(rings("circle"), Background::Gradient { shape: Shape::Circle, angle: 180.0, .. }));
        assert!(matches!(rings("ellipse"), Background::Gradient { shape: Shape::Ellipse, .. }));
        assert!(
            matches!(rings("conic"), Background::Gradient { shape: Shape::Linear, .. }),
            "unknown is straight"
        );
        assert_eq!(
            Background::parse(Some(&json!({"kind": "drift", "palette": "ocean", "speed": "fast"}))),
            Background::Drift { palette: 1, speed: Speed::Fast }
        );
        assert_eq!(
            Background::parse(Some(&json!({"kind": "snow", "density": "heavy"}))),
            Background::Snow { density: Density::Heavy, speed: Speed::Medium, settle: true }
        );
        assert_eq!(
            Background::parse(Some(&json!({"kind": "snow", "settle": false}))),
            Background::Snow { density: Density::Medium, speed: Speed::Medium, settle: false }
        );
        assert_eq!(
            Background::parse(Some(&json!({"kind": "snow", "settle": "no"}))),
            Background::Snow { density: Density::Medium, speed: Speed::Medium, settle: true },
            "not a boolean: the default"
        );
        let hash = "AB".repeat(32);
        assert_eq!(
            Background::parse(Some(
                &json!({"kind": "photo", "blob": hash, "fit": "contain", "fill": "#112233"})
            )),
            Background::Photo {
                blob: "ab".repeat(32),
                fit: Fit::Contain,
                fill: Rgba([0x11, 0x22, 0x33, 255])
            }
        );
    }

    #[test]
    fn stops_that_dont_match_the_colours_are_dropped() {
        let g = Background::parse(Some(
            &json!({"kind": "gradient", "colors": ["#000000", "#ffffff"], "stops": [0.5]}),
        ));
        assert!(matches!(g, Background::Gradient { stops: None, .. }), "{g:?}");
    }

    #[test]
    fn only_the_animated_kinds_have_a_rate() {
        assert_eq!(Background::Theme.rate(), None);
        assert_eq!(Background::Color(Rgba::BLACK).rate(), None);
        assert_eq!(Background::Drift { palette: 0, speed: Speed::Slow }.rate(), Some(DRIFT_RATE));
        assert_eq!(
            Background::Snow { density: Density::Light, speed: Speed::Slow, settle: true }.rate(),
            Some(SNOW_RATE)
        );
    }

    #[test]
    fn a_globe_needs_both_maps_and_may_be_seen_from_a_place() {
        let (day, night) = ("a".repeat(64), "B".repeat(64));
        assert_eq!(
            Background::parse(Some(&json!({"kind": "globe", "day": day, "night": night}))),
            Background::Globe { day: day.clone(), night: "b".repeat(64), view: None }
        );
        assert_eq!(Background::parse(Some(&json!({"kind": "globe", "day": day}))), Background::Theme);
        assert_eq!(
            Background::parse(Some(&json!({"kind": "globe", "day": day, "night": "../x"}))),
            Background::Theme
        );
        let refs = json!({"kind": "globe", "day": {"$blob": day}, "night": {"$blob": "b".repeat(64)}});
        assert_eq!(
            Background::parse(Some(&refs)),
            Background::Globe { day: day.clone(), night: "b".repeat(64), view: None }
        );
        let photo = json!({"kind": "photo", "blob": {"$blob": day}});
        assert!(matches!(Background::parse(Some(&photo)), Background::Photo { blob, .. } if blob == day));
        let link = json!({"kind": "photo", "blob": {"$link": day}});
        assert_eq!(Background::parse(Some(&link)), Background::Theme);
        let place = json!({"kind": "globe", "day": day, "night": night, "lat": 37.5, "lon": -122.0});
        assert!(matches!(
            Background::parse(Some(&place)),
            Background::Globe { view: Some((37.5, -122.0)), .. }
        ));
        // A place off the Earth, or half of one, is no place.
        let off = json!({"kind": "globe", "day": day, "night": night, "lat": 95, "lon": 0});
        assert!(matches!(Background::parse(Some(&off)), Background::Globe { view: None, .. }));
        let half = json!({"kind": "globe", "day": day, "night": night, "lat": 10});
        assert!(matches!(Background::parse(Some(&half)), Background::Globe { view: None, .. }));
        let globe = Background::parse(Some(&place));
        assert_eq!((globe.kind(), globe.rate()), ("globe", Some(GLOBE_RATE)));
        assert_eq!(globe.globe_maps(), Some((day.as_str(), "b".repeat(64).as_str())));
        assert!(globe.desktop_props(0.0, 0.5)["gradient_grain"].is_null(), "the globe covers the grain");
    }

    #[test]
    fn the_globe_is_lit_by_the_sun_now_and_seen_from_the_time_zone() {
        let globe = Background::Globe { day: "0".repeat(64), night: "1".repeat(64), view: None };
        // 2026-12-21 20:50 UTC: the December solstice, sun over the Pacific.
        let at = std::time::UNIX_EPOCH + Duration::from_secs(1_797_886_200);
        let pacific = Home { utc_offset: -8 * 3600, ..Home::default() };
        let p = globe.globe_params(at, pacific).expect("a globe");
        let (sun_lat, sun_lon) = crate::sun::subsolar_at(at);
        assert!((p["sun_lat"].as_f64().unwrap() - sun_lat).abs() < 1e-9 && (sun_lat + 23.44).abs() < 0.05);
        assert!((p["sun_lon"].as_f64().unwrap() - sun_lon).abs() < 1e-9);
        // Pacific time: seen from 120 W, a little north.
        assert_eq!((p["view_lat"].as_f64(), p["view_lon"].as_f64()), (Some(20.0), Some(-120.0)));
        // East of the date line's wrap: UTC+13 is 165 W, not 195 E.
        let tonga = globe.globe_params(at, Home { utc_offset: 13 * 3600, ..Home::default() }).unwrap();
        assert_eq!(tonga["view_lon"].as_f64(), Some(-165.0));
        // A place set wins over the time zone.
        let set = Background::Globe { day: "0".repeat(64), night: "1".repeat(64), view: Some((51.5, 0.0)) };
        let eugene = Home { place: Some((44.05, -123.09)), ..pacific };
        let p = set.globe_params(at, eugene).unwrap();
        assert_eq!((p["view_lat"].as_f64(), p["view_lon"].as_f64()), (Some(51.5), Some(0.0)));
        assert_eq!(Background::Theme.globe_params(at, pacific), None);
    }

    #[test]
    fn the_globe_faces_its_user() {
        let near = |(a, b): (f32, f32), (c, d): (f32, f32)| (a - c).abs() < 1e-4 && (b - d).abs() < 1e-4;
        let la = crate::zones::city_of("America/Los_Angeles");
        // Settings > Location's place first, then the time zone's city, then the offset.
        let all = Home { place: Some((44.05, -123.09)), zone_city: la, utc_offset: -8 * 3600 };
        assert!(near(all.facing(), (44.05, -123.09)), "{:?}", all.facing());
        let zone = Home { place: None, ..all };
        assert!(near(zone.facing(), (34.0522, -118.2428)), "{:?}", zone.facing());
        let offset = Home { zone_city: None, ..zone };
        assert!(near(offset.facing(), (20.0, -120.0)), "{:?}", offset.facing());
        // Near a pole, it tilts no further than 60°.
        let svalbard = Home { place: Some((78.2, 15.6)), ..Home::default() };
        assert!(near(svalbard.facing(), (60.0, 15.6)), "{:?}", svalbard.facing());
        let globe = Background::Globe { day: "0".repeat(64), night: "1".repeat(64), view: None };
        let p = globe.globe_params(std::time::UNIX_EPOCH, all).unwrap();
        assert!((p["view_lat"].as_f64().unwrap() - 44.05).abs() < 1e-4);
        assert!((p["view_lon"].as_f64().unwrap() + 123.09).abs() < 1e-4);
    }

    #[test]
    fn the_globe_takes_a_square_in_the_middle_of_the_screen() {
        assert_eq!(globe_square(3440.0, 1440.0), json!({"x": 1115.0, "y": 115.0, "w": 1210.0, "h": 1210.0}));
        assert_eq!(globe_square(800.0, 1280.0), json!({"x": 64.0, "y": 304.0, "w": 672.0, "h": 672.0}));
    }

    #[test]
    fn a_budget_slows_an_animation_on_a_big_screen_only() {
        const MP: f64 = 1_000_000.0;
        assert_eq!(budget_for("V3D 4.2.14.0"), Some(V3D_BUDGET));
        assert_eq!(budget_for("Apple M2"), None);
        // No budget, or one it's within: as fast as it goes.
        assert_eq!(within_budget(SNOW_RATE, 5.0 * MP, None), SNOW_RATE);
        assert_eq!(within_budget(SNOW_RATE, 1920.0 * 1080.0, Some(V3D_BUDGET)), SNOW_RATE, "1080p");
        // 3440x1440 on a Pi: half as often.
        let wide = within_budget(SNOW_RATE, 3440.0 * 1440.0, Some(V3D_BUDGET));
        assert!((Duration::from_millis(60)..Duration::from_millis(70)).contains(&wide), "{wide:?}");
        // Never slower than SLOWEST, and a slow one (drift) as it was.
        assert_eq!(within_budget(SNOW_RATE, 100.0 * MP, Some(V3D_BUDGET)), SLOWEST);
        assert_eq!(within_budget(DRIFT_RATE, 5.0 * MP, Some(V3D_BUDGET)), DRIFT_RATE);
    }

    #[test]
    fn every_kind_sets_every_desktop_prop() {
        let kinds = [
            Background::Theme,
            Background::Color(Rgba::BLACK),
            Background::Gradient {
                colors: vec![Rgba::BLACK, Rgba::BLACK],
                stops: None,
                angle: 0.0,
                shape: Shape::Linear,
            },
            Background::Gradient {
                colors: vec![Rgba::BLACK, Rgba::BLACK],
                stops: None,
                angle: 0.0,
                shape: Shape::Circle,
            },
            Background::Drift { palette: 2, speed: Speed::Medium },
            Background::Snow { density: Density::Medium, speed: Speed::Medium, settle: true },
            Background::Photo { blob: "0".repeat(64), fit: Fit::Cover, fill: Rgba::BLACK },
            Background::Globe { day: "0".repeat(64), night: "1".repeat(64), view: None },
        ];
        for k in kinds {
            let p = k.desktop_props(3.0, 0.0);
            for key in
                ["color", "gradient", "gradient_stops", "gradient_angle", "gradient_shape", "gradient_grain"]
            {
                assert!(p.get(key).is_some(), "{k:?} leaves {key} as it was");
            }
        }
    }

    #[test]
    fn grain_goes_on_the_desktop_rect_and_turns_a_colour_into_a_gradient() {
        let navy = Rgba([20, 30, 60, 255]);
        let flat = Background::Color(navy).desktop_props(0.0, 0.4);
        assert_eq!(flat["gradient"], json!([hex(navy), hex(navy)]));
        assert!((flat["gradient_grain"].as_f64().unwrap() - 0.4).abs() < 1e-6);
        // Without grain, a colour stays a colour, and no grain is left behind.
        let plain = Background::Color(navy).desktop_props(0.0, 0.0);
        assert!(plain["gradient"].is_null() && plain["gradient_grain"].is_null());
        // A gradient keeps its own colours.
        let theme = Background::Theme.desktop_props(0.0, 1.0);
        assert_eq!(theme["gradient"], json!("$desktop-end"));
        assert_eq!(theme["gradient_grain"], json!(1.0));
        // A photo covers it.
        let photo = Background::Photo { blob: "0".repeat(64), fit: Fit::Cover, fill: navy };
        assert!(photo.desktop_props(0.0, 0.5)["gradient_grain"].is_null());
    }

    #[test]
    fn the_grain_setting_is_a_number_from_0_to_1() {
        assert_eq!(grain_from(None), 0.0);
        assert_eq!(grain_from(Some(&json!("lots"))), 0.0);
        assert_eq!(grain_from(Some(&json!(0.25))), 0.25);
        assert_eq!(grain_from(Some(&json!(7))), 1.0);
        assert_eq!(grain_from(Some(&json!(-1))), 0.0);
    }

    #[test]
    fn a_drift_starts_on_its_first_frame_and_moves_smoothly() {
        let p = &PALETTES[0];
        let (at0, angle0) = drift(p, 0.0);
        assert_eq!(at0[0], Rgba::parse(p.frames[0].colors[0]).unwrap());
        assert_eq!(angle0, p.frames[0].angle);
        // A frame's length on, the next frame exactly.
        let (at1, _) = drift(p, DRIFT_FRAME_SECS);
        assert_eq!(at1[2], Rgba::parse(p.frames[1].colors[2]).unwrap());
        // And round to the start again after the last.
        let (wrapped, _) = drift(p, DRIFT_FRAME_SECS * p.frames.len() as f32);
        assert_eq!(wrapped, at0);
        // A tick at the drift rate changes each channel by a step or two at most.
        let step = DRIFT_RATE.as_secs_f32();
        let mut t = 0.0;
        while t < DRIFT_FRAME_SECS * p.frames.len() as f32 {
            let (a, _) = drift(p, t);
            let (b, _) = drift(p, t + step);
            for (x, y) in a.iter().zip(&b) {
                for c in 0..3 {
                    assert!((x.0[c] as i32 - y.0[c] as i32).abs() <= 3, "at {t}: {x:?} to {y:?}");
                }
            }
            t += step;
        }
    }

    #[test]
    fn the_clock_ticks_at_its_rate() {
        let t0 = Instant::now();
        let mut c = Clock::default();
        assert!(!c.tick(t0, true, ms(250)), "starting draws nothing new");
        assert_eq!(c.next_wake(), Some(t0 + ms(250)));
        assert!(!c.tick(t0 + ms(100), true, ms(250)), "not due yet");
        assert!(c.tick(t0 + ms(250), true, ms(250)));
        assert_eq!(c.seconds(), 0.25);
        assert_eq!(c.next_wake(), Some(t0 + ms(500)));
    }

    #[test]
    fn a_flake_is_in_the_same_place_at_any_scale() {
        // The background plane draws snow at half size (#716); landing works it out
        // at the screen's scale.
        let (w, h) = (3440.0, 1440.0);
        for i in [0, 7, 123, 4567] {
            for t in [0.0, 3.3, 600.0, 2047.0] {
                let (a, b) = (Flake::new(i, 1.0), Flake::new(i, 0.5));
                let (x, y) = (a.x(t, w), a.y(t, h));
                let (hx, hy) = (b.x(t, w / 2.0) * 2.0, b.y(t, h / 2.0) * 2.0);
                assert!(
                    (x - hx).abs() < 0.05 && (y - hy).abs() < 0.05,
                    "flake {i} at {t}: ({x}, {y}) vs ({hx}, {hy})"
                );
            }
        }
    }

    #[test]
    fn a_paused_clock_carries_on_without_a_jump() {
        let t0 = Instant::now();
        let mut c = Clock::default();
        c.tick(t0, true, ms(100));
        c.tick(t0 + ms(100), true, ms(100));
        assert!(!c.tick(t0 + ms(150), false, ms(100)));
        assert_eq!(c.next_wake(), None, "paused, it wants no frames");
        // Ten seconds later it starts again where it stopped.
        let later = t0 + Duration::from_secs(10);
        assert!(!c.tick(later, true, ms(100)));
        assert!(c.tick(later + ms(100), true, ms(100)));
        assert!((c.seconds() - 0.2).abs() < 1e-6, "{}", c.seconds());
    }

    #[test]
    fn a_held_up_loop_steps_the_clock_a_little() {
        let t0 = Instant::now();
        let mut c = Clock::default();
        c.tick(t0, true, ms(33));
        assert!(c.tick(t0 + Duration::from_secs(5), true, ms(33)));
        assert_eq!(c.seconds(), MAX_STEP.as_secs_f32());
        assert!(c.next_wake().unwrap() > t0 + Duration::from_secs(5), "and isn't left behind");
    }

    /// The index finds what looking at every flake finds, in the same order.
    #[test]
    fn the_flake_index_finds_every_flake_meeting_a_rectangle() {
        let (n, time, scale, size) = (900, 37.5, 1.5, (600, 400));
        let index = FlakeIndex::new(n, time, scale, size);
        let boxes: Vec<[f32; 4]> =
            (0..n).map(|i| flake_box(i, time, scale, (size.0 as f32, size.1 as f32))).collect();
        let rects = [
            [0.0, 0.0, 600.0, 400.0],
            [10.0, 20.0, 30.0, 5.0],
            [590.0, 390.0, 40.0, 40.0],
            [-20.0, 100.0, 25.0, 300.0],
        ];
        for rect in rects {
            let [x, y, w, h] = rect;
            let want: Vec<u32> = (0..n)
                .filter(|&i| {
                    let [l, t, r, b] = boxes[i as usize];
                    r + 2.0 > x && b + 2.0 > y && l - 2.0 < x + w && t - 2.0 < y + h
                })
                .collect();
            let mut got = vec![7];
            index.meeting(rect, 2.0, &mut got);
            assert_eq!(got[0], 7, "added to what's there");
            assert_eq!(got[1..], want[..], "in {rect:?}");
        }
        let mut all = Vec::new();
        index.meeting([0.0, 0.0, 600.0, 400.0], 2.0, &mut all);
        assert!(all.len() > 850, "the screen holds nearly all of them: {}", all.len());
    }

    #[test]
    fn snow_scales_with_the_screen() {
        let p = Background::Snow { density: Density::Medium, speed: Speed::Fast, settle: false }
            .particles(2.0)
            .unwrap();
        assert_eq!(p.time, 4.0);
        assert_eq!(p.count(1000.0, 1000.0), 260);
        assert_eq!(p.count(3440.0, 1440.0), (260.0f32 * 3440.0 * 1440.0 / 1e6).round() as u32);
    }
}
