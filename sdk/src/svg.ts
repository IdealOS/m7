// SVG files as canvas nodes: paths, labels, images and groups. The file is read
// here, in the app, so a bad one can't trouble the compositor. Every shape comes out
// as one path with its transforms worked in; what the scene can't show is named in
// `unsupported`, never dropped in silence.

import { hslToRgb } from "./color.ts";
import { storeBlob } from "./bus.ts";
import { NAMED_COLORS } from "./svg-colors.ts";
import { group, image, label, path, type GroupProps, type ImageProps, type LabelProps, type PathProps, type TextRun, type UiNode } from "./ui.ts";

/** Something in a file that isn't shown as the file says, and how many times. */
export interface Unsupported {
  what: string;
  count: number;
}

type Plain<T> = { [K in keyof T]?: T[K] extends infer V | undefined ? Exclude<V, (...a: never[]) => unknown> : never };

/** One thing in a drawing: plain data, which can be kept in a document. */
export type SvgNode =
  | { kind: "path"; props: Plain<PathProps> }
  | { kind: "label"; props: Plain<LabelProps> }
  | { kind: "image"; props: Plain<ImageProps> }
  | { kind: "group"; props: Plain<GroupProps>; children: SvgNode[] };

export interface SvgDrawing {
  /** What the file says it's called. */
  title: string;
  width: number;
  height: number;
  nodes: SvgNode[];
  /** What it couldn't do, most common first. */
  unsupported: Unsupported[];
}

/** The largest file it reads, in characters. */
export const MAX_SVG = 16 * 1024 * 1024;
/** Most elements drawn, each `use` counted again. */
const MAX_NODES = 20_000;
const MAX_DEPTH = 100;
/** Longest path data a node takes. */
const MAX_D = 256 * 1024;
/** Most colours a gradient has. */
const MAX_STOPS = 16;

/**
 * Read an SVG file as nodes for a canvas (`svg` draws them). Its embedded pictures
 * are stored in db (see `storeBlob`): keep the nodes in a document, naming each
 * picture's blob as `{"$blob": hash}` too, before showing them, or they stay
 * placeholders. Rejects a file that isn't SVG; anything it can't show is in
 * `unsupported`.
 */
export async function importSvg(text: string): Promise<SvgDrawing> {
  const pictures: { base64: string; props: Plain<ImageProps> }[] = [];
  const reader = new Reader((base64, props) => pictures.push({ base64, props }));
  const drawing = reader.read(text);
  const stored = new Map<string, string | null>();
  for (const { base64, props } of pictures) {
    let hash = stored.get(base64);
    if (hash === undefined) {
      hash = await storeBlob(base64).catch(() => null);
      stored.set(base64, hash);
    }
    if (hash === null) reader.miss("an embedded picture that couldn't be stored");
    else props.blob = hash;
  }
  const kept = (nodes: SvgNode[]): SvgNode[] =>
    nodes.flatMap((n): SvgNode[] => {
      if (n.kind === "image" && !n.props.blob) return [];
      return n.kind === "group" ? [{ ...n, children: kept(n.children) }] : [n];
    });
  return { ...drawing, nodes: kept(drawing.nodes), unsupported: reader.missed() };
}

/** `drawing` as one group, `props.w` wide if given (else its own size). */
export function svg(drawing: Pick<SvgDrawing, "width" | "height" | "nodes">, props: { x?: number; y?: number; w?: number; object?: string } = {}): UiNode {
  const build = (n: SvgNode): UiNode => {
    switch (n.kind) {
      case "path":
        return path(n.props as PathProps);
      case "label":
        return label(n.props as LabelProps);
      case "image":
        return image(n.props as ImageProps);
      case "group":
        return group(n.props as GroupProps, ...n.children.map(build));
    }
  };
  const { w, ...rest } = props;
  const nodes = drawing.nodes.map(build);
  const size = { w: drawing.width, h: drawing.height };
  if (w === undefined || w === drawing.width) return group({ x: 0, y: 0, ...rest, ...size }, ...nodes);
  const k = w / drawing.width;
  const inner = group({ x: 0, y: 0, ...size, scale: k, origin_x: 0, origin_y: 0 }, ...nodes);
  return group({ x: 0, y: 0, ...rest, w, h: drawing.height * k }, inner);
}

// --- XML ------------------------------------------------------------------------

interface Element {
  name: string;
  attrs: Record<string, string>;
  children: (Element | string)[];
}

const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', apos: "'" };

function unescape(s: string): string {
  return s.replace(/&(#x[0-9a-f]+|#\d+|\w+);/gi, (all, e: string) => {
    if (e[0] !== "#") return ENTITIES[e] ?? all;
    const code = /^#x/i.test(e) ? parseInt(e.slice(2), 16) : parseInt(e.slice(1), 10);
    return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "";
  });
}

