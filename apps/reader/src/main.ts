// Reader: PDFs (Document documents), opened from Files, Mail or search, or with
// `osctl open DOC`. session shows each document in the Reader; each gets a
// window, its pages drawn by pdfd. Started from the launcher with nothing to
// open, it lists the PDFs in the library in a table (it may read every
// Document), and a double-click or Return opens one. Those selected can be
// deleted there, with Undo, or for good, files and all, once the user agrees.

import {
  button,
  db,
  deleting,
  eraseChoice,
  hstack,
  label,
  links,
  memo,
  nextSort,
  onCleanup,
  openWindow,
  opens,
  signal,
  table,
  vstack,
  windowsKept,
  type AppAction,
  type AppWindow,
  type Sort,
} from "moxonkit";
import { dayText } from "../../../sdk/src/date.ts";
import { openReader, type ReaderWindow } from "./reader.ts";
import { SHELF_FIELDS, shelfFrom, sortShelf } from "./shelf.ts";
import { docKept } from "./places.ts";
import { places as remembered } from "./store.ts";
import style from "./style.css";

/** How long to wait for the document the Reader was started for before saying
 * there's nothing to show. */
const NOTHING_AFTER_MS = 800;

/** How tall the table's rows are. */
const ROW = 28;

const OPEN = "Open";

const places = remembered();
/** The documents shown, by id: opening one again doesn't make a second window. */
const shown = new Map<string, Promise<ReaderWindow | undefined>>();
let hint: AppWindow | undefined;
let heard = false;
/** The windows from before a restart are being opened again. */
let returning = false;

/** Show Document `doc` in a window of its own, or bring back the one it's in;
 * at `at`, a link's place (`page=3&text=...`), if given. Resolves once it's open. */
async function show(doc: string, at?: string): Promise<void> {
  const place = links.parsePdfPlace(at);
  const had = shown.get(doc);
  if (had) {
    const r = await had;
    if (!r) return;
    void r.win.raise();
    if (place) r.go(place);
    return;
  }
  const win = openReader(doc, places, place).catch((e: unknown) => {
    console.error("Reader couldn't show a document:", e instanceof Error ? e.message : e);
    return undefined;
  });
  shown.set(doc, win);
  void win.then(async (w) => {
    if (w) await w.win.closed;
    shown.delete(doc);
    quitIfDone();
  });
  await win;
}

/** Close Document `doc`'s window, if it has one. */
function close(doc: string): void {
  void shown.get(doc)?.then((r) => r?.win.close());
}

const stop = opens.onOpen(
  (doc, type, at) => {
    heard = true;
    if (type !== "Document") return;
    hint?.close();
    void show(doc, at);
  },
  (error) => {
    if (error) console.error("Reader stopped hearing of documents:", error.message);
  },
);

void comeBack().then(() => {
  setTimeout(() => {
    if (!heard && shown.size === 0 && hint === undefined) void showHint();
  }, NOTHING_AFTER_MS);
});

/** After a restart, show the documents that were open, each at the page it was
 * left at, and the list if that was too. One at a time, in the order they were
 * opened, as that's how each window finds its place. */
async function comeBack(): Promise<void> {
  const docs = (await windowsKept()).map(docKept);
  // The list alone is what the Reader opens anyway.
  if (docs.every((d) => d === undefined)) return;
  returning = true;
  for (const doc of docs) {
    if (doc !== undefined) await show(doc);
    else if (hint === undefined) await showHint();
  }
  returning = false;
  quitIfDone();
}

/** The PDFs in the library, in a table: a double-click or Return opens one. It
 * stays open beside the documents opened from it, and follows the library as
 * PDFs come and go. */
