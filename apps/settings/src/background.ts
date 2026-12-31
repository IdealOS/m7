// The desktop background setting, apart from the widgets so it can be tested. The
// compositor reads the same document (crates/renderer/src/background.rs): a
// `kind` and that kind's choices. Anything it can't make sense of is the theme's
// gradient, so this reads the value the same way.

/** The setting's key. */
export const BACKGROUND_KEY = "desktop.background";

/**
 * The grain setting's key: how much still, film-like noise the compositor puts over
 * the background, 0 (none) to 1. Its own setting, so it stays as the kind changes.
 */
export const GRAIN_KEY = "desktop.grain";

/** The grain a setting document holds, read as the compositor reads it: 0 to 1, 0 for none. */
export function grainOf(doc: { data: { value?: unknown } } | undefined): number {
  const v = doc?.data.value;
  return typeof v === "number" && Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 0;
}

/** Whether the compositor puts grain over `b`: everything but a photo or the globe, which cover it. */
export function takesGrain(b: Background): boolean {
  return b.kind !== "photo" && b.kind !== "globe";
}

/**
 * The globe's two whole-world maps, the day side and the night lights: files in
 * assets/, NASA Earth Observatory's Blue Marble: Next Generation (January 2004, with
 * topography and bathymetry, scaled to 4096x2048, the most the compositor shows) and
 * Black Marble 2016.
 */
export const GLOBE_DAY = "globe-day.jpg";
export const GLOBE_NIGHT = "globe-night.jpg";
/** A still picture of the globe, for the preview (`globe_shot` in crates/renderer drew it). */
export const GLOBE_PREVIEW = "globe-preview.jpg";

/** The globe's maps, by hash. */
export interface GlobeMaps {
  day: string;
  night: string;
}

/** The maps a saved globe names, or undefined unless it names both. */
function mapsOf(v: Record<string, unknown>): GlobeMaps | undefined {
  const maps = { day: pictureOf(v.day), night: pictureOf(v.night) };
  return maps.day && maps.night ? { day: maps.day, night: maps.night } : undefined;
}

/** The hash of a picture a setting names: `{"$blob": hash}`, or the bare hash older
 * settings hold. */
function pictureOf(v: unknown): string | undefined {
  const hash = blobOf(v) ?? v;
  return typeof hash === "string" && isBlob(hash) ? hash.toLowerCase() : undefined;
}

/**
 * `b` as the setting holds it, for a merge patch: its pictures as `{"$blob": hash}`,
 * which keeps them from the database's clean-up, and `null` (no field) for the
 * pictures of other kinds, so one that's gone from the desktop isn't kept.
 */
export function savedAs(b: Background): Record<string, unknown> {
  const keep = (hash: string) => ({ $blob: hash });
  return {
    ...b,
    blob: b.kind === "photo" ? keep(b.blob) : null,
    day: b.kind === "globe" ? keep(b.day) : null,
    night: b.kind === "globe" ? keep(b.night) : null,
  };
}

/** The most colours a gradient has (the compositor's MAX_STOPS). */
export const MAX_COLORS = 8;

export type Speed = "slow" | "medium" | "fast";
export type Density = "light" | "medium" | "heavy";
export type Fit = "cover" | "contain";
/** Straight bands, or rings round the middle of the screen. */
export type Shape = "linear" | "circle" | "ellipse";

export interface GradientValue {
  kind: "gradient";
  colors: string[];
  /** Where each colour sits, 0 to 1, one per colour. */
  stops: number[];
  /** CSS degrees: 0 up, 90 right, 180 down; for straight bands only. */
  angle: number;
  shape: Shape;
}

export type Background =
  | { kind: "theme" }
  | { kind: "color"; color: string }
  | GradientValue
  | { kind: "drift"; palette: string; speed: Speed }
  | { kind: "snow"; density: Density; speed: Speed; settle: boolean }
  | { kind: "photo"; blob: string; fit: Fit; fill: string }
  | ({ kind: "globe"; lat?: number; lon?: number } & GlobeMaps);

export type Kind = Background["kind"];

/** The kinds, in the order the menu offers them, with their names there. */
export const KINDS: readonly { kind: Kind; label: string }[] = [
  { kind: "theme", label: "Theme" },
  { kind: "color", label: "Colour" },
  { kind: "gradient", label: "Gradient" },
  { kind: "drift", label: "Animated gradient" },
  { kind: "snow", label: "Snow" },
  { kind: "photo", label: "Photo" },
  { kind: "globe", label: "Globe" },
];

/**
 * The animated gradients' palettes: their names, and the colours each starts on
 * (for previews; the compositor has the rest of each).
 */
