// Reader: PDFs (Document documents), opened from Files, Mail or search, or with
// `osctl open DOC`. session shows each document in the Reader; each gets a
// window, its pages drawn by pdfd. Started from the launcher with nothing to
// open, it lists the PDFs in the library in a table (it may read every
// Document), and a double-click or Return opens one.

import {
  db,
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
  type AppWindow,
  type Sort,
} from "@idealos/sdk";
import { dayText } from "../../../sdk/src/date.ts";
import { openReader, type ReaderWindow } from "./reader.ts";
import { SHELF_FIELDS, shelfFrom, sortShelf } from "./shelf.ts";
import { places as remembered } from "./store.ts";
import style from "./style.css";

/** How long to wait for the document the Reader was started for before saying
 * there's nothing to show. */
const NOTHING_AFTER_MS = 800;

/** How tall the table's rows are. */
const ROW = 28;

const places = remembered();
/** The documents shown, by id: opening one again doesn't make a second window. */
const shown = new Map<string, Promise<ReaderWindow | undefined>>();
let hint: AppWindow | undefined;
let heard = false;

/** Show Document `doc` in a window of its own, or bring back the one it's in;
 * at `at`, a link's place (`page=3&text=...`), if given. */
function show(doc: string, at?: string): void {
  const place = links.parsePdfPlace(at);
  const had = shown.get(doc);
  if (had) {
    void had.then((r) => {
      if (!r) return;
      void r.win.raise();
      if (place) r.go(place);
    });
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
}

const stop = opens.onOpen(
  (doc, type, at) => {
    heard = true;
    if (type !== "Document") return;
    hint?.close();
    show(doc, at);
  },
  (error) => {
    if (error) console.error("Reader stopped hearing of documents:", error.message);
  },
);

setTimeout(() => {
  if (!heard && shown.size === 0) void showHint();
}, NOTHING_AFTER_MS);

/** The PDFs in the library, in a table: a double-click or Return opens one. It
 * stays open beside the documents opened from it, and follows the library as
 * PDFs come and go. */
async function showHint(): Promise<void> {
  hint = await openWindow({ title: "Reader", width: 860, height: 480, style }, () => {
    const docs = db.live({ type: "Document", fields: SHELF_FIELDS, limit: 2_000 });
    onCleanup(() => docs.close());
    const [sort, setSort] = signal<Sort>({ key: "title", dir: "asc" });
    // The document selected, not its row: it stays selected as rows move.
    const [selected, setSelected] = signal<string | undefined>(undefined);
    const entries = memo(() => shelfFrom(docs()));
    const shelf = memo(() => sortShelf(entries(), sort()));
    const empty = () => docs.ready() && entries().length === 0;
    return vstack(
      { grow: 1, padding: 20, gap: 10 },
      label({ text: "Documents", weight: "bold", size: 16 }),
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
          selectable: "single",
          selected: () => {
            const i = shelf().findIndex((e) => e.id === selected());
            return i < 0 ? [] : [i];
          },
          onSelectionChange: (rows) => setSelected(shelf()[rows[0] ?? -1]?.id),
          onActivate: (row) => {
            const e = shelf()[row];
            if (e) show(e.id);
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
    );
  });
  await hint.closed;
  hint = undefined;
  quitIfDone();
}

/** With no window left, stop listening, so the Reader ends. */
function quitIfDone(): void {
  if (shown.size === 0 && hint === undefined) stop();
}