/** The root element of `text`. No entities but XML's own, nothing fetched. */
function parseXml(text: string): Element {
  const top: Element = { name: "", attrs: {}, children: [] };
  const open = [top];
  let at = 0;
  const skipTo = (end: string) => {
    const i = text.indexOf(end, at);
    if (i < 0) throw new Error(`not an SVG file: no "${end}" after character ${at}`);
    at = i + end.length;
  };
  while (at < text.length) {
    const lt = text.indexOf("<", at);
    const words = text.slice(at, lt < 0 ? text.length : lt);
    if (words) open.at(-1)!.children.push(unescape(words));
    if (lt < 0) break;
    at = lt;
    if (text.startsWith("<!--", at)) skipTo("-->");
    else if (text.startsWith("<![CDATA[", at)) {
      const from = at + 9;
      skipTo("]]>");
      open.at(-1)!.children.push(text.slice(from, at - 3));
    } else if (text.startsWith("<?", at)) skipTo("?>");
    else if (text.startsWith("<!", at)) {
      // A DOCTYPE, maybe with declarations in brackets.
      const end = text.indexOf(">", at);
      const bracket = text.indexOf("[", at);
      if (bracket >= 0 && bracket < end) skipTo("]");
      skipTo(">");
    } else if (text[at + 1] === "/") {
      const from = at + 2;
      skipTo(">");
      const name = local(text.slice(from, at - 1).trim());
      if (open.length < 2 || open.at(-1)!.name !== name) throw new Error(`not an SVG file: </${name}> closes nothing`);
      open.pop();
    } else {
      const tag = /<([^\s/>]+)((?:\s+[^\s=/>]+\s*=\s*(?:"[^"]*"|'[^']*'))*)\s*(\/?)>/y;
      tag.lastIndex = at;
      const m = tag.exec(text);
      if (!m) throw new Error(`not an SVG file: a bad tag at character ${at}`);
      at = tag.lastIndex;
      const attrs: Record<string, string> = Object.create(null);
      for (const a of m[2]!.matchAll(/([^\s=]+)\s*=\s*(?:"([^"]*)"|'([^']*)')/g)) attrs[local(a[1]!)] ??= unescape(a[2] ?? a[3]!);
      const e: Element = { name: local(m[1]!), attrs, children: [] };
      open.at(-1)!.children.push(e);
      if (!m[3]) open.push(e);
      if (open.length > 1000) throw new Error("the SVG file's elements are too deep");
    }
  }
  const root = elements(top)[0];
  if (open.length > 1 || root?.name !== "svg") throw new Error("not an SVG file");
  return root;
}

/** `xlink:href` as `href`, `svg:g` as `g`. */
function local(name: string): string {
  return name.slice(name.indexOf(":") + 1);
}

function elements(e: Element): Element[] {
  return e.children.filter((c) => typeof c !== "string");
}

function words(e: Element): string {
  return e.children.map((c) => (typeof c === "string" ? c : words(c))).join("");
}

// --- Geometry -------------------------------------------------------------------

/** `x' = a x + c y + e`, `y' = b x + d y + f`. */
type Matrix = readonly [number, number, number, number, number, number];
type Point = [number, number];
const IDENTITY: Matrix = [1, 0, 0, 1, 0, 0];
const RAD = Math.PI / 180;

/** `inner`, then `outer`. */
function times(outer: Matrix, inner: Matrix): Matrix {
  const [a, b, c, d, e, f] = outer;
  const [g, h, i, j, k, l] = inner;
  return [a * g + c * h, b * g + d * h, a * i + c * j, b * i + d * j, a * k + c * l + e, b * k + d * l + f];
}

function map([a, b, c, d, e, f]: Matrix, [x, y]: Point): Point {
  return [a * x + c * y + e, b * x + d * y + f];
}

function inverse([a, b, c, d, e, f]: Matrix): Matrix | null {
  const det = a * d - b * c;
  if (!(Math.abs(det) > 1e-12)) return null;
  return [d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det];
}

const NUMBER = /[-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?/gi;

function numbers(s: string): number[] {
  return (s.match(NUMBER) ?? []).map(Number);
}

function parseTransform(s: string): Matrix {
  let m = IDENTITY;
  for (const [, name, args] of s.matchAll(/(\w+)\s*\(([^)]*)\)/g)) {
    const n = numbers(args!);
    const [p = 0, q, r, t = 0, u = 0, v = 0] = n;
    const turn = (deg: number): Matrix => [Math.cos(deg * RAD), Math.sin(deg * RAD), -Math.sin(deg * RAD), Math.cos(deg * RAD), 0, 0];
    let next = IDENTITY;
    if (name === "matrix" && n.length === 6) next = [p, q!, r!, t, u, v];
    else if (name === "translate") next = [1, 0, 0, 1, p, q ?? 0];
    else if (name === "scale") next = [p, 0, 0, q ?? p, 0, 0];
    else if (name === "rotate") next = times(times([1, 0, 0, 1, q ?? 0, r ?? 0], turn(p)), [1, 0, 0, 1, -(q ?? 0), -(r ?? 0)]);
    else if (name === "skewX") next = [1, 0, Math.tan(p * RAD), 1, 0, 0];
    else if (name === "skewY") next = [1, Math.tan(p * RAD), 0, 1, 0, 0];
    m = times(m, next);
  }
  return m;
}

type Seg = { to: "M" | "L"; p: Point } | { to: "C"; a: Point; b: Point; p: Point } | { to: "Z" };

interface Handle {
  kind: "C" | "Q";
  p: Point;
}

/** Path data as moves, lines and cubics, up to its first mistake, as SVG says. */
export function parsePath(d: string): Seg[] {
  const out: Seg[] = [];
  let at: Point = [0, 0];
  let start: Point = [0, 0];
  // The last curve's second handle, which a smooth one mirrors.
  let handle = null as Handle | null;
  const token = /\s*,?\s*(?:([a-zA-Z])|([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?))/y;
  const flag = /\s*,?\s*([01])/y;
  let i = 0;
  const number = (): number | null => {
    token.lastIndex = i;
    const m = token.exec(d);
    if (!m || m[2] === undefined) return null;
    i = token.lastIndex;
    return Number(m[2]);
  };
  const bit = (): number | null => {
    flag.lastIndex = i;
    const m = flag.exec(d);
    if (!m) return null;
    i = flag.lastIndex;
    return Number(m[1]);
  };
  const cubic = (a: Point, b: Point, p: Point) => {
    out.push({ to: "C", a, b, p });
    at = p;
  };
  const quad = (q: Point, p: Point) => {
    const near = (e: Point): Point => [e[0] + ((q[0] - e[0]) * 2) / 3, e[1] + ((q[1] - e[1]) * 2) / 3];
    cubic(near(at), near(p), p);
    handle = { kind: "Q", p: q };
  };
  while (i < d.length) {
    token.lastIndex = i;
    const m = token.exec(d);
    if (!m?.[1]) break;
    i = token.lastIndex;
    let c = m[1];
    if (out.length === 0 && c.toUpperCase() !== "M") break;
    for (let first = true; ; first = false) {
      const up = c.toUpperCase();
      const relative = c !== up;
      if (up === "Z") {
        out.push({ to: "Z" });
        at = start;
        handle = null;
        break;
      }
      const count = { M: 2, L: 2, H: 1, V: 1, C: 6, S: 4, Q: 4, T: 2, A: 7 }[up];
      if (count === undefined) return out;
      const mark = i;
      const n: number[] = [];
      while (n.length < count) {
        const v = up === "A" && (n.length === 3 || n.length === 4) ? bit() : number();
        if (v === null) break;
        n.push(v);
      }
      if (n.length < count) {
        i = mark;
        if (first || n.length > 0) return out;
        break;
      }
      const from = at;
      const p = (k: number): Point => (relative ? [from[0] + n[k]!, from[1] + n[k + 1]!] : [n[k]!, n[k + 1]!]);
      const mirror = (kind: "C" | "Q"): Point => (handle?.kind === kind ? [2 * from[0] - handle.p[0], 2 * from[1] - handle.p[1]] : from);
      const was = handle as Handle | null;
      if (up === "M") {
        // After a close, a move starts a new shape; its later pairs are lines.
        out.push({ to: "M", p: p(0) });
        at = start = p(0);
        c = relative ? "l" : "L";
      } else {
        if (out.at(-1)!.to === "Z") out.push({ to: "M", p: at });
        if (up === "L" || up === "H" || up === "V") {
          const x = up === "V" ? from[0] : relative ? from[0] + n[0]! : n[0]!;
          const v = n[up === "V" ? 0 : 1]!;
          at = [x, up === "H" ? from[1] : relative ? from[1] + v : v];
          out.push({ to: "L", p: at });
        } else if (up === "C") {
          cubic(p(0), p(2), p(4));
          handle = { kind: "C", p: p(2) };
        } else if (up === "S") {
          cubic(mirror("C"), p(0), p(2));
          handle = { kind: "C", p: p(0) };
        } else if (up === "Q") quad(p(0), p(2));
        else if (up === "T") quad(mirror("Q"), p(0));
        else for (const [a, b, e] of arc(from, n[0]!, n[1]!, n[2]!, n[3] === 1, n[4] === 1, p(5))) cubic(a, b, e);
      }
      if (handle === was) handle = null;
    }
  }
  return out;
}

/** An elliptical arc as cubics (SVG 2, appendix B.2). */
function arc(from: Point, rx: number, ry: number, tilt: number, large: boolean, sweep: boolean, to: Point): [Point, Point, Point][] {
  if (from[0] === to[0] && from[1] === to[1]) return [];
  rx = Math.abs(rx);
  ry = Math.abs(ry);
  if (rx === 0 || ry === 0) return [[from, to, to]];
  const [sin, cos] = [Math.sin(tilt * RAD), Math.cos(tilt * RAD)];
  const [hx, hy] = [(from[0] - to[0]) / 2, (from[1] - to[1]) / 2];
  const [x, y] = [cos * hx + sin * hy, -sin * hx + cos * hy];
  const grow = Math.sqrt((x / rx) ** 2 + (y / ry) ** 2);
  if (grow > 1) [rx, ry] = [rx * grow, ry * grow];
  const under = (x * ry) ** 2 + (y * rx) ** 2;
  const k = Math.sqrt(Math.max(0, (rx * ry) ** 2 - under) / under) * (large === sweep ? -1 : 1);
  const [cx, cy] = [(k * rx * y) / ry, (-k * ry * x) / rx];
  const a0 = Math.atan2((y - cy) / ry, (x - cx) / rx);
  let turn = Math.atan2((-y - cy) / ry, (-x - cx) / rx) - a0;
  if (sweep && turn < 0) turn += 2 * Math.PI;
  if (!sweep && turn > 0) turn -= 2 * Math.PI;
  const mid: Point = [(from[0] + to[0]) / 2, (from[1] + to[1]) / 2];
  const place = (px: number, py: number): Point => [cos * rx * px - sin * ry * py + cos * cx - sin * cy + mid[0], sin * rx * px + cos * ry * py + sin * cx + cos * cy + mid[1]];
  const parts = Math.max(1, Math.ceil(Math.abs(turn) / (Math.PI / 2) - 1e-9));
  const step = turn / parts;
  const h = (4 / 3) * Math.tan(step / 4);
  return Array.from({ length: parts }, (_, i) => {
    const [s, e] = [a0 + i * step, a0 + (i + 1) * step];
    const last = i === parts - 1;
    return [place(Math.cos(s) - h * Math.sin(s), Math.sin(s) + h * Math.cos(s)), place(Math.cos(e) + h * Math.sin(e), Math.sin(e) - h * Math.cos(e)), last ? to : place(Math.cos(e), Math.sin(e))];
  });
}

function mapPath(m: Matrix, segs: readonly Seg[]): Seg[] {
  return segs.map((s) => (s.to === "Z" ? s : s.to === "C" ? { to: "C", a: map(m, s.a), b: map(m, s.b), p: map(m, s.p) } : { to: s.to, p: map(m, s.p) }));
}

interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** The tight box round `segs`; null for none. */
export function pathBox(segs: readonly Seg[]): Box | null {
  const lo: Point = [Infinity, Infinity];
  const hi: Point = [-Infinity, -Infinity];
  let at: Point = [0, 0];
  const add = (k: 0 | 1, v: number) => {
    lo[k] = Math.min(lo[k], v);
    hi[k] = Math.max(hi[k], v);
  };
  for (const s of segs) {
    if (s.to === "Z") continue;
    for (const k of [0, 1] as const) {
      add(k, s.p[k]);
      if (s.to !== "C") continue;
      // Where the curve turns back.
      const [p, q, r, t] = [at[k], s.a[k], s.b[k], s.p[k]];
      const [a, b, c] = [-p + 3 * q - 3 * r + t, 2 * (p - 2 * q + r), q - p];
      const root = Math.sqrt(b * b - 4 * a * c);
      for (const u of Math.abs(a) < 1e-9 ? [-c / b] : [(-b + root) / (2 * a), (-b - root) / (2 * a)]) {
        if (u > 0 && u < 1) add(k, (1 - u) ** 3 * p + 3 * (1 - u) ** 2 * u * q + 3 * (1 - u) * u * u * r + u ** 3 * t);
      }
    }
    at = s.p;
  }
  return lo[0] <= hi[0] && [...lo, ...hi].every(Number.isFinite) ? { x: lo[0], y: lo[1], w: hi[0] - lo[0], h: hi[1] - lo[1] } : null;
}

function round(v: number): number {
  const r = Math.round(v * 1000) / 1000;
  return Object.is(r, -0) ? 0 : r;
}

function pathData(segs: readonly Seg[]): string {
  const p = (q: Point) => `${round(q[0])} ${round(q[1])}`;
  return segs.map((s) => (s.to === "Z" ? "Z" : s.to === "C" ? `C${p(s.a)} ${p(s.b)} ${p(s.p)}` : `${s.to}${p(s.p)}`)).join("");
}

// --- Colour ---------------------------------------------------------------------

/** Red, green and blue to 255, and alpha to 1. */
type Color = readonly [number, number, number, number];

function parseColor(s: string, current: Color): Color | null {
  const t = s.trim().toLowerCase();
  if (t === "currentcolor") return current;
  if (t === "transparent") return [0, 0, 0, 0];
  const name = Object.hasOwn(NAMED_COLORS, t) ? NAMED_COLORS[t] : undefined;
  const hex = name === undefined ? /^#([0-9a-f]+)$/.exec(t)?.[1] : name;
  if (hex !== undefined) {
    const long = hex.length < 5 ? [...hex].map((c) => c + c).join("") : hex;
    if (long.length !== 6 && long.length !== 8) return null;
    const at = (i: number) => parseInt(long.slice(i, i + 2), 16);
    return [at(0), at(2), at(4), long.length === 8 ? at(6) / 255 : 1];
  }
  const f = /^(rgb|hsl)a?\(([^)]*)\)$/.exec(t);
  if (!f) return null;
  const parts = f[2]!.split(/[\s,/]+/).filter(Boolean);
  const n = parts.map(parseFloat);
  if (n.length < 3 || n.length > 4 || n.some((v) => !Number.isFinite(v))) return null;
  const share = (i: number, whole: number) => (parts[i]!.endsWith("%") ? (n[i]! / 100) * whole : n[i]!);
  const alpha = n.length === 4 ? clamp(share(3, 1), 0, 1) : 1;
  if (f[1] === "rgb") return [clamp(share(0, 255), 0, 255), clamp(share(1, 255), 0, 255), clamp(share(2, 255), 0, 255), alpha];
  const { r, g, b } = hslToRgb({ h: ((n[0]! % 360) + 360) % 360, s: clamp(n[1]!, 0, 100), l: clamp(n[2]!, 0, 100) });
  return [r, g, b, alpha];
}

interface Stop {
  at: number;
  color: Color;
}

/** `stops` with more between those that change in colour and in alpha both: SVG
 * mixes the two apart, and CSS the colour times its alpha, so a fade to clear
 * yellow would lose its yellow. As many as there's room for. */
function straight(stops: readonly Stop[]): Stop[] {
  const mixed = (a: Color, b: Color) => a[3] !== b[3] && (a[0] !== b[0] || a[1] !== b[1] || a[2] !== b[2]);
  const pairs = stops.filter((s, i) => i > 0 && s.at > stops[i - 1]!.at && mixed(stops[i - 1]!.color, s.color)).length;
  // Leaving room for a repeat's first and last.
  const each = pairs === 0 ? 0 : clamp(Math.floor((MAX_STOPS - 2 - stops.length) / pairs), 0, 3);
  return stops.flatMap((s, i) => {
    const last = stops[i - 1];
    if (!last || s.at <= last.at || !mixed(last.color, s.color)) return [s];
    const between = Array.from({ length: each }, (_, k): Stop => {
      const t = (k + 1) / (each + 1);
      const mix = (n: 0 | 1 | 2 | 3) => last.color[n] + (s.color[n] - last.color[n]) * t;
      return { at: last.at + (s.at - last.at) * t, color: [mix(0), mix(1), mix(2), mix(3)] };
    });
    return [...between, s];
  });
}

function clamp(v: number, lo: number, hi: number): number {
  return Math.min(hi, Math.max(lo, v));
}

function hex([r, g, b, a]: Color, alpha = 1): string {
  const two = (v: number) => Math.round(clamp(v, 0, 255)).toString(16).padStart(2, "0");
  const at = clamp(a * alpha, 0, 1);
  return `#${two(r)}${two(g)}${two(b)}${at < 1 ? two(at * 255) : ""}`;
}

// --- Reading --------------------------------------------------------------------

/** Properties a child takes from its parent. */
const INHERITED = new Set([
  "clip-rule", "color", "fill", "fill-opacity", "fill-rule", "font-family", "font-size", "font-style", "font-weight", "letter-spacing", "marker-end", "marker-mid", "marker-start", "paint-order", "stroke", "stroke-dasharray", "stroke-dashoffset", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-opacity", "stroke-width", "text-anchor", "visibility", "writing-mode",
]);
const OWN = new Set(["clip-path", "display", "filter", "mask", "mix-blend-mode", "opacity", "stop-color", "stop-opacity", "text-decoration", "transform", "vector-effect", "dominant-baseline"]);

type Style = Readonly<Record<string, string>>;
/** What an element is drawn in: its style, and where. */
interface State {
  style: Style;
  matrix: Matrix;
  /** The nearest viewport's size, which percentages are of. */
  view: Point;
  depth: number;
  /** The `use`s it's in, so none draws itself. */
  uses: readonly Element[];
}

interface Rule {
  match: (e: Element) => boolean;
  weight: number;
  declared: Record<string, string>;
}

const SHAPES = new Set(["path", "rect", "circle", "ellipse", "line", "polyline", "polygon"]);
const BLENDS = new Set(["multiply", "screen", "overlay", "darken", "lighten"]);
/** Nothing to draw, or drawn only where something refers to them. */
const SILENT = new Set(["defs", "symbol", "clipPath", "mask", "linearGradient", "radialGradient", "marker", "pattern", "filter", "title", "desc", "metadata", "style", "namedview", "RDF"]);
const NAMES: Record<string, string> = { foreignObject: "embedded HTML", script: "a script", animate: "an animation", animateTransform: "an animation", animateMotion: "an animation", set: "an animation" };

class Reader {
  private count = 0;
  private readonly ids = new Map<string, Element>();
  private readonly rules: Rule[] = [];
  private readonly misses = new Map<string, number>();

  private readonly picture: (base64: string, props: Plain<ImageProps>) => void;

  constructor(picture: (base64: string, props: Plain<ImageProps>) => void) {
    this.picture = picture;
  }

  miss(what: string) {
    this.misses.set(what, (this.misses.get(what) ?? 0) + 1);
  }

  missed(): Unsupported[] {
    return [...this.misses].map(([what, count]) => ({ what, count })).sort((a, b) => b.count - a.count);
  }

  read(text: string): SvgDrawing {
    if (text.length > MAX_SVG) throw new Error("the SVG file is over 16 MB");
    const root = parseXml(text);
    let title = "";
    const index = (e: Element) => {
      if (e.attrs.id !== undefined && !this.ids.has(e.attrs.id)) this.ids.set(e.attrs.id, e);
      if (e.name === "style") this.sheet(words(e));
      if (e.name === "title" && !title) title = words(e).trim();
      elements(e).forEach(index);
    };
    index(root);
    const box = viewBox(root);
    const size = (k: "width" | "height", i: 2 | 3): number => {
      const given = root.attrs[k];
      const v = given && !given.trim().endsWith("%") ? length(given, 0, 16) : NaN;
      return v > 0 ? v : NaN;
    };
    let [width, height] = [size("width", 2), size("height", 3)];
    if (box) {
      if (Number.isNaN(width)) width = Number.isNaN(height) ? box[2] : (height * box[2]) / box[3];
      if (Number.isNaN(height)) height = (width * box[3]) / box[2];
    }
    if (Number.isNaN(width)) width = 300;
    if (Number.isNaN(height)) height = 150;
    const view: Point = box ? [box[2], box[3]] : [width, height];
    const state: State = { style: this.styled(root, {}), matrix: fit(root, box, [0, 0, width, height]), view, depth: 0, uses: [] };
    const nodes = this.effects(root, { ...state, matrix: IDENTITY }, [width, height], () => this.all(root, state, [width, height]));
    return { title, width: round(width), height: round(height), nodes, unsupported: this.missed() };
  }

  /** Rules by a tag, a class or an id: what drawing apps write. */
  private sheet(css: string) {
    for (const [, selectors, body] of css.replace(/\/\*[\s\S]*?\*\//g, "").matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      const declared = declarations(body!);
      for (const s of selectors!.split(",").map((t) => t.trim())) {
        const m = /^([\w-]+|\*)?(?:([.#])([\w-]+))?$/.exec(s);
        if (!s || !m || s.startsWith("@")) {
          this.miss("a style rule");
          continue;
        }
        const [, tag, mark, name] = m;
        const match = (e: Element) =>
          (!tag || tag === "*" || e.name === tag) && (!mark || (mark === "#" ? e.attrs.id === name : (e.attrs.class ?? "").split(/\s+/).includes(name!)));
        this.rules.push({ match, declared, weight: (mark === "#" ? 100 : mark ? 10 : 0) + (tag && tag !== "*" ? 1 : 0) });
      }
    }
    this.rules.sort((a, b) => a.weight - b.weight);
  }

  /** `e`'s style, in one of style `parent`. */
  private styled(e: Element, parent: Style): Style {
    const own: Record<string, string> = Object.create(null);
    for (const k in e.attrs) if (INHERITED.has(k) || OWN.has(k)) own[k] = e.attrs[k]!;
    for (const r of this.rules) if (r.match(e)) Object.assign(own, r.declared);
    if (e.attrs.style) Object.assign(own, declarations(e.attrs.style));
    const out: Record<string, string> = Object.create(null);
    for (const k in parent) if (INHERITED.has(k)) out[k] = parent[k]!;
    for (const k in own) {
      const v = own[k]!.replace(/\s*!important$/, "").trim();
      if (v === "inherit") {
        if (parent[k] !== undefined) out[k] = parent[k]!;
      } else out[k] = v;
    }
    // Sizes in ems are of the parent's.
    if (own["font-size"]) out["font-size"] = String(fontSize(out["font-size"]!, fontSize(parent["font-size"] ?? "16", 16)));
    return out;
  }

  private all(parent: Element, state: State, size: Point): SvgNode[] {
    return elements(parent).flatMap((e) => this.draw(e, state, size));
  }

  private draw(e: Element, parent: State, size: Point): SvgNode[] {
    if (SILENT.has(e.name)) return [];
    if (++this.count > MAX_NODES) throw new Error(`the SVG file has more than ${MAX_NODES} parts`);
    if (parent.depth > MAX_DEPTH) throw new Error("the SVG file's groups are too deep");
    const style = this.styled(e, parent.style);
    if (style.display === "none") return [];
    const matrix = times(parent.matrix, parseTransform(style.transform ?? ""));
    const state: State = { ...parent, style, matrix, depth: parent.depth + 1 };
    if (style.filter && style.filter !== "none") this.miss("a filter effect");
    const hidden = style.visibility === "hidden" || style.visibility === "collapse";
    if (SHAPES.has(e.name)) return hidden ? [] : this.shape(e, state, size);
    if (e.name === "text") return hidden ? [] : this.effects(e, state, size, () => this.text(e, state));
    if (e.name === "image") return hidden ? [] : this.effects(e, state, size, () => this.image(e, state));
    if (e.name === "g" || e.name === "a") return this.effects(e, state, size, () => this.all(e, state, size));
    if (e.name === "switch") return this.effects(e, state, size, () => elements(e).slice(0, 1).flatMap((c) => this.draw(c, state, size)));
    if (e.name === "svg") return this.effects(e, state, size, () => this.nested(e, e, state, size));
    if (e.name === "use") return this.effects(e, state, size, () => this.use(e, state, size));
    this.miss(NAMES[e.name] ?? `a <${e.name.slice(0, 40)}>`);
    return [];
  }

  /** An `svg` or `symbol` drawn where `at` says. */
  private nested(e: Element, at: Element, state: State, size: Point): SvgNode[] {
    const n = (k: string, i: 0 | 1, d: string) => length(at.attrs[k] ?? e.attrs[k] ?? d, state.view[i], 16);
    const box = viewBox(e);
    const [w, h] = [n("width", 0, "100%"), n("height", 1, "100%")];
    if (!(w > 0 && h > 0)) return [];
    const [x, y] = e.name === "svg" && at === e ? [n("x", 0, "0"), n("y", 1, "0")] : [0, 0];
    const matrix = times(state.matrix, fit(e, box, [x, y, w, h]));
    const nodes = this.all(e, { ...state, matrix, view: box ? [box[2], box[3]] : [w, h] }, size);
    if (nodes.length === 0) return nodes;
    const clip = mapPath(state.matrix, rectPath(x, y, w, h, 0, 0));
    return [{ kind: "group", props: { x: 0, y: 0, w: round(size[0]), h: round(size[1]), clip_path: pathData(clip) }, children: nodes }];
  }

  private use(e: Element, state: State, size: Point): SvgNode[] {
    const target = this.refer(e.attrs.href);
    if (!target) {
      this.miss("a <use> of another file, or of nothing");
      return [];
    }
    if (state.uses.includes(target)) return [];
    const n = (k: string, i: 0 | 1) => length(e.attrs[k] ?? "0", state.view[i], 16);
    const matrix = times(state.matrix, [1, 0, 0, 1, n("x", 0), n("y", 1)]);
    const inner: State = { ...state, matrix, uses: [...state.uses, target] };
    if (target.name !== "symbol") return this.draw(target, inner, size);
    const style = this.styled(target, state.style);
    return this.nested(target, e, { ...inner, style, depth: state.depth + 1 }, size);
  }

  private refer(href: string | undefined): Element | undefined {
    const id = /^(?:url\(\s*)?["']?#([^"')]+)/.exec(href?.trim() ?? "")?.[1];
    return id === undefined ? undefined : this.ids.get(id);
  }

  /** What `draw` makes, in a group if `e` fades, clips, masks or blends it. */
  private effects(e: Element, state: State, size: Point, draw: () => SvgNode[], opacity = true): SvgNode[] {
    const { style } = state;
    const props: Plain<GroupProps> = {};
    const faded = share(style.opacity, 1);
    if (opacity && faded < 1) props.opacity = round(faded);
    const blend = style["mix-blend-mode"];
    if (blend && blend !== "normal") {
      if (BLENDS.has(blend)) props.blend = blend as "multiply";
      else this.miss("a blend mode");
    }
    let nodes = draw();
    if (nodes.length === 0) return nodes;
    const refer = (k: "clip-path" | "mask", name: string): Element | undefined => {
      const v = style[k];
      if (!v || v === "none") return undefined;
      const found = this.refer(v);
      if (found?.name === name) return found;
      this.miss(k === "mask" ? "a mask" : "a clip path");
      return undefined;
    };
    /** In the space of `e`'s own box, if it's so given. */
    const units = (of: Element, key: string, usual: string): Matrix => {
      if ((of.attrs[key] ?? usual) !== "objectBoundingBox") return state.matrix;
      const local = inverse(state.matrix);
      const b = local && this.box(nodes, local);
      return b ? times(state.matrix, [b.w, 0, 0, b.h, b.x, b.y]) : state.matrix;
    };
    const clip = refer("clip-path", "clipPath");
    if (clip) {
      const matrix = times(units(clip, "clipPathUnits", "userSpaceOnUse"), parseTransform(clip.attrs.transform ?? ""));
      const { segs, evenOdd } = this.clip(clip, { ...state, matrix });
      props.clip_path = pathData(segs) || "M0 0Z";
      if (evenOdd) props.clip_rule = "evenodd";
    }
    const mask = refer("mask", "mask");
    if (mask && state.depth <= MAX_DEPTH) {
      const style = this.styled(mask, {});
      const inner: State = { ...state, style, matrix: units(mask, "maskContentUnits", "userSpaceOnUse"), depth: state.depth + 1, uses: [...state.uses, mask] };
      if (!state.uses.includes(mask)) {
        const children = this.all(mask, inner, size);
        props.mask = mask.attrs["mask-type"] === "alpha" || /mask-type:\s*alpha/.test(mask.attrs.style ?? "") ? "alpha" : "luminance";
        nodes = [{ kind: "group", props: { x: 0, y: 0, w: round(size[0]), h: round(size[1]) }, children }, ...nodes];
      }
    }
    if (Object.keys(props).length === 0) return nodes;
    return [{ kind: "group", props: { x: 0, y: 0, w: round(size[0]), h: round(size[1]), ...props }, children: nodes }];
  }

  /** The box round `nodes`' paths, mapped by `m`. */
  private box(nodes: readonly SvgNode[], m: Matrix): Box | null {
    const segs: Seg[] = [];
    const add = (n: SvgNode) => {
      if (n.kind === "group") return n.children.forEach(add);
      const { x = 0, y = 0, w = 0, h = 0 } = n.props as { x?: number; y?: number; w?: number; h?: number };
      const own = n.kind === "path" ? parsePath(n.props.d as string) : rectPath(0, 0, w, h, 0, 0);
      segs.push(...mapPath(times(m, [1, 0, 0, 1, x, y]), own));
    };
    nodes.forEach(add);
    return pathBox(segs);
  }

  /** A clip path's shapes as one. */
  private clip(e: Element, state: State): { segs: Seg[]; evenOdd: boolean } {
    const segs: Seg[] = [];
    let [evenOdd, rounds] = [false, 0];
    const add = (c: Element, at: State) => {
      const style = this.styled(c, at.style);
      if (style.display === "none" || at.depth > MAX_DEPTH) return;
      const matrix = times(at.matrix, parseTransform(style.transform ?? ""));
      const target = c.name === "use" ? this.refer(c.attrs.href) : undefined;
      if (target) {
        const n = (k: string) => length(c.attrs[k] ?? "0", 0, 16);
        add(target, { ...at, style, matrix: times(matrix, [1, 0, 0, 1, n("x"), n("y")]), depth: at.depth + 1 });
      } else if (SHAPES.has(c.name)) {
        segs.push(...mapPath(matrix, outline(c, at.view, style)));
        rounds++;
        evenOdd ||= style["clip-rule"] === "evenodd";
      } else if (!SILENT.has(c.name)) this.miss(`a clip path's <${c.name.slice(0, 40)}>`);
    };
    const style = this.styled(e, state.style);
    if (style["clip-path"] && style["clip-path"] !== "none") this.miss("a clip path's own clip path");
    for (const c of elements(e)) add(c, { ...state, style });
    // Several by the even-odd rule would cut each other out.
    if (evenOdd && rounds > 1) {
      this.miss("a clip path of several even-odd shapes");
      evenOdd = false;
    }
    return { segs, evenOdd };
  }

  private shape(e: Element, state: State, size: Point): SvgNode[] {
    const { style, matrix } = state;
    const local = outline(e, state.view, style);
    if (e.name === "path" && style["marker-end"] && style["marker-end"] !== "none") this.miss("a marker (arrowheads)");
    const box = pathBox(local);
    const mapped = mapPath(matrix, local);
    const placed = pathBox(mapped);
    if (!box || !placed) return [];
    const paints = {
      fill: e.name === "line" ? null : this.paint(style.fill ?? "black", share(style["fill-opacity"], 1), state, box, placed),
      stroke: this.paint(style.stroke ?? "none", share(style["stroke-opacity"], 1), state, box, placed),
    };
    const [a, b, c, d] = matrix;
    const k = Math.sqrt(Math.abs(a * d - b * c));
    const width = length(style["stroke-width"] ?? "1", Math.hypot(...state.view) / Math.SQRT2, 16) * (style["vector-effect"] === "non-scaling-stroke" ? 1 : k);
    if (!(width > 0)) paints.stroke = null;
    if (!paints.fill && !paints.stroke) return [];
    if (paints.stroke && Math.abs(Math.hypot(a, b) - Math.hypot(c, d)) + Math.abs(a * c + b * d) / (k || 1) > 0.01 * k) this.miss("a stroke stretched more one way");
    // Fading one paint is the same as fading the shape, and cheaper.
    const alone = !(paints.fill && paints.stroke);
    const fade = alone ? share(style.opacity, 1) : 1;
    const d_ = pathData(mapPath([1, 0, 0, 1, -placed.x, -placed.y], mapped));
    if (d_.length > MAX_D) {
      this.miss("a path too long for one shape");
      return [];
    }
    const props: Plain<PathProps> = { x: round(placed.x), y: round(placed.y), d: d_, fill: paints.fill?.(fade) ?? "none" };
    if (style["fill-rule"] === "evenodd" && paints.fill) props.fill_rule = "evenodd";
    if (paints.stroke) {
      props.stroke = paints.stroke(fade);
      props.stroke_width = round(width);
      const cap = style["stroke-linecap"];
      if (cap === "round" || cap === "square") props.stroke_cap = cap;
      const join = style["stroke-linejoin"];
      if (join === "round" || join === "bevel") props.stroke_join = join;
      const miter = parseFloat(style["stroke-miterlimit"] ?? "");
      if (miter >= 1) props.stroke_miter = miter;
      const dash = (style["stroke-dasharray"] ?? "none").split(/[\s,]+/).filter(Boolean).map((v) => length(v, state.view[0], 16) * k);
      if (dash.length > 0 && dash.every((v) => v >= 0) && dash.some((v) => v > 0)) {
        props.stroke_dash = dash.map(round);
        const offset = length(style["stroke-dashoffset"] ?? "0", state.view[0], 16) * k;
        if (offset) props.stroke_dash_offset = round(offset);
      }
      const order = style["paint-order"];
      if (order && order !== "normal" && /^(stroke|markers\s+stroke)/.test(order) && paints.fill) this.miss("a stroke drawn under its fill");
    }
    return this.effects(e, state, size, () => [{ kind: "path", props }], !alone);
  }

  /** A `fill` or `stroke`, as a function of how much it's faded; null for none.
   * `box` is the shape's in its own space, `placed` where it goes. */
  private paint(value: string, alpha: number, state: State, box: Box, placed: Box): ((fade: number) => string) | null {
    const current = parseColor(state.style.color ?? "black", [0, 0, 0, 1]) ?? ([0, 0, 0, 1] as const);
    if (value === "none") return null;
    const ref = /^url\([^)]*\)\s*(.*)$/s.exec(value);
    if (ref) {
      const e = this.refer(value);
      const g = e && this.gradient(e, state, box, placed, current);
      if (g !== undefined) return g && ((fade) => g(alpha * fade));
      this.miss(e?.name === "pattern" ? "a pattern fill" : "a fill that isn't there");
      if (!ref[1] || ref[1] === "none") return null;
    }
    const c = parseColor(ref ? ref[1]! : value, current);
    if (!c) {
      this.miss("a colour");
      return null;
    }
    return (fade) => hex(c, alpha * fade);
  }

  /** Gradient `e` as CSS writes it, laid out across `placed`; undefined if it isn't
   * one, null if it draws nothing. */
  private gradient(e: Element, state: State, box: Box, placed: Box, current: Color): ((alpha: number) => string) | null | undefined {
    if (e.name !== "linearGradient" && e.name !== "radialGradient") return undefined;
    // What it doesn't say, the ones it refers to may.
    const attrs: Record<string, string> = Object.create(null);
    let from: Element | undefined;
    const seen = new Set<Element>();
    for (let g: Element | undefined = e; g && !seen.has(g) && seen.size < 32; g = this.refer(g.attrs.href)) {
      seen.add(g);
      for (const k in g.attrs) attrs[k] ??= g.attrs[k]!;
      if (!from && elements(g).some((c) => c.name === "stop")) from = g;
    }
    let last = 0;
    let stops = (from ? elements(from) : [])
      .filter((s) => s.name === "stop")
      .map((s) => {
        const style = this.styled(s, {});
        const color = parseColor(style["stop-color"] ?? "black", current) ?? ([0, 0, 0, 1] as const);
        last = Math.max(last, share(s.attrs.offset, 0));
        return { at: last, color: [color[0], color[1], color[2], color[3] * share(style["stop-opacity"], 1)] as Color };
      });
    if (stops.length === 0) return null;
    if (stops.length === 1 || (box.w === 0 || box.h === 0) && attrs.gradientUnits !== "userSpaceOnUse") {
      const c = stops.at(-1)!.color;
      return (alpha) => hex(c, alpha);
    }
    if (stops.length > MAX_STOPS) {
      this.miss(`a gradient's colours past ${MAX_STOPS}`);
      const all = stops;
      stops = Array.from({ length: MAX_STOPS }, (_, i) => all[Math.round((i * (all.length - 1)) / (MAX_STOPS - 1))]!);
    }
    stops = straight(stops);
    const user = attrs.gradientUnits === "userSpaceOnUse";
    const own = parseTransform(attrs.gradientTransform ?? "");
    const matrix = times(times(state.matrix, user ? IDENTITY : [box.w, 0, 0, box.h, box.x, box.y]), own);
    const n = (k: string, d: string, i: 0 | 1 | 2) => length(attrs[k] ?? d, user ? (i === 2 ? Math.hypot(...state.view) / Math.SQRT2 : state.view[i]) : 1, 16);
    const spread = attrs.spreadMethod;
    if (spread === "reflect") {
      // There and back again is one round.
      const back = stops.map((s) => ({ ...s, at: 2 - s.at })).reverse();
      if (stops.length * 2 <= MAX_STOPS) stops = [...stops, ...back];
      else this.miss("a gradient that reflects");
    } else if (spread === "repeat") {
      if (stops[0]!.at > 0 && stops.length < MAX_STOPS) stops = [{ ...stops[0]!, at: 0 }, ...stops];
      if (stops.at(-1)!.at < 1 && stops.length < MAX_STOPS) stops = [...stops, { ...stops.at(-1)!, at: 1 }];
    }
    const repeating = spread === "reflect" || spread === "repeat" ? "repeating-" : "";
    if (repeating && spread === "reflect") {
      if (stops[0]!.at > 0 && stops.length + 2 <= MAX_STOPS) stops = [{ ...stops[0]!, at: 0 }, ...stops, { ...stops.at(-1)!, at: 2 }];
    }
    const list = (alpha: number, place: (at: number) => number) => stops.map((s) => `${hex(s.color, alpha)} ${round(place(s.at))}px`).join(", ");
    if (e.name === "linearGradient") {
      const [p, q] = [
        [n("x1", "0%", 0), n("y1", "0%", 1)],
        [n("x2", "100%", 0), n("y2", "0%", 1)],
      ] as [Point, Point];
      const back = inverse(matrix);
      const along = [q[0] - p[0], q[1] - p[1]];
      const span = along[0]! ** 2 + along[1]! ** 2;
      if (!back || span === 0) {
        const c = stops.at(-1)!.color;
        return (alpha) => hex(c, alpha);
      }
      // How fast the colours go, across and down the page: a transform that slants
      // the lines of one colour turns the way they go too.
      const gx = (along[0]! * back[0] + along[1]! * back[1]) / span;
      const gy = (along[0]! * back[2] + along[1]! * back[3]) / span;
      const speed = Math.hypot(gx, gy);
      const [dx, dy] = [gx / speed, gy / speed];
      const start = map(matrix, p);
      // CSS counts from where the line through the box's middle starts.
      const half = (Math.abs(placed.w * dx) + Math.abs(placed.h * dy)) / 2;
      const origin = (start[0] - placed.x - placed.w / 2) * dx + (start[1] - placed.y - placed.h / 2) * dy + half;
      const angle = round(Math.atan2(dx, -dy) / RAD);
      return (alpha) => `${repeating}linear-gradient(${angle}deg, ${list(alpha, (at) => origin + at / speed)})`;
    }
    const [cx, cy, r] = [n("cx", "50%", 0), n("cy", "50%", 1), n("r", "50%", 2)];
    if (attrs.fx !== undefined && Math.abs(n("fx", "50%", 0) - cx) > 1e-6 * r || attrs.fy !== undefined && Math.abs(n("fy", "50%", 1) - cy) > 1e-6 * r) this.miss("a radial gradient's off-centre focus");
    const [a, b, c, d] = matrix;
    // The circle as it's drawn: an ellipse, upright if its axes are the page's.
    const upright = Math.abs(a * b + c * d) <= 1e-6 * (a * a + b * b + c * c + d * d) || Math.abs(a * c + b * d) + Math.abs(Math.hypot(a, b) - Math.hypot(c, d)) < 1e-6;
    let [rx, ry] = [r * Math.hypot(a, c), r * Math.hypot(b, d)];
    if (!upright) {
      this.miss("a turned oval gradient");
      rx = ry = r * Math.sqrt(Math.abs(a * d - b * c));
    }
    if (!(rx > 0 && ry > 0)) {
      const c = stops.at(-1)!.color;
      return (alpha) => hex(c, alpha);
    }
    const middle = map(matrix, [cx, cy]);
    const at = `${round(rx)}px ${round(ry)}px at ${round(middle[0] - placed.x)}px ${round(middle[1] - placed.y)}px`;
    return (alpha) => `${repeating}radial-gradient(${at}, ${stops.map((s) => `${hex(s.color, alpha)} ${round(s.at * 100)}%`).join(", ")})`;
  }

  /** Text, a label for each place it starts, in rows of its own size. */
  private text(e: Element, state: State): SvgNode[] {
    interface Chunk {
      x: number;
      y: number;
      style: Style;
      runs: { text: string; style: Style }[];
    }
    const chunks: Chunk[] = [];
    const em = (s: Style) => fontSize(s["font-size"] ?? "16", 16);
    let pen: Point = [0, 0];
    const walk = (n: Element, style: Style, top: boolean) => {
      const at = (k: "x" | "y" | "dx" | "dy") => {
        const v = n.attrs[k]?.trim().split(/[\s,]+/) ?? [];
        if (v.length > 1) this.miss("letters placed one by one");
        return v[0] ? length(v[0], state.view[k.endsWith("x") ? 0 : 1], em(style)) : undefined;
      };
      if (n.attrs.rotate) this.miss("letters turned one by one");
      const [x, y, dx, dy] = [at("x"), at("y"), at("dx"), at("dy")];
      if (top || x !== undefined || y !== undefined || dy !== undefined) {
        pen = [(x ?? pen[0]) + (dx ?? 0), (y ?? pen[1]) + (dy ?? 0)];
        if (!top && x === undefined && chunks.at(-1)?.runs.length) this.miss("text raised or lowered in its line");
        chunks.push({ x: pen[0], y: pen[1], style, runs: [] });
      } else if (dx) this.miss("text moved along its line");
      for (const c of n.children) {
        if (typeof c === "string") {
          chunks.at(-1)!.runs.push({ text: c.replace(/\s+/g, " "), style });
        } else if (c.name === "tspan" || c.name === "a") {
          const inner = this.styled(c, style);
          if (inner.display !== "none") walk(c, inner, false);
        } else if (!SILENT.has(c.name)) this.miss(c.name === "textPath" ? "text along a path" : `a <${c.name.slice(0, 40)}> in text`);
      }
    };
    walk(e, state.style, true);
    if (state.style["letter-spacing"] && state.style["letter-spacing"] !== "normal") this.miss("letter spacing");
    if (state.style["writing-mode"]?.startsWith("v")) this.miss("text down the page");
    return chunks.flatMap((c) => {
      // Spaces at either end, and doubled across runs, don't show.
      let space = true;
      const runs = c.runs.map((r) => {
        const text = space ? r.text.replace(/^ /, "") : r.text;
        if (text) space = text.endsWith(" ");
        return { ...r, text };
      });
      for (let i = runs.length - 1; i >= 0 && space; i--) {
        runs[i]!.text = runs[i]!.text.replace(/ $/, "");
        if (runs[i]!.text) space = false;
      }
      const shown = runs.filter((r) => r.text);
      if (shown.length === 0) return [];
      return this.label(c, shown, state, em);
    });
  }

  private label(c: { x: number; y: number; style: Style }, runs: { text: string; style: Style }[], state: State, em: (s: Style) => number): SvgNode[] {
    const [m0, m1, m2, m3] = state.matrix;
    const across = Math.hypot(m0, m1);
    const det = m0 * m3 - m1 * m2;
    if (!(across > 0) || Math.abs(det) < 1e-12) return [];
    // Only bigger or smaller: worked into its size. Otherwise a group turns it.
    const plain = Math.abs(m1) + Math.abs(m2) + Math.abs(m0 - m3) < 1e-6 * across && m0 > 0;
    const k = plain ? across : 1;
    const flat: Box = { x: 0, y: 0, w: 1, h: 1 };
    const ink = (s: Style, key: "fill" | "stroke", usual: string): string | null => {
      const v = s[key] ?? usual;
      let shown = v;
      if (this.refer(v)) {
        this.miss("text filled with a gradient or pattern");
        const e = this.refer(v)!;
        const stop = elements(e).find((x) => x.name === "stop") ?? elements(this.refer(e.attrs.href) ?? e).find((x) => x.name === "stop");
        shown = (stop && this.styled(stop, {})["stop-color"]) ?? "black";
      }
      return this.paint(shown, share(s[`${key}-opacity`], 1), { ...state, style: s }, flat, flat)?.(1) ?? null;
    };
    const look = (s: Style): Omit<TextRun, "text"> => {
      const weight = s["font-weight"] ?? "normal";
      const heavy = weight === "bold" || weight === "bolder" ? 700 : parseInt(weight, 10) || 400;
      const font = family(s["font-family"] ?? "");
      const run: Omit<TextRun, "text"> = { size: round(em(s) * k), color: ink(s, "fill", "black") ?? "transparent" };
      if (heavy !== 400) run.weight = clamp(heavy, 100, 900);
      if (font) run.font = font;
      if (/^(italic|oblique)/.test(s["font-style"] ?? "")) run.italic = true;
      return run;
    };
    const size = Math.max(...runs.map((r) => em(r.style))) * k;
    const [px, py] = plain ? map(state.matrix, [c.x, c.y]) : [0, 0];
    // A row is 1.3 of the size, and the letters stand about this far down it.
    const top = py - size * ASCENT;
    const props: Plain<LabelProps> = { x: round(px), y: round(top), h: round(size * 1.3), runs: runs.map((r) => ({ text: r.text, ...look(r.style) })) };
    const anchor = c.style["text-anchor"];
    if (anchor === "middle" || anchor === "end") {
      // In a box wide enough for any letters.
      const w = size * 1.5 * Array.from(runs.map((r) => r.text).join("")).length;
      props.x = round(anchor === "middle" ? px - w / 2 : px - w);
      props.w = round(w);
      props.align = anchor === "middle" ? "center" : "right";
    }
    const stroke = ink(runs[0]!.style, "stroke", "none");
    if (stroke) {
      props.stroke = stroke;
      props.stroke_width = round(length(runs[0]!.style["stroke-width"] ?? "1", state.view[0], 16) * k);
    }
    if (runs.some((r) => (r.style["text-decoration"] ?? "none") !== "none") || (state.style["text-decoration"] ?? "none") !== "none") this.miss("underlined or struck text");
    const node: SvgNode = { kind: "label", props };
    if (plain) return [node];
    // Its start at the group's corner, which the turn and the scales are about.
    return [this.turned(times(state.matrix, [1, 0, 0, 1, c.x, c.y]), node)];
  }

  /** `node`, by matrix `m`, in a group turned, scaled and slanted to match. */
  private turned([a, b, c, d, e, f]: Matrix, node: SvgNode): SvgNode {
    const sx = Math.hypot(a, b);
    const sy = (a * d - b * c) / sx;
    const slant = Math.atan((a * c + b * d) / (sx * sx) * (sx / sy)) / RAD;
    const props: Plain<GroupProps> = { x: round(e), y: round(f), w: 1, h: 1, origin_x: 0, origin_y: 0, rotate: round(Math.atan2(b, a) / RAD), scale_x: sx, scale_y: sy };
    if (Math.abs(slant) > 1e-6) props.skew_x = slant;
    return { kind: "group", props, children: [node] };
  }

  private image(e: Element, state: State): SvgNode[] {
    const n = (k: string, i: 0 | 1) => length(e.attrs[k] ?? "0", state.view[i], 16);
    const [x, y, w, h] = [n("x", 0), n("y", 1), n("width", 0), n("height", 1)];
    const data = /^data:image\/(png|jpe?g|webp|gif);base64,([\s\S]*)$/i.exec(e.attrs.href?.trim() ?? "");
    if (!data) {
      this.miss(/^data:/i.test(e.attrs.href ?? "") ? "an embedded picture of another kind" : "a picture in another file");
      return [];
    }
    if (!(w > 0 && h > 0)) {
      this.miss("a picture with no size");
      return [];
    }
    const [a, b, c, d] = state.matrix;
    const upright = Math.abs(b) + Math.abs(c) < 1e-9 && a > 0 && d > 0;
    const at = upright ? map(state.matrix, [x, y]) : ([0, 0] as Point);
    const props: Plain<ImageProps> = { x: round(at[0]), y: round(at[1]), w: round(upright ? w * a : w), h: round(upright ? h * d : h) };
    const keep = e.attrs.preserveAspectRatio ?? "";
    if (!keep.startsWith("none")) {
      props.fit = keep.includes("slice") ? "cover" : "contain";
      if (keep && !/^xMidYMid/.test(keep)) this.miss("a picture kept to one side of its box");
    }
    this.picture(data[2]!.replace(/\s+/g, ""), props);
    const node: SvgNode = { kind: "image", props };
    return [upright ? node : this.turned(times(state.matrix, [1, 0, 0, 1, x, y]), node)];
  }
}

/** Where letters stand in a label's row, down from its top, in ems: the same for
 * the built-in fonts within a fiftieth. */
const ASCENT = 1.014;

/** A `font-family` list's first that a label has a word for. */
function family(list: string): string {
  const first = list.split(",")[0]!.trim().replace(/^["']|["']$/g, "");
  return /^(sans-serif|system-ui|inherit|initial)$/i.test(first) ? "" : first.toLowerCase() === "monospace" ? "monospace" : first.slice(0, 100);
}

function declarations(css: string): Record<string, string> {
  const out: Record<string, string> = Object.create(null);
  // Not split inside brackets, where a data URL has semicolons.
  for (const [, k, v] of css.matchAll(/([\w-]+)\s*:\s*((?:\([^)]*\)|[^;(])*)/g)) {
    const name = k!.toLowerCase();
    if (INHERITED.has(name) || OWN.has(name)) out[name] = v!.trim();
  }
  return out;
}

/** `0.5` or `50%`, within 0 to 1. */
function share(s: string | undefined, usual: number): number {
  const v = parseFloat(s ?? "");
  return Number.isFinite(v) ? clamp(s!.trim().endsWith("%") ? v / 100 : v, 0, 1) : usual;
}

const UNITS: Record<string, number> = { px: 1, pt: 4 / 3, pc: 16, in: 96, cm: 96 / 2.54, mm: 9.6 / 2.54, q: 2.4 / 2.54 };

/** A length in user units; percentages are of `whole`. */
function length(s: string, whole: number, em: number): number {
  const m = /^\s*([-+]?(?:\d+\.?\d*|\.\d+)(?:e[-+]?\d+)?)\s*(%|[a-z]*)/i.exec(s);
  if (!m) return NaN;
  const v = Number(m[1]);
  const unit = m[2]!.toLowerCase();
  if (unit === "%") return (v / 100) * whole;
  if (unit === "em" || unit === "rem") return v * em;
  if (unit === "ex") return (v * em) / 2;
  return v * (UNITS[unit] ?? 1);
}

const SIZES: Record<string, number> = { "xx-small": 9, "x-small": 10, small: 13, medium: 16, large: 18, "x-large": 24, "xx-large": 32 };

function fontSize(s: string, parent: number): number {
  const v = SIZES[s.trim()] ?? length(s, parent, parent);
  return v >= 0 ? v : parent;
}

function viewBox(e: Element): [number, number, number, number] | null {
  const n = numbers(e.attrs.viewBox ?? "");
  return n.length === 4 && n[2]! > 0 && n[3]! > 0 ? (n as [number, number, number, number]) : null;
}

/** What maps `box`, `e`'s view box, onto the viewport `to`, as its
 * `preserveAspectRatio` says. */
function fit(e: Element, box: [number, number, number, number] | null, [x, y, w, h]: readonly [number, number, number, number]): Matrix {
  if (!box) return [1, 0, 0, 1, x, y];
  const keep = e.attrs.preserveAspectRatio ?? "xMidYMid";
  let [kx, ky] = [w / box[2], h / box[3]];
  if (keep.startsWith("none")) return [kx, 0, 0, ky, x - box[0] * kx, y - box[1] * ky];
  kx = ky = keep.includes("slice") ? Math.max(kx, ky) : Math.min(kx, ky);
  const side = (min: string, max: string) => (keep.includes(min) ? 0 : keep.includes(max) ? 1 : 0.5);
  return [kx, 0, 0, ky, x + (w - box[2] * kx) * side("xMin", "xMax") - box[0] * kx, y + (h - box[3] * ky) * side("YMin", "YMax") - box[1] * ky];
}

function rectPath(x: number, y: number, w: number, h: number, rx: number, ry: number): Seg[] {
  if (!(rx > 0 && ry > 0)) {
    return [{ to: "M", p: [x, y] }, { to: "L", p: [x + w, y] }, { to: "L", p: [x + w, y + h] }, { to: "L", p: [x, y + h] }, { to: "Z" }];
  }
  const [a, b] = [Math.min(rx, w / 2), Math.min(ry, h / 2)];
  const corner = `A${a} ${b} 0 0 1 `;
  return parsePath(`M${x + a} ${y}H${x + w - a}${corner}${x + w} ${y + b}V${y + h - b}${corner}${x + w - a} ${y + h}H${x + a}${corner}${x} ${y + h - b}V${y + b}${corner}${x + a} ${y}Z`);
}

/** A shape element's outline, in its own space. */
function outline(e: Element, view: Point, style: Style): Seg[] {
  const em = fontSize(style["font-size"] ?? "16", 16);
  const n = (k: string, whole: number) => {
    const v = length(e.attrs[k] ?? "0", whole, em);
    return Number.isFinite(v) ? v : 0;
  };
  const [vw, vh] = view;
  const across = Math.hypot(vw, vh) / Math.SQRT2;
  switch (e.name) {
    case "path":
      return parsePath(e.attrs.d ?? "");
    case "rect": {
      const [w, h] = [n("width", vw), n("height", vh)];
      if (!(w > 0 && h > 0)) return [];
      const [rx, ry] = [e.attrs.rx, e.attrs.ry];
      return rectPath(n("x", vw), n("y", vh), w, h, rx === undefined ? n("ry", vh) : n("rx", vw), ry === undefined ? n("rx", vw) : n("ry", vh));
    }
    case "circle":
    case "ellipse": {
      const [cx, cy] = [n("cx", vw), n("cy", vh)];
      const [rx, ry] = e.name === "circle" ? [n("r", across), n("r", across)] : [n("rx", vw), n("ry", vh)];
      return rx > 0 && ry > 0 ? parsePath(`M${cx + rx} ${cy}A${rx} ${ry} 0 0 1 ${cx - rx} ${cy}A${rx} ${ry} 0 0 1 ${cx + rx} ${cy}Z`) : [];
    }
    case "line":
      return [{ to: "M", p: [n("x1", vw), n("y1", vh)] }, { to: "L", p: [n("x2", vw), n("y2", vh)] }];
    default: {
      const v = numbers(e.attrs.points ?? "");
      const out: Seg[] = [];
      for (let i = 0; i + 1 < v.length; i += 2) out.push({ to: i === 0 ? "M" : "L", p: [v[i]!, v[i + 1]!] });
      if (e.name === "polygon" && out.length > 0) out.push({ to: "Z" });
      return out;
    }
  }
}
