// The picture with its marks, to edit: a canvas that pans and zooms. With the Select tool
// the canvas itself selects, moves and scales marks (its `edit`). With any other it only
// hears where the pointer goes, and what's drawn so far is shown on top.

import {
  batch, canvasEach, effect, image, memo, onCleanup, path, signal, untrack,
  type CanvasEditEvent, type CanvasView, type ObjectChange, type TextControl, type TrackEvent, type UiNode,
} from "moxonkit";
import { changed, newId } from "../../../sdk/src/shapes.ts";
import { fitView, toDrawing } from "../../../sdk/src/shapetools.ts";
import type { Box } from "../../../sdk/src/svg.ts";
import { around, cropped, type Hold, holdAt, type Mark, upright } from "./edit.ts";
import { markNode } from "./marknode.ts";
import { markFrom, type Pen, type Tool } from "./marks.ts";
import type { Store } from "./store.ts";

/** How near an edge of the crop takes hold of it, in screen px. */
const NEAR = 12;
/** How far past the picture what hides the rest of it reaches. */
const REACH = 20_000;

export interface BoardOptions {
  store: Store;
  tool: () => Tool;
  pen: () => Pen;
  view: () => CanvasView;
  setView: (v: CanvasView) => void;
  selection: () => readonly string[];
  select: (ids: readonly string[]) => void;
  panning: () => boolean;
  /** The crop being chosen. */
  crop: () => Box;
  setCrop: (c: Box) => void;
  /** Return or Escape: done with what the tool's doing, or leave it. */
  onDone: (keep: boolean) => void;
  onDrawn: (m: Mark, by: Tool) => void;
  onWords: () => void;
  copy: () => void;
  onPaste: (e: Parameters<NonNullable<Parameters<typeof canvasEach>[3]>["onPaste"] & {}>[0]) => void;
  control: TextControl;
}

