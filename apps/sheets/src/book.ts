// A spreadsheet: its sheets, each with the name and the place its tab has. They're kept by
// an id, so one that's renamed on one device while it's written in on another is the same
// sheet, but formulas name them as people do: `Costs!B4`. An edit can change several, as
// formulas on the others follow what's done to one.

import { type Area, areaName, COLUMNS, holds, nameOf, type Place, placeOf, ROWS } from "./address.ts";
import { entryOf, inside } from "./blocks.ts";
import { type Cell, isFormula, MAIN } from "./calc.ts";
import { type Ref, rewritten, type Target } from "./formula.ts";
import { areaNamed, asData, type Change, changeOf, type Clip, empty, type Fields, fields, following, type Lines, make, moved, namesIn, ownLooks, PARTS, type Part, patchFor, type Puts, readSheet, same, type Sheet, split, type Was } from "./sheet.ts";

export interface Tab {
  readonly name: string;
  /** Tabs go by this, and those with the same by their ids. */
  readonly order: number;
}
/** The two have the same ids, and there's always one. */
export interface Book {
  readonly tabs: Map<string, Tab>;
  readonly sheets: Map<string, Sheet>;
}
type Both<T> = readonly [before: T | undefined, after: T | undefined];
export interface BookChange {
  /** A sheet that's new has nothing before, and one that's deleted nothing after. */
  readonly tabs: ReadonlyMap<string, Both<Tab>>;
  readonly sheets: ReadonlyMap<string, Change>;
}
/** What's to be put where. A tab that's undefined is deleted, with its sheet. */
export interface BookPuts {
  readonly tabs?: Iterable<readonly [id: string, tab: Tab | undefined]>;
  readonly sheets?: Iterable<readonly [id: string, puts: Puts]>;
}

const compare = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
const like = (name: string) => name.toLowerCase();
/** The ids of its sheets, first to last. */
export const idsOf = (b: Book): string[] => [...b.tabs].sort(([a, x], [c, y]) => x.order - y.order || compare(a, c)).map(([id]) => id);
/** The sheet called `name`, in capitals or not. */
export const called = (b: Book, name: string): string | undefined => idsOf(b).find((id) => like(b.tabs.get(id)!.name) === like(name));

// --- Names --------------------------------------------------------------------------------

/** The longest a sheet's name can be, as in Excel. */
export const LONGEST = 31;
/** A name that's not taken: `base` and a number. */
export function unused(b: Book, base = "Sheet", from = b.tabs.size + 1): string {
  for (let n = from; ; n++) if (called(b, `${base} ${n}`) === undefined) return `${base} ${n}`;
}
/** Why sheet `id` can't be called `name`, or null if it can. */
export function wrongName(b: Book, id: string, name: string): string | null {
  if (name === "") return "A sheet needs a name.";
  if (name.length > LONGEST) return `A sheet's name can have ${LONGEST} letters at most.`;
  if (/[[\]:*?/\\\p{Cc}]/u.test(name) || name.startsWith("'") || name.endsWith("'")) return "A sheet's name can't have : * ? / \\ [ or ] in it, or a ' at either end.";
  if (like(name) === "history") return "Excel keeps the name History for itself.";
  const other = called(b, name);
  return other !== undefined && other !== id ? `There's a sheet called ${b.tabs.get(other)!.name} already.` : null;
}

// --- Changes ------------------------------------------------------------------------------

