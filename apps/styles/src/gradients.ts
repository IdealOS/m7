// A gradient as its editor shows and changes it: its angle and centre, and its
// stops along a bar. A stop without a place is put where the compositor puts
// it; once one is changed, all have places of their own, so the others stay.

import {
  type Color, degrees, type Gradient, type Length, printColor, type Stop, words,
} from "./values.ts";

/** What places along the bar are in, and the place at its end. */
export interface Span {
  unit: "%" | "px" | "deg";
  to: number;
}

/** A colour at one place, or (with no colour) a hint. */
export interface Handle {
  color: Color | null;
  /** Where the sheet says it is; null where it doesn't. */
  at: number | null;
  /** Where it comes to. */
  place: number;
}

export const MOST_STOPS = 16;

const REM = 16;
const round = (n: number) => Math.round(n * 10) / 10;

/** The bar for a gradient's stops, or null where they're in units that can't
 * be put on one: px and % together, or a `calc()`. */
export function spanOf(g: Gradient): Span | null {
  const all = g.stops.flatMap((s) => s.at);
  const units = new Set<Span["unit"]>();
  let most = 0;
  for (const l of all) {
    if (l.type !== "number") return null;
    if (l.unit === "") continue;
    const unit = l.unit === "%" ? "%" : l.unit === "px" || l.unit === "rem" ? "px" : "deg";
    units.add(unit);
    if (unit === "px") most = Math.max(most, l.unit === "rem" ? l.n * REM : l.n);
  }
  if (units.has("deg")) return { unit: "deg", to: 360 };
  if (units.size > 1) return null;
  // Some room past the last, to drag it out to.
  return units.has("px") ? { unit: "px", to: Math.max(10, Math.ceil(most * 1.25)) } : { unit: "%", to: 100 };
}

function placeOf(l: Length, span: Span): number {
  if (l.type !== "number" || l.unit === "") return 0;
  if (span.unit === "px") return l.unit === "rem" ? l.n * REM : l.n;
  if (l.unit === "%") return (l.n / 100) * span.to;
  return round(degrees(`${l.n}${l.unit}`) ?? 0);
}

/** The stops one by one (a colour at two places is two), each with its place. */
export function handles(g: Gradient, span: Span): Handle[] {
  const out: Handle[] = g.stops.flatMap((s): Handle[] => {
    const color = s.type === "color" ? s.color : null;
    const at = s.type === "color" ? s.at : [s.at];
    const places = at.length === 0 ? [null] : at.map((l) => placeOf(l, span));
    return places.map((p) => ({ color, at: p, place: p ?? NaN }));
  });
  if (out[0]?.at === null) out[0].place = 0;
  const last = out.at(-1);
  if (last?.at === null) last.place = span.to;
  // None is before the one ahead of it; those that don't say are spread evenly.
  let from = 0;
  for (let i = 1; i < out.length; i++) {
    if (Number.isNaN(out[i]!.place)) continue;
    out[i]!.place = Math.max(out[i]!.place, out[from]!.place);
    const [a, b] = [out[from]!.place, out[i]!.place];
    for (let j = from + 1; j < i; j++) out[j]!.place = a + ((b - a) * (j - from)) / (i - from);
    from = i;
  }
  return out;
}

/** `g` with these stops, each at its place. Neighbours of one colour are
 * written as one at two places, and the ends don't say where they are. */
export function withHandles(g: Gradient, hs: readonly Handle[], span: Span): Gradient {
  const length = (n: number): Length => ({ type: "number", n: round(n), unit: round(n) === 0 && span.unit !== "%" ? "" : span.unit });
  const stops: Stop[] = [];
  hs.forEach((h, i) => {
    if (!h.color) return stops.push({ type: "hint", at: length(h.place) });
    const before = stops.at(-1);
    // (How long a line in px is isn't known here, so nor is a place at its end.)
    const free = span.unit === "px" && h.at === null && i === hs.length - 1;
    if (!free && before?.type === "color" && before.at.length === 1 && printColor(before.color) === printColor(h.color)) {
      return before.at.push(length(h.place));
    }
    return stops.push({ type: "color", color: h.color, at: free ? [] : [length(h.place)] });
  });
  const [first, last] = [stops[0], stops.at(-1)];
  if (first?.type === "color" && first.at.length === 1 && hs[0]!.place === 0) first.at = [];
  if (span.unit !== "px" && last?.type === "color" && last.at.length === 1 && hs.at(-1)!.place === span.to) last.at = [];
  return { ...g, stops };
}

