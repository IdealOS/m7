// Values a style sheet's declarations hold, parsed for a control to show and
// change, and printed again: colours, lists of lengths, shadows, outlines,
// background layers with their gradients, and transitions. It reads what the
// compositor does (style.rs, css_color.rs, css_gradient.rs and
// css_transition.rs); anything else is null, or kept as text by parseValue, so
// a control never changes what it doesn't understand.

/** A variable's value, to tell a `var()` that's a length from one that's a colour. */
export type Lookup = (name: string) => string | undefined;

/** A colour as written: a literal, with what it comes to (0 to 255 each, alpha
 * too), a variable, or `currentcolor`. */
export type Color =
  | { type: "literal"; text: string; rgba: [number, number, number, number] }
  | { type: "var"; name: string; fallback: Color | null }
  | { type: "current" };

/** A number with its unit (`""` for none), or a `var()` or `calc()` as written. */
export type Length = { type: "number"; n: number; unit: string } | { type: "expr"; text: string };

/** One of a `box-shadow` or `text-shadow` list, the first drawn on top. */
export interface Shadow {
  inset: boolean;
  x: Length;
  y: Length;
  blur: Length | null;
  spread: Length | null;
  /** Null: `currentcolor`, as it was left out. */
  color: Color | null;
}

/** One band of a `text-outline`, the first innermost. */
export interface Outline {
  width: Length;
  color: Color | null;
}

/** A gradient's colour, at up to two places, or a hint: where the colours
 * either side of it are half and half. */
export type Stop = { type: "color"; color: Color; at: Length[] } | { type: "hint"; at: Length };

export interface Gradient {
  kind: "linear" | "radial" | "conic";
  repeating: boolean;
  /** Its first argument less the colour space (`45deg`, `to top`,
   * `circle at 30% 20%`), or "" for none. */
  shape: string;
  /** What it blends in (`oklab`), or "" if it doesn't say. */
  space: string;
  stops: Stop[];
}

/** One layer of a background, the first on top. */
export interface Layer {
  image: Gradient | "none" | null;
  color: Color | null;
  /** `padding-box` and `border-box`, for a gradient border. */
  boxes: string[];
}

/** One item of a `transition`; null for what it leaves out. */
export interface Transition {
  property: string | null;
  ms: number | null;
  ease: string | null;
}

export type Value =
  | { type: "color"; color: Color }
  | { type: "lengths"; lengths: Length[] }
  | { type: "shadows"; shadows: Shadow[] }
  | { type: "outlines"; outlines: Outline[] }
  | { type: "layers"; layers: Layer[] }
  | { type: "transitions"; transitions: Transition[] }
  | { type: "raw"; text: string };

/** `text` split where `at` matches outside brackets, each part trimmed. */
function split(text: string, at: RegExp): string[] {
  const out = [""];
  let depth = 0;
  for (const c of text) {
    if (c === "(") depth++;
    if (c === ")") depth = Math.max(0, depth - 1);
    if (depth === 0 && at.test(c)) out.push("");
    else out[out.length - 1] += c;
  }
  return out.map((s) => s.trim());
}

/** A value's words: what's between spaces outside brackets. */
export function words(text: string): string[] {
  return split(text, /\s/).filter((w) => w !== "");
}

/** Each of a list's items read by `read`, or null if any can't be. */
function every<T>(items: readonly string[], read: (item: string) => T | null): T[] | null {
  const out: T[] = [];
  for (const item of items) {
    const v = read(item);
    if (v === null) return null;
    out.push(v);
  }
  return out;
}

const NUMBER = String.raw`[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?`;

// Colours.

