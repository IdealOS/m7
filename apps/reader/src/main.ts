// Reader: PDFs (Document documents), opened from Files, Mail or search, or with
// `osctl open DOC`. session shows each document in the Reader and grants it read
// access to that one document only; each gets a window, its pages drawn by pdfd.
// Started from the launcher with nothing to open, it says where documents come
// from.

import { label, openWindow, opens, vstack, type AppWindow } from "@idealos/sdk";
import { openReader } from "./reader.ts";
import { places as remembered } from "./store.ts";
import style from "./style.css";

/** How long to wait for the document the Reader was started for before saying
 * there's nothing to show. */
const NOTHING_AFTER_MS = 800;

const places = remembered();
/** The documents shown, by id: opening one again doesn't make a second window. */
const shown = new Map<string, Promise<AppWindow | undefined>>();
let hint: AppWindow | undefined;
let heard = false;

const stop = opens.onOpen(
  (doc, type) => {
    heard = true;
    if (type !== "Document" || shown.has(doc)) return;
    hint?.close();
    const win = openReader(doc, places).catch((e: unknown) => {
      console.error("Reader couldn't show a document:", e instanceof Error ? e.message : e);
      return undefined;
    });
    shown.set(doc, win);
    void win.then(async (w) => {
      if (w) await w.closed;
      shown.delete(doc);
      quitIfDone();
    });
  },
  (error) => {
    if (error) console.error("Reader stopped hearing of documents:", error.message);
  },
);

setTimeout(() => {
  if (!heard && shown.size === 0) void showHint();
}, NOTHING_AFTER_MS);

async function showHint(): Promise<void> {
  hint = await openWindow({ title: "Reader", width: 420, height: 140, style }, () =>
    vstack(
      { grow: 1, padding: 20, gap: 6, justify: "center" },
      label({ text: "No document is open", weight: "bold", size: 16 }),
      label({ text: "Open a PDF from Files, or one attached to an email.", color: "$muted", max_w: 380 }),
    ),
  );
  await hint.closed;
  hint = undefined;
  quitIfDone();
}

/** With no window left, stop listening, so the Reader ends. */
function quitIfDone(): void {
  if (shown.size === 0 && hint === undefined) stop();
}
