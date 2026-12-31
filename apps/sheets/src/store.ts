// The spreadsheet open, kept with its document: every edit is saved a moment after it's
// made, and what another window or device changes comes in, cell by cell.

import { db, effect, onCleanup, signal, untrack, type Doc } from "moxonkit";
import { countText } from "../../../sdk/src/count.ts";
import type { Area } from "./address.ts";
import { Calc } from "./calc.ts";
import { fromCsv } from "./csv.ts";
import { fromExcel, missing } from "./excel.ts";
import { type Edit, edited, redone, start, undone } from "./history.ts";
import { asData, type Change, changeOf, make, type Part, PARTS, patchFor, type Puts, readSheet, type Sheet } from "./sheet.ts";
import type { Scalar } from "./values.ts";

export const SPREADSHEET = "Spreadsheet";
/** How long an edit waits for more before it's saved. */
const PAUSE = 400;
/** The most a document may hold, as JSON: db takes a little more. */
const MAX_DATA = 900_000;

type Names = Record<Part, Set<string>>;
const none = (): Names => ({ cells: new Set(), looks: new Set(), widths: new Set() });

export interface Store {
  id: string;
  /** What the file it's a copy of had that it hasn't, until that's been read. */
  imported: () => string;
  /** The sheet as it is now. It's changed in place: this is heard when it is. */
  sheet: () => Sheet;
  /** What a cell comes to. */
  value: (name: string) => Scalar;
  /** Put these in it, as one edit made with `area` selected. False if they're there already. */
  edit: (puts: Puts, area: Area, run?: string) => boolean;
  /** Take back the last edit: what was selected for it, or null if there's none. */
  undo: () => Area | null;
  redo: () => Area | null;
  canUndo: () => boolean;
  canRedo: () => boolean;
  /** Whether there's something db doesn't have yet. */
  unsaved: () => boolean;
  /** Save what isn't. */
  flush: () => Promise<void>;
}

/** The sheet of the file a document was made of, if it hasn't been opened yet: the field
 * it's in, and what of it isn't here, in words: the document's `imported`, until it's been read. */
function fileIn(data: Record<string, unknown>): { field: "csv" | "excel"; sheet: Sheet; lost: string } | null {
  const { csv, excel } = data;
  if (typeof csv === "string") {
    const { sheet, rows, cols } = fromCsv(csv);
    const over = [rows && countText(rows, "row", "rows"), cols && countText(cols, "column", "columns")].filter(Boolean).join(" and ");
    return { field: "csv", sheet, lost: over && `Left out of this copy: ${over}, as the file is bigger than a spreadsheet can be.` };
  }
  if (typeof excel === "object" && excel !== null) {
    const given = excel as Record<string, unknown>;
    const { sheet, answers } = fromExcel(given);
    return { field: "excel", sheet, lost: missing(given, answers) };
  }
  return null;
}

/** Keeps `first`, the document as it was when it was opened. */
export function store(first: Doc, onProblem: (text: string) => void): Store {
  const { id } = first;
  const live = db.live({ type: SPREADSHEET, where: { $id: id }, limit: 1 });
  // One made of a file has what was in the file until it's first opened, which is now.
  let from = fileIn(first.data);
  const now = from?.sheet ?? readSheet(first.data);
  const calc = new Calc(now.cells);
  /** The sheet as db has it. */
  let saved = readSheet(first.data);
  /** What's been changed here that db may not have. */
  let pending = none();
  const [version, setVersion] = signal(0);
  const [history, setHistory] = signal(start);
  /** When db's copy was last changed, that this has seen. */
  let seen = first.updated;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let saving: Promise<void> | undefined;
  let failed = false;

  const changed = (names: Record<Part, readonly string[]>) => {
    if (names.cells.length) calc.changed(names.cells);
    if (PARTS.some((p) => names[p].length)) setVersion(untrack(version) + 1);
  };
  /** Take in db's copy, but for what's changed here and not saved. */
  const take = (doc: Doc) => {
    if (doc.updated < seen) return;
    seen = doc.updated;
    saved = readSheet(doc.data);
    const puts: { [P in Part]?: [string, never][] } = {};
    for (const part of PARTS) {
      const names = new Set([...now[part].keys(), ...saved[part].keys()]);
      puts[part] = [...names].filter((n) => !pending[part].has(n)).map((n) => [n, saved[part].get(n) as never]);
    }
    const change = changeOf(now, puts);
    if (change) changed(make(now, change));
  };
  effect(() => {
    const doc = live()[0];
    // One that comes while saving may be from before it: the save's answer has all.
    if (doc && !saving) untrack(() => take(doc));
  });

  const save = async () => {
    while (from || PARTS.some((p) => pending[p].size)) {
      const cells = patchFor(now, pending, saved);
      const patch = from ? { ...cells, [from.field]: null, ...(from.lost ? { imported: from.lost } : {}) } : cells;
      if (!patch) {
        pending = none();
        return;
      }
      if (JSON.stringify(asData(now)).length > MAX_DATA) throw new Error("This is too large to save as one spreadsheet. Undo, or move some of it to another.");
      const sent = pending;
      pending = none();
      let doc: Doc;
      try {
        doc = await db.update(id, patch);
      } catch (e) {
        for (const part of PARTS) for (const n of sent[part]) pending[part].add(n);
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
  const apply = (c: Change, back = false) => {
    const names = make(now, c, back);
    for (const part of PARTS) for (const n of names[part]) pending[part].add(n);
    changed(names);
    timer ??= setTimeout(() => void flush(), PAUSE);
  };
  const step = (to: typeof undone, back: boolean): Area | null => {
    const next = to(untrack(history));
    if (!next) return null;
    setHistory(next[1]);
    apply(next[0].change, back);
    return next[0].area;
  };
  if (from) {
    for (const part of PARTS) for (const n of now[part].keys()) pending[part].add(n);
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
    sheet: () => (version(), now),
    value: (name) => (version(), calc.value(name)),
    edit: (puts, area, run) => {
      const change = changeOf(now, puts);
      if (!change) return false;
      const e: Edit = { change, area, run };
      setHistory(edited(untrack(history), e));
      apply(change);
      return true;
    },
    undo: () => step(undone, true),
    redo: () => step(redone, false),
    canUndo: () => history().past.length > 0,
    canRedo: () => history().future.length > 0,
    unsaved: () => from !== null || PARTS.some((p) => pending[p].size > 0) || saving !== undefined,
    flush,
  };
}