/** The change that puts `puts` in `b`, or null if it's all there already. */
export function bookChangeOf(b: Book, puts: BookPuts): BookChange | null {
  const tabs = new Map<string, Both<Tab>>();
  for (const [id, tab] of puts.tabs ?? []) if (!same(b.tabs.get(id), tab)) tabs.set(id, [b.tabs.get(id), tab]);
  const sheets = new Map<string, Change>();
  for (const [id, p] of puts.sheets ?? []) {
    const change = changeOf(b.sheets.get(id) ?? empty(), p);
    if (change) sheets.set(id, change);
  }
  return tabs.size || sheets.size ? { tabs, sheets } : null;
}
export interface Done {
  readonly tabs: string[];
  readonly sheets: Map<string, Record<Part, string[]>>;
}
/** Make `c` in `b`, or take it back, as `make` does in a sheet. Returns what was changed. */
export function makeBook(b: Book, c: BookChange, back = false): Done {
  const done: Done = { tabs: [], sheets: new Map() };
  const gone: string[] = [];
  for (const [id, [before, after]] of c.tabs) {
    const [from, to] = back ? [after, before] : [before, after];
    const now = b.tabs.get(id);
    if (!to) {
      if (now) gone.push(id);
    } else if (same(now, from)) {
      b.tabs.set(id, to);
      if (!now) b.sheets.set(id, empty());
      done.tabs.push(id);
    }
  }
  for (const [id, change] of c.sheets) {
    const sheet = b.sheets.get(id);
    if (sheet) done.sheets.set(id, make(sheet, change, back));
  }
  for (const id of gone) {
    // There's always one.
    if (b.tabs.size === 1) break;
    b.tabs.delete(id);
    b.sheets.delete(id);
    done.tabs.push(id);
  }
  return done;
}

/** Each formula of `b` with what it names changed by `to`, which is told what sheet the
 * formula's on. */
function followed(b: Book, to: (t: Target, on: string) => Target | null): [string, Puts][] {
  return [...b.sheets].map(([id, s]) => {
    const cells = [...s.cells].flatMap(([name, c]) => (isFormula(c) ? [[name, rewritten(c, (t) => to(t, id))] as const] : []));
    return [id, { cells }];
  });
}
/** What sheet `t`, in a formula on sheet `on`, is of. */
const sheetOf = (b: Book, t: Target, on: string) => (t.sheet === undefined ? on : called(b, t.sheet));

export function added(b: Book, id: string): BookPuts {
  return { tabs: [[id, { name: unused(b), order: Math.max(...[...b.tabs.values()].map((t) => t.order)) + 1 }]] };
}
/** Sheet `id` called `name`, in the formulas that name it too. */
export function renamed(b: Book, id: string, name: string): BookPuts {
  return { tabs: [[id, { ...b.tabs.get(id)!, name }]], sheets: followed(b, (t) => (t.sheet !== undefined && called(b, t.sheet) === id ? { ...t, sheet: name } : t)) };
}
/** Sheet `id` gone. Formulas that named it say so. */
export function deleted(b: Book, id: string): BookPuts {
  const s = b.sheets.get(id)!;
  const rest = followed(b, (t, on) => (sheetOf(b, t, on) === id ? null : t)).filter(([on]) => on !== id);
  // All of it's said, so it can be put back.
  const all = Object.fromEntries(PARTS.map((p) => [p, [...s[p].keys()].map((n) => [n, undefined] as const)])) as Puts;
  return { tabs: [[id, undefined]], sheets: [...rest, [id, all]] };
}
/** Sheet `id`'s tab moved `by` places along. */
export function shuffled(b: Book, id: string, by: number): BookPuts {
  const ids = idsOf(b);
  const from = ids.indexOf(id);
  const to = Math.max(0, Math.min(ids.length - 1, from + by));
  ids.splice(to, 0, ...ids.splice(from, 1));
  return { tabs: ids.map((each, order) => [each, { ...b.tabs.get(each)!, order }]) };
}

/** Rows or columns put in sheet `id` or taken out of it, as `moved` does. */
export function movedIn(b: Book, id: string, l: Lines): BookPuts | null {
  const follow = following(l);
  const mine = (t: Target, on: string) => (sheetOf(b, t, on) === id ? follow(t) : t);
  const puts = moved(b.sheets.get(id)!, l, (t) => mine(t, id));
  return puts && { sheets: [...followed(b, mine).filter(([on]) => on !== id), [id, puts]] };
}

/** What was cut from sheet `home` put at `at` on sheet `to`. Formulas that name cells in
 * it, its own and all the rest, go on naming them where they are now. */
