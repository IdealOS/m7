// Draw: a vector drawing app and whiteboard.
//
// On the left the drawings, most recently changed first. The one open has its tools
// over a canvas with no edges, and a panel for how things look (editor.ts). A drawing
// is a Drawing document, `{title, paper, shapes: {id: shape}, order: [id]}`, saved as it
// changes: shapes are kept by id, so edits on two devices merge shape by shape
// (shapes.ts, store.ts).

import style from "./style.css";
import {
  agoText, button, colorPicker, db, dialog, each, effect, hstack, installedPalettes, label, listStatus, memo, onCleanup, opens, openWindow, signal, split, virtualList, vstack, windowsKept,
  type AppAction, type AppWindow, type Doc,
} from "moxonkit";
import { type Editor, editor, titleField } from "./editor.ts";
import { DRAWING, titleOf } from "./shapes.ts";

const WIDTH = 1180;
const HEIGHT = 760;
/** The list's share of the window. */
const LIST = 0.17;
/** The panel beside the canvas, and what's over and under it. */
const PANEL = 236;
const BARS = 80;

const [openId, setOpenId] = signal<string | null>(null);
const [window, setWindow] = signal<AppWindow | null>(null);
const [now, setNow] = signal<Editor | null>(null);
let actions = (): AppAction[] => [];
/** One opened in the app, or open before a restart, comes before the last changed. */
let chosen = false;
const open = (id: string | null) => {
  chosen = true;
  setOpenId(id);
};

const kept = (await windowsKept())[0];
if (typeof kept === "string") open(kept);

const main = await openWindow(
  {
    title: "Draw",
    width: WIDTH,
    height: HEIGHT,
    style,
    keep: () => openId() ?? undefined,
    menu: [{ action: "new-document" }, { action: "draw.export-pdf" }, { action: "draw.fit" }, { action: "draw.delete-drawing" }],
    actions: () => [...actions(), ...(now()?.actions() ?? [])],
    onClose: () => {
      const e = now();
      if (!e?.unsaved()) return;
      void e.flush().finally(() => main.close());
      return false;
    },
  },
  () => {
    const drawings = db.live({ type: DRAWING, orderBy: [["$updated", "desc"]], limit: 2000, fields: ["title"] });
    onCleanup(() => drawings.close());
    const [problem, setProblem] = signal("");
    const [confirming, setConfirming] = signal(false);
    const [time, setTime] = signal(Date.now());
    const clock = setInterval(() => setTime(Date.now()), 60_000);
    onCleanup(() => clearInterval(clock));
    const fail = (e: Error) => setProblem(e.message);
    const picker = colorPicker({ palettes: installedPalettes() });

    const current = memo(() => drawings().find((d) => d.id === openId()));
    effect(() => {
      if (!chosen && drawings.ready()) open(drawings()[0]?.id ?? null);
    });
    /** The drawing just made: it opens ready to draw on. */
    let made: string | null = null;
    const create = async () => {
      made = (await db.put(DRAWING, { title: "", shapes: {}, order: [] })).id;
      open(made);
    };
    const remove = async () => {
      setConfirming(false);
      const id = openId();
      if (!id) return;
      open(drawings().find((d) => d.id !== id)?.id ?? null);
      await db.remove(id);
    };
    actions = () => [
      { id: "new-document", label: "New Drawing", run: () => void create().catch(fail) },
      { id: "draw.delete-drawing", label: "Delete Drawing…", enabled: current() !== undefined, run: () => setConfirming(true) },
    ];

    const row = (i: number) => {
      const d = () => drawings()[i];
      const text = (of: (d: Doc) => string) => () => (d() ? of(d()!) : "");
      return vstack(
        { gap: 1, padding: [5, 12], hidden: () => d() === undefined },
        label({ text: text((x) => titleOf(x.data)), truncate: true }),
        label({ text: text((x) => agoText(x.updated, time())), size: 12, color: "$muted", truncate: true }),
      );
    };
    const list = vstack(
      { grow: 1, class: "side" },
      hstack(
        { gap: 8, padding: [8, 10, 8, 12], align: "center" },
        label({ text: "Drawings", weight: "bold", grow: 1 }),
        button({ icon: "plus", class: "primary", onClick: () => void create().catch(fail) }),
      ),
      listStatus({ loading: drawings.loading, empty: () => (drawings.ready() && drawings().length === 0 ? "No drawings yet." : ""), padding: [4, 12] }),
      virtualList(
        {
          count: () => drawings().length,
          rowHeight: 44,
          grow: 1,
          selectable: "single",
          selected: () => {
            const i = drawings().findIndex((d) => d.id === openId());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const d = drawings()[rows[0] ?? -1];
            if (d && d.id !== openId()) open(d.id);
          },
        },
        row,
      ),
      label({ text: problem, class: "err", hidden: () => problem() === "" }),
    );

    const room = () => {
      const size = window()?.size() ?? { width: 0, height: 0 };
      return { w: size.width * (1 - LIST) - PANEL, h: size.height - BARS - 40 };
    };
    const one = (id: string) => {
      const e = editor({ id, picker, room, exportPdf: (canvas, title) => main.exportCanvas(canvas, { format: "pdf", title }) });
      setNow(e);
      if (id === made) setTimeout(e.focus, 0);
      onCleanup(() => setNow((was) => (was === e ? null : was)));
      return vstack(
        { grow: 1, h: "fill" },
        hstack({ padding: [6, 10, 0, 10], align: "center", class: "bar" }, titleField(id), button({ icon: "trash-2", class: "flat", onClick: () => setConfirming(true) })),
        e.node,
      );
    };
    const right = vstack(
      { grow: 1 },
      each(() => (current() ? [current()!.id] : []), (id) => id, (id) => one(id()), { grow: 1, hidden: () => current() === undefined }),
      vstack(
        { grow: 1, align: "center", justify: "center", gap: 12, hidden: () => current() !== undefined || !drawings.ready() },
        label({ text: "Sketch, diagram, or think out loud.", color: "$muted" }),
        button({ icon: "plus", label: "New Drawing", class: "primary", onClick: () => void create().catch(fail) }),
      ),
    );
    const confirm = dialog(
      { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 400 },
      label({ text: () => `Delete “${titleOf(current()?.data ?? {})}”?`, size: 18, weight: "bold" }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setConfirming(false) }),
        button({ label: "Delete", class: "danger", onClick: () => void remove().catch(fail) }),
      ),
    );
    return vstack({ grow: 1 }, split({ ratio: LIST, grow: 1 }, list, right), confirm, picker.node);
  },
);
setWindow(main);

const stop = opens.onOpen((doc, type) => {
  if (type !== DRAWING) return;
  open(doc);
  void main.raise();
});
// Still listening, it would go on with no window, and show what it was sent nowhere.
void main.closed.then(stop);
