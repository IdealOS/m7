// One Markup window: a picture, what's drawn on it, and the tools. Each window has its
// own picture, marks and undo (store.ts), and main.ts says which opens when.

import style from "./style.css";
import {
  batch, button, buttonGroup, canvas, db, each, effect, group, hstack, image, label, memo, openWindow, opens, setClipboard, signal, textControl, textField, toggle, untrack, vstack,
  type AppAction, type AppWindow, type CanvasView, type PasteEvent, type UiNode,
} from "moxonkit";
import { photoPicker } from "../../../sdk/src/photopicker.ts";
import type { Picture } from "../../../sdk/src/picture.ts";
import { fitText, newId } from "../../../sdk/src/shapes.ts";
import { fitView, zoomed } from "../../../sdk/src/shapetools.ts";
import type { Box } from "../../../sdk/src/svg.ts";
import { board, fitOn } from "./board.ts";
import { beside, captionOf, type Edit, grain, type Mark, MOST_PX, opened, smallOf, whole } from "./edit.ts";
import { markNode } from "./marknode.ts";
import { COLORS, FIRST_PEN, type Pen, penOf, restyled, SIZES, type Tool } from "./marks.ts";
import { openStore, type Source } from "./store.ts";

/** The app that posts pictures. */
const SOCIAL = "org.moxon-os.social";
const WIDTH = 1100;
const HEIGHT = 760;
/** The two bars over the picture and the line under it. */
const BARS = 124;

const TOOLS: readonly { tool: Tool; icon: string; name: string; hint: string }[] = [
  { tool: "select", icon: "mouse-pointer-2", name: "Select", hint: "Click a mark to change it, drag to move it. Hold Space to pan, Ctrl-scroll or pinch to zoom." },
  { tool: "crop", icon: "crop", name: "Crop", hint: "Drag over the part to keep, then drag it or its edges. Return when it’s right, Escape to leave it." },
  { tool: "pencil", icon: "pencil", name: "Pencil", hint: "Draw freehand." },
  { tool: "highlighter", icon: "highlighter", name: "Highlighter", hint: "Drag over what to highlight." },
  { tool: "line", icon: "slash", name: "Line", hint: "Drag a line. Shift keeps it to steps of 15°." },
  { tool: "arrow", icon: "move-up-right", name: "Arrow", hint: "Drag from the tail to what it points at." },
  { tool: "rect", icon: "square", name: "Rectangle", hint: "Drag a rectangle. Shift makes it square." },
  { tool: "ellipse", icon: "circle", name: "Ellipse", hint: "Drag an ellipse. Shift makes it a circle." },
  { tool: "text", icon: "type", name: "Text", hint: "Click where the words go, then type them above." },
  { tool: "blur", icon: "droplet", name: "Blur", hint: "Drag over what to hide. For a password, a filled rectangle is safest." },
];

/** What a window opens with. */
export interface Opening {
  readonly source: Source;
  /** The `Image` document the edit it starts with was made from. */
  readonly from?: string;
  /** What its foot says at first. */
  readonly told?: string;
  readonly problem?: string;
}

export interface MarkupWindow {
  readonly win: AppWindow;
  /** The document its edit is kept in. */
  doc: () => string | undefined;
  /** The picture it has now. */
  picture: () => Picture | null;
  /** Whether nothing has been put in it. */
  empty: () => boolean;
  /** Resolves once it's closed and what it leaves behind is settled. */
  readonly closed: Promise<void>;
}

