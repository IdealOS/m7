// The drawing tools Draw and Markup have: what a press, a drag and letting go on the canvas make, each as
// plain points in, a shape out.

import type { Box } from "./svg.ts";
import type { CanvasView } from "./ui.ts";
import { pencil, type Anchor, pen } from "./curve.ts";
import { fitText, LEAST, newId, pathShape, type Point, round, type Shape, TEXT_SIZE } from "./shapes.ts";

export type Tool = "select" | "hand" | "pen" | "pencil" | "line" | "arrow" | "rect" | "ellipse" | "text" | "note";

/** How the next shape looks: what was last chosen in the inspector. */
export interface Look {
  readonly fill: string;
  readonly stroke: string;
  readonly strokeWidth: number;
  readonly dash: "solid" | "dashed" | "dotted";
  readonly textColor: string;
  readonly textSize: number;
}

export const FIRST_LOOK: Look = { fill: "#a5d8ff", stroke: "#1e1e1e", strokeWidth: 3, dash: "solid", textColor: "#1e1e1e", textSize: TEXT_SIZE };
const NOTE = { fill: "#ffec99", w: 180, h: 180 };
/** What a click makes, without a drag. */
const CLICKED = { w: 160, h: 100 };

/** Where on the drawing a point of the canvas is. */
export function toDrawing(view: CanvasView, x: number, y: number): Point {
  return [view.x + x / view.zoom, view.y + y / view.zoom];
}

/** The view that shows `box` whole, in a canvas `w` by `h`, no bigger than life. */
export function fitView(box: { x: number; y: number; w: number; h: number } | null, w: number, h: number): CanvasView {
  if (!box || !(w > 0 && h > 0)) return { x: 0, y: 0, zoom: 1 };
  const edge = 48;
  const zoom = Math.max(0.1, Math.min(1, (w - edge * 2) / Math.max(1, box.w), (h - edge * 2) / Math.max(1, box.h)));
  return { x: round(box.x + box.w / 2 - w / 2 / zoom), y: round(box.y + box.h / 2 - h / 2 / zoom), zoom: round(zoom) };
}

/** `view` with its zoom made `zoom`, about the middle of a canvas `w` by `h`. */
export function zoomed(view: CanvasView, zoom: number, w: number, h: number): CanvasView {
  const to = Math.min(32, Math.max(0.1, zoom));
  const [cx, cy] = toDrawing(view, w / 2, h / 2);
  return { x: cx - w / 2 / to, y: cy - h / 2 / to, zoom: to };
}

/** `p`, on the nearest line of the grid if there's one. */
export function snapped(p: Point, grid: number): Point {
  return grid > 0 ? [Math.round(p[0] / grid) * grid, Math.round(p[1] / grid) * grid] : p;
}

/** The shape a drag from the first of `points` to the last makes, with `tool`;
 * `constrain` keeps to a square, a circle or steps of 15°. `zoom` says how fine a hand
 * could draw. Null if there's nothing to it yet. */
export function drawn(tool: Tool, points: readonly Point[], look: Look, constrain: boolean, zoom: number): Shape | null {
  const [from, to] = [points[0], points.at(-1)];
  if (!from || !to) return null;
  const line = { stroke: look.stroke, strokeWidth: look.strokeWidth, dash: look.dash, cap: "round", join: "round" } as const;
  let [dx, dy] = [to[0] - from[0], to[1] - from[1]];
  // A press that hardly moved was a click.
  const click = Math.hypot(dx, dy) * zoom < 4;
  switch (tool) {
    case "pencil":
      return pathShape(pencil(points, 1.5 / zoom), { ...line, fill: "none" });
    case "line":
    case "arrow": {
      if (click) return null;
      if (constrain) {
        const step = Math.PI / 12;
        const a = Math.round(Math.atan2(dy, dx) / step) * step;
        const l = Math.hypot(dx, dy);
        [dx, dy] = [l * Math.cos(a), l * Math.sin(a)];
      }
      const d = `M${round(from[0])} ${round(from[1])}L${round(from[0] + dx)} ${round(from[1] + dy)}`;
      return pathShape(d, { ...line, fill: "none", ...(tool === "arrow" ? { arrow: "end" } : {}) });
    }
    case "rect":
    case "ellipse":
    case "note": {
      if (constrain && !click) {
        const l = Math.max(Math.abs(dx), Math.abs(dy));
        [dx, dy] = [dx < 0 ? -l : l, dy < 0 ? -l : l];
      }
      const usual = tool === "note" ? NOTE : CLICKED;
      const [w, h] = click ? [usual.w, usual.h] : [Math.abs(dx), Math.abs(dy)];
      const [x, y] = click ? [from[0] - w / 2, from[1] - h / 2] : [Math.min(from[0], from[0] + dx), Math.min(from[1], from[1] + dy)];
      const box = { id: newId(), x: round(x), y: round(y), w: Math.max(LEAST, round(w)), h: Math.max(LEAST, round(h)) };
      const text = { text: "", textSize: look.textSize, textColor: look.textColor };
      if (tool === "note") return { ...box, ...text, kind: "rect", fill: NOTE.fill, stroke: "none", strokeWidth: look.strokeWidth, textColor: "#1e1e1e", radius: 4 };
      return { ...box, ...text, kind: tool, fill: look.fill, stroke: look.stroke, strokeWidth: look.strokeWidth, dash: look.dash };
    }
    case "text":
      return fitText({ id: newId(), kind: "text", x: round(from[0]), y: round(from[1] - (look.textSize * 1.3) / 2), w: 1, h: 1, text: "", textSize: look.textSize, textColor: look.textColor, align: "left", auto: true });
    default:
      return null;
  }
}

/** The pen's anchors as a shape. */
export function penned(anchors: readonly Anchor[], shut: boolean, look: Look): Shape | null {
  if (anchors.length < 2) return null;
  return pathShape(pen(anchors, shut), { fill: shut ? look.fill : "none", stroke: look.stroke, strokeWidth: look.strokeWidth, dash: look.dash, cap: "round", join: "round" });
}

/** The lines of a grid `step` apart over a canvas `w` by `h` that shows `view`, with
 * half as much again on every side so panning has some to show; wider apart zoomed out. */
export function gridLines(view: CanvasView, w: number, h: number, step: number): Box & { d: string } {
  let gap = step;
  while (gap * view.zoom < 10) gap *= 5;
  const [vw, vh] = [w / view.zoom, h / view.zoom];
  const x0 = Math.floor((view.x - vw / 2) / gap) * gap;
  const y0 = Math.floor((view.y - vh / 2) / gap) * gap;
  const [cols, lines] = [Math.ceil((vw * 2) / gap) + 1, Math.ceil((vh * 2) / gap) + 1];
  let d = "";
  for (let i = 0; i <= cols; i++) d += `M${round(i * gap)} 0V${round(lines * gap)}`;
  for (let i = 0; i <= lines; i++) d += `M0 ${round(i * gap)}H${round(cols * gap)}`;
  return { d, x: x0, y: y0, w: round(cols * gap), h: round(lines * gap) };
}