export const PALETTES: readonly { name: string; label: string; colors: string[] }[] = [
  { name: "sunset", label: "Sunset", colors: ["#2b1055", "#d53369", "#f8b26a"] },
  { name: "ocean", label: "Ocean", colors: ["#0f2027", "#203a43", "#2c5364"] },
  { name: "aurora", label: "Aurora", colors: ["#0b1d2a", "#1d976c", "#93f9b9"] },
  { name: "meadow", label: "Meadow", colors: ["#a8e063", "#56ab2f", "#2f5d1c"] },
];

export const SPEEDS: readonly { value: Speed; label: string }[] = [
  { value: "slow", label: "Slow" },
  { value: "medium", label: "Medium" },
  { value: "fast", label: "Fast" },
];

export const DENSITIES: readonly { value: Density; label: string }[] = [
  { value: "light", label: "Light" },
  { value: "medium", label: "Medium" },
  { value: "heavy", label: "Heavy" },
];

export const SHAPES: readonly { value: Shape; label: string }[] = [
  { value: "linear", label: "Straight" },
  { value: "circle", label: "Circle" },
  { value: "ellipse", label: "Ellipse" },
];

export const FITS: readonly { value: Fit; label: string }[] = [
  { value: "cover", label: "Fill the screen" },
  { value: "contain", label: "Show the whole photo" },
];

/** Round the globe, as the compositor draws it. */
const SPACE = "#02040a";

/** The sky under the snow, as the compositor draws it. */
export const NIGHT = ["#070b1a", "#16244a", "#3b4f78"];

/** Colours offered as swatches beside each colour field. */
export const SWATCHES = [
  "#0f172a", "#1e3a8a", "#2563eb", "#0ea5e9", "#14b8a6", "#16a34a",
  "#facc15", "#f97316", "#dc2626", "#db2777", "#7c3aed", "#e2e8f0",
];

/** Whether `s` is a colour the compositor takes: `#rrggbb` or `#rrggbbaa`. */
export function isColor(s: string): boolean {
  return /^#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(s);
}

/** Whether `s` names a blob: a SHA-256 in hex. */
export function isBlob(s: string): boolean {
  return /^[0-9a-fA-F]{64}$/.test(s);
}

const THEME: Background = { kind: "theme" };

/** Colours spread evenly from 0 to 1. */
export function evenStops(n: number): number[] {
  return Array.from({ length: n }, (_, i) => (n === 1 ? 0 : i / (n - 1)));
}

const oneOf = <T extends string>(v: unknown, values: readonly { value: T }[], fallback: T): T =>
  values.some((x) => x.value === v) ? (v as T) : fallback;

/**
 * The background a setting document holds, read as the compositor reads it: the
 * theme's for none, or for a value it couldn't use.
 */
export function backgroundOf(doc: { data: { value?: unknown } } | undefined): Background {
  const v = doc?.data.value;
  if (typeof v !== "object" || v === null) return THEME;
  const o = v as Record<string, unknown>;
  const str = (k: string) => (typeof o[k] === "string" ? (o[k] as string) : "");
  switch (o.kind) {
    case "color":
      return isColor(str("color")) ? { kind: "color", color: str("color") } : THEME;
    case "gradient": {
      const colors = (Array.isArray(o.colors) ? o.colors : [])
        .filter((c): c is string => typeof c === "string" && isColor(c))
        .slice(0, MAX_COLORS);
      if (colors.length < 2) return THEME;
      const raw = Array.isArray(o.stops) ? o.stops.filter((s): s is number => typeof s === "number") : [];
      const stops = raw.length === colors.length ? raw.map((s) => Math.min(1, Math.max(0, s))) : evenStops(colors.length);
      const angle = typeof o.angle === "number" && Number.isFinite(o.angle) ? ((o.angle % 360) + 360) % 360 : 180;
      return { kind: "gradient", colors, stops, angle, shape: oneOf(o.shape, SHAPES, "linear") };
    }
    case "drift": {
      const palette = PALETTES.some((p) => p.name === o.palette) ? str("palette") : PALETTES[0]!.name;
      return { kind: "drift", palette, speed: oneOf(o.speed, SPEEDS, "medium") };
    }
    case "snow":
      return {
        kind: "snow",
        density: oneOf(o.density, DENSITIES, "medium"),
        speed: oneOf(o.speed, SPEEDS, "medium"),
        // Settling on windows is on unless turned off, as the compositor reads it.
        settle: typeof o.settle === "boolean" ? o.settle : true,
      };
    case "photo": {
      const blob = pictureOf(o.blob);
      if (!blob) return THEME;
      const fill = isColor(str("fill")) ? str("fill") : "#000000";
      return { kind: "photo", blob, fit: oneOf(o.fit, FITS, "cover"), fill };
    }
    case "globe": {
      const maps = mapsOf(o);
      if (!maps) return THEME;
      // A place it's seen from (without one, the time zone says) is kept.
      const { lat, lon } = o;
      return typeof lat === "number" && typeof lon === "number"
        ? { kind: "globe", ...maps, lat, lon }
        : { kind: "globe", ...maps };
    }
    default:
      return THEME;
  }
}

