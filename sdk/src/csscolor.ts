// Colours as CSS writes them (CSS Color 4): hex, the named colours, `rgb()` and
// `hsl()` with commas or spaces, and `hwb()`, `lab()`, `lch()`, `oklab()`,
// `oklch()` and `color()`. It reads what the compositor does (css_color.rs), and
// fixtures/css-colors.json holds both to what Chrome shows. `currentcolor` and
// `var()` depend on where a colour is used, so they aren't here.
//
// Also the spaces themselves, to and from RGB, for the colour picker's models
// (color.ts).

import type { Rgb } from "./color.ts";
import { NAMED_COLORS } from "./svg-colors.ts";

/** A colour with its alpha, 0 to 1. Its channels are 0 to 255, but one that the
 * screen's sRGB can't show has some outside that. */
export interface Rgba extends Rgb {
  a: number;
}

type Three = readonly [number, number, number];

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
/** `c` with each channel kept within 0 to 255: how a screen shows it. */
export const inRange = (c: Rgb): Rgb => ({ r: clamp(c.r, 0, 255), g: clamp(c.g, 0, 255), b: clamp(c.b, 0, 255) });
const turn = (h: number) => ((h % 360) + 360) % 360;

/** The colour `text` names as CSS writes it, or null if it isn't one. */
export function parseCssColor(text: string): Rgba | null {
  const t = text.trim().toLowerCase();
  if (t === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
  const hex = t.startsWith("#") ? t.slice(1) : Object.hasOwn(NAMED_COLORS, t) ? NAMED_COLORS[t]! : null;
  if (hex !== null) return hexColor(hex);
  const f = /^([a-z]+)\(([^()]*)\)$/.exec(t);
  if (!f) return null;
  const [, name, args] = f as unknown as [string, string, string];
  if (name === "color") {
    const m = /^\s*([\w-]+)\s+(.*)$/s.exec(args);
    const from = m && Object.hasOwn(SPACES, m[1]!) ? SPACES[m[1]!]! : null;
    const p = from && split(m![2]!);
    const c = p && !p.legacy ? three(p.parts.map((s) => amount(s, 1))) : null;
    return c && finish(from!(c), p!.alpha);
  }
  const read = Object.hasOwn(FUNCTIONS, name) ? FUNCTIONS[name]! : null;
  const p = read && split(args);
  const rgb = p && read(p.parts, p.legacy);
  return rgb ? finish(rgb, p!.alpha) : null;
}

/** The colour `text` names as `#rrggbb`, or `#rrggbbaa` if it isn't opaque; null
 * if it isn't a colour. */
export function cssToHex(text: string): string | null {
  const c = parseCssColor(text);
  if (!c) return null;
  const bytes = [c.r, c.g, c.b, c.a * 255].map((v) => Math.round(clamp(v, 0, 255)));
  if (bytes[3] === 255) bytes.pop();
  return `#${bytes.map((v) => v.toString(16).padStart(2, "0")).join("")}`;
}

function hexColor(hex: string): Rgba | null {
  if (!/^([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/.test(hex)) return null;
  const long = hex.length < 6 ? hex.replace(/./g, "$&$&") : hex;
  const at = (i: number) => parseInt(long.slice(i, i + 2), 16);
  return { r: at(0), g: at(2), b: at(4), a: long.length === 8 ? at(6) / 255 : 1 };
}

const finish = (c: Rgb, a: number): Rgba => ({ ...c, a });

/** A function's three components and its alpha; `legacy` if commas part them. */
function split(args: string): { parts: string[]; alpha: number; legacy: boolean } | null {
  const legacy = args.includes(",");
  const [main = "", slash, ...more] = legacy ? [args] : args.split("/");
  if (more.length > 0 || (legacy && args.includes("/"))) return null;
  const parts = legacy ? main.split(",").map((s) => s.trim()) : main.trim().split(/\s+/);
  const alphaText = legacy && parts.length === 4 ? parts.pop() : slash?.trim();
  if (parts.length !== 3 || (legacy && parts.includes("none"))) return null;
  const alpha = alphaText === undefined ? 1 : legacy && alphaText === "none" ? null : amount(alphaText, 1);
  return alpha === null ? null : { parts, alpha: clamp(alpha, 0, 1), legacy };
}

const NUMBER = String.raw`[+-]?(?:\d+\.?\d*|\.\d+)(?:e[+-]?\d+)?`;
const AMOUNT = new RegExp(`^(${NUMBER})(%?)$`);
const ANGLE = new RegExp(`^(${NUMBER})(deg|grad|rad|turn)?$`);
const PER_DEGREE: Readonly<Record<string, number>> = { deg: 1, grad: 0.9, rad: 180 / Math.PI, turn: 360 };

/** A number, a percentage of `whole`, or `none` (0). */
function amount(s: string, whole: number): number | null {
  if (s === "none") return 0;
  const m = AMOUNT.exec(s);
  return m && (m[2] ? (Number(m[1]) / 100) * whole : Number(m[1]));
}

function hue(s: string): number | null {
  if (s === "none") return 0;
  const m = ANGLE.exec(s);
  return m && Number(m[1]) * (m[2] ? PER_DEGREE[m[2]]! : 1);
}

function three(v: readonly (number | null)[]): Three | null {
  return v.includes(null) ? null : (v as unknown as Three);
}

/** Each function but `color()`: its components to RGB, or null if they aren't its own. */
const FUNCTIONS: Readonly<Record<string, (parts: string[], legacy: boolean) => Rgb | null>> = {
  rgb,
  rgba: rgb,
  hsl,
  hsla: hsl,
  hwb: ([h, w, k], legacy) => {
    const c = legacy ? null : three([hue(h!), amount(w!, 100), amount(k!, 100)]);
    return c && hwbToRgb({ h: c[0], w: clamp(c[1], 0, 100), b: clamp(c[2], 0, 100) });
  },
  lab: ([l, a, b], legacy) => {
    const c = legacy ? null : three([amount(l!, 100), amount(a!, 125), amount(b!, 125)]);
    return c && labToRgb([clamp(c[0], 0, 100), c[1], c[2]]);
  },
  lch: ([l, c, h], legacy) => {
    const v = legacy ? null : three([amount(l!, 100), amount(c!, 150), hue(h!)]);
    return v && labToRgb(fromPolar([clamp(v[0], 0, 100), Math.max(0, v[1]), v[2]]));
  },
  oklab: ([l, a, b], legacy) => {
    const c = legacy ? null : three([amount(l!, 1), amount(a!, 0.4), amount(b!, 0.4)]);
    return c && oklabToRgb([clamp(c[0], 0, 1), c[1], c[2]]);
  },
  oklch: ([l, c, h], legacy) => {
    const v = legacy ? null : three([amount(l!, 1), amount(c!, 0.4), hue(h!)]);
    return v && oklabToRgb(fromPolar([clamp(v[0], 0, 1), Math.max(0, v[1]), v[2]]));
  },
};

function rgb(parts: string[], legacy: boolean): Rgb | null {
  // The legacy form takes three numbers or three percentages, not a mix.
  const percents = parts.filter((p) => p.endsWith("%")).length;
  if (legacy && percents !== 0 && percents !== 3) return null;
  const c = three(parts.map((s) => amount(s, 255)));
  return c && inRange({ r: c[0], g: c[1], b: c[2] });
}

function hsl([h, s, l]: string[], legacy: boolean): Rgb | null {
  if (legacy && !(s!.endsWith("%") && l!.endsWith("%"))) return null;
  const c = three([hue(h!), amount(s!, 100), amount(l!, 100)]);
  return c && hslToRgb({ h: c[0], s: clamp(c[1], 0, 100), l: clamp(c[2], 0, 100) });
}

// --- HSL and HWB: other ways to say sRGB -------------------------------------------

/** Hue (0 to 360), saturation and lightness (0 to 100). */
export interface Hsl {
  h: number;
  s: number;
  l: number;
}

export function rgbToHsl({ r, g, b }: Rgb): Hsl {
  const [R, G, B] = [r / 255, g / 255, b / 255];
  const max = Math.max(R, G, B);
  const min = Math.min(R, G, B);
  const l = (max + min) / 2;
  const d = max - min;
  if (d === 0) return { h: 0, s: 0, l: l * 100 };
  const s = d / (1 - Math.abs(2 * l - 1));
  let h: number;
  if (max === R) h = ((G - B) / d) % 6;
  else if (max === G) h = (B - R) / d + 2;
  else h = (R - G) / d + 4;
  h *= 60;
  if (h < 0) h += 360;
  return { h, s: s * 100, l: l * 100 };
}

export function hslToRgb({ h, s, l }: Hsl): Rgb {
  const S = s / 100;
  const L = l / 100;
  const c = (1 - Math.abs(2 * L - 1)) * S;
  const hh = turn(h) / 60;
  const x = c * (1 - Math.abs((hh % 2) - 1));
  const [r, g, b] =
    hh < 1 ? [c, x, 0] : hh < 2 ? [x, c, 0] : hh < 3 ? [0, c, x] : hh < 4 ? [0, x, c] : hh < 5 ? [x, 0, c] : [c, 0, x];
  const m = L - c / 2;
  return { r: (r + m) * 255, g: (g + m) * 255, b: (b + m) * 255 };
}

/** Hue (0 to 360), and how much white and black is mixed in (0 to 100). */
export interface Hwb {
  h: number;
  w: number;
  b: number;
}

export function rgbToHwb(c: Rgb): Hwb {
  return { h: rgbToHsl(c).h, w: (Math.min(c.r, c.g, c.b) / 255) * 100, b: (1 - Math.max(c.r, c.g, c.b) / 255) * 100 };
}

/** More white and black than the whole is a grey. */
export function hwbToRgb({ h, w, b }: Hwb): Rgb {
  const most = Math.max(100, w + b);
  const [white, left] = [(w / most) * 255, (most - w - b) / most];
  const c = hslToRgb({ h, s: 100, l: 50 });
  return { r: c.r * left + white, g: c.g * left + white, b: c.b * left + white };
}

// --- The spaces past sRGB: each to linear sRGB, by way of XYZ but for Oklab --------

type Matrix = readonly [Three, Three, Three];

const times = (m: Matrix, [x, y, z]: Three): Three => [
  m[0][0] * x + m[0][1] * y + m[0][2] * z,
  m[1][0] * x + m[1][1] * y + m[1][2] * z,
  m[2][0] * x + m[2][1] * y + m[2][2] * z,
];
/** `f` for each channel, keeping the sign of what's out of range. */
const each = (v: Three, f: (n: number) => number): Three => {
  const one = (n: number) => Math.sign(n) * f(Math.abs(n));
  return [one(v[0]), one(v[1]), one(v[2])];
};

const toLinear = (v: number) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4);
const fromLinear = (v: number) => (v <= 0.0031308 ? v * 12.92 : 1.055 * v ** (1 / 2.4) - 0.055);
const linearOf = (c: Rgb): Three => each([c.r / 255, c.g / 255, c.b / 255], toLinear);
function ofLinear(v: Three): Rgb {
  const [r, g, b] = each(v, fromLinear);
  return { r: r * 255, g: g * 255, b: b * 255 };
}

// CSS Color 4's matrices (its sample code for colour conversions).
const XYZ_TO_SRGB: Matrix = [
  [12831 / 3959, -329 / 214, -1974 / 3959],
  [-851781 / 878810, 1648619 / 878810, 36519 / 878810],
  [705 / 12673, -2585 / 12673, 705 / 667],
];
const SRGB_TO_XYZ: Matrix = [
  [506752 / 1228815, 87881 / 245763, 12673 / 70218],
  [87098 / 409605, 175762 / 245763, 12673 / 175545],
  [7918 / 409605, 87881 / 737289, 1001167 / 1053270],
];
const D50_TO_D65: Matrix = [
  [0.955473421488075, -0.02309845494876471, 0.06325924320057072],
  [-0.0283697093338637, 1.0099953980813041, 0.021041441191917323],
  [0.012314014864481998, -0.020507649298898964, 1.330365926242124],
];
const D65_TO_D50: Matrix = [
  [1.0479297925449969, 0.022946870601609652, -0.05019226628920524],
  [0.02962780877005599, 0.9904344267538799, -0.017073799063418826],
  [-0.009243040646204504, 0.015055191490298152, 0.7518742814281371],
];
const P3_TO_XYZ: Matrix = [
  [608311 / 1250200, 189793 / 714400, 198249 / 1000160],
  [35783 / 156275, 247089 / 357200, 198249 / 2500400],
  [0, 32229 / 714400, 5220557 / 5000800],
];
const A98_TO_XYZ: Matrix = [
  [573536 / 994567, 263643 / 1420810, 187206 / 994567],
  [591459 / 1989134, 6239551 / 9945670, 374412 / 4972835],
  [53769 / 1989134, 351524 / 4972835, 4929758 / 4972835],
];
const PROPHOTO_TO_XYZ_D50: Matrix = [
  [0.7977666449006423, 0.13518129740053308, 0.0313477341283922],
  [0.2880748288194013, 0.711835234241873, 0.00008993693872564],
  [0, 0, 0.8251046025104602],
];
const REC2020_TO_XYZ: Matrix = [
  [63426534 / 99577255, 20160776 / 139408157, 47086771 / 278816314],
  [26158966 / 99577255, 472592308 / 697040785, 8267143 / 139408157],
  [0, 19567812 / 697040785, 295819943 / 278816314],
];

const fromXyz = (v: Three) => ofLinear(times(XYZ_TO_SRGB, v));

/** `color()`'s spaces, their components 0 to 1. */
const SPACES: Readonly<Record<string, (c: Three) => Rgb>> = {
  srgb: ([r, g, b]) => ({ r: r * 255, g: g * 255, b: b * 255 }),
  "srgb-linear": ofLinear,
  "display-p3": (c) => fromXyz(times(P3_TO_XYZ, each(c, toLinear))),
  "a98-rgb": (c) => fromXyz(times(A98_TO_XYZ, each(c, (v) => v ** (563 / 256)))),
  "prophoto-rgb": (c) =>
    fromXyz(times(D50_TO_D65, times(PROPHOTO_TO_XYZ_D50, each(c, (v) => (v <= 16 / 512 ? v / 16 : v ** 1.8))))),
  rec2020: (c) => {
    const [alpha, beta] = [1.09929682680944, 0.018053968510807];
    return fromXyz(times(REC2020_TO_XYZ, each(c, (v) => (v < beta * 4.5 ? v / 4.5 : ((v + alpha - 1) / alpha) ** (1 / 0.45)))));
  },
  xyz: fromXyz,
  "xyz-d65": fromXyz,
  "xyz-d50": (c) => fromXyz(times(D50_TO_D65, c)),
};

const KAPPA = 24389 / 27;
const EPSILON = 216 / 24389;
/** D50's white, for a y of 1. */
const WHITE: Three = [0.3457 / 0.3585, 1, (1 - 0.3457 - 0.3585) / 0.3585];

/** CIE Lab: lightness (0 to 100), and a and b (about -125 to 125). */
export function labToRgb([l, a, b]: Three): Rgb {
  const fy = (l + 16) / 116;
  const f = (v: number) => (v ** 3 > EPSILON ? v ** 3 : (116 * v - 16) / KAPPA);
  const y = l > KAPPA * EPSILON ? fy ** 3 : l / KAPPA;
  return fromXyz(times(D50_TO_D65, [f(fy + a / 500) * WHITE[0], y, f(fy - b / 200) * WHITE[2]]));
}

export function rgbToLab(c: Rgb): Three {
  const [x, y, z] = times(D65_TO_D50, times(SRGB_TO_XYZ, linearOf(c)));
  const f = (v: number) => (v > EPSILON ? Math.cbrt(v) : (KAPPA * v + 16) / 116);
  const [fx, fy, fz] = [f(x / WHITE[0]), f(y), f(z / WHITE[2])];
  return [116 * fy - 16, 500 * (fx - fy), 200 * (fy - fz)];
}

/** Oklab: lightness (0 to 1), and a and b (about -0.4 to 0.4), by Björn Ottosson's matrices. */
export function oklabToRgb([L, a, b]: Three): Rgb {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  return ofLinear([
    4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
    -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
    -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
  ]);
}

export function rgbToOklab(c: Rgb): Three {
  const [r, g, b] = linearOf(c);
  const l = Math.cbrt(0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b);
  const m = Math.cbrt(0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b);
  const s = Math.cbrt(0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

/** Lightness, chroma and hue (LCH, OKLCH) as lightness, a and b (Lab, Oklab). */
export function fromPolar([l, c, h]: Three): Three {
  const angle = (h * Math.PI) / 180;
  return [l, c * Math.cos(angle), c * Math.sin(angle)];
}

/** Lightness, a and b as lightness, chroma and hue. A chroma under `grey` is
 * rounding, not a colour: it's 0, and so is its hue. */
export function toPolar([l, a, b]: Three, grey: number): Three {
  const c = Math.hypot(a, b);
  return c < grey ? [l, 0, 0] : [l, c, turn((Math.atan2(b, a) * 180) / Math.PI)];
}