export function cutTo(b: Book, from: Clip, home: string, to: string, at: Place): BookPuts {
  const { area } = from;
  const [rows, cols] = [at.row - area.top, at.col - area.left];
  const ref = (r: Ref): Ref => ({ ...r, row: r.row + rows, col: r.col + cols });
  const inIt = (r: Ref) => holds(area, r.row, r.col);
  const fits = (r: Ref) => r.row < ROWS && r.col < COLUMNS;
  /** `t`, in a formula that was on sheet `was` and is on sheet `now`. */
  const follow = (t: Target, was: string, now: string): Target | null => {
    const on = sheetOf(b, t, was);
    if (on === undefined) return t;
    const goes = on === home && (t.kind === "cell" ? inIt(t.at) : !t.columns && inIt(t.from) && inIt(t.to));
    if (goes && !(t.kind === "cell" ? fits(ref(t.at)) : fits(ref(t.from)) && fits(ref(t.to)))) return null;
    const next: Target = !goes ? t : t.kind === "cell" ? { ...t, at: ref(t.at) } : { ...t, from: ref(t.from), to: ref(t.to) };
    const there = goes ? to : on;
    // It says which sheet if it did, or has to.
    if (there === on && was === now) return next;
    const { sheet: _, ...place } = next;
    return there === now ? place : { ...place, sheet: b.tabs.get(there)!.name };
  };
  const again = (c: Cell): Cell => (isFormula(c) ? rewritten(c, (t) => follow(t, home, to)) : c);
  const puts = new Map<string, { cells: (readonly [string, Was])[]; looks: (readonly [string, Was])[]; merged: (readonly [string, Was])[]; charts: (readonly [string, Was])[] }>();
  for (const [id, p] of followed(b, (t, on) => follow(t, on, on))) puts.set(id, { cells: [...p.cells!], looks: [], merged: [], charts: [] });
  // It may be back where it was, if the cut's been undone.
  const left = puts.get(home);
  for (const name of from.cells.keys()) left?.cells.push([name, undefined]);
  for (const name of from.looks.keys()) left?.looks.push([name, undefined]);
  for (const a of from.merged) left?.merged.push([entryOf(a)[0], undefined]);
  const into = puts.get(to)!;
  const shift = (a: Area): Area => ({ top: a.top + rows, left: a.left + cols, bottom: a.bottom + rows, right: a.right + cols });
  into.merged.push(...split(b.sheets.get(to)!, shift(area)).merged!);
  for (const a of from.merged.map(shift)) if (a.bottom < ROWS && a.right < COLUMNS) into.merged.push(entryOf(a));
  // A chart of cells that are all in it goes on being of them, if they're on its sheet still.
  if (home === to) {
    for (const [id, c] of b.sheets.get(to)!.charts) {
      const [a, now] = [areaNamed(c.of), shift(areaNamed(c.of))];
      if (inside(a, area) && now.bottom < ROWS && now.right < COLUMNS) into.charts.push([id, { ...c, of: areaName(now) }]);
    }
  }
  for (const name of namesIn(area)) {
    const p = placeOf(name)!;
    if (p.row + rows >= ROWS || p.col + cols >= COLUMNS) continue;
    const there = nameOf(p.row + rows, p.col + cols);
    const c = from.cells.get(name);
    into.cells.push([there, c === undefined ? undefined : again(c)]);
    into.looks.push(...ownLooks(b.sheets.get(to)!, [[there, from.looks.get(name)]]));
  }
  return { sheets: puts };
}

// --- Reading and saving -------------------------------------------------------------------

/** The spreadsheet a document holds. A sheet with no name but the first is what's left of
 * one that was deleted while it was written in. */
