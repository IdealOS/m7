// What a drawing tool does as the pointer goes: the shape so far, and the pen's points.

import { batch, memo, signal, untrack, type CanvasView, type TrackEvent } from "moxonkit";
import type { Box } from "../../../sdk/src/svg.ts";
import type { Anchor } from "../../../sdk/src/curve.ts";
import { newId, type Point, type Shape } from "./shapes.ts";
import { drawn, FIRST_LOOK, type Look, penned, snapped, type Tool, toDrawing } from "../../../sdk/src/shapetools.ts";

/** How near the pen's first point closes its path, in screen px. */
const NEAR = 10;
/** The look chosen last is the next drawing's too. */
export const [look, setLook] = signal<Look>(FIRST_LOOK);

export interface Drawing {
  /** What's drawn so far: a shape being dragged, or the pen's line. */
  draft: () => Shape | null;
  /** A square on each point the pen has set. */
  dots: () => Box & { d: string };
  /** Whether the pen is part way through a line. */
  penning: () => boolean;
  /** Make the pen's line a shape as it is, closed if `shut`. */
  finishPen: (shut: boolean) => void;
  /** Leave what's being dragged. */
  drop: () => void;
  onTrack: (e: TrackEvent) => void;
}

export function drawing(o: {
  tool: () => Tool;
  view: () => CanvasView;
  /** What points snap to, or 0. */
  grid: () => number;
  /** A shape is finished. */
  onDrawn: (shape: Shape, by: Tool) => void;
}): Drawing {
  const [draft, setDraft] = signal<Shape | null>(null);
  const [anchors, setAnchors] = signal<readonly Anchor[]>([]);
  let drag: Point[] = [];
  let draftId = "";
  const finishPen = (shut: boolean) => {
    const made = penned(untrack(anchors), shut, untrack(look));
    setAnchors([]);
    if (made) o.onDrawn(made, "pen");
  };
  const onTrack = (e: TrackEvent) => {
    const t = untrack(o.tool);
    if (t === "select" || t === "hand") return;
    const { zoom } = untrack(o.view);
    const at = toDrawing(untrack(o.view), e.x, e.y);
    const p = snapped(at, t === "pencil" ? 0 : untrack(o.grid));
    if (t === "pen") return penTo(e.phase, p, zoom);
    if (e.phase === "cancel") {
      drag = [];
      return setDraft(null);
    }
    if (e.phase === "start") {
      drag = [p];
      draftId = newId();
    } else if (t === "pencil") drag.push(p);
    else drag = [drag[0] ?? p, p];
    const made = drawn(t, drag, untrack(look), e.constrain, zoom);
    const now = made && { ...made, id: draftId };
    if (e.phase !== "end") {
      // A click's shape comes as the button does up.
      return setDraft(t === "text" || (t !== "pencil" && drag.length < 2) ? null : now);
    }
    drag = [];
    batch(() => {
      setDraft(null);
      if (now) o.onDrawn(now, t);
    });
  };
  const penTo = (phase: TrackEvent["phase"], p: Point, zoom: number) => {
    const all = untrack(anchors);
    if (phase === "start") {
      const first = all[0]?.p;
      if (first && all.length > 1 && Math.hypot(p[0] - first[0], p[1] - first[1]) * zoom <= NEAR) return finishPen(true);
      return setAnchors([...all, { p }]);
    }
    const last = all.at(-1);
    if (!last) return;
    if (phase === "cancel") return setAnchors(all.slice(0, -1));
    const out: Point = [p[0] - last.p[0], p[1] - last.p[1]];
    setAnchors([...all.slice(0, -1), Math.hypot(...out) * zoom < 4 ? { p: last.p } : { p: last.p, out }]);
  };

  const penPath = memo(() => {
    const all = anchors();
    return all.length > 1 ? penned(all, false, look()) : null;
  });
  /** A square on each point the pen has set. */
  const dots = memo(() => {
    const at = anchors().map((a) => a.p);
    const r = 4 / o.view().zoom;
    const [x, y] = [Math.min(...at.map((p) => p[0])) - r, Math.min(...at.map((p) => p[1])) - r];
    if (at.length === 0) return { d: "M0 0", x: 0, y: 0, w: 1, h: 1 };
    const d = at.map((p) => `M${p[0] - x - r} ${p[1] - y - r}h${2 * r}v${2 * r}h${-2 * r}Z`).join("");
    return { d, x, y, w: Math.max(...at.map((p) => p[0])) + r - x, h: Math.max(...at.map((p) => p[1])) + r - y };
  });
  return { draft: () => draft() ?? penPath(), dots, penning: () => anchors().length > 0, finishPen, drop: () => setDraft(null), onTrack };
}