// prettier-ignore
const NAMED = new Map(`
  aliceblue f0f8ff, antiquewhite faebd7, aqua 00ffff, aquamarine 7fffd4, azure f0ffff, beige f5f5dc,
  bisque ffe4c4, black 000000, blanchedalmond ffebcd, blue 0000ff, blueviolet 8a2be2, brown a52a2a,
  burlywood deb887, cadetblue 5f9ea0, chartreuse 7fff00, chocolate d2691e, coral ff7f50,
  cornflowerblue 6495ed, cornsilk fff8dc, crimson dc143c, cyan 00ffff, darkblue 00008b, darkcyan 008b8b,
  darkgoldenrod b8860b, darkgray a9a9a9, darkgreen 006400, darkgrey a9a9a9, darkkhaki bdb76b,
  darkmagenta 8b008b, darkolivegreen 556b2f, darkorange ff8c00, darkorchid 9932cc, darkred 8b0000,
  darksalmon e9967a, darkseagreen 8fbc8f, darkslateblue 483d8b, darkslategray 2f4f4f, darkslategrey 2f4f4f,
  darkturquoise 00ced1, darkviolet 9400d3, deeppink ff1493, deepskyblue 00bfff, dimgray 696969,
  dimgrey 696969, dodgerblue 1e90ff, firebrick b22222, floralwhite fffaf0, forestgreen 228b22,
  fuchsia ff00ff, gainsboro dcdcdc, ghostwhite f8f8ff, gold ffd700, goldenrod daa520, gray 808080,
  green 008000, greenyellow adff2f, grey 808080, honeydew f0fff0, hotpink ff69b4, indianred cd5c5c,
  indigo 4b0082, ivory fffff0, khaki f0e68c, lavender e6e6fa, lavenderblush fff0f5, lawngreen 7cfc00,
  lemonchiffon fffacd, lightblue add8e6, lightcoral f08080, lightcyan e0ffff, lightgoldenrodyellow fafad2,
  lightgray d3d3d3, lightgreen 90ee90, lightgrey d3d3d3, lightpink ffb6c1, lightsalmon ffa07a,
  lightseagreen 20b2aa, lightskyblue 87cefa, lightslategray 778899, lightslategrey 778899,
  lightsteelblue b0c4de, lightyellow ffffe0, lime 00ff00, limegreen 32cd32, linen faf0e6, magenta ff00ff,
  maroon 800000, mediumaquamarine 66cdaa, mediumblue 0000cd, mediumorchid ba55d3, mediumpurple 9370db,
  mediumseagreen 3cb371, mediumslateblue 7b68ee, mediumspringgreen 00fa9a, mediumturquoise 48d1cc,
  mediumvioletred c71585, midnightblue 191970, mintcream f5fffa, mistyrose ffe4e1, moccasin ffe4b5,
  navajowhite ffdead, navy 000080, oldlace fdf5e6, olive 808000, olivedrab 6b8e23, orange ffa500,
  orangered ff4500, orchid da70d6, palegoldenrod eee8aa, palegreen 98fb98, paleturquoise afeeee,
  palevioletred db7093, papayawhip ffefd5, peachpuff ffdab9, peru cd853f, pink ffc0cb, plum dda0dd,
  powderblue b0e0e6, purple 800080, rebeccapurple 663399, red ff0000, rosybrown bc8f8f, royalblue 4169e1,
  saddlebrown 8b4513, salmon fa8072, sandybrown f4a460, seagreen 2e8b57, seashell fff5ee, sienna a0522d,
  silver c0c0c0, skyblue 87ceeb, slateblue 6a5acd, slategray 708090, slategrey 708090, snow fffafa,
  springgreen 00ff7f, steelblue 4682b4, tan d2b48c, teal 008080, thistle d8bfd8, tomato ff6347,
  turquoise 40e0d0, violet ee82ee, wheat f5deb3, white ffffff, whitesmoke f5f5f5, yellow ffff00,
  yellowgreen 9acd32
`.split(",").map((s) => s.trim().split(" ") as [string, string]));

const clamp = (n: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, n));
const byte = (n: number) => Math.round(clamp(n, 0, 1) * 255);

