// Turning the plain-text notes there were before notes were Markdown into
// Markdown, once. Only their format changes, not their text. A note that's a file
// on a server, or that was imported, keeps its format.
//
// The first run writes down which notes to convert in a Setting, and takes each
// off as it's done. So a run that's cut short is finished by the next, a note set
// back to Plain text stays so, and notes made later are left alone.

import type { Doc } from "@idealos/sdk";
import { TYPE } from "./library.ts";

/** The Setting that keeps the notes still to convert, none once it's done. */
export const TO_CONVERT = "org.idealos.editor.markdown-notes";

/** What it needs of the SDK's `db`. */
export interface NotesDb {
  query(q: { type: string; where: Record<string, unknown>; fields?: string[]; orderBy?: [string, "asc" | "desc"][]; limit: number }): Promise<Doc[]>;
  put(type: string, data: Record<string, unknown>): Promise<Doc>;
  update(id: string, patch: Record<string, unknown>): Promise<Doc>;
}

/** The most a query gives. */
const MOST = 10_000;

const CONVERTIBLE = {
  $or: [{ format: "plain" }, { format: { $exists: false } }],
  remote: { $exists: false },
  // Where an imported document came from (importd).
  source: { $exists: false },
};

const idsIn = (value: unknown): string[] => (Array.isArray(value) ? value.filter((x) => typeof x === "string") : []);

/** Convert what's left to convert. Resolves to how many it converted. */
export async function convertNotes(db: NotesDb): Promise<number> {
  let setting = (await db.query({ type: "Setting", where: { key: TO_CONVERT }, limit: 1 }))[0];
  if (!setting) {
    // The one changed longest ago first: converting counts as a change, so the
    // list, most recently changed first, keeps its order.
    const notes = await db.query({ type: TYPE, where: CONVERTIBLE, fields: ["format"], orderBy: [["$updated", "asc"]], limit: MOST });
    setting = await db.put("Setting", { key: TO_CONVERT, value: notes.map((d) => d.id) });
  }
  const left = idsIn(setting.data.value);
  let converted = 0;
  while (left.length > 0) {
    const id = left[0];
    // Not if it's been deleted, or changed so it isn't one to convert.
    const [note] = await db.query({ type: TYPE, where: { $id: id, ...CONVERTIBLE }, fields: ["format"], limit: 1 });
    if (note) {
      await db.update(id, { format: "markdown" });
      converted++;
      // Two changed in the same millisecond could change places.
      await new Promise((r) => setTimeout(r, 2));
    }
    left.shift();
    await db.update(setting.id, { value: [...left] });
  }
  return converted;
}
