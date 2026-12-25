// A small anti-aliased rasterizer and PNG encoder, with no dependencies, for
// drawing the card images (tools/draw-cards.ts). Shapes are inside-tests over a
// bounding box; each pixel samples 4 by 4 points, so edges are smooth, and the
// same drawing always gives the same bytes.

import { deflateSync } from "node:zlib";

export type Rgba = [number, number, number, number];

export interface Box {
  x0: number;
  y0: number;
  x1: number;
  y1: number;
}

/** A filled region: where it is, and whether a point is in it. */
export interface Shape {
  box: Box;
  inside(x: number, y: number): boolean;
}

export type Point = [number, number];

/** A colour from `#rrggbb` or `#rrggbbaa`. */
export function hex(c: string): Rgba {
  const n = (i: number) => parseInt(c.slice(i, i + 2), 16);
  return [n(1), n(3), n(5), c.length > 7 ? n(7) : 255];
}

export function circle(cx: number, cy: number, r: number): Shape {
  return {
    box: { x0: cx - r, y0: cy - r, x1: cx + r, y1: cy + r },
    inside: (x, y) => (x - cx) ** 2 + (y - cy) ** 2 <= r * r,
  };
}

export function ellipse(cx: number, cy: number, rx: number, ry: number): Shape {
  return {
    box: { x0: cx - rx, y0: cy - ry, x1: cx + rx, y1: cy + ry },
    inside: (x, y) => ((x - cx) / rx) ** 2 + ((y - cy) / ry) ** 2 <= 1,
  };
}

export function roundRect(x: number, y: number, w: number, h: number, r: number): Shape {
  return {
    box: { x0: x, y0: y, x1: x + w, y1: y + h },
    inside: (px, py) => {
      if (px < x || px > x + w || py < y || py > y + h) return false;
      const cx = Math.min(Math.max(px, x + r), x + w - r);
      const cy = Math.min(Math.max(py, y + r), y + h - r);
      return (px - cx) ** 2 + (py - cy) ** 2 <= r * r;
    },
  };
}

/** A polygon, filled by the even-odd rule. */
export function polygon(points: readonly Point[]): Shape {
  const xs = points.map((p) => p[0]);
  const ys = points.map((p) => p[1]);
  return {
    box: { x0: Math.min(...xs), y0: Math.min(...ys), x1: Math.max(...xs), y1: Math.max(...ys) },
    inside: (x, y) => {
      let inside = false;
      for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
        const [xi, yi] = points[i];
        const [xj, yj] = points[j];
        if (yi > y !== yj > y && x < ((xj - xi) * (y - yi)) / (yj - yi) + xi) inside = !inside;
      }
      return inside;
    },
  };
}

/** A line from `a` to `b`, `width` thick, with round ends. */
export function segment(a: Point, b: Point, width: number): Shape {
  const r = width / 2;
  const [ax, ay] = a;
  const dx = b[0] - ax;
  const dy = b[1] - ay;
  const len2 = dx * dx + dy * dy || 1;
  return {
    box: { x0: Math.min(ax, b[0]) - r, y0: Math.min(ay, b[1]) - r, x1: Math.max(ax, b[0]) + r, y1: Math.max(ay, b[1]) + r },
    inside: (x, y) => {
      const t = Math.min(1, Math.max(0, ((x - ax) * dx + (y - ay) * dy) / len2));
      return (x - ax - t * dx) ** 2 + (y - ay - t * dy) ** 2 <= r * r;
    },
  };
}

/** Any of `shapes`. */
export function union(shapes: readonly Shape[]): Shape {
  return {
    box: {
      x0: Math.min(...shapes.map((s) => s.box.x0)),
      y0: Math.min(...shapes.map((s) => s.box.y0)),
      x1: Math.max(...shapes.map((s) => s.box.x1)),
      y1: Math.max(...shapes.map((s) => s.box.y1)),
    },
    inside: (x, y) => shapes.some((s) => inBox(s.box, x, y) && s.inside(x, y)),
  };
}

/** `shape`, only where it's inside `within`. */
export function clip(shape: Shape, within: Shape): Shape {
  const a = shape.box;
  const b = within.box;
  return {
    box: { x0: Math.max(a.x0, b.x0), y0: Math.max(a.y0, b.y0), x1: Math.min(a.x1, b.x1), y1: Math.min(a.y1, b.y1) },
    inside: (x, y) => shape.inside(x, y) && within.inside(x, y),
  };
}

/** `shape` moved by a transform: `map` takes a point of the result to the
 * shape's own, and `box` is the result's bounds. */
function mapped(shape: Shape, box: Box, map: (x: number, y: number) => Point): Shape {
  return { box, inside: (x, y) => shape.inside(...map(x, y)) };
}

/** `shape` turned half a turn about (`cx`, `cy`). */
export function turned(shape: Shape, cx: number, cy: number): Shape {
  const b = shape.box;
  return mapped(shape, { x0: 2 * cx - b.x1, y0: 2 * cy - b.y1, x1: 2 * cx - b.x0, y1: 2 * cy - b.y0 }, (x, y) => [
    2 * cx - x,
    2 * cy - y,
  ]);
}

