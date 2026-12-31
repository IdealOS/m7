// One drawing, open: the tools, the canvas and the panel beside it.
//
// With the Select tool the canvas itself does the selecting, dragging, scaling,
// turning, snapping and reshaping (its `edit`), and says what came of each. With a
// drawing tool it only hears where the pointer goes (`onTrack`), and what's drawn so
// far is shown as a shape on top. Either way the result is one edit to undo.

import {
  batch, button, canvasEach, db, each, effect, group, hstack, label, memo, onCleanup, path, rect, signal, textControl, textField, untrack, vstack,
  type AppAction, type CanvasEditEvent, type CanvasView, type ColorPicker, type ObjectChange, type UiNode,
} from "moxonkit";
import { shapeNode } from "../../../sdk/src/shapenode.ts";
import type { Box } from "../../../sdk/src/svg.ts";
import { clipboard } from "./clip.ts";
import { drawing, look, setLook } from "./drawing.ts";
import { inspector } from "./inspector.ts";
import { aligned, bounds, changed, copied, grouped, moved, restacked, type Shape, type Side, styled, titleOf, ungrouped, type Where } from "./shapes.ts";
import { store } from "./store.ts";
import { fitView, gridLines, type Tool, toDrawing, zoomed } from "../../../sdk/src/shapetools.ts";

const GRID = 20;
const PAPER = "#ffffff";
/** Space round what's exported. */
const EDGE = 24;

const TOOLS: readonly { tool: Tool; icon: string; name: string; hint: string }[] = [
  { tool: "select", icon: "mouse-pointer-2", name: "Select", hint: "Drag to move, Alt-drag to copy. Double-click a shape to edit its points. Hold Space to pan." },
  { tool: "hand", icon: "hand", name: "Hand", hint: "Drag to move the view. Scroll does too, and Ctrl-scroll or a pinch zooms." },
  { tool: "pencil", icon: "pencil", name: "Pencil", hint: "Draw freehand. End where you began to close the shape." },
  { tool: "pen", icon: "pen-tool", name: "Pen", hint: "Click for corners, drag for curves. Click the first point to close the shape, or press Return to finish." },
  { tool: "line", icon: "slash", name: "Line", hint: "Drag a line. Shift keeps it to steps of 15°." },
  { tool: "arrow", icon: "move-up-right", name: "Arrow", hint: "Drag from the tail to the head. Shift keeps it to steps of 15°." },
  { tool: "rect", icon: "square", name: "Rectangle", hint: "Drag a rectangle, or click for one. Shift makes it square." },
  { tool: "ellipse", icon: "circle", name: "Ellipse", hint: "Drag an ellipse, or click for one. Shift makes it a circle." },
  { tool: "text", icon: "type", name: "Text", hint: "Click where the words go, then type them." },
  { tool: "note", icon: "sticky-note", name: "Note", hint: "Click for a sticky note, then type on it." },
];

export interface Editor {
  node: UiNode;
  actions: () => AppAction[];
  unsaved: () => boolean;
  flush: () => Promise<void>;
  /** Put the keyboard on the canvas, where the tools' keys work. */
  focus: () => void;
}

export interface EditorOptions {
  id: string;
  picker: ColorPicker;
  /** The window's size, less what's beside the canvas. */
  room: () => { w: number; h: number };
  /** Write a canvas as a PDF; its blob, and what's not in it. */
  exportPdf: (canvas: UiNode, title: string) => Promise<{ blob: string; left_out: readonly { what: string }[] }>;
}