/** Stop `i` at `to`, or as near as the stops either side of it let it. */
export function moveHandle(hs: readonly Handle[], i: number, to: number): Handle[] {
  const [lo, hi] = [hs[i - 1]?.place ?? -Infinity, hs[i + 1]?.place ?? Infinity];
  const place = round(Math.min(hi, Math.max(lo, to)));
  return hs.map((h, j) => (j === i ? { ...h, at: place, place } : h));
}

/** A stop of `color` added at `place`, and which it is. */
export function addHandle(hs: readonly Handle[], place: number, color: Color): { handles: Handle[]; index: number } {
  const index = hs.filter((h) => h.place <= place).length;
  const at = round(place);
  return { handles: [...hs.slice(0, index), { color, at, place: at }, ...hs.slice(index)], index };
}

/** Without stop `i`, nor a hint that's left with no colour beside it; null if
 * there would be fewer than two colours. */
export function removeHandle(hs: readonly Handle[], i: number): Handle[] | null {
  const rest = hs.filter((_, j) => j !== i);
  const out = rest.filter((h, j) => h.color || (rest[j - 1]?.color && rest[j + 1]?.color));
  return out.filter((h) => h.color).length < 2 ? null : out;
}

/** The stops the other way round, between the same ends. */
export function flipped(hs: readonly Handle[]): Handle[] {
  const ends = hs[0]!.place + hs.at(-1)!.place;
  return hs.map((h) => ({ ...h, at: ends - h.place, place: ends - h.place })).reverse();
}

/** The stop to take hold of at `place`, within `reach`: the nearest, and of
 * those in one place, one that can move the way it's pressed. */
export function handleAt(hs: readonly Handle[], place: number, reach: number): number | null {
  let best: number | null = null;
  hs.forEach((h, i) => {
    const d = Math.abs(h.place - place);
    if (d > reach) return;
    const than = best === null ? Infinity : Math.abs(hs[best]!.place - place);
    if (d < than || (d === than && place >= h.place)) best = i;
  });
  return best;
}

// Blending, as the compositor does it.

export type Rgba = readonly [number, number, number, number];

const linear = (c: number) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
const gamma = (c: number) => (c <= 0.0031308 ? c * 12.92 : 1.055 * c ** (1 / 2.4) - 0.055);

function toOklab([r, g, b]: Rgba): [number, number, number] {
  const [lr, lg, lb] = [linear(r / 255), linear(g / 255), linear(b / 255)];
  const l = Math.cbrt(0.4122214708 * lr + 0.5363325363 * lg + 0.0514459929 * lb);
  const m = Math.cbrt(0.2119034982 * lr + 0.6806995451 * lg + 0.1073969566 * lb);
  const s = Math.cbrt(0.0883024619 * lr + 0.2817188376 * lg + 0.6299787005 * lb);
  return [
    0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
    1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s,
    0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s,
  ];
}