export function board(o: BoardOptions): UiNode {
  const { store: s } = o;
  const picture = () => s.edit().picture;
  const [draft, setDraft] = signal<Mark | null>(null);
  const [raw, setRaw] = signal<ReadonlyMap<string, ObjectChange> | null>(null);

  // --- The pointer --------------------------------------------------------------------

  let points: (readonly [number, number])[] = [];
  let id = "";
  let hold: { by: Hold; was: Box } | null = null;
  const cropTo = (e: TrackEvent, at: readonly [number, number], zoom: number) => {
    const p = untrack(picture);
    if (!p) return;
    if (e.phase === "start") {
      points = [at];
      const was = untrack(o.crop);
      hold = { by: holdAt(was, at[0], at[1], NEAR / zoom, p), was };
      return;
    }
    const from = points[0];
    if (!hold || !from) return;
    if (e.phase === "cancel") o.setCrop(hold.was);
    // A press that hardly moves doesn't make a tiny crop.
    else if (hold.by.kind !== "new" || Math.hypot(at[0] - from[0], at[1] - from[1]) * zoom >= 4) o.setCrop(cropped(hold.was, hold.by, from, at, p));
    if (e.phase !== "move") hold = null;
  };
  const onTrack = (e: TrackEvent) => {
    const tool = untrack(o.tool);
    if (tool === "select" || !untrack(picture)) return;
    const { zoom } = untrack(o.view);
    const at = toDrawing(untrack(o.view), e.x, e.y);
    if (tool === "crop") return cropTo(e, at, zoom);
    if (e.phase === "cancel") {
      points = [];
      return setDraft(null);
    }
    if (e.phase === "start") {
      points = [at];
      id = newId();
    } else if (tool === "pencil" || tool === "highlighter") points.push(at);
    else points = [points[0] ?? at, at];
    const made = markFrom(tool, points, untrack(o.pen), e.constrain, zoom, untrack(picture));
    const mark = made && { ...made, id };
    // Words come as the button does up.
    if (e.phase !== "end") return setDraft(tool === "text" ? null : mark);
    points = [];
    batch(() => {
      setDraft(null);
      if (mark) o.onDrawn(mark, tool);
    });
  };

  // --- The canvas's own edits ------------------------------------------------------------

  // It scales a mark by a transform, and shows its own until the app's props say the
  // same. So they do, for one commit, and in the next it's worked into the mark.
  let working: (() => void) | null = null;
  const settle = () => {
    const work = working;
    working = null;
    work?.();
  };
  onCleanup(settle);
  const onEdit = (e: CanvasEditEvent) => {
    settle();
    const by = new Map(e.changes.map((c) => [c.object, c]));
    const change = (m: Mark): Mark => upright(m.blur ? { ...changed(m, by.get(m.id)!), blur: true } : changed(m, by.get(m.id)!));
    if (e.duplicate) {
      const copies = untrack(s.edit).marks.filter((m) => by.has(m.id)).map((m) => ({ ...change(m), id: newId() }));
      s.change((x) => ({ ...x, marks: [...x.marks, ...copies] }));
      return o.select(copies.map((m) => m.id));
    }
    const work = () => batch(() => {
      setRaw(null);
      s.change((x) => ({ ...x, marks: x.marks.map((m) => (by.has(m.id) ? change(m) : m)) }));
    });
    if (e.by !== "scale" && e.by !== "points") return work();
    setRaw(by);
    working = work;
    setTimeout(settle, 0);
  };

  // --- What's shown ------------------------------------------------------------------------

  const cropping = () => o.tool() === "crop";
  const kept = memo(() => (cropping() ? o.crop() : s.edit().crop));
  const hidden = memo(() => around(kept(), picture() ?? { blob: "", w: 1, h: 1, turn: 0 }, REACH));
  const px = () => 1 / o.view().zoom;
  type Layer = { key: string; mark?: Mark };
  return canvasEach<Layer>(
    () => {
      if (!picture()) return [];
      const d = draft();
      return [
        { key: "picture" },
        ...s.edit().marks.map((mark) => ({ key: mark.id, mark })),
        ...(d ? [{ key: `draft ${d.kind} ${d.blur ?? ""}`, mark: d }] : []),
        { key: "hidden" },
        { key: "edge" },
      ];
    },
    (l) => l.key,
    (l) => {
      const { key, mark } = untrack(l);
      if (key === "picture") return image({ x: 0, y: 0, w: () => picture()?.w ?? 1, h: () => picture()?.h ?? 1, blob: () => picture()?.blob ?? "", turn: () => picture()?.turn ?? 0 });
      // Cropped away: gone, but while the crop is chosen it's only dimmed.
      if (key === "hidden")
        return path({ x: () => hidden().x, y: () => hidden().y, w: () => hidden().w, h: () => hidden().h, d: () => hidden().d, fill: () => (cropping() ? "#000000a0" : "$surface-alt"), fill_rule: "evenodd" });
      if (key === "edge")
        return path({
          x: () => kept().x, y: () => kept().y, w: () => kept().w, h: () => kept().h, d: () => grips(kept(), px()),
          fill: "none", stroke: "#ffffff", stroke_width: () => 2 * px(), hidden: () => !cropping(),
        });
      // One gone from the list is drawn once more before its node goes.
      const first = mark!;
      return markNode(() => l().mark ?? first, picture, s.small, key.startsWith("draft ") ? undefined : (name) => raw()?.get(name));
    },
    {
      grow: 1,
      class: "board",
      control: o.control,
      view: o.view,
      onView: o.setView,
      pan: o.panning,
      edit: () => o.tool() === "select",
      selected: o.selection,
      onObjects: o.select,
      onEdit,
      onTrack,
      onCopy: o.copy,
      onPaste: o.onPaste,
      onKey: (e) => {
        if (e.key === "Enter" && untrack(o.tool) === "select") o.onWords();
        else if (e.key === "Enter" || e.key === "Escape") o.onDone(e.key === "Enter");
      },
      contextMenu: () => (o.selection().length > 0 ? [{ action: "markup.duplicate" }, { action: "markup.delete" }] : [{ action: "markup.copy" }, { action: "markup.save" }]),
    },
  );
}

/** The crop's edge, with a corner piece at each corner; `px` is a screen pixel. */
function grips(c: Box, px: number): string {
  const l = Math.min(18 * px, c.w / 3, c.h / 3);
  const i = 3 * px;
  const [r, b] = [c.w - i, c.h - i];
  return `M0 0H${c.w}V${c.h}H0ZM${i} ${i + l}V${i}H${i + l}M${r - l} ${i}H${r}V${i + l}M${r} ${b - l}V${b}H${r - l}M${i + l} ${b}H${i}V${b - l}`;
}

/** Look at all of `box` whenever `when` changes and there's room. */
export function fitOn(when: () => unknown, box: () => Box | null, room: () => { w: number; h: number }, setView: (v: CanvasView) => void): void {
  let seen: unknown;
  effect(() => {
    const now = when();
    const { w, h } = room();
    if (now === seen || !(w > 0 && h > 0)) return;
    seen = now;
    setView(fitView(untrack(box), w, h));
  });
}