function inBox(b: Box, x: number, y: number): boolean {
  return x >= b.x0 && x <= b.x1 && y >= b.y0 && y <= b.y1;
}

/** Points along an elliptical arc, from angle `a0` to `a1` in degrees (0 to the
 * right, 90 down), for strokes. */
export function arc(cx: number, cy: number, rx: number, ry: number, a0: number, a1: number): Point[] {
  const steps = Math.max(8, Math.ceil(Math.abs(a1 - a0) / 8));
  const out: Point[] = [];
  for (let i = 0; i <= steps; i++) {
    const a = ((a0 + ((a1 - a0) * i) / steps) * Math.PI) / 180;
    out.push([cx + rx * Math.cos(a), cy + ry * Math.sin(a)]);
  }
  return out;
}

/** A polyline through `points`, `width` thick, as one shape. */
export function stroke(points: readonly Point[], width: number): Shape {
  const parts: Shape[] = [];
  for (let i = 1; i < points.length; i++) parts.push(segment(points[i - 1], points[i], width));
  return union(parts);
}

const SAMPLES = 4;

/** An RGBA picture to paint shapes on, starting transparent. Shapes are in units
 * of `zoom` pixels each, so one drawing can be made at any size. */
export class Canvas {
  /** Its size in pixels. */
  readonly width: number;
  readonly height: number;
  readonly pixels: Uint8Array;
  private readonly zoom: number;

  /** A picture `width` by `height` units. */
  constructor(width: number, height: number, zoom = 1) {
    this.width = Math.round(width * zoom);
    this.height = Math.round(height * zoom);
    this.zoom = zoom;
    this.pixels = new Uint8Array(this.width * this.height * 4);
  }

  /** Paint `shape` in `color`, over what's there. */
  fill(shape: Shape, color: Rgba): void {
    const b = shape.box;
    const z = this.zoom;
    const x0 = Math.max(0, Math.floor(b.x0 * z));
    const y0 = Math.max(0, Math.floor(b.y0 * z));
    const x1 = Math.min(this.width, Math.ceil(b.x1 * z));
    const y1 = Math.min(this.height, Math.ceil(b.y1 * z));
    for (let y = y0; y < y1; y++) {
      for (let x = x0; x < x1; x++) {
        const hits = this.hits(shape, x, y);
        if (hits > 0) this.blend(x, y, color, hits / (SAMPLES * SAMPLES));
      }
    }
  }

  /** How many of pixel (`x`, `y`)'s sample points are in `shape`. When its four
   * outermost ones agree the rest are taken to as well, which is most pixels and
   * most of the time: only an edge's pixels are sampled in full. */
  private hits(shape: Shape, x: number, y: number): number {
    const at = (sx: number, sy: number) => shape.inside((x + (sx + 0.5) / SAMPLES) / this.zoom, (y + (sy + 0.5) / SAMPLES) / this.zoom);
    const last = SAMPLES - 1;
    const first = at(0, 0);
    if (at(last, 0) === first && at(0, last) === first && at(last, last) === first) return first ? SAMPLES * SAMPLES : 0;
    let hits = 0;
    for (let sy = 0; sy < SAMPLES; sy++) {
      for (let sx = 0; sx < SAMPLES; sx++) if (at(sx, sy)) hits++;
    }
    return hits;
  }

  private blend(x: number, y: number, [r, g, b, a]: Rgba, coverage: number): void {
    const i = (y * this.width + x) * 4;
    const p = this.pixels;
    const src = (a / 255) * coverage;
    const dst = p[i + 3] / 255;
    const out = src + dst * (1 - src);
    if (out === 0) return;
    const mix = (s: number, d: number) => Math.round((s * src + d * dst * (1 - src)) / out);
    p[i] = mix(r, p[i]);
    p[i + 1] = mix(g, p[i + 1]);
    p[i + 2] = mix(b, p[i + 2]);
    p[i + 3] = Math.round(out * 255);
  }

  /** The picture as a PNG file. */
  png(): Uint8Array {
    const rows = new Uint8Array(this.height * (this.width * 4 + 1));
    for (let y = 0; y < this.height; y++) {
      // Filter 0 (none) for each row.
      rows.set(this.pixels.subarray(y * this.width * 4, (y + 1) * this.width * 4), y * (this.width * 4 + 1) + 1);
    }
    const header = new Uint8Array(13);
    const view = new DataView(header.buffer);
    view.setUint32(0, this.width);
    view.setUint32(4, this.height);
    header.set([8, 6, 0, 0, 0], 8); // 8 bits, RGBA, deflate, adaptive filters, no interlace
    return concat([
      new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
      chunk("IHDR", header),
      chunk("IDAT", deflateSync(rows, { level: 9 })),
      chunk("IEND", new Uint8Array()),
    ]);
  }
}

function chunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.length);
  const view = new DataView(out.buffer);
  view.setUint32(0, data.length);
  for (let i = 0; i < 4; i++) out[4 + i] = type.charCodeAt(i);
  out.set(data, 8);
  view.setUint32(8 + data.length, crc32(out.subarray(4, 8 + data.length)));
  return out;
}

const CRC_TABLE = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

export function crc32(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (const b of bytes) c = CRC_TABLE[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function concat(parts: Uint8Array[]): Uint8Array {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}