export function readBook(data: Fields): Book {
  const b: Book = { tabs: new Map(), sheets: new Map() };
  const given = Object.entries(fields(data["sheets"])).map(([id, v]) => [id, fields(v)] as const);
  const good = given.filter(([id, f]) => id === MAIN || (typeof f["name"] === "string" && f["name"] !== ""));
  const order = (f: Fields) => (typeof f["order"] === "number" && Number.isFinite(f["order"]) ? f["order"] : 0);
  good.sort(([a, x], [c, y]) => order(x) - order(y) || compare(a, c));
  for (const [id, f] of good.length ? good : [[MAIN, {}] as const]) {
    const name = typeof f["name"] === "string" && f["name"] !== "" ? f["name"] : "Sheet 1";
    // Two can be given the same name on two devices.
    b.tabs.set(id, { name: called(b, name) === undefined ? name : unused(b, name, 2), order: order(f) });
    b.sheets.set(id, readSheet(f));
  }
  return b;
}
/** One that's the same, and that changing the first leaves as it is. */
export const copyOf = (b: Book): Book => ({
  tabs: new Map(b.tabs),
  sheets: new Map([...b.sheets].map(([id, s]) => [id, { cells: new Map(s.cells), looks: new Map(s.looks), columns: new Map(s.columns), widths: new Map(s.widths), frozen: new Map(s.frozen), merged: new Map(s.merged), charts: new Map(s.charts) }])),
});
export const bookOf = (sheet: Sheet): Book => ({ tabs: new Map([[MAIN, { name: "Sheet 1", order: 0 }]]), sheets: new Map([[MAIN, sheet]]) });
/** The document's fields for a spreadsheet as it is. */
export const bookData = (b: Book): Fields => ({ sheets: Object.fromEntries([...b.tabs].map(([id, tab]) => [id, { ...tab, ...asData(b.sheets.get(id)!) }])) });

/** What's been changed: which tabs, and what in each sheet. */
export interface Pending {
  readonly tabs: Set<string>;
  readonly sheets: Map<string, Record<Part, Set<string>>>;
}
export const nothing = (): Pending => ({ tabs: new Set(), sheets: new Map() });
export const isNothing = (p: Pending): boolean => p.tabs.size === 0 && p.sheets.size === 0;
/** `also` is changed too. */
export function note(p: Pending, also: { readonly tabs: Iterable<string>; readonly sheets: ReadonlyMap<string, Readonly<Record<Part, Iterable<string>>>> }) {
  for (const id of also.tabs) p.tabs.add(id);
  for (const [id, names] of also.sheets) {
    const all = p.sheets.get(id) ?? { cells: new Set(), looks: new Set(), columns: new Set(), widths: new Set(), frozen: new Set(), merged: new Set(), charts: new Set() };
    for (const part of PARTS) for (const n of names[part]) all[part].add(n);
    if (PARTS.some((part) => all[part].size)) p.sheets.set(id, all);
  }
}
/** The merge patch that saves what's `pending` in `b` over `old`, a copy of what's saved. */
export function bookPatch(b: Book, pending: Pending, old: Book): Fields | null {
  const out = new Map<string, Fields | null>();
  for (const id of new Set([...pending.tabs, ...pending.sheets.keys()])) {
    const [tab, sheet, names] = [b.tabs.get(id), b.sheets.get(id), pending.sheets.get(id)];
    if (!tab || !sheet) {
      if (old.tabs.has(id)) out.set(id, null);
      continue;
    }
    const f = { ...(pending.tabs.has(id) && !same(tab, old.tabs.get(id)) ? tab : {}), ...(names ? patchFor(sheet, names, old.sheets.get(id) ?? empty()) : {}) };
    if (Object.keys(f).length) out.set(id, f);
  }
  return out.size ? { sheets: Object.fromEntries(out) } : null;
}
/** What to put in `b` to have it as `saved`, but for what's `pending`. */
export function incoming(b: Book, saved: Book, pending: Pending): BookPuts {
  const tabs = [...new Set([...b.tabs.keys(), ...saved.tabs.keys()])].filter((id) => !pending.tabs.has(id)).map((id) => [id, saved.tabs.get(id)] as const);
  const sheets = [...saved.sheets].map(([id, s]) => {
    const now = b.sheets.get(id);
    const puts = PARTS.map((part) => [part, [...new Set([...(now?.[part].keys() ?? []), ...s[part].keys()])].filter((n) => !pending.sheets.get(id)?.[part].has(n)).map((n) => [n, s[part].get(n)] as const)]);
    return [id, Object.fromEntries(puts) as Puts] as const;
  });
  return { tabs, sheets };
}
/** Everything in it, as if it had all been changed. */
export const allOf = (b: Book) => ({ tabs: b.tabs.keys(), sheets: new Map([...b.sheets].map(([id, s]) => [id, { cells: s.cells.keys(), looks: s.looks.keys(), columns: s.columns.keys(), widths: s.widths.keys(), frozen: s.frozen.keys(), merged: s.merged.keys(), charts: s.charts.keys() }])) });