async function showHint(): Promise<void> {
  let actions: () => AppAction[] = () => [];
  const menu = [{ action: "undo" }, { action: "reader.delete" }];
  hint = await openWindow({ title: "Reader", width: 860, height: 480, style, menu, actions: () => actions() }, () => {
    const docs = db.live({ type: "Document", fields: SHELF_FIELDS, limit: 2_000 });
    onCleanup(() => docs.close());
    const [sort, setSort] = signal<Sort>({ key: "title", dir: "asc" });
    // The documents selected, not their rows: they stay selected as rows move.
    const [selected, setSelected] = signal<readonly string[]>([]);
    const entries = memo(() => shelfFrom(docs()));
    const shelf = memo(() => sortShelf(entries(), sort()));
    const empty = () => docs.ready() && entries().length === 0;
    const picks = () => shelf().filter((e) => selected().includes(e.id));
    const bin = deleting({
      type: "Document",
      one: "document",
      many: "documents",
      gone: (ids) => setSelected(selected().filter((id) => !ids.includes(id))),
      back: setSelected,
      // Its pages can't be drawn without its file.
      erase: (ids) => ids.forEach(close),
    });
    actions = () => [
      { id: "reader.delete", label: "Delete", enabled: picks().length > 0, run: () => bin.remove(picks()) },
      { id: "undo", enabled: bin.canUndo(), run: bin.undo },
    ];
    return vstack(
      { grow: 1, padding: 20, gap: 10 },
      hstack(
        { align: "center" },
        label({ text: "Documents", weight: "bold", size: 16, grow: 1 }),
        button({ icon: "trash-2", label: "Delete", hidden: () => picks().length === 0, onClick: () => bin.remove(picks()) }),
      ),
      bin.notice(),
      label({
        text: () => (docs.error() ? "The library can't be read." : "No PDFs in the library yet. Import some with Files, or open one attached to an email."),
        color: "$muted",
        max_w: 420,
        hidden: () => !empty() && !docs.error(),
      }),
      table(
        {
          count: () => shelf().length,
          rowHeight: ROW,
          grow: 1,
          striped: true,
          hidden: empty,
          columns: [
            { key: "name", title: "Name", width: 160, grow: 1, sortable: true },
            { key: "title", title: "Title", width: 180, grow: 1, sortable: true },
            { key: "created", title: "Created", width: 110, sortable: true },
            { key: "pages", title: "Pages", width: 70, align: "right", sortable: true },
            { key: "tags", title: "Tags", width: 150, sortable: true },
          ],
          sort,
          onSort: (key) => setSort((s) => nextSort(s, key)),
          selectable: "multiple",
          selected: () => shelf().flatMap((e, i) => (selected().includes(e.id) ? [i] : [])),
          onSelectionChange: (rows) => setSelected(rows.flatMap((i) => shelf()[i]?.id ?? [])),
          contextMenu: () => [OPEN, { action: "reader.delete" }, eraseChoice(bin.synced())],
          onContextMenu: (what) => {
            if (what === OPEN) for (const e of picks()) void show(e.id);
            else if (what === eraseChoice(bin.synced())) bin.ask(picks());
          },
          onActivate: (row) => {
            const e = shelf()[row];
            if (e) void show(e.id);
          },
        },
        (i) => {
          const e = () => shelf()[i];
          const day = () => e()?.created;
          return hstack(
            { align: "center" },
            // $text said outright: a colour only inherited from a selected row
            // stays the selection's when the list loses the focus.
            label({ text: () => e()?.name ?? "", color: "$text", truncate: true }),
            label({ text: () => e()?.title ?? "", color: "$text", truncate: true }),
            label({ text: () => (day() === undefined ? "" : dayText(day()!)), color: "$muted", truncate: true }),
            label({ text: () => String(e()?.pages ?? ""), color: "$muted", align: "right", truncate: true }),
            label({ text: () => e()?.tags ?? "", color: "$muted", truncate: true }),
          );
        },
      ),
      bin.dialog(),
    );
  });
  void hint.closed.then(() => {
    hint = undefined;
    quitIfDone();
  });
}

/** With no window left, stop listening, so the Reader ends. */
function quitIfDone(): void {
  if (shown.size === 0 && hint === undefined && !returning) stop();
}