export function editor(o: EditorOptions): Editor {
  const [problem, setProblem] = signal("");
  const [told, setTold] = signal("");
  const s = store(o.id, setProblem);
  const [tool, setTool] = signal<Tool>("select");
  const [panning, setPanning] = signal(false);
  const [view, setView] = signal<CanvasView>({ x: 0, y: 0, zoom: 1 });
  const [selection, setSelection] = signal<readonly string[]>([]);
  const [points, setPoints] = signal<string | null>(null);
  const [grid, setGrid] = signal(false);
  const [raw, setRaw] = signal<ReadonlyMap<string, ObjectChange> | null>(null);
  const [exporting, setExporting] = signal(false);
  const words = textControl();
  const keys = textControl();
  const title = () => titleOf(s.doc()?.data ?? {});
  const paper = () => {
    const p = s.doc()?.data.paper;
    return typeof p === "string" ? p : PAPER;
  };
  const selected = memo(() => {
    const names = new Set(selection());
    return s.shapes().filter((x) => names.has(x.id));
  });
  const fail = (e: Error) => setProblem(e.message);

  // Told for a while, in place of the tool's hint.
  let telling: ReturnType<typeof setTimeout> | undefined;
  const tell = (text: string) => {
    if (telling !== undefined) clearTimeout(telling);
    setTold(text);
    telling = setTimeout(() => setTold(""), 8000);
  };
  onCleanup(() => {
    if (telling !== undefined) clearTimeout(telling);
  });

  // The whole drawing, the first time there is one and room to show it.
  let fitted = false;
  const fit = () => setView(fitView(bounds(untrack(s.shapes)), untrack(o.room).w, untrack(o.room).h));
  effect(() => {
    if (fitted || !s.doc() || o.room().w <= 0) return;
    fitted = true;
    fit();
  });

  // --- Edits -----------------------------------------------------------------------

  const select = (names: readonly string[]) => {
    const gone = untrack(s.shapes).filter((x) => x.kind === "text" && !x.text?.trim() && !names.includes(x.id));
    // A text left with no words can't be seen, or clicked again.
    if (gone.length > 0) s.edit(untrack(s.shapes).filter((x) => !gone.includes(x)), "words");
    setSelection(names);
  };
  const change = (names: readonly string[], to: (x: Shape) => Shape, run?: string) => {
    if (names.length === 0) return;
    s.edit(untrack(s.shapes).map((x) => (names.includes(x.id) ? to(x) : x)), run && `${run} ${names.join()}`);
  };
  const add = (shapes: readonly Shape[]) => {
    s.edit([...untrack(s.shapes), ...shapes]);
    setSelection(shapes.map((x) => x.id));
  };
  const names = () => untrack(selected).map((x) => x.id);
  const type = () => setTimeout(() => words.focusAll(), 0);

  // The canvas scales a shape by a transform, and shows its own until the app's props
  // say the same. So they do, for one commit, and in the next it's worked in.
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
    if (e.duplicate) {
      const copies = untrack(s.shapes).flatMap((x) => (by.has(x.id) ? [copied(changed(x, by.get(x.id)!))] : []));
      return add(copies);
    }
    const work = () => batch(() => {
      setRaw(null);
      change([...by.keys()], (x) => changed(x, by.get(x.id)!));
    });
    if (e.by !== "scale" && e.by !== "points") return work();
    setRaw(by);
    working = work;
    setTimeout(settle, 0);
  };

  const onLook = (next: Partial<Shape>, run?: string) => {
    const { fill, stroke, strokeWidth, dash, textColor, textSize } = next;
    const kept = Object.entries({ fill, stroke, strokeWidth, dash, textColor, textSize }).filter(([, v]) => v !== undefined);
    if (kept.length > 0) setLook((l) => ({ ...l, ...Object.fromEntries(kept) }));
    change(names(), (x) => styled(x, next), run);
  };
  const remove = () => {
    const gone = names();
    if (gone.length === 0) return;
    s.edit(untrack(s.shapes).filter((x) => !gone.includes(x.id)));
    setSelection([]);
  };
  const duplicate = () => {
    if (names().length > 0) add(untrack(selected).map((x) => moved(copied(x), GRID, GRID)));
  };
  const restack = (where: Where) => s.edit(restacked(untrack(s.shapes), names(), where));
  const makeGroup = () => {
    const parts = untrack(selected);
    const g = parts.length > 1 ? grouped(parts) : null;
    if (!g) return;
    // Where the topmost of them was.
    const all = untrack(s.shapes);
    const top = all.indexOf(parts.at(-1)!);
    s.edit([...all.slice(0, top + 1).filter((x) => !parts.includes(x)), g, ...all.slice(top + 1)]);
    setSelection([g.id]);
  };
  const ungroup = () => {
    const opened = new Map(untrack(selected).filter((x) => x.kind === "group").map((g) => [g.id, ungrouped(g)]));
    if (opened.size === 0) return;
    s.edit(untrack(s.shapes).flatMap((x) => opened.get(x.id) ?? [x]));
    setSelection(untrack(selection).flatMap((n) => opened.get(n)?.map((x) => x.id) ?? [n]));
  };
  const align = (side: Side) => {
    const all = bounds(untrack(selected));
    if (all) change(names(), (x) => aligned(x, side, all));
  };

  // --- Drawing ---------------------------------------------------------------------

  const pen = drawing({
    tool,
    view,
    grid: () => (grid() ? GRID : 0),
    onDrawn: (shape, by) => {
      add([shape]);
      // The pencil goes on drawing: a sketch is many lines.
      if (by === "pencil") setSelection([]);
      else if (by !== "pen") setTool("select");
      if (by === "text" || by === "note") type();
    },
  });

  const choose = (t: Tool) => {
    if (untrack(pen.penning)) pen.finishPen(false);
    batch(() => {
      setTool(t);
      setPoints(null);
      pen.drop();
      if (t !== "select" && t !== "hand") select([]);
    });
  };
  // --- Copy and paste ----------------------------------------------------------------

  /** `shapes` in the middle of what's shown. */
  const place = (shapes: readonly Shape[]) => {
    const b = bounds(shapes);
    if (!b) return;
    const { w, h } = untrack(o.room);
    const [cx, cy] = toDrawing(untrack(view), w / 2, h / 2);
    choose("select");
    add(shapes.map((x) => moved(x, cx - b.x - b.w / 2, cy - b.y - b.h / 2)));
  };
  const { copy, paste } = clipboard({ selected, place, add: (shapes) => (choose("select"), add(shapes)), tell, fail });

  // --- Export ------------------------------------------------------------------------

  let sheet: UiNode | null = null;
  const exportPdf = async () => {
    if (untrack(exporting) || untrack(s.shapes).length === 0) return;
    setExporting(true);
    try {
      const name = untrack(title);
      const made = await o.exportPdf(sheet!, name);
      await db.put("Document", { type: "application/pdf", title: name, pages: 1, blob: { $blob: made.blob } });
      const left = made.left_out.map((l) => l.what);
      tell(`“${name}” is a PDF in Reader now${left.length > 0 ? `, without ${left.join(", ")}` : ""}.`);
    } catch (e) {
      setProblem(`Couldn't export it: ${(e as Error).message}`);
    } finally {
      setExporting(false);
    }
  };
  /** The drawing alone, on its paper, with nothing of the editor's: made only to export. */
  const page = () => {
    const b = bounds(untrack(s.shapes)) ?? { x: 0, y: 0, w: 1, h: 1 };
    const sheetSize = [b.w + EDGE * 2, b.h + EDGE * 2] as const;
    const drawing = untrack(s.shapes).map((x) => moved(x, EDGE - b.x, EDGE - b.y));
    sheet = canvasEach<Shape | null>(
      () => [null, ...drawing],
      (x) => x?.id ?? "paper",
      (x) => {
        const one = untrack(x);
        return one ? shapeNode(() => one) : rect({ x: 0, y: 0, w: sheetSize[0], h: sheetSize[1], color: untrack(paper) });
      },
      { x: 0, y: 0, w: 10, h: 10, page: sheetSize },
    );
    return sheet;
  };

  // --- The window's part ---------------------------------------------------------------

  const zoomBy = (k: number) => setView((v) => zoomed(v, v.zoom * k, untrack(o.room).w, untrack(o.room).h));
  const some = () => selected().length > 0;
  const actions = (): AppAction[] => [
    { id: "undo", enabled: s.canUndo(), run: s.undo },
    { id: "redo", enabled: s.canRedo(), run: s.redo },
    { id: "select-all", run: () => (choose("select"), select(untrack(s.shapes).map((x) => x.id))) },
    { id: "zoom-in", run: () => zoomBy(1.25) },
    { id: "zoom-out", run: () => zoomBy(0.8) },
    { id: "zoom-reset", run: () => zoomBy(1 / untrack(view).zoom) },
    { id: "draw.fit", label: "Show the Whole Drawing", run: fit },
    { id: "draw.pan", label: "Pan the Drawing", hold: setPanning },
    ...TOOLS.map((t) => ({ id: `draw.${t.tool}`, label: `${t.name} Tool`, run: () => choose(t.tool) })),
    { id: "draw.delete", label: "Delete Shape", enabled: some(), run: remove },
    { id: "draw.duplicate", label: "Duplicate", enabled: some(), run: duplicate },
    { id: "draw.group", label: "Group", enabled: selected().length > 1, run: makeGroup },
    { id: "draw.ungroup", label: "Ungroup", enabled: selected().some((x) => x.kind === "group"), run: ungroup },
    { id: "draw.front", label: "Bring to Front", enabled: some(), run: () => restack("front") },
    { id: "draw.back", label: "Send to Back", enabled: some(), run: () => restack("back") },
    { id: "draw.export-pdf", label: "Export as PDF", enabled: s.shapes().length > 0, run: () => void exportPdf() },
  ];

  const pick = (t: (typeof TOOLS)[number]) => button({ icon: t.icon, class: () => (tool() === t.tool ? "tool on" : "tool"), onClick: () => choose(t.tool) });
  const flat = (icon: string, onClick: () => void) => button({ icon, class: "flat", onClick });
  const bar = hstack(
    { gap: 2, padding: [6, 10], align: "center", class: "bar tools" },
    ...TOOLS.map(pick),
    label({ text: "", grow: 1 }),
    flat("undo-2", s.undo),
    flat("redo-2", s.redo),
    button({ icon: "grid-3x3", class: () => (grid() ? "tool on" : "tool"), onClick: () => setGrid((g) => !g) }),
    flat("zoom-out", () => zoomBy(0.8)),
    label({ text: () => `${Math.round(view().zoom * 100)}%`, w: 42, align: "center", size: 12 }),
    flat("zoom-in", () => zoomBy(1.25)),
    flat("maximize", fit),
    button({ icon: "file-down", label: "PDF", class: "flat", onClick: () => void exportPdf() }),
  );

  // The grid is a stretch of lines round what's shown, made again as the view nears its edge.
  const [gridView, setGridView] = signal<CanvasView>({ x: 0, y: 0, zoom: 1 });
  effect(() => {
    const [v, { w, h }] = [view(), o.room()];
    const g = untrack(gridView);
    if (grid() && (v.zoom !== g.zoom || Math.abs(v.x - g.x) * v.zoom > w / 3 || Math.abs(v.y - g.y) * v.zoom > h / 3)) setGridView(v);
  });
  const lines = memo(() => gridLines(gridView(), Math.max(1, o.room().w), Math.max(1, o.room().h), GRID));

  /** Where a path is and how far it reaches: the canvas shows only what's in view. */
  const part = (of: () => Box & { d: string }) => ({ x: () => of().x, y: () => of().y, w: () => of().w, h: () => of().h, d: () => of().d });
  type Layer = { key: string; shape?: Shape };
  const board = canvasEach<Layer>(
    () => [
      { key: "grid" },
      ...s.shapes().map((shape) => ({ key: shape.id, shape })),
      ...[pen.draft()].flatMap((shape) => (shape ? [{ key: `draft ${shape.kind}`, shape }] : [])),
      { key: "dots" },
    ],
    (l) => l.key,
    (l) => {
      const { key } = untrack(l);
      if (key === "grid") return path({ ...part(lines), stroke: "#94a3b850", stroke_width: () => 1 / gridView().zoom, hidden: () => !grid() });
      if (key === "dots") return path({ ...part(pen.dots), fill: "#ffffff", stroke: "#1971c2", stroke_width: () => 1 / view().zoom, hidden: () => !pen.penning() });
      // One gone from the list is drawn once more before its node goes.
      const first = untrack(l).shape!;
      return shapeNode(() => l().shape ?? first, key.startsWith("draft ") ? undefined : (id) => raw()?.get(id));
    },
    {
      grow: 1,
      control: keys,
      view,
      onView: setView,
      pan: () => panning() || tool() === "hand",
      edit: () => (tool() === "select" ? { grid: grid() ? GRID : 0 } : false),
      selected: selection,
      onObjects: select,
      points,
      onPoints: setPoints,
      onEdit,
      onTrack: pen.onTrack,
      onCopy: copy,
      onCut: () => {
        copy();
        remove();
      },
      onPaste: (e) => void paste(e).catch(fail),
      onKey: (e) => {
        if (e.key !== "Enter" && e.key !== "Escape") return;
        if (untrack(pen.penning)) return pen.finishPen(false);
        if (untrack(tool) !== "select") return choose("select");
        if (e.key === "Enter" && untrack(selected).length === 1) type();
      },
      contextMenu: () => [{ action: "draw.duplicate" }, { action: "draw.group" }, { action: "draw.ungroup" }, { action: "draw.front" }, { action: "draw.back" }, { action: "draw.delete" }],
    },
  );

  const hint = () => {
    if (told()) return told();
    if (points()) return "Drag a point or its handles. Escape when you're done.";
    const [only] = selected();
    if (tool() === "select" && selected().length === 1 && (only?.kind === "text" || only?.text)) return "Press Return to edit the words.";
    return TOOLS.find((t) => t.tool === tool())?.hint ?? "";
  };

  const node = vstack(
    { grow: 1, h: "fill" },
    bar,
    hstack(
      { grow: 1, align: "stretch" },
      vstack(
        { grow: 1 },
        // The paper's colour is the drawing's, whatever the desktop's theme.
        vstack({ grow: 1, style: () => `:root { --paper: ${/^#[0-9a-f]{6,8}$/i.test(paper()) ? paper() : PAPER}; } canvas { background: var(--paper); }` }, board),
        hstack(
          { padding: [5, 12], gap: 8, align: "center", class: "bar status" },
          label({ text: () => problem() || hint(), class: () => (problem() ? "err" : "hint"), truncate: true, grow: 1 }),
          button({ label: "Dismiss", hidden: () => problem() === "", onClick: () => setProblem("") }),
        ),
      ),
      inspector({
        selected, look, onLook, paper, onPaper: (color) => void db.update(o.id, { paper: color }).catch(fail),
        picker: o.picker, words, onWordsDone: () => keys.focus(), restack, group: makeGroup, ungroup, align, duplicate, remove,
      }),
    ),
    group({ x: 0, y: 0, w: 0, h: 0, clip: true, hidden: () => !exporting() }, each(() => (exporting() ? ["page"] : []), (k) => k, page)),
  );
  return { node, actions, unsaved: s.unsaved, flush: s.flush, focus: () => keys.focus() };
}

/** The drawing's name, over the list's selection: bound to the document. */
export function titleField(id: string): UiNode {
  return textField({ bind: { doc: id, path: "title" }, placeholder: "Untitled", class: "title", grow: 1 });
}
