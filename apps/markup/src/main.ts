// Markup: a simple editor for pictures, screenshots above all. Crop one, draw arrows,
// boxes and words on it, highlight it, blur what's private, and save it to Photos.
//
// What's drawn stays separate from the picture while it's here, so it can be moved or
// taken back (edit.ts). Saving exports a canvas of the part that's kept as a PNG, a pixel
// to a pixel: in that file it's all one picture, and nothing under a blur is left.
//
// Each picture sent here gets a window of its own (window.ts), so a new screenshot never
// takes the place of one being marked up.

import { db, opens, windowsKept, type Doc } from "moxonkit";
import { pictureOf } from "../../../sdk/src/picture.ts";
import { MARKUP, opened, restored, samePicture, worked } from "./edit.ts";
import { type MarkupWindow, openMarkup, type Opening } from "./window.ts";

/** How long to wait for the picture Markup was started for, before opening the last one. */
const NOTHING_AFTER_MS = 300;
/** How many edits are kept to come back to. */
const MOST_KEPT = 30;

const windows = new Set<MarkupWindow>();
/** The pictures on their way into a window, by document: sent twice, one opens once. */
const coming = new Map<string, Promise<void>>();
/** Windows on their way, or still to come back: Markup doesn't end meanwhile. */
let busy = 0;
let heard = false;

async function show(o: Opening): Promise<void> {
  const w = await openMarkup(o);
  windows.add(w);
  void w.closed.then(() => {
    windows.delete(w);
    quitIfDone();
  });
  for (const other of windows) if (other !== w && other.empty()) other.win.close();
}

/** The edits kept, the latest first. */
const kept = (): Promise<Doc[]> => db.query({ type: MARKUP, orderBy: [["$updated", "desc"]], limit: 200 });

/** Show picture `id`: in the window it's in already, as it was left last time, or in a
 * window of its own. */
async function openPicture(id: string): Promise<void> {
  try {
    const doc = await db.get(id);
    const picture = doc && pictureOf(doc.data);
    if (!picture) throw new Error("That picture couldn’t be opened.");
    const has = [...windows].find((w) => samePicture(w.picture(), picture));
    if (has) {
      await has.win.raise();
      return;
    }
    const before = (await kept()).find((d) => {
      const e = restored(d.data);
      if ([...windows].some((w) => w.doc() === d.id)) return false;
      return samePicture(e.picture, picture) && worked(e);
    });
    if (before) return await show({ source: { doc: before }, told: "This is how you left it. Undo won’t go further back." });
    await show({ source: { edit: opened(picture, typeof doc.data.caption === "string" ? doc.data.caption : "") }, from: id });
  } catch (e) {
    await show({ source: null, problem: (e as Error).message });
  }
}

const during = async (work: Promise<unknown>): Promise<void> => {
  busy++;
  try {
    await work;
  } catch (e) {
    console.error("Markup couldn't open a window:", (e as Error).message);
  } finally {
    busy--;
    quitIfDone();
  }
};

const stop = opens.onOpen((id, type) => {
  if (type !== "Image") return;
  heard = true;
  if (coming.has(id)) return;
  const work = openPicture(id).finally(() => coming.delete(id));
  coming.set(id, work);
  void during(work);
});

/** The windows there were before a restart, or the last edit when Markup is started for
 * no picture. */
async function start(): Promise<void> {
  const before = await windowsKept();
  const edits = await kept();
  for (const id of before) {
    const doc = edits.find((d) => d.id === id);
    if (doc) await show({ source: { doc } });
  }
  if (before.length === 0) await new Promise((done) => setTimeout(done, NOTHING_AFTER_MS));
  if (!heard && windows.size === 0) await show({ source: edits[0] ? { doc: edits[0] } : null });
  // Old ones go, but not one a window was opened with since.
  const old = edits.slice(MOST_KEPT).filter((d) => !before.includes(d.id) && ![...windows].some((w) => w.doc() === d.id));
  for (const d of old) await db.remove(d.id);
}
void during(start());

/** With no window left, stop listening, so Markup ends. Still listening, it would be sent
 * the next picture and show it nowhere. */
function quitIfDone(): void {
  if (windows.size === 0 && busy === 0) stop();
}
