// The tools, and how the marks they make look: Draw's shapes, and the blur.

import type { Picture } from "../../../sdk/src/picture.ts";
import { fitText, type Shape, TEXT_SIZE } from "../../../sdk/src/shapes.ts";
import { drawn, type Look, type Tool as ShapeTool } from "../../../sdk/src/shapetools.ts";
import { grain, type Mark } from "./edit.ts";

export type Tool = "select" | "crop" | "pencil" | "highlighter" | "line" | "arrow" | "rect" | "ellipse" | "text" | "blur";

/** How the next mark looks: what was last chosen. */
export interface Pen {
  readonly color: string;
  /** Which of `SIZES`. */
  readonly size: number;
  /** Whether rectangles and ellipses are filled in. */
  readonly filled: boolean;
}

export const COLORS = ["#e03131", "#f08c00", "#ffd43b", "#2f9e44", "#1971c2", "#7048e8", "#000000", "#ffffff"];
export const SIZES = [
  { name: "Small", line: 2.5, text: 16 },
  { name: "Medium", line: 5, text: 28 },
  { name: "Large", line: 10, text: 48 },
] as const;
export const FIRST_PEN: Pen = { color: COLORS[0]!, size: 1, filled: false };
/** How much wider than a line a highlighter's is, and how much shows through it. */
const HIGHLIGHT = { wide: 5, opacity: 0.4 };

const sizeOf = (pen: Pen) => SIZES[pen.size] ?? SIZES[1];

/** The mark that a drag from the first of `points` to the last makes. */
export function markFrom(tool: Tool, points: readonly (readonly [number, number])[], pen: Pen, constrain: boolean, zoom: number, p: Picture | null): Mark | null {
  if (tool === "select" || tool === "crop") return null;
  const k = grain(p);
  const size = sizeOf(pen);
  const look: Look = { fill: pen.filled ? pen.color : "none", stroke: pen.color, strokeWidth: size.line * k, dash: "solid", textColor: pen.color, textSize: Math.round(size.text * k) };
  const [from, to] = [points[0], points.at(-1)];
  if (!from || !to) return null;
  // Draw's tools make a shape of a click; here only words come from one.
  const still = Math.hypot(to[0] - from[0], to[1] - from[1]) * zoom < 4;
  if (still && tool !== "text" && tool !== "pencil" && tool !== "highlighter") return null;
  if (tool === "blur") {
    const box = drawn("rect", points, look, constrain, zoom);
    return box && { id: box.id, kind: "rect", x: box.x, y: box.y, w: box.w, h: box.h, blur: true };
  }
  const by: ShapeTool = tool === "highlighter" ? "pencil" : tool;
  const shape = drawn(by, points, look, constrain, zoom);
  if (!shape || tool !== "highlighter") return shape;
  return { ...shape, strokeWidth: size.line * k * HIGHLIGHT.wide, opacity: HIGHLIGHT.opacity };
}

const highlighted = (m: Mark) => m.kind === "path" && (m.opacity ?? 1) < 1;

/** `m` with what `next` says of a pen. */
export function restyled(m: Mark, next: Partial<Pen>, p: Picture | null): Mark {
  if (m.blur) return m;
  const k = grain(p);
  let out: Shape = m;
  if (next.color !== undefined) {
    const { color } = next;
    out = m.kind === "text" ? { ...out, textColor: color } : { ...out, stroke: color, ...(filled(m) ? { fill: color } : {}) };
  }
  if (next.size !== undefined) {
    const size = SIZES[next.size] ?? SIZES[1];
    out = m.kind === "text" ? fitText({ ...out, textSize: Math.round(size.text * k) }) : { ...out, strokeWidth: size.line * k * (highlighted(m) ? HIGHLIGHT.wide : 1) };
  }
  if (next.filled !== undefined && (m.kind === "rect" || m.kind === "ellipse")) out = { ...out, fill: next.filled ? (out.stroke ?? "none") : "none" };
  return out;
}

export const filled = (m: Mark): boolean => (m.kind === "rect" || m.kind === "ellipse") && !m.blur && m.fill !== undefined && m.fill !== "none";

/** The pen that would draw `m`. */
export function penOf(m: Mark, pen: Pen, p: Picture | null): Pen {
  if (m.blur) return pen;
  const k = grain(p);
  const near = (v: number, of: (s: (typeof SIZES)[number]) => number) => SIZES.reduce((best, s, i) => (Math.abs(of(s) - v) < Math.abs(of(SIZES[best]!) - v) ? i : best), 0);
  if (m.kind === "text") return { ...pen, color: m.textColor ?? pen.color, size: near((m.textSize ?? TEXT_SIZE) / k, (s) => s.text) };
  return { color: m.stroke ?? pen.color, size: near((m.strokeWidth ?? 1) / k / (highlighted(m) ? HIGHLIGHT.wide : 1), (s) => s.line), filled: filled(m) };
}