function hexBytes(hex: string): [number, number, number, number] | null {
  if (!/^([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(hex)) return null;
  const long = hex.length < 6 ? hex.replace(/./g, "$&$&") : hex;
  const at = (i: number) => (i < long.length ? parseInt(long.slice(i, i + 2), 16) : 255);
  return [at(0), at(2), at(4), at(6)];
}

/** A number, or with `%` a percentage as a fraction of `whole`. */
function amount(s: string, whole: number): number | null {
  const m = new RegExp(`^(${NUMBER})(%?)$`, "i").exec(s);
  return m ? (m[2] ? (Number(m[1]) / 100) * whole : Number(m[1])) : null;
}

/** An `rgb()` or `hsl()`, with commas or (the modern form) spaces and `/ alpha`. */
function functionBytes(name: string, args: string): [number, number, number, number] | null {
  const legacy = args.includes(",");
  const [main = "", slash, ...more] = legacy ? [args] : args.split("/");
  if (more.length > 0 || (legacy && args.includes("/"))) return null;
  const parts = legacy ? main.split(",").map((s) => s.trim()) : main.trim().split(/\s+/);
  const alphaText = legacy && parts.length === 4 ? parts.pop() : slash?.trim();
  if (parts.length !== 3) return null;
  const [a, b, c] = parts as [string, string, string];
  const none = (s: string) => !legacy && s.toLowerCase() === "none";
  const alpha = alphaText === undefined ? 1 : none(alphaText) ? 0 : amount(alphaText, 1);
  if (alpha === null) return null;
  if (name.startsWith("rgb")) {
    const percents = parts.filter((p) => p.endsWith("%")).length;
    if (legacy && percents !== 0 && percents !== 3) return null;
    const rgb = every(parts, (s) => (none(s) ? 0 : amount(s, 255)));
    return rgb && [byte(rgb[0]! / 255), byte(rgb[1]! / 255), byte(rgb[2]! / 255), byte(alpha)];
  }
  const h = none(a) ? 0 : degrees(a) ?? amount(a, NaN);
  const sl = every([b, c], (s) => {
    if (none(s)) return 0;
    if (legacy && !s.endsWith("%")) return null;
    const n = amount(s, 100);
    return n === null ? null : clamp(n / 100, 0, 1);
  });
  if (h === null || Number.isNaN(h) || !sl) return null;
  const [s, l] = sl as [number, number];
  const hue = ((h % 360) + 360) % 360;
  const channel = (n: number) => {
    const k = (n + hue / 30) % 12;
    return byte(l - s * Math.min(l, 1 - l) * Math.max(-1, Math.min(k - 3, 9 - k, 1)));
  };
  return [channel(0), channel(8), channel(4), byte(alpha)];
}

const PER_DEGREE: Record<string, number> = { deg: 1, grad: 0.9, rad: 180 / Math.PI, turn: 360 };

/** An angle in degrees, or null if `text` has no angle's unit. */
export function degrees(text: string): number | null {
  const m = new RegExp(`^(${NUMBER})(deg|grad|rad|turn)$`, "i").exec(text);
  return m ? Number(m[1]) * PER_DEGREE[m[2]!.toLowerCase()]! : null;
}

export function parseColor(text: string): Color | null {
  return colorAt(text, 0);
}

function colorAt(text: string, depth: number): Color | null {
  const t = text.trim();
  const lower = t.toLowerCase();
  if (lower === "currentcolor") return { type: "current" };
  const v = /^var\(\s*--([\w-]+)\s*(?:,(.*))?\)$/is.exec(t);
  if (v) {
    if (v[2] === undefined) return { type: "var", name: `--${v[1]}`, fallback: null };
    const fallback = depth < 8 ? colorAt(v[2], depth + 1) : null;
    return fallback && { type: "var", name: `--${v[1]}`, fallback };
  }
  const f = /^(rgba?|hsla?)\((.*)\)$/s.exec(lower);
  const hex = lower.startsWith("#") ? lower.slice(1) : NAMED.get(lower);
  const rgba =
    lower === "transparent" ? ([0, 0, 0, 0] as [number, number, number, number])
    : f ? functionBytes(f[1]!, f[2]!)
    : hex ? hexBytes(hex)
    : null;
  return rgba && { type: "literal", text: t, rgba };
}

export function printColor(c: Color): string {
  if (c.type === "literal") return c.text;
  if (c.type === "current") return "currentcolor";
  return `var(${c.name}${c.fallback ? `, ${printColor(c.fallback)}` : ""})`;
}

/** The colour of four bytes, written in hex. */
export function rgbaColor(...rgba: [number, number, number, number]): Color {
  const hex = (rgba[3] === 255 ? rgba.slice(0, 3) : rgba).map((n) => n.toString(16).padStart(2, "0")).join("");
  return { type: "literal", text: `#${hex}`, rgba };
}

// Lengths.

/** `text` as a length: a number in one of `units`, a `calc()`, or a `var()`
 * that's a length: one that isn't known to be anything else, if `bare`. */
function length(text: string, units: readonly string[], lookup?: Lookup, bare = true): Length | null {
  const m = new RegExp(`^(${NUMBER})([a-z%]*)$`).exec(text);
  if (m) {
    const n = Number(m[1]);
    const unit = m[2]!;
    return units.includes(unit) || (n === 0 && unit === "") ? { type: "number", n, unit } : null;
  }
  // A variable or a calc() comes to px, so it's nowhere px can't be.
  if (!units.includes("px")) return null;
  if (/^calc\(.*\)$/s.test(text)) return { type: "expr", text };
  const v = /^var\(\s*(--[\w-]+)\s*(?:,(.*))?\)$/s.exec(text);
  if (!v) return null;
  const value = lookup?.(v[1]!) ?? v[2];
  // Followed without itself, so a loop ends.
  const rest: Lookup | undefined = lookup && ((n) => (n === v[1] ? undefined : lookup(n)));
  const is = value === undefined ? bare : length(value.trim(), units, rest, bare) !== null;
  return is ? { type: "expr", text } : null;
}

/** `text` as a colour, unless it's a variable known to be a length. */
function colorWord(text: string, lookup?: Lookup): Color | null {
  return length(text, PX, lookup, false) ? null : parseColor(text);
}

const PX = ["", "px", "rem"];
const negative = (l: Length | null) => l?.type === "number" && l.n < 0;

/** One length or more, up to `max`. */
export function parseLengths(text: string, max = 4, canBeNegative = false): Length[] | null {
  const ws = words(text);
  if (ws.length === 0 || ws.length > max) return null;
  return every(ws, (w) => {
    const l = length(w, PX);
    return negative(l) && !canBeNegative ? null : l;
  });
}

export function printLength(l: Length): string {
  return l.type === "expr" ? l.text : `${l.n}${l.unit}`;
}

export function printLengths(ls: readonly Length[]): string {
  return ls.map(printLength).join(" ");
}

// Shadows and outlines.

/** Most shadows, or outlines, in a list. */
const MAX_SHADOWS = 4;

/** A list's items read by `read`: none for `none`, and no more than the
 * compositor takes. */
function list<T>(text: string, read: (item: string) => T | null): T[] | null {
  if (text.trim() === "none") return [];
  const items = split(text, /,/);
  return items.length > MAX_SHADOWS ? null : every(items, read);
}

/** An item's sizes and its colour, in any order; the rest are in `other`. A
 * variable `lookup` doesn't know is a colour, as most are. */
function sizesAndColor(text: string, lookup?: Lookup) {
  const sizes: Length[] = [];
  const colors: Color[] = [];
  const other: string[] = [];
  for (const w of words(text)) {
    const l = length(w, PX, lookup, false);
    const c = l ? null : parseColor(w);
    if (l) sizes.push(l);
    else if (c) colors.push(c);
    else other.push(w.toLowerCase());
  }
  return colors.length > 1 ? null : { sizes, color: colors[0] ?? null, other };
}

/** A `box-shadow` (or with `inset` false a `text-shadow`, which takes none). */
export function parseShadows(text: string, lookup?: Lookup, inset = true): Shadow[] | null {
  return list(text, (item) => {
    const p = sizesAndColor(item, lookup);
    if (!p || p.sizes.length < 2 || p.sizes.length > 4 || p.other.length > (inset ? 1 : 0)) return null;
    if (p.other.some((w) => w !== "inset")) return null;
    const [x, y, blur = null, spread = null] = p.sizes as [Length, Length, Length?, Length?];
    return negative(blur) ? null : { inset: p.other.length > 0, x, y, blur, spread, color: p.color };
  });
}

export function printShadows(shadows: readonly Shadow[]): string {
  if (shadows.length === 0) return "none";
  return shadows
    .map((s) => {
      const blur = s.blur ?? (s.spread ? ({ type: "number", n: 0, unit: "" } as const) : null);
      const sizes = [s.x, s.y, blur, s.spread].filter((l) => l !== null);
      const parts = [s.inset ? "inset" : "", printLengths(sizes), s.color ? printColor(s.color) : ""];
      return parts.filter(Boolean).join(" ");
    })
    .join(", ");
}

export function parseOutlines(text: string, lookup?: Lookup): Outline[] | null {
  return list(text, (item) => {
    const p = sizesAndColor(item, lookup);
    const width = p?.sizes[0];
    if (!p || !width || p.sizes.length > 1 || p.other.length > 0) return null;
    return width.type === "number" && width.n <= 0 ? null : { width, color: p.color };
  });
}

export function printOutlines(outlines: readonly Outline[]): string {
  if (outlines.length === 0) return "none";
  return outlines.map((o) => printLength(o.width) + (o.color ? ` ${printColor(o.color)}` : "")).join(", ");
}

// Backgrounds.

/** Most stops in a gradient; a colour at two places is two. */
const MAX_STOPS = 16;

const POSITION = /^(left|right|top|bottom|center)$/;
const RADIAL = /^(circle|ellipse|(closest|farthest)-(side|corner))$/;

/** Whether `shape` is a first argument a gradient of this kind takes. */
function isShape(kind: Gradient["kind"], shape: string): boolean {
  const s = shape.toLowerCase();
  const isLength = (w: string) => length(w, ["px", "rem", "%"]) !== null;
  const isAngle = (w: string) => w === "0" || degrees(w) !== null;
  if (kind === "linear") {
    const to = /^to (top|bottom|left|right|(top|bottom) (left|right)|(left|right) (top|bottom))$/;
    return isAngle(s) || to.test(words(s).join(" "));
  }
  const ws = words(s);
  const at = ws.indexOf("at");
  const before = at < 0 ? ws : ws.slice(0, at);
  if (at >= 0) {
    const where = ws.slice(at + 1);
    if (![1, 2, 4].includes(where.length) || !where.every((w) => POSITION.test(w) || isLength(w))) return false;
  }
  if (kind === "conic") {
    return before.length === 0 || (before.length === 2 && before[0] === "from" && isAngle(before[1]!));
  }
  return before.length <= 3 && before.every((w) => RADIAL.test(w) || isLength(w));
}

/** A gradient's first argument as its shape and its colour space, or null if
 * the space isn't one. */
function shapeAndSpace(text: string): { shape: string; space: string } | null {
  const ws = words(text);
  const i = ws.findIndex((w) => w.toLowerCase() === "in");
  if (i < 0) return { shape: ws.join(" "), space: "" };
  let n = 2;
  const space = ws[i + 1]?.toLowerCase() ?? "";
  if (!["srgb", "oklab", "oklch"].includes(space)) return null;
  // `shorter hue` is what there is anyway.
  if (space === "oklch" && ws.slice(i + 2, i + 4).join(" ").toLowerCase() === "shorter hue") n = 4;
  return { shape: [...ws.slice(0, i), ...ws.slice(i + n)].join(" "), space };
}

export function parseGradient(text: string, lookup?: Lookup): Gradient | null {
  const m = /^(repeating-)?(linear|radial|conic)-gradient\((.*)\)$/is.exec(text.trim());
  if (!m) return null;
  const kind = m[2]!.toLowerCase() as Gradient["kind"];
  const args = split(m[3]!, /,/);
  const startsWithColor = (arg: string) => colorWord(words(arg)[0] ?? "", lookup);
  let first = { shape: "", space: "" };
  if (!startsWithColor(args[0]!)) {
    const read = shapeAndSpace(args.shift()!);
    if (!read || (read.shape === "" ? read.space === "" : !isShape(kind, read.shape))) return null;
    first = read;
  }
  const units = kind === "conic" ? ["%", ...Object.keys(PER_DEGREE)] : ["px", "rem", "%"];
  const stops = every(args, (arg): Stop | null => {
    const color = startsWithColor(arg);
    const places = every(words(arg).slice(color ? 1 : 0), (w) => length(w, units, lookup));
    if (!places) return null;
    if (color) return places.length <= 2 ? { type: "color", color, at: places } : null;
    return places.length === 1 ? { type: "hint", at: places[0]! } : null;
  });
  if (!stops || stops.length < 2) return null;
  // A hint goes between two colours.
  const hint = (i: number) => stops[i]?.type !== "color";
  if (stops.some((s, i) => s.type === "hint" && (hint(i - 1) || hint(i + 1)))) return null;
  const count = stops.reduce((n, s) => n + (s.type === "color" ? Math.max(1, s.at.length) : 0), 0);
  if (count > MAX_STOPS) return null;
  return { kind, repeating: m[1] !== undefined, ...first, stops };
}

export function printGradient(g: Gradient): string {
  const first = [g.shape, g.space && `in ${g.space}`].filter(Boolean).join(" ");
  const stops = g.stops.map((s) =>
    s.type === "hint" ? printLength(s.at) : [printColor(s.color), ...s.at.map(printLength)].join(" "),
  );
  return `${g.repeating ? "repeating-" : ""}${g.kind}-gradient(${(first ? [first, ...stops] : stops).join(", ")})`;
}

/** A `background`, or with `imagesOnly` a `background-image`: one layer, two
 * gradients with maybe a colour under them, or the two of a gradient border. */
export function parseLayers(text: string, lookup?: Lookup, imagesOnly = false): Layer[] | null {
  const items = split(text, /,/);
  if (items.length > 2) return null;
  const layers = every(items, (item): Layer | null => {
    const layer: Layer = { image: null, color: null, boxes: [] };
    for (const w of words(item)) {
      const image = w.toLowerCase() === "none" ? "none" : parseGradient(w, lookup);
      const color = image ? null : colorWord(w, lookup);
      if (image && !layer.image) layer.image = image;
      else if (color && !layer.color && !imagesOnly) layer.color = color;
      else if (/^(padding|border)-box$/i.test(w) && !imagesOnly) layer.boxes.push(w.toLowerCase());
      else return null;
    }
    return layer.image || layer.color ? layer : null;
  });
  if (!layers) return null;
  const isGradient = (l: Layer) => l.image !== null && l.image !== "none";
  const [top, under] = layers as [Layer, Layer?];
  if (!under) return top.boxes.length === 0 ? layers : null;
  if (!isGradient(top) || !isGradient(under) || top.color) return null;
  if (top.boxes.length === 0 && under.boxes.length === 0) return layers;
  const boxed = (l: Layer, box: string) => [1, 2].includes(l.boxes.length) && l.boxes.every((b) => b === box);
  return boxed(top, "padding-box") && boxed(under, "border-box") && !under.color ? layers : null;
}

export function printLayers(layers: readonly Layer[]): string {
  return layers
    .map((l) => {
      const image = l.image && l.image !== "none" ? printGradient(l.image) : l.image;
      return [image, l.color && printColor(l.color), ...l.boxes].filter(Boolean).join(" ");
    })
    .join(", ");
}

// Transitions.

const EASES = ["linear", "ease", "ease-in", "ease-out", "ease-in-out"];
/** What a transition can fade. */
export const FADES = [
  "all",
  "color",
  "background",
  "background-color",
  "background-image",
  "border-color",
  "border-image",
  "border-image-source",
  "accent-color",
  "box-shadow",
  "text-shadow",
  "text-outline",
];

/** A time in ms, or null if `text` isn't one. */
function time(text: string): number | null {
  if (text === "0") return 0;
  const m = new RegExp(`^(${NUMBER})(ms|s)$`).exec(text);
  // To a millionth, so 0.07s is 70ms and not a hair more.
  return m ? Math.round(Number(m[1]) * (m[2] === "s" ? 1000 : 1) * 1e6) / 1e6 : null;
}

export function parseTransitions(text: string): Transition[] | null {
  const items = split(text, /,/);
  return every(items, (item) => {
    const t: Transition = { property: null, ms: null, ease: null };
    if (item === "") return null;
    for (const w of words(item.toLowerCase())) {
      const ms = time(w);
      if (ms !== null) {
        if (ms < 0) return null;
        // The second time is the delay, which can only be 0.
        if (t.ms === null) t.ms = ms;
        else if (ms !== 0) return null;
      } else if (EASES.includes(w) && t.ease === null) t.ease = w;
      else if (t.property === null && (FADES.includes(w) || (w === "none" && items.length === 1))) t.property = w;
      else return null;
    }
    return t;
  });
}

export function printTransitions(ts: readonly Transition[]): string {
  return ts
    .map((t) => [t.property, t.ms === null ? null : `${t.ms}ms`, t.ease].filter((w) => w !== null).join(" "))
    .join(", ");
}

// Any property's value.

/** How many lengths each property that's lengths alone takes. */
const LENGTHS = new Map<string, number>([
  ["padding", 4],
  ["border-radius", 4],
  ...[
    ...["top", "right", "bottom", "left"].flatMap((s) => [`padding-${s}`, `border-${s}-width`]),
    ...["top-left", "top-right", "bottom-right", "bottom-left"].map((c) => `border-${c}-radius`),
    ...["border-width", "outline-width", "outline-offset", "height", "gap", "font-size"],
  ].map((name): [string, number] => [name, 1]),
]);

const COLORS = [
  "color",
  "background-color",
  "border-color",
  "accent-color",
  "caret-color",
  "selection-color",
  "placeholder-color",
  "outline-color",
];

/** `prop`'s value `text`, parsed, or as it is if it can't be or `prop` has no
 * parser here. `lookup` tells variables that are lengths from colours. */
export function parseValue(prop: string, text: string, lookup?: Lookup): Value {
  const raw: Value = { type: "raw", text };
  // The compositor steps over comments before a value, not in it.
  const t = text.replace(/^(\s|\/\*[^]*?\*\/)+/, "");
  if (COLORS.includes(prop)) {
    const color = colorWord(t, lookup);
    return color ? { type: "color", color } : raw;
  }
  const most = LENGTHS.get(prop);
  if (most !== undefined) {
    const lengths = parseLengths(t, most, prop === "outline-offset");
    return lengths ? { type: "lengths", lengths } : raw;
  }
  if (prop === "box-shadow" || prop === "text-shadow") {
    const shadows = parseShadows(t, lookup, prop === "box-shadow");
    return shadows ? { type: "shadows", shadows } : raw;
  }
  if (prop === "text-outline") {
    const outlines = parseOutlines(t, lookup);
    return outlines ? { type: "outlines", outlines } : raw;
  }
  if (prop === "background" || prop === "background-image") {
    const layers = parseLayers(t, lookup, prop === "background-image");
    return layers ? { type: "layers", layers } : raw;
  }
  if (prop === "transition") {
    const transitions = parseTransitions(t);
    return transitions ? { type: "transitions", transitions } : raw;
  }
  return raw;
}

export function printValue(v: Value): string {
  switch (v.type) {
    case "color":
      return printColor(v.color);
    case "lengths":
      return printLengths(v.lengths);
    case "shadows":
      return printShadows(v.shadows);
    case "outlines":
      return printOutlines(v.outlines);
    case "layers":
      return printLayers(v.layers);
    case "transitions":
      return printTransitions(v.transitions);
    case "raw":
      return v.text;
  }
}