function fromOklab([L, a, b]: readonly [number, number, number]): [number, number, number] {
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3;
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3;
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3;
  const byte = (c: number) => Math.min(255, Math.max(0, gamma(Math.max(0, c)) * 255));
  return [
    byte(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
    byte(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
    byte(-0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s),
  ];
}

/** The colour `t` (0 to 1) of the way from `a` to `b` in a colour space. */
export function blend(a: Rgba, b: Rgba, t: number, space: string): Rgba {
  const alpha = a[3] + (b[3] - a[3]) * t;
  if (alpha === 0) return [0, 0, 0, 0];
  /** Mixed as if each were laid on by its alpha, so a clear one adds no colour. */
  const mix = (x: number, y: number) => (x * a[3] * (1 - t) + y * b[3] * t) / alpha;
  const whole = (rgb: readonly number[]): Rgba => [Math.round(rgb[0]!), Math.round(rgb[1]!), Math.round(rgb[2]!), Math.round(alpha)];
  if (space !== "oklab" && space !== "oklch") return whole([mix(a[0], b[0]), mix(a[1], b[1]), mix(a[2], b[2])]);
  const [p, q] = [toOklab(a), toOklab(b)];
  if (space === "oklab") return whole(fromOklab([mix(p[0], q[0]), mix(p[1], q[1]), mix(p[2], q[2])]));
  const [cp, cq] = [Math.hypot(p[1], p[2]), Math.hypot(q[1], q[2])];
  // A grey has no hue of its own: it takes the other's. The shorter way round.
  const GREY = 2e-4;
  let hp = Math.atan2(p[2], p[1]);
  let hq = Math.atan2(q[2], q[1]);
  if (cp < GREY) hp = hq;
  if (cq < GREY) hq = hp;
  const turn = Math.PI * 2;
  const by = ((((hq - hp + Math.PI) % turn) + turn) % turn) - Math.PI;
  const [c, h] = [mix(cp, cq), hp + by * t];
  return whole(fromOklab([mix(p[0], q[0]), c * Math.cos(h), c * Math.sin(h)]));
}

/** A stretch of the bar, in places, and the colours evenly along it. */
export interface Stretch {
  from: number;
  to: number;
  colors: Rgba[];
}

/** How many colours stand for a blend that isn't straight: as many as a rect's gradient takes. */
const STEPS = 8;

/** The bar's colours from 0 to its end. Past the last stop of one that
 * repeats, there's nothing: it starts again there. */
export function stretches(g: Gradient, hs: readonly Handle[], span: Span, rgba: (c: Color) => Rgba): Stretch[] {
  const out: Stretch[] = [];
  const colors = hs.flatMap((h, i) => (h.color ? [{ place: h.place, rgba: rgba(h.color), hint: hs[i + 1]?.color === null ? hs[i + 1]!.place : null }] : []));
  const [first, last] = [colors[0], colors.at(-1)];
  if (!first || !last) return [];
  if (first.place > 0 && !g.repeating) out.push({ from: 0, to: first.place, colors: [first.rgba, first.rgba] });
  for (let i = 0; i + 1 < colors.length; i++) {
    const [a, b] = [colors[i]!, colors[i + 1]!];
    const wide = b.place - a.place;
    if (wide <= 0) continue;
    const half = a.hint === null ? 0.5 : (a.hint - a.place) / wide;
    const bend = (t: number) => (half <= 0 ? 1 : half >= 1 ? 0 : t ** (Math.log(0.5) / Math.log(half)));
    const straight = half === 0.5 && g.space !== "oklab" && g.space !== "oklch";
    const n = straight ? 2 : STEPS;
    const along = (k: number) => (k === 0 ? 0 : k === n - 1 ? 1 : bend(k / (n - 1)));
    out.push({ from: a.place, to: b.place, colors: Array.from({ length: n }, (_, k) => blend(a.rgba, b.rgba, along(k), g.space)) });
  }
  if (last.place < span.to && !g.repeating) out.push({ from: last.place, to: span.to, colors: [last.rgba, last.rgba] });
  return out;
}

/** The colour at `place` along the bar. */
export function colorAt(all: readonly Stretch[], place: number, space: string): Rgba {
  const s = all.find((x) => place >= x.from && place <= x.to) ?? (place < (all[0]?.from ?? 0) ? all[0] : all.at(-1));
  if (!s) return [128, 128, 128, 255];
  const t = Math.min(1, Math.max(0, (place - s.from) / (s.to - s.from))) * (s.colors.length - 1);
  const i = Math.min(s.colors.length - 2, Math.floor(t));
  return blend(s.colors[i]!, s.colors[i + 1]!, t - i, space);
}

// Its first argument.

const SIDE_ANGLES: Record<string, number> = {
  top: 0, "top right": 45, right: 90, "bottom right": 135, bottom: 180, "bottom left": 225, left: 270, "top left": 315,
};

/** The way a linear gradient goes, or where a conic one starts, in degrees from
 * straight up. (`to` a corner depends on the box: this is a square's.) */
export function angleOf(g: Gradient): number | null {
  const ws = words(g.shape.toLowerCase());
  if (g.kind === "radial") return null;
  if (g.kind === "conic") return ws[0] === "from" ? degrees(ws[1]!) ?? 0 : 0;
  if (ws.length === 0) return 180;
  if (ws[0] !== "to") return degrees(ws[0]!) ?? 0;
  const to = ws.slice(1).sort((a) => (a === "top" || a === "bottom" ? -1 : 1));
  return SIDE_ANGLES[to.join(" ")] ?? 180;
}

/** An angle from 0 up to 360. */
export const turned = (deg: number) => ((round(deg) % 360) + 360) % 360;

export function withAngle(g: Gradient, deg: number): Gradient {
  const angle = `${turned(deg)}deg`;
  if (g.kind === "linear") return { ...g, shape: angle };
  const { at } = parts(g);
  return { ...g, shape: [turned(deg) === 0 ? "" : `from ${angle}`, at].filter(Boolean).join(" ") };
}

/** What's before `at`, and that with where it is. */
function parts(g: Gradient): { before: string; at: string } {
  const ws = words(g.shape);
  const i = ws.findIndex((w) => w.toLowerCase() === "at");
  return i < 0 ? { before: ws.join(" "), at: "" } : { before: ws.slice(0, i).join(" "), at: ws.slice(i).join(" ") };
}

const KEYWORDS: Record<string, number> = { left: 0, top: 0, center: 50, right: 100, bottom: 100 };

/** Where a radial or conic one's middle is, in percent across and down; null if
 * it has none, or it isn't in percent. */
export function centreOf(g: Gradient): [number, number] | null {
  if (g.kind === "linear") return null;
  const where = words(parts(g).at.toLowerCase()).slice(1);
  if (where.length === 0) return [50, 50];
  const percent = (w: string) => KEYWORDS[w] ?? (/^[+-]?[\d.]+%$/.test(w) ? Number(w.slice(0, -1)) : null);
  const down = (w: string) => w === "top" || w === "bottom";
  const across = (w: string) => w === "left" || w === "right";
  if (where.length > 2) return null;
  let [x, y = "center"] = where as [string, string?];
  if (down(x) || across(y)) [x, y] = [y, x];
  const [px, py] = [percent(x), percent(y)];
  return px === null || py === null ? null : [px, py];
}

export function withCentre(g: Gradient, x: number, y: number): Gradient {
  const at = x === 50 && y === 50 ? "" : `at ${round(x)}% ${round(y)}%`;
  return { ...g, shape: [parts(g).before, at].filter(Boolean).join(" ") };
}

/** Whether a radial one's rings are circles. (As in CSS, one length says so.) */
export function isCircle(g: Gradient): boolean {
  const ws = words(parts(g).before.toLowerCase());
  return ws.includes("circle") || (!ws.includes("ellipse") && ws.filter((w) => !/^[a-z-]+$/.test(w)).length === 1);
}

/** Its rings as circles or ellipses. A size in px goes, as it's the other's. */
export function withCircle(g: Gradient, circle: boolean): Gradient {
  const { before, at } = parts(g);
  const extent = words(before).filter((w) => /^(closest|farthest)-/i.test(w));
  return { ...g, shape: [circle ? "circle" : "", ...extent, at].filter(Boolean).join(" ") };
}

/** Another kind of gradient through the same colours. */
export function withKind(g: Gradient, kind: Gradient["kind"]): Gradient {
  if (kind === g.kind) return g;
  const at = kind === "linear" ? "" : parts(g).at;
  const to: Gradient = { ...g, kind, shape: at };
  const span = spanOf(g);
  // Round a turn there are no px, nor degrees along a line.
  if (!span || span.unit === "%" || (kind !== "conic" && span.unit === "px")) return span ? to : { ...to, stops: evenly(g) };
  const hs = handles(g, span);
  const end = span.unit === "px" ? Math.max(1, hs.at(-1)!.place) : span.to;
  const part = (n: number) => (n / end) * 100;
  return withHandles(to, hs.map((h) => ({ ...h, at: part(h.place), place: part(h.place) })), { unit: "%", to: 100 });
}

/** The colours alone, for places another kind can't have. */
const evenly = (g: Gradient): Stop[] => g.stops.flatMap((s) => (s.type === "color" ? [{ ...s, at: [] }] : []));

/** A name for it, for its row. */
export function nameOf(g: Gradient): string {
  const angle = angleOf(g);
  const kind = g.kind[0]!.toUpperCase() + g.kind.slice(1);
  return [g.repeating ? `Repeating ${g.kind}` : kind, angle === null ? "" : `${angle}°`].filter(Boolean).join(" ");
}
