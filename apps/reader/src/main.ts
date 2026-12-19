// Reader: PDFs (Document documents), opened from Files, Mail or search, or with
// `osctl open DOC`. session shows each document in the Reader; each gets a
// window, its pages drawn by pdfd. Started from the launcher with nothing to
// open, it lists the PDFs in the library (it may read every Document), and one
// click opens one.

import { button, db, each, hstack, label, links, memo, onCleanup, openWindow, opens, scroll, vstack, type AppWindow } from "@idealos/sdk";
import { openReader, type ReaderWindow } from "./reader.ts";
import { SHELF_FIELDS, shelfFrom } from "./shelf.ts";
import { places as remembered } from "./store.ts";
import style from "./style.css";

/** How long to wait for the document the Reader was started for before saying
 * there's nothing to show. */
const NOTHING_AFTER_MS = 800;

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

/** The PDFs in the library, each a button that opens it. It stays open beside
 * the documents opened from it, and follows the library as PDFs come and go. */
async function showHint(): Promise<void> {
  hint = await openWindow({ title: "Reader", width: 460, height: 440, style }, () => {
    const docs = db.live({ type: "Document", fields: SHELF_FIELDS, limit: 2_000 });
    onCleanup(() => docs.close());
    const shelf = memo(() => shelfFrom(docs()));
    const empty = () => docs.ready() && shelf().length === 0;
    return vstack(
      { grow: 1, padding: 20, gap: 10 },
      label({ text: "Documents", weight: "bold", size: 16 }),
      label({
        text: () => (docs.error() ? "The library can't be read." : "No PDFs in the library yet. Import some with Files, or open one attached to an email."),
        color: "$muted",
        max_w: 420,
        hidden: () => !empty() && !docs.error(),
      }),
      scroll(
        { grow: 1, gap: 2, hidden: empty },
        each(
          shelf,
          (e) => e.id,
          (e) =>
            hstack(
              { gap: 8, align: "center" },
              button({ label: () => e().title, icon: "file-text", onClick: () => show(e().id) }),
              label({ text: () => e().detail, color: "$muted", size: 12 }),
            ),
        ),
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