export async function openMarkup(o: Opening): Promise<MarkupWindow> {
  const [problem, setProblem] = signal(o.problem ?? "");
  const [told, setTold] = signal(o.told ?? "");
  const [busy, setBusy] = signal(false);
  const store = await openStore(o.source, setProblem);
  const { edit, change } = store;

  const [tool, setTool] = signal<Tool>("select");
  const [pen, setPen] = signal<Pen>(FIRST_PEN);
  const [view, setView] = signal<CanvasView>({ x: 0, y: 0, zoom: 1 });
  const [selection, setSelection] = signal<readonly string[]>([]);
  const [panning, setPanning] = signal(false);
  const [crop, setCrop] = signal<Box>(untrack(edit).crop);
  const [size, setSize] = signal({ width: WIDTH, height: HEIGHT });
  /** What's being made to export: the picture as it's saved, or the small one to blur with. */
  const [making, setMaking] = signal<"none" | "sheet" | "small">("none");
  const words = textControl();
  const keys = textControl();
  let sheet: UiNode | undefined;
  /** The `Image` document that looks as `edit` did: saved from it, or what it was opened from. */
  let inPhotos: { readonly edit: Edit; readonly id: string } | undefined = o.from ? { edit: untrack(edit), id: o.from } : undefined;

  const picture = () => edit().picture;
  const room = () => ({ w: size().width, h: size().height - BARS });
  const selected = memo(() => {
    const ids = new Set(selection());
    return edit().marks.filter((m) => ids.has(m.id));
  });
  const say = (text: string) => {
    setProblem("");
    setTold(text);
  };
  const fail = (e: Error) => setProblem(e.message);

  // --- Tools and marks ----------------------------------------------------------------------

  const select = (ids: readonly string[]) => {
    // A text left with no words can't be seen, or clicked again.
    const empty = (m: Mark) => m.kind === "text" && !m.text?.trim() && !ids.includes(m.id);
    if (untrack(edit).marks.some(empty)) change((e) => ({ ...e, marks: e.marks.filter((m) => !empty(m)) }), "words");
    setSelection(ids);
  };
  const finishCrop = (keep: boolean) => {
    const c = untrack(crop);
    const was = untrack(edit).crop;
    if (keep && (c.x !== was.x || c.y !== was.y || c.w !== was.w || c.h !== was.h)) change((e) => ({ ...e, crop: c }));
  };
  const fit = () => {
    const p = untrack(picture);
    const { w, h } = untrack(room);
    if (p) setView(fitView(untrack(tool) === "crop" ? whole(p) : untrack(edit).crop, w, h));
  };
  const choose = (t: Tool, keepCrop = true) => {
    const was = untrack(tool);
    if (was === t || !untrack(picture)) return;
    batch(() => {
      if (was === "crop") finishCrop(keepCrop);
      if (t !== "select") select([]);
      if (t === "crop") setCrop(untrack(edit).crop);
      if (t === "highlighter") setPen((p) => ({ ...p, color: "#ffd43b" }));
      else if (was === "highlighter" && untrack(pen).color === "#ffd43b") setPen((p) => ({ ...p, color: FIRST_PEN.color }));
      setTold("");
      setTool(t);
      if (t === "crop" || was === "crop") fit();
    });
  };
  const look = (next: Partial<Pen>) => {
    setPen((p) => ({ ...p, ...next }));
    const ids = untrack(selected).map((m) => m.id);
    if (ids.length > 0) change((e) => ({ ...e, marks: e.marks.map((m) => (ids.includes(m.id) ? restyled(m, next, e.picture) : m)) }));
  };
  const remove = () => {
    const ids = untrack(selected).map((m) => m.id);
    if (ids.length > 0) change((e) => ({ ...e, marks: e.marks.filter((m) => !ids.includes(m.id)) }));
    setSelection([]);
  };
  const duplicate = () => {
    const copies = untrack(selected).map((m) => ({ ...beside(m, 16 * grain(untrack(picture))), id: newId() }));
    if (copies.length === 0) return;
    change((e) => ({ ...e, marks: [...e.marks, ...copies] }));
    setSelection(copies.map((m) => m.id));
  };
  const type = () => setTimeout(() => words.focusAll(), 0);
  const text = () => {
    const [only] = selected();
    return selected().length === 1 && only?.kind === "text" ? only : undefined;
  };
  const drawnMark = (m: Mark, by: Tool) => {
    change((e) => ({ ...e, marks: [...e.marks, m] }));
    // The hand tools go on drawing, and hiding things is seldom done once.
    if (by === "pencil" || by === "highlighter" || by === "blur") return;
    choose("select");
    setSelection([m.id]);
    if (by === "text") type();
  };

  // --- Pictures in ----------------------------------------------------------------------------

  const use = (p: Picture, name = "") => {
    const marked = untrack(edit).marks.length > 0;
    batch(() => {
      setTool("select");
      setSelection([]);
      change(() => opened(p, name));
      say(Math.max(p.w, p.h) > MOST_PX ? `This picture is ${p.w} × ${p.h}. Crop it to ${MOST_PX} pixels a side or less to save it.` : marked ? "Undo brings back the picture you were marking up." : "");
    });
  };
  const step = (way: () => void) => () => {
    setTold("");
    way();
  };
  const undo = step(store.undo);
  const redo = step(store.redo);
  const paste = (e: PasteEvent) => {
    if (e.image) use({ blob: e.image.blob, w: e.image.width, h: e.image.height, turn: 0 });
    else if (e.files?.length) say("Copy the picture itself, from Photos say, and paste that.");
  };

  // --- Pictures out ---------------------------------------------------------------------------

  /** Exports take turns, as they share a canvas, and start once there's a window. */
  let windowReady = () => {};
  let turns: Promise<unknown> = new Promise<void>((resolve) => (windowReady = resolve));
  const exported = (what: "sheet" | "small"): Promise<string> => {
    const mine = turns.then(async () => {
      setMaking(what);
      try {
        const { blob, left_out } = await main.exportCanvas(sheet!, { format: "png" });
        if (left_out.length > 0) throw new Error("The picture couldn’t be read.");
        return blob;
      } finally {
        setMaking("none");
      }
    });
    turns = mine.catch(() => {});
    return mine;
  };

  /** The small copy of the picture, made the first time something's blurred. */
  let blurring = "";
  let blurred: Promise<void> = Promise.resolve();
  const makeSmall = (p: Picture) => {
    if (blurring === p.blob) return;
    blurring = p.blob;
    blurred = exported("small")
      .then((blob) => store.setSmall({ of: p.blob, blob }))
      .catch(fail)
      .finally(() => (blurring = ""));
  };

  const make = async (then: (blob: string, size: Box, of: Edit) => Promise<string>) => {
    if (!untrack(picture) || untrack(busy)) return;
    if (untrack(tool) === "crop") choose("select");
    select(untrack(selection));
    const of = untrack(edit);
    const { crop: kept } = of;
    if (Math.max(kept.w, kept.h) > MOST_PX) return setProblem(`It’s ${kept.w} × ${kept.h}. Crop it to ${MOST_PX} pixels a side or less to save it.`);
    setBusy(true);
    try {
      // One saved as soon as something's blurred has the blur in it, not a grey box.
      await blurred;
      say(await then(await exported("sheet"), kept, of));
    } catch (e) {
      fail(e as Error);
    } finally {
      setBusy(false);
    }
  };
  const keep = async (blob: string, { w, h }: Box, of: Edit): Promise<string> => {
    const caption = captionOf(of);
    const { id } = await db.put("Image", { blob: { $blob: blob }, type: "image/png", width: w, height: h, taken: Date.now(), ...(caption ? { caption } : {}) });
    inPhotos = { edit: of, id };
    return id;
  };
  const save = () =>
    make(async (blob, size, of) => {
      await keep(blob, size, of);
      return "Saved as a new picture in Photos.";
    });
  const copy = () =>
    make(async (blob, { w, h }) => {
      await store.keep(blob);
      await setClipboard({ text: "", image: { blob, mime: "image/png", width: w, height: h } });
      return "Copied. Paste it into Mail, Chat or Writer.";
    });

  /** Put it on a post in Social, which takes a picture from Photos: saved there first, if
   * it isn't there as it looks now. */
  const post = async () => {
    const there = inPhotos;
    if (untrack(tool) !== "crop" && there?.edit === untrack(edit)) {
      return opens.open(there.id, undefined, SOCIAL).then(() => say("It’s on a post in Social."), fail);
    }
    await make(async (blob, size, of) => {
      await opens.open(await keep(blob, size, of), undefined, SOCIAL);
      return "Saved to Photos, and on a post in Social.";
    });
  };

  /** What's exported, made only for that: the part that's kept, at its own size. */
  const page = (what: "sheet" | "small"): UiNode => {
    const { picture: p, crop: c, marks } = untrack(edit);
    const shown = p ?? { blob: "", w: 1, h: 1, turn: 0 };
    if (what === "small") {
      const s = smallOf(shown);
      return (sheet = canvas({ x: 0, y: 0, w: 10, h: 10, page: [s.w, s.h] }, image({ x: 0, y: 0, w: s.w, h: s.h, blob: shown.blob, turn: shown.turn })));
    }
    return (sheet = canvas(
      { x: 0, y: 0, w: 10, h: 10, page: [c.w, c.h] },
      group(
        { x: -c.x, y: -c.y, w: shown.w, h: shown.h },
        image({ x: 0, y: 0, w: shown.w, h: shown.h, blob: shown.blob, turn: shown.turn }),
        ...marks.map((m) => markNode(() => m, () => shown, store.small)),
      ),
    ));
  };

  // --- The window --------------------------------------------------------------------------------

  const zoomBy = (k: number) => setView((v) => zoomed(v, v.zoom * k, untrack(room).w, untrack(room).h));
  const some = () => selected().length > 0;
  const has = () => picture() !== null;
  const actions = (): AppAction[] => [
    { id: "undo", enabled: store.canUndo(), run: undo },
    { id: "redo", enabled: store.canRedo(), run: redo },
    { id: "select-all", enabled: has(), run: () => (choose("select"), select(untrack(edit).marks.map((m) => m.id))) },
    { id: "zoom-in", run: () => zoomBy(1.25) },
    { id: "zoom-out", run: () => zoomBy(0.8) },
    { id: "zoom-reset", run: () => zoomBy(1 / untrack(view).zoom) },
    { id: "markup.fit", label: "Show the Whole Picture", enabled: has(), run: fit },
    { id: "markup.pan", label: "Pan the Picture", hold: setPanning },
    { id: "markup.save", label: "Save to Photos", enabled: has(), run: () => void save() },
    { id: "markup.post", label: "Post Picture", enabled: has(), run: () => void post() },
    { id: "markup.copy", label: "Copy Picture", enabled: has(), run: () => void copy() },
    ...TOOLS.map((t) => ({ id: `markup.${t.tool}`, label: `${t.name} Tool`, enabled: has(), run: () => choose(t.tool) })),
    { id: "markup.delete", label: "Delete Mark", enabled: some(), run: remove },
    { id: "markup.duplicate", label: "Duplicate Mark", enabled: some(), run: duplicate },
  ];

  let closing = false;
  const main: AppWindow = await openWindow(
    {
      title: () => (edit().name ? `${edit().name} – Markup` : "Markup"),
      width: WIDTH,
      height: HEIGHT,
      style,
      menu: [{ action: "markup.save" }, { action: "markup.copy" }, { action: "markup.post" }, { action: "markup.fit" }],
      actions,
      keep: () => store.id(),
      onClose: () => {
        // Not when the desktop goes away: the window comes back after that.
        closing = true;
        if (!store.unsaved()) return;
        void store.flush().finally(() => main.close());
        return false;
      },
    },
    () => {
      const library = photoPicker({ onPick: (p, doc) => use(p, typeof doc.data.caption === "string" ? doc.data.caption : ""), fail });
      // The whole of what's kept, whenever another picture opens.
      fitOn(() => picture()?.blob, () => untrack(edit).crop, room, setView);
      // Undo can bring back a blur on a picture whose small copy isn't the one kept.
      effect(() => {
        const p = picture();
        if (p && edit().marks.some((m) => m.blur) && store.small()?.of !== p.blob) makeSmall(p);
      });
      // And take away a mark that's selected.
      effect(() => {
        const ids = new Set(edit().marks.map((m) => m.id));
        if (untrack(selection).some((id) => !ids.has(id))) setSelection((now) => now.filter((id) => ids.has(id)));
      });

      /** The look of what's selected, else the next mark's. */
      const shown = () => {
        const [first] = selected();
        return first ? penOf(first, pen(), picture()) : pen();
      };
      const plain = (icon: string, onClick: () => void, more: { hidden?: () => boolean } = {}) => button({ icon, class: "flat", onClick, ...more });
      const bar = hstack(
        { gap: 2, padding: [6, 10], align: "center", class: "bar" },
        ...TOOLS.map((t) => button({ icon: t.icon, class: () => (tool() === t.tool && has() ? "tool on" : "tool"), onClick: () => choose(t.tool) })),
        label({ text: "", grow: 1 }),
        plain("undo-2", undo),
        plain("redo-2", redo),
        plain("zoom-out", () => zoomBy(0.8)),
        label({ text: () => `${Math.round(view().zoom * 100)}%`, w: 42, align: "center", size: 12 }),
        plain("zoom-in", () => zoomBy(1.25)),
        plain("maximize", fit),
        label({ text: "", w: 8 }),
        button({ icon: "folder-open", label: "Open…", onClick: library.show }),
        button({ icon: "copy", label: "Copy", hidden: () => !has(), onClick: () => void copy() }),
        button({ icon: "send", label: "Post", hidden: () => !has(), onClick: () => void post() }),
        button({ icon: "image-down", label: "Save to Photos", class: "primary", hidden: () => !has(), onClick: () => void save() }),
      );
      const canFill = () => (some() ? selected().some((m) => (m.kind === "rect" || m.kind === "ellipse") && !m.blur) : tool() === "rect" || tool() === "ellipse");
      const options = hstack(
        { gap: 10, padding: [6, 10], h: 44, align: "center", class: "bar options" },
        hstack(
          { gap: 4, align: "center", hidden: () => tool() === "crop" },
          ...COLORS.map((c) => button({ w: 22, h: 22, label: "", color: c, class: () => (shown().color === c ? "swatch picked" : "swatch"), onClick: () => look({ color: c }) })),
        ),
        hstack(
          { hidden: () => tool() === "crop" },
          buttonGroup({}, ...SIZES.map((s, i) => ({ label: s.name, class: () => (shown().size === i ? "on" : ""), onClick: () => look({ size: i }) }))),
        ),
        toggle({ label: "Filled", hidden: () => !canFill() || tool() === "crop", checked: () => shown().filled, onChange: (filled) => look({ filled }) }),
        textField({
          grow: 1, control: words, placeholder: "Type the words here", hidden: () => text() === undefined, value: () => text()?.text ?? "",
          onChange: (t) => {
            const now = untrack(text);
            if (now && t !== (now.text ?? "")) change((e) => ({ ...e, marks: e.marks.map((m) => (m.id === now.id ? fitText({ ...m, text: t }) : m)) }), `words ${now.id}`);
          },
          onSubmit: () => keys.focus(),
        }),
        hstack(
          { gap: 8, align: "center", hidden: () => tool() !== "crop" },
          label({ text: () => `${crop().w} × ${crop().h}`, w: 110 }),
          button({ label: "Crop", class: "primary", onClick: () => choose("select") }),
          button({ label: "Cancel", onClick: () => choose("select", false) }),
          button({ label: "Whole Picture", onClick: () => { const p = untrack(picture); if (p) setCrop(whole(p)); } }),
        ),
        label({ text: "", grow: 1, hidden: () => text() !== undefined }),
        plain("copy-plus", duplicate, { hidden: () => !some() }),
        plain("trash-2", remove, { hidden: () => !some() }),
      );
      const stage = board({
        store, tool, pen, view, setView, selection, select, panning, crop, setCrop,
        onDone: (keep) => choose("select", keep),
        onDrawn: drawnMark,
        onWords: () => untrack(text) && type(),
        copy: () => void copy(),
        onPaste: paste,
        control: keys,
      });
      const hint = () => problem() || (busy() ? "Making it…" : told()) || (has() ? (TOOLS.find((t) => t.tool === tool())?.hint ?? "") : "");
      return vstack(
        { grow: 1, onPaste: paste },
        bar,
        options,
        vstack({ grow: 1, hidden: () => !has() }, stage),
        vstack(
          { grow: 1, align: "center", justify: "center", gap: 10, hidden: has, class: "board" },
          label({ text: "Open a picture to mark up", size: 22, weight: "bold" }),
          label({ text: "Choose one from Photos, or paste one.", class: "muted" }),
          button({ icon: "image", label: "Choose from Photos…", class: "primary", onClick: library.show }),
        ),
        hstack(
          { padding: [5, 12], h: 28, align: "center", class: "bar status" },
          label({ text: hint, class: () => (problem() ? "err" : "hint"), truncate: true, grow: 1 }),
          label({ text: () => (has() ? `${edit().crop.w} × ${edit().crop.h}` : ""), class: "hint" }),
        ),
        group({ x: 0, y: 0, w: 0, h: 0, clip: true, hidden: () => making() === "none" }, each(() => { const m = making(); return m === "none" ? [] : [m]; }, (k) => k, (k) => page(untrack(k)))),
        library.node,
      );
    },
  );
  effect(() => setSize(main.size()));
  windowReady();
  return {
    win: main,
    doc: () => untrack(store.id),
    picture: () => untrack(picture),
    empty: () => untrack(picture) === null && !store.canUndo(),
    closed: main.closed.then(() => (closing ? store.leave() : undefined)),
  };
}
