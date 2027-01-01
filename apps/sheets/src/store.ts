// The spreadsheet open, kept with its document: every edit is saved a moment after it's
// made, and what another window or device changes comes in, cell by cell.

import { db, effect, onCleanup, signal, untrack, type Doc } from "moxonkit";
import { countText } from "../../../sdk/src/count.ts";
import type { Area } from "./address.ts";
import { Calc } from "./calc.ts";
import { fromCsv } from "./csv.ts";
import { fromExcel, missing } from "./excel.ts";
import { allOf, type Book, type BookChange, bookChangeOf, bookData, bookOf, bookPatch, type BookPuts, called, copyOf, type Done, idsOf, incoming, isNothing, makeBook, note, nothing, readBook } from "./book.ts";
import { type Edit, edited, redone, start, undone } from "./history.ts";
import { type Lines, PARTS, type Sheet } from "./sheet.ts";
import type { Scalar } from "./values.ts";

export const SPREADSHEET = "Spreadsheet";
/** How long an edit waits for more before it's saved. */
const PAUSE = 400;
/** The most a document may hold, as JSON: db takes a little more. */
const MAX_DATA = 900_000;

export interface Store {
  id: string;
  /** What the file it's a copy of had that it hasn't, until that's been read. */
  imported: () => string;
  /** All its sheets. They're changed in place: this is heard when they are. */
  book: () => Book;
  /** The id of the sheet that's shown, and that sheet. */
  tab: () => string;
  sheet: () => Sheet;
  show: (tab: string) => void;
  /** What a cell comes to, on the sheet that's shown or the one with id `tab`. */
  value: (name: string, tab?: string) => Scalar;
  /** Put these in it, as one edit made with `area` selected. False if they're there already. */
  edit: (puts: BookPuts, area: Area, run?: string, lines?: Lines) => boolean;
  /** Take back the last edit: the sheet it was made on and what was selected there, or null
   * if there's none. */
  undo: () => Pick<Edit, "tab" | "area" | "lines"> | null;
  redo: () => Pick<Edit, "tab" | "area" | "lines"> | null;
  canUndo: () => boolean;
  canRedo: () => boolean;
  /** Whether there's something db doesn't have yet. */
  unsaved: () => boolean;
  /** Save what isn't. */
  flush: () => Promise<void>;
}

/** What was in the file a document was made of, if it hasn't been opened yet: the field
 * it's in, and what of it isn't here, in words: the document's `imported`, until it's been read. */
function fileIn(data: Record<string, unknown>): { field: "csv" | "excel"; book: Book; lost: string } | null {
  const { csv, excel } = data;
  if (typeof csv === "string") {
    const { sheet, rows, cols } = fromCsv(csv);
    const over = [rows && countText(rows, "row", "rows"), cols && countText(cols, "column", "columns")].filter(Boolean).join(" and ");
    return { field: "csv", book: bookOf(sheet), lost: over && `Left out of this copy: ${over}, as the file is bigger than a spreadsheet can be.` };
  }
  if (typeof excel === "object" && excel !== null) {
    const given = excel as Record<string, unknown>;
    const { book, answers, charts } = fromExcel(given);
    return { field: "excel", book, lost: missing(given, answers, charts) };
  }
  return null;
}

/** Keeps `first`, the document as it was when it was opened. */
export function store(first: Doc, onProblem: (text: string) => void): Store {
  const { id } = first;
  const live = db.live({ type: SPREADSHEET, where: { $id: id }, limit: 1 });
  // One made of a file has what was in the file until it's first opened, which is now.
  let from = fileIn(first.data);
  const now = from ? from.book : readBook(first.data);
  const calc = new Calc(now.sheets, (name) => called(now, name));
  /** It as db has it. */
  let saved = from ? readBook(first.data) : copyOf(now);
  /** What's been changed here that db may not have. */
  let pending = nothing();
  const [chosen, setChosen] = signal(idsOf(now)[0]!);
  const [version, setVersion] = signal(0);
  const [history, setHistory] = signal(start);
  /** When db's copy was last changed, that this has seen. */
  let seen = first.updated;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;
  let failed = false;

  /** The one that's shown: the first, if the one chosen has gone. */
  const tab = () => (version(), now.tabs.has(chosen()) ? chosen() : idsOf(now)[0]!);

  const changed = (done: Done) => {
    if (done.tabs.length) calc.again();
    else for (const [id, names] of done.sheets) if (names.cells.length) calc.changed(names.cells, id);
    if (done.tabs.length || [...done.sheets.values()].some((names) => PARTS.some((p) => names[p].length))) setVersion(untrack(version) + 1);
  };
  /** Take in db's copy, but for what's changed here and not saved. */
  const take = (doc: Doc) => {
    if (doc.updated < seen) return;
    seen = doc.updated;
    saved = readBook(doc.data);
    const change = bookChangeOf(now, incoming(now, saved, pending));
    if (change) changed(makeBook(now, change));
  };
  effect(() => {
    const doc = live()[0];
    // One that comes while saving may be from before it: the save's answer has all.
    // The first is what it was opened with, unless it's been changed since.
    if (doc && !saving && !(doc.updated === first.updated && seen === first.updated)) untrack(() => take(doc));
  });

  const save = async () => {
    while (from || !isNothing(pending)) {
      const cells = bookPatch(now, pending, saved);
      const patch = from ? { ...cells, [from.field]: null, ...(from.lost ? { imported: from.lost } : {}) } : cells;
      if (!patch) {
        pending = nothing();
        return;
      }
      if (JSON.stringify(bookData(now)).length > MAX_DATA) throw new Error("This is too large to save as one spreadsheet. Undo, or move some of it to another.");
      const sent = pending;
      pending = nothing();
      let doc: Doc;
      try {
        doc = await db.update(id, patch);
      } catch (e) {
        note(pending, sent);
        throw e;
      }
      from = null;
      take(doc);
      // Only what a save said goes: what else there is to say stays until it's dismissed.
      if (failed) onProblem("");
      failed = false;
    }
  };
  const flush = (): Promise<void> => {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
    saving ??= save()
      .catch((e: Error) => {
        failed = true;
        onProblem(`Couldn't save: ${e.message}`);
      })
      .finally(() => {
        saving = undefined;
      });
    return saving;
  };
  const apply = (c: BookChange, back = false) => {
    const done = makeBook(now, c, back);
    note(pending, done);
    changed(done);
    timer ??= setTimeout(() => void flush(), PAUSE);
  };
  const step = (to: typeof undone, back: boolean): Edit | null => {
    const next = to(untrack(history));
    if (!next) return null;
    setHistory(next[1]);
    apply(next[0].change, back);
    return next[0];
  };
  if (from) {
    note(pending, allOf(now));
    void flush();
  }
  onCleanup(() => {
    void flush();
    live.close();
  });

  return {
    id,
    imported: () => {
      const text = live()[0]?.data["imported"];
      return typeof text === "string" ? text : "";
    },
    book: () => (version(), now),
    tab,
    sheet: () => now.sheets.get(tab())!,
    show: setChosen,
    value: (name, on) => (version(), calc.value(name, on ?? tab())),
    edit: (puts, area, run, lines) => {
      const change = bookChangeOf(now, puts);
      if (!change) return false;
      const e: Edit = { change, tab: untrack(tab), area, run, lines };
      setHistory(edited(untrack(history), e));
      apply(change);
      return true;
    },
    undo: () => step(undone, true),
    redo: () => step(redone, false),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    unsaved: () => from !== null || !isNothing(pending) || saving !== undefined,
    flush,
  };
}