/**
 * A background of kind `kind`, starting from `from` where they share something
 * (a colour becomes a gradient's first colour), else from defaults. A photo needs
 * a blob: `null` until one is picked; the globe its maps: `null` without them.
 */
export function switchKind(from: Background, kind: Kind, blob?: string, maps?: GlobeMaps): Background | null {
  const first = from.kind === "color" ? from.color : from.kind === "gradient" ? from.colors[0]! : "#1e3a8a";
  switch (kind) {
    case "theme":
      return THEME;
    case "color":
      return { kind: "color", color: first };
    case "gradient":
      return from.kind === "gradient"
        ? from
        : { kind: "gradient", colors: [first, "#0f172a"], stops: [0, 1], angle: 160, shape: "linear" };
    case "drift":
      return { kind: "drift", palette: PALETTES[0]!.name, speed: "medium" };
    case "snow":
      return { kind: "snow", density: "medium", speed: "medium", settle: true };
    case "photo":
      return blob && isBlob(blob) ? { kind: "photo", blob, fit: "cover", fill: "#000000" } : null;
    case "globe":
      return maps ? { kind: "globe", ...maps } : null;
  }
}

// --- Ready-made gradients --------------------------------------------------------

/** A gradient's colours and where they sit: what a preset sets. Its shape and
 * angle aren't part of it, and stay as they are. */
export interface GradientPreset {
  name: string;
  colors: string[];
  stops: number[];
}

export const GRADIENT_PRESETS: readonly GradientPreset[] = [
  { name: "Midnight", colors: ["#1e3a8a", "#0f172a"], stops: [0, 1] },
  { name: "Ocean", colors: ["#0ea5e9", "#2563eb", "#1e3a8a"], stops: [0, 0.5, 1] },
  { name: "Lagoon", colors: ["#5eead4", "#14b8a6", "#0f766e"], stops: [0, 0.5, 1] },
  { name: "Forest", colors: ["#86efac", "#16a34a", "#14532d"], stops: [0, 0.45, 1] },
  { name: "Sunrise", colors: ["#fde68a", "#f97316", "#db2777"], stops: [0, 0.5, 1] },
  { name: "Sunset", colors: ["#f97316", "#db2777", "#4c1d95"], stops: [0, 0.5, 1] },
  { name: "Ember", colors: ["#facc15", "#dc2626", "#450a0a"], stops: [0, 0.5, 1] },
  { name: "Grape", colors: ["#c4b5fd", "#7c3aed", "#2e1065"], stops: [0, 0.5, 1] },
  { name: "Peach", colors: ["#fff1e6", "#fecaca", "#fb7185"], stops: [0, 0.5, 1] },
  { name: "Mist", colors: ["#f8fafc", "#e2e8f0", "#94a3b8"], stops: [0, 0.5, 1] },
  { name: "Aurora", colors: ["#0f172a", "#14b8a6", "#7c3aed", "#0f172a"], stops: [0, 0.35, 0.65, 1] },
  { name: "Slate", colors: ["#475569", "#1e293b"], stops: [0, 1] },
];

/** `g` with `p`'s colours and stops, its shape and angle kept. */
export function applyPreset(g: GradientValue, p: GradientPreset): GradientValue {
  return { ...g, colors: p.colors.slice(), stops: p.stops.slice() };
}

/** The preset `g` is, if its colours and stops are one's; else undefined (a gradient of its own). */
export function presetOf(g: GradientValue): GradientPreset | undefined {
  const same = (a: readonly (string | number)[], b: readonly (string | number)[]) =>
    a.length === b.length && a.every((x, i) => (typeof x === "string" ? x.toLowerCase() === String(b[i]).toLowerCase() : Math.abs(x - Number(b[i])) < 0.005));
  return GRADIENT_PRESETS.find((p) => same(p.colors, g.colors) && same(p.stops, g.stops));
}

// --- Editing a gradient ----------------------------------------------------------

/** `g` with stop `i` moved to `at`, kept between its neighbours. */
export function moveStop(g: GradientValue, i: number, at: number): GradientValue {
  const lo = i > 0 ? g.stops[i - 1]! : 0;
  const hi = i < g.stops.length - 1 ? g.stops[i + 1]! : 1;
  const stops = g.stops.slice();
  stops[i] = Math.min(hi, Math.max(lo, at));
  return { ...g, stops };
}

/** `g` with stop `i`'s colour `color`. */
export function recolor(g: GradientValue, i: number, color: string): GradientValue {
  const colors = g.colors.slice();
  colors[i] = color;
  return { ...g, colors };
}

/**
 * `g` with one more colour, up to [MAX_COLORS]: halfway between the two stops
 * furthest apart, in the first's colour.
 */
export function addStop(g: GradientValue): GradientValue {
  if (g.colors.length >= MAX_COLORS) return g;
  let at = 0;
  for (let i = 1; i < g.stops.length; i++) {
    if (g.stops[i]! - g.stops[i - 1]! > g.stops[at + 1]! - g.stops[at]!) at = i - 1;
  }
  const colors = [...g.colors.slice(0, at + 1), g.colors[at]!, ...g.colors.slice(at + 1)];
  const stops = [...g.stops.slice(0, at + 1), (g.stops[at]! + g.stops[at + 1]!) / 2, ...g.stops.slice(at + 1)];
  return { ...g, colors, stops };
}

/** `g` without stop `i`, keeping two at least. */
export function removeStop(g: GradientValue, i: number): GradientValue {
  if (g.colors.length <= 2) return g;
  return { ...g, colors: g.colors.filter((_, j) => j !== i), stops: g.stops.filter((_, j) => j !== i) };
}

/** A rect's gradient props, all of them, so a preview never keeps one from before. */
export interface Preview {
  gradient: string[];
  gradient_stops: number[];
  gradient_angle: number;
  gradient_shape: Shape;
}

const through = (colors: string[], angle: number, stops = evenStops(colors.length), shape: Shape = "linear"): Preview => ({
  gradient: colors,
  gradient_stops: stops,
  gradient_angle: angle,
  gradient_shape: shape,
});

/**
 * The gradient that shows `b` as a small preview, as the compositor draws it. A
 * flat colour is a gradient from it to itself; a photo previews as its fill, and
 * the globe as the space round it, with a picture over it ({@link previewPicture}).
 */
export function previewOf(b: Background): Preview {
  switch (b.kind) {
    case "theme":
      return through(["$desktop", "$desktop-end"], 160);
    case "color":
      return through([b.color, b.color], 180);
    case "gradient":
      return through(b.colors, b.angle, b.stops, b.shape);
    case "drift":
      return through((PALETTES.find((x) => x.name === b.palette) ?? PALETTES[0]!).colors, 170);
    case "snow":
      return through(NIGHT, 180);
    case "photo":
      return through([b.fill, b.fill], 180);
    case "globe":
      return through([SPACE, SPACE], 180);
  }
}

/**
 * The picture that shows `b` as a small preview, if a gradient can't: the photo, or
 * `globe`, which gives a still picture's blob. It's asked only for the globe, as
 * looking a file up fails where the app isn't installed, such as in a test.
 */
export function previewPicture(b: Background, globe: () => string): { blob: string; fit: Fit } | null {
  switch (b.kind) {
    case "photo":
      return { blob: b.blob, fit: b.fit };
    case "globe":
      return { blob: globe(), fit: "cover" };
    default:
      return null;
  }
}

/** `items` in rows of `n`, the last row shorter. */
export function rowsOf<T>(items: readonly T[], n: number): T[][] {
  const rows: T[][] = [];
  for (let i = 0; i < items.length; i += n) rows.push(items.slice(i, i + n));
  return rows;
}

/** A photo the picker offers: its document, its blob, and its thumbnail's. */
export interface Photo {
  id: string;
  blob: string;
  thumb: string;
}

/** A blob field's hash: the database gives them as `{"$blob": hash}`. */
function blobOf(v: unknown): string | undefined {
  const hash = typeof v === "object" && v !== null ? (v as { $blob?: unknown }).$blob : undefined;
  return typeof hash === "string" && isBlob(hash) ? hash : undefined;
}

/** An `Image` document as the picker offers it; `null` without a blob. */
export function photoOf(d: { id: string; data: Record<string, unknown> }): Photo | null {
  // A WebP or GIF shows as its display copy (a JPEG or PNG) as Photos does.
  const blob = blobOf(d.data.display) ?? blobOf(d.data.blob);
  return blob ? { id: d.id, blob, thumb: blobOf(d.data.thumb) ?? blob } : null;
}
