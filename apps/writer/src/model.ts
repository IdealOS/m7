// A piece of writing: paragraphs, each with a style, and text in runs that say only
// what's unlike it. They're never changed in place, so a step to undo costs only the
// paragraphs it changed, and one that's the same object is the same paragraph.
//
// Places are counted in characters (code points) of the whole text, with one for the
// break between two paragraphs, as the text area counts them.

import { address } from "./links.ts";
import { type Page, readPage } from "./paper.ts";
import { full, type Look, own, STYLES, type StyleId } from "./styles.ts";

export const WRITING = "Writing";
/** The most a document may hold, as JSON: under what one message to db can be. */
export const MAX_DATA = 900_000;
/** The one character of a picture's paragraph. */
export const PICTURE = "\ufffc";
export const MAX_LEVEL = 8;

export interface Run<L = Look> {
  readonly text: string;
  readonly look: L;
}
export interface Picture {
  readonly blob: string;
  readonly w: number;
  readonly h: number;
}
export type Align = "left" | "center" | "right" | "justify";
export type ListKind = "bullet" | "number";

/** Which cell of a table a paragraph is in (see tables.ts). */
export interface Cell {
  readonly table: string;
  readonly row: string;
  readonly column: string;
}

/** What an edit goes by: the text area's paragraphs have it too (see mirror.ts). */
export interface Flowing<L> {
  readonly runs: readonly Run<L>[];
  /** What's typed looks like while there's no text to go by. */
  readonly end: L;
  readonly break?: boolean;
  /** The paper from it on, if that's another: it starts a page too. */
  readonly section?: unknown;
  readonly picture?: Picture;
  readonly cell?: Cell;
}
export interface Para extends Flowing<Look> {
  readonly section?: Page;
  readonly id: string;
  readonly style: StyleId;
  readonly align?: Align;
  readonly list?: ListKind;
  /** How far in it is, or how deep in its list. */
  readonly level?: number;
  /** Its list's numbers go on from those of the one before. */
  readonly goesOn?: boolean;
  /** The height of its lines, if not its style's. */
  readonly line?: number;
}
export type Paras = readonly Para[];

export interface Splice {
  readonly at: number;
  readonly remove: number;
  readonly insert: string;
}

export function newId(): string {
  let id = "";
  while (id.length < 10) id += Math.floor(Math.random() * 36).toString(36);
  return id;
}

// --- Looks ----------------------------------------------------------------------------

const looks = new Map<string, object>();

/** The one object there is for a look like `look`, so looks compare by `===`. */
export function intern<L extends object>(look: L): L {
  const key = JSON.stringify(Object.entries(look).filter(([, v]) => v !== undefined).sort(([a], [b]) => (a < b ? -1 : 1)));
  let kept = looks.get(key);
  if (!kept) looks.set(key, (kept = Object.freeze(Object.fromEntries(JSON.parse(key) as [string, unknown][]))));
  return kept as L;
}
export const PLAIN: Look = intern({});

// --- Text -----------------------------------------------------------------------------

/** How many characters `s` has. */
export function chars(s: string): number {
  if (!/[\ud800-\udbff]/.test(s)) return s.length;
  let n = 0;
  for (const _ of s) n++;
  return n;
}
/** Characters `from` to `to` of `s`. */
export function cut(s: string, from: number, to = Infinity): string {
  return /[\ud800-\udbff]/.test(s) ? Array.from(s).slice(from, to).join("") : s.slice(from, to);
}

const lengths = new WeakMap<object, number>();
export function lengthOf(p: Flowing<unknown>): number {
  let n = lengths.get(p);
  if (n === undefined) lengths.set(p, (n = p.runs.reduce((sum, r) => sum + chars(r.text), 0)));
  return n;
}
export const textOf = (p: Flowing<unknown>): string => p.runs.map((r) => r.text).join("");
export const wholeText = (paras: Paras): string => paras.map(textOf).join("\n");
export const totalOf = (paras: readonly Flowing<unknown>[]): number => paras.reduce((n, p) => n + lengthOf(p) + 1, -1);

/** The paragraph character `at` is in, and how far in; the end, past it. */
export function place(paras: readonly Flowing<unknown>[], at: number): [number, number] {
  let left = at;
  for (const [i, p] of paras.entries()) {
    const n = lengthOf(p);
    if (left <= n) return [i, left];
    left -= n + 1;
  }
  const last = paras.length - 1;
  return [last, last < 0 ? 0 : lengthOf(paras[last]!)];
}
/** Where paragraph `i` starts. */
export function startOf(paras: readonly Flowing<unknown>[], i: number): number {
  let at = 0;
  for (let k = 0; k < i; k++) at += lengthOf(paras[k]!) + 1;
  return at;
}

function push<L>(runs: Run<L>[], text: string, look: L): void {
  if (text === "") return;
  const last = runs.at(-1);
  if (last?.look === look) runs[runs.length - 1] = { text: last.text + text, look };
  else runs.push({ text, look });
}
/** Runs with those that look the same made one, and none empty. */
export function tidy<L>(runs: Iterable<Run<L>>): Run<L>[] {
  const out: Run<L>[] = [];
  for (const r of runs) push(out, r.text, r.look);
  return out;
}
/** The runs of characters `from` to `to`. */
export function cutRuns<L>(runs: readonly Run<L>[], from: number, to = Infinity): Run<L>[] {
  const out: Run<L>[] = [];
  let at = 0;
  for (const r of runs) {
    const n = chars(r.text);
    push(out, cut(r.text, Math.max(0, from - at), Math.max(0, to - at)), r.look);
    at += n;
  }
  return out;
}

/** What's typed at `at` looks like: as the character before it, or at a paragraph's
 * start, the one after. */
export function lookFor(paras: Paras, at: number): Look {
  const [i, off] = place(paras, at);
  const p = paras[i];
  return p ? (cutRuns(p.runs, Math.max(0, off - 1), Math.max(1, off))[0]?.look ?? p.end) : PLAIN;
}

/**
 * Make edit `s`, what it types looking like `look`. The text area makes the same edit
 * its own way (`Rich::splice` in the compositor's flow.rs), and the two must agree.
 * `made` finishes each paragraph made: `first` is the one that was there.
 */
export function splice<L, P extends Flowing<L>>(paras: readonly P[], s: Splice, look: L, made: (p: P, first: boolean) => P = (p) => p): readonly P[] {
  const [i, from] = place(paras, s.at);
  const [j, to] = place(paras, s.at + s.remove);
  const [first, last] = [paras[i], paras[j]];
  if (!first || !last) return paras;
  // Joined, an empty paragraph takes the look of the one that comes into it.
  // The paper from there on stays.
  const { picture: _, ...base } = j > i && from === 0 ? { ...last, ...(first.section ? { section: first.section } : {}) } : first;
  const { break: _b, section: _s, ...next } = base;
  const lines = s.insert.split("\n");
  const out = lines.map((line, k) => {
    const runs = k === 0 ? cutRuns(first.runs, 0, from) : [];
    push(runs, line, look);
    let end = look;
    if (k === lines.length - 1) {
      for (const r of cutRuns(last.runs, to)) push(runs, r.text, r.look);
      if (s.insert === "") end = last.end;
    }
    // The picture is where its character is.
    const picture = (k === 0 && from > 0 ? first.picture : undefined) ?? (k === lines.length - 1 && to === 0 ? last.picture : undefined);
    const shows = picture !== undefined && runs.some((r) => r.text.includes(PICTURE));
    return made({ ...(k === 0 ? base : next), runs, end, ...(shows ? { picture } : {}) } as unknown as P, k === 0);
  });
  return [...paras.slice(0, i), ...out, ...paras.slice(j + 1)];
}

/** Whether two paragraphs are in the same cell, or neither is in one. */
export const together = (a: Flowing<unknown> | undefined, b: Flowing<unknown> | undefined): boolean =>
  a?.cell?.table === b?.cell?.table && a?.cell?.row === b?.cell?.row && a?.cell?.column === b?.cell?.column;

/** Edit `s` as edits that each leave a table's cells apart, in the order to make them, the
 * last being the one that types. A cell it's all of is left empty, and a table goes only if
 * it's all of that and there's more on both sides. The text area does the same
 * (`Rich::apart` in flow.rs). */
export function split(paras: Paras, s: Splice): Splice[] {
  const [i] = place(paras, s.at);
  const [j, end] = place(paras, s.at + s.remove);
  if (paras.slice(i, j + 1).every((p) => together(p, paras[i]))) return [s];
  const goes = (k: number) => {
    const { table } = paras[k]!.cell!;
    let [a, b] = [k, k];
    while (paras[a - 1]?.cell?.table === table) a--;
    while (paras[b + 1]?.cell?.table === table) b++;
    return b < j && (a > i || (a === i && s.at === startOf(paras, i)));
  };
  const known = new Map<string, boolean>();
  const parts: { of: Para | undefined; from: number; to: number }[] = [];
  let at = startOf(paras, i);
  for (let k = i; k <= j; k++) {
    const p = paras[k]!;
    if (p.cell && !known.has(p.cell.table)) known.set(p.cell.table, goes(k));
    const of = p.cell && !known.get(p.cell.table) ? p : undefined;
    const to = k === j ? at + end : at + lengthOf(p);
    const last = parts.at(-1);
    if (last && together(last.of, of)) last.to = to;
    else parts.push({ of, from: Math.max(at, s.at), to });
    at += lengthOf(p) + 1;
  }
  return parts.map((x, k) => ({ at: x.from, remove: x.to - x.from, insert: k === 0 ? s.insert : "" })).filter((x) => x.remove > 0 || x.insert !== "").reverse();
}

/** The same with a document's own rules: each paragraph has an id, a new one after a
 * heading isn't one, a picture stays in a paragraph of its own, and so does what's in each
 * cell of a table. */
export function edit(paras: Paras, s: Splice, look: Look): Paras {
  return split(paras, s).reduce((now, one) => editOne(now, one, look), paras);
}
function editOne(paras: Paras, s: Splice, look: Look): Paras {
  const [i, from] = place(paras, s.at);
  const [j] = place(paras, s.at + s.remove);
  const [first, last] = [paras[i]!, paras[j]!];
  // Only a break beside a picture goes: it's what keeps the picture by itself.
  if (s.remove === 1 && s.insert === "" && j > i && (first.picture || last.picture) && lengthOf(first) > 0 && lengthOf(last) > 0) return paras;
  // Two pictures are never on one line.
  const both = j > i && first.picture && last.picture && from > 0 && place(paras, s.at + s.remove)[1] === 0 && !s.insert.includes("\n");
  let out = splice<Look, Para>(paras, both ? { ...s, insert: `${s.insert}\n` } : s, look, (p, isFirst) => (isFirst ? p : { ...p, id: newId() }));
  const after = STYLES[first.style].next;
  if (s.insert === "\n" && after && from > 0 && out[i + 1] && lengthOf(out[i + 1]!) === 0) {
    const { align: _, ...rest } = out[i + 1]!;
    out = out.with(i + 1, { ...rest, style: after, end: PLAIN });
  }
  return apart(out);
}

/** Paragraphs with each picture in one of its own. */
function apart(paras: Paras): Paras {
  if (!paras.some((p) => p.picture && lengthOf(p) > 1)) return paras;
  return paras.flatMap((p) => {
    if (!p.picture || lengthOf(p) === 1) return [p];
    const { picture, ...rest } = p;
    const at = Array.from(textOf(p)).indexOf(PICTURE);
    const [before, behind] = [cutRuns(p.runs, 0, at), cutRuns(p.runs, at + 1)];
    const { break: _, section: _s, ...later } = rest;
    return [
      ...(before.length > 0 ? [{ ...rest, runs: before, id: newId() }] : []),
      { ...(before.length > 0 ? later : rest), picture, runs: [{ text: PICTURE, look: PLAIN }] },
      ...(behind.length > 0 ? [{ ...later, runs: behind, id: newId() }] : []),
    ];
  });
}

// --- Edits that cross ------------------------------------------------------------------

/** Text `at` to `at + remove` gone, and `insert` characters come. */
export interface Shift {
  readonly at: number;
  readonly remove: number;
  readonly insert: number;
}

/** What changing `gone` of a document's paragraphs, the first starting at `start`, to
 * `come` does to its text. Null if that's the same. */
export function shiftOf(start: number, gone: readonly string[], come: readonly string[]): Shift | null {
  // Each with the break before it, so none and one differ.
  const [a, b] = [gone, come].map((t) => Array.from(t.map((x) => `\n${x}`).join(""))) as [string[], string[]];
  const most = Math.min(a.length, b.length);
  let head = 0;
  while (head < most && a[head] === b[head]) head++;
  let tail = 0;
  while (tail < most - head && a[a.length - 1 - tail] === b[b.length - 1 - tail]) tail++;
  const [remove, insert] = [a.length - head - tail, b.length - head - tail];
  return remove === 0 && insert === 0 ? null : { at: start - 1 + head, remove, insert };
}
/** Where `at` is after `by`: what's put in right there comes before it. */
export function moved(at: number, by: Shift): number {
  if (at >= by.at + by.remove) return Math.max(0, at + by.insert - by.remove);
  return Math.max(0, at > by.at ? by.at + by.insert : at);
}
/** An edit and a change made to the same text, neither knowing of the other: each as it
 * is after the other. The compositor's flow.rs does the same. */
export function crossed<S extends Splice>(edit: S, change: Shift): [S, Shift] {
  const at = moved(edit.at, change);
  const now = { ...edit, at, remove: Math.max(0, moved(edit.at + edit.remove, change) - at) };
  const by = { at: edit.at, remove: edit.remove, insert: chars(edit.insert) };
  // One right where the change is comes after it.
  const from = change.at <= edit.at ? change.at : moved(change.at, by);
  const end = change.at + change.remove;
  const to = end <= edit.at ? end : moved(end, by);
  // What it takes out of what the change put in isn't there any more.
  const lost = Math.min(at + now.remove, change.at + change.insert) - Math.max(at, change.at);
  // Typed in what it takes away, it's part of what's there in its place.
  const within = edit.at > change.at && edit.at < end ? by.insert : 0;
  return [now, { at: from, remove: Math.max(0, to - from), insert: change.insert - Math.max(0, lost) + within }];
}

// --- Changing looks and paragraphs ------------------------------------------------------

/** The paragraphs a selection is in, first and last. One it only ends at the start of
 * isn't. */
export function touched(paras: Paras, from: number, to: number): [number, number] {
  const [i] = place(paras, from);
  const [j, off] = place(paras, to);
  return [i, j > i && off === 0 ? j - 1 : j];
}

/** Paragraphs `from` to `to` is in, each as `change` makes it. */
export function reshaped(paras: Paras, from: number, to: number, change: (p: Para) => Para): Paras {
  const [i, j] = touched(paras, from, to);
  return paras.map((p, k) => (k >= i && k <= j ? change(p) : p));
}

/** Text `from` to `to` with `look` over what it has. */
export function dressed(paras: Paras, from: number, to: number, look: Partial<Look>): Paras {
  const [i, a] = place(paras, from);
  const [j, b] = place(paras, to);
  return paras.map((p, k) => {
    if (k < i || k > j || p.picture) return p;
    const [lo, hi] = [k === i ? a : 0, k === j ? b : lengthOf(p)];
    const to = (was: Look) => own(p.style, { ...was, ...look });
    if (lengthOf(p) === 0) return { ...p, end: to(p.end) };
    if (lo >= hi) return p;
    const middle = cutRuns(p.runs, lo, hi).map((r) => ({ text: r.text, look: to(r.look) }));
    return { ...p, runs: tidy([...cutRuns(p.runs, 0, lo), ...middle, ...cutRuns(p.runs, hi)]), end: hi === lengthOf(p) ? to(p.end) : p.end };
  });
}

/** `p` in style `style`: a look all of its text has goes, one on some words stays. */
export function inStyle(p: Para, style: StyleId): Para {
  const all = p.runs.length <= 1;
  const to = (l: Look) => {
    const { font: _f, size: _s, color: _c, bold: _b, italic: _i, ...rest } = l;
    return own(style, all ? rest : l);
  };
  const { line: _, ...rest } = p;
  return { ...rest, style, runs: tidy(p.runs.map((r) => ({ text: r.text, look: to(r.look) }))), end: to(p.end) };
}

/** `p` without what `keys` names, and with `more`. */
export function but(p: Para, keys: readonly ("align" | "list" | "level" | "line" | "break" | "section" | "cell")[], more: Partial<Para> = {}): Para {
  return { ...(Object.fromEntries(Object.entries(p).filter(([k]) => !(keys as readonly string[]).includes(k))) as unknown as Para), ...more };
}
export function atLevel(p: Para, by: number): Para {
  const level = Math.max(0, Math.min(MAX_LEVEL, (p.level ?? 0) + by));
  return level === (p.level ?? 0) ? p : level === 0 ? but(p, ["level"]) : { ...p, level };
}

// --- Copying ---------------------------------------------------------------------------

/** What's from `from` to `to`, as paragraphs. */
export function slice(paras: Paras, from: number, to: number): Paras {
  const [i, a] = place(paras, from);
  const [j, b] = place(paras, to);
  return paras.slice(i, j + 1).map((p, k) => {
    const runs = cutRuns(p.runs, k === 0 ? a : 0, k === j - i ? b : Infinity);
    return runs.some((r) => r.text.includes(PICTURE)) || !p.picture ? { ...p, runs } : { ...p, runs, picture: undefined };
  });
}

/** `bits` in place of `from` to `to`, and where the caret goes after. */
export function pasted(paras: Paras, from: number, to: number, bits: Paras): [Paras, number] {
  const were = from === to ? paras : edit(paras, { at: from, remove: to - from, insert: "" }, PLAIN);
  if (bits.length === 0) return [were, from];
  const [i, off] = place(were, from);
  const p = were[i]!;
  const [head, tail] = [cutRuns(p.runs, 0, off), cutRuns(p.runs, off)];
  // They're where they're put: in that cell, if it is one, and out of any they were in.
  const put = bits.map((b): Para => (p.cell ? { ...but(b, ["break", "section"]), id: newId(), cell: p.cell } : { ...but(b, ["cell"]), id: newId() }));
  if (p.picture) {
    // It stays by itself, and they go before or after it.
    const k = off > 0 ? i + 1 : i;
    const out = [...were.slice(0, k), ...put, ...were.slice(k)];
    return [out, startOf(out, k + put.length) - 1];
  }
  // A paragraph's first words go on the line they're put in, as that is.
  const joins = head.length > 0 || (bits.length === 1 && tail.length > 0 && !bits[0]!.picture);
  const into = (b: Para, runs: Iterable<Run>): Para => ({ ...b, runs: tidy(Array.from(runs, (r) => ({ text: r.text, look: own(b.style, r.look) }))) });
  if (put[0]!.picture && head.length > 0) put.unshift(p);
  if (joins) put[0] = into(p, [...head, ...(put[0] === p ? [] : put[0]!.runs)]);
  else put[0] = { ...put[0]!, id: p.id, ...(p.break ? { break: true } : {}), ...(p.section ? { section: p.section } : {}) };
  // How much of the text is after what was put in stays so.
  let last = put.length - 1;
  if (tail.length > 0) {
    if (put[last]!.picture) put.push({ ...but(p, ["break", "section"]), id: newId(), runs: [], picture: undefined }), last++;
    put[last] = into(put[last]!, [...put[last]!.runs, ...tail]);
  }
  const out = [...were.slice(0, i), ...put, ...were.slice(i + 1)];
  const left = tail.reduce((n, r) => n + chars(r.text), 0);
  return [apart(out), startOf(out, i + last) + lengthOf(put[last]!) - left];
}

/** Plain text as paragraphs of body text. */
export function plain(text: string): Paras {
  const lines = text.replace(/\r\n?/g, "\n").replaceAll(PICTURE, "").split("\n");
  return lines.map((line) => para({ runs: line ? [{ text: line, look: PLAIN }] : [] }));
}
export function para(p: Partial<Para> = {}): Para {
  return { id: newId(), style: "body", runs: [], end: PLAIN, ...p };
}

// --- Finding ---------------------------------------------------------------------------

/** The most places found. */
const FOUND = 2000;
/** Where `query` is, in any case of letters, as `[from, to]`. */
export function found(paras: Paras, query: string): [number, number][] {
  const out: [number, number][] = [];
  if (query === "") return out;
  const re = new RegExp(query.replace(/[\\^$.*+?()[\]{}|/-]/g, "\\$&"), "giu");
  let start = 0;
  for (const p of paras) {
    const text = textOf(p);
    let [seen, at] = [0, start];
    for (const m of text.matchAll(re)) {
      at += chars(text.slice(seen, m.index));
      const to = at + chars(m[0]);
      out.push([at, to]);
      if (out.length >= FOUND) return out;
      [seen, at] = [m.index + m[0].length, to];
    }
    start += lengthOf(p) + 1;
  }
  return out;
}
/** `text` in each of `places`, as what was there looked. */
export function replaced(paras: Paras, places: readonly (readonly [number, number])[], text: string): Paras {
  const one = text.replace(/[\r\n]+/g, " ");
  return places.toReversed().reduce((now, [from, to]) => edit(now, { at: from, remove: to - from, insert: one }, lookFor(now, from + 1)), paras);
}

const counts = new WeakMap<Para, number>();
export function wordsIn(paras: Paras): number {
  let n = 0;
  for (const p of paras) {
    let c = counts.get(p);
    if (c === undefined) counts.set(p, (c = textOf(p).match(/[\p{L}\p{N}]+(?:['’.,-][\p{L}\p{N}]+)*/gu)?.length ?? 0));
    n += c;
  }
  return n;
}

// --- Keeping ---------------------------------------------------------------------------

export type Fields = Record<string, unknown>;
const isObject = (v: unknown): v is Fields => typeof v === "object" && v !== null && !Array.isArray(v);
const one = <T extends string>(v: unknown, of: readonly T[]): T | undefined => of.find((x) => x === v);
const within = (v: unknown, lo: number, hi: number) => (typeof v === "number" && Number.isFinite(v) ? Math.max(lo, Math.min(hi, v)) : undefined);

function readLook(v: unknown): Look {
  if (!isObject(v)) return PLAIN;
  const ink = (c: unknown) => (typeof c === "string" && /^#[0-9a-f]{6}([0-9a-f]{2})?$/i.test(c) ? c : undefined);
  const flag = (b: unknown) => (typeof b === "boolean" ? b : undefined);
  return intern({
    font: typeof v.font === "string" && v.font ? v.font.slice(0, 100) : undefined,
    size: within(v.size, 6, 75),
    bold: flag(v.bold), italic: flag(v.italic), underline: flag(v.underline), strike: flag(v.strike),
    color: ink(v.color), highlight: ink(v.highlight),
    link: address(v.link) ?? undefined,
  }) as Look;
}
function readCell(v: unknown): Cell | undefined {
  if (!isObject(v)) return undefined;
  const { table, row, column } = v;
  return typeof table === "string" && typeof row === "string" && typeof column === "string" && table && row && column ? { table, row, column } : undefined;
}
function readPara(id: string, v: unknown): Para | null {
  if (!isObject(v)) return null;
  const pic = isObject(v.picture) && isObject(v.picture.blob) ? v.picture : undefined;
  const blob = (pic?.blob as Fields | undefined)?.$blob;
  const [w, h] = [within(pic?.w, 1, 4000), within(pic?.h, 1, 4000)];
  const picture = typeof blob === "string" && w && h ? { blob, w, h } : undefined;
  const said = Array.isArray(v.runs) ? v.runs.filter(isObject) : [];
  const runs = picture
    ? [{ text: PICTURE, look: PLAIN }]
    : tidy(said.map((r) => ({ text: String(r.text ?? "").replace(/[\r\n]/g, " ").replaceAll(PICTURE, ""), look: readLook(r) })));
  const [align, list] = [one(v.align, ["center", "right", "justify"]), one(v.list, ["bullet", "number"])];
  const cell = readCell(v.cell);
  const [level, line] = [within(v.level, 0, MAX_LEVEL), within(v.line, 0.5, 5)];
  return {
    id, runs,
    style: one(v.style, Object.keys(STYLES) as StyleId[]) ?? "body",
    end: v.end === undefined ? (runs.at(-1)?.look ?? PLAIN) : readLook(v.end),
    ...(align ? { align } : {}), ...(list ? { list } : {}), ...(list && v.goesOn === true ? { goesOn: true } : {}), ...(level ? { level: Math.round(level) } : {}),
    ...(line ? { line } : {}), ...(cell ? { cell } : {}), ...(v.break === true && !cell ? { break: true } : {}), ...(isObject(v.section) && !cell ? { section: readPage(v.section) } : {}), ...(picture ? { picture } : {}),
  };
}
/** A Writing document's paragraphs, `{blocks: {id: paragraph}, order: [id]}`: always one
 * at least. */
export function readWriting(data: Fields): Paras {
  const all = isObject(data.blocks) ? data.blocks : {};
  const listed = Array.isArray(data.order) ? data.order.filter((id): id is string => typeof id === "string") : [];
  const ids = [...new Set([...listed, ...Object.keys(all).sort()])];
  const paras = ids.map((id) => (Object.hasOwn(all, id) ? readPara(id, all[id]) : null)).filter((p) => p !== null);
  return paras.length > 0 ? paras : [para({ id: "first" })];
}
function fields(p: Para): Fields {
  const { id: _, runs, end, picture, ...rest } = p;
  return {
    ...rest,
    ...(picture ? { picture: { ...picture, blob: { $blob: picture.blob } } } : { runs: runs.map((r) => ({ ...r.look, text: r.text })) }),
    // As its last words, unless it says.
    ...(picture || end === (runs.at(-1)?.look ?? PLAIN) ? {} : { end }),
  };
}
export function asData(paras: Paras): Fields {
  return { blocks: Object.fromEntries(paras.map((p) => [p.id, fields(p)])), order: paras.map((p) => p.id) };
}

/** The merge patch that makes a document with paragraphs `was` have `now`: only what
 * differs, so edits of two paragraphs on two devices both stay. Null if nothing does. */
export function patchFor(was: Paras, now: Paras): Fields | null {
  const before = new Map(was.map((p) => [p.id, p]));
  const after = new Set(now.map((p) => p.id));
  const blocks: Fields = {};
  for (const p of was) if (!after.has(p.id)) blocks[p.id] = null;
  for (const p of now) {
    const old = before.get(p.id);
    if (old === p) continue;
    if (!old) {
      blocks[p.id] = fields(p);
      continue;
    }
    const [a, b] = [fields(old), fields(p)];
    const diff: Fields = {};
    for (const k of new Set([...Object.keys(a), ...Object.keys(b)])) {
      if (JSON.stringify(a[k]) === JSON.stringify(b[k])) continue;
      // `end` is whole: what's not said of it any more would stay.
      diff[k] = b[k] === undefined ? null : k === "end" ? { ...Object.fromEntries(Object.keys((a[k] as Fields) ?? {}).map((x) => [x, null])), ...(b[k] as Fields) } : b[k];
    }
    if (Object.keys(diff).length > 0) blocks[p.id] = diff;
  }
  const patch: Fields = {};
  if (Object.keys(blocks).length > 0) patch.blocks = blocks;
  if (now.length !== was.length || now.some((p, i) => p.id !== was[i]?.id)) patch.order = now.map((p) => p.id);
  return Object.keys(patch).length > 0 ? patch : null;
}

/** `mine`, edited here from `base`, with what `theirs`, edited elsewhere from it, changed
 * too. A paragraph both changed is as it is here; one added there comes after the one it
 * was put after. */
export function merged(base: Paras, mine: Paras, theirs: Paras): Paras {
  const by = (list: Paras) => new Map(list.map((p) => [p.id, p]));
  const [b, m, t] = [by(base), by(mine), by(theirs)];
  const ids = (list: Paras) => list.map((p) => p.id);
  const order = ids(mine).join() === ids(base).join() ? ids(theirs).filter((id) => !m.has(id) || t.has(id)) : ids(mine);
  let at = -1;
  for (const id of ids(theirs)) {
    const was = order.indexOf(id);
    if (was >= 0) at = was;
    else if (!b.has(id)) order.splice(++at, 0, id);
  }
  // Changed here, and taken out there: it stays, where it was here.
  for (const [i, p] of mine.entries()) {
    if (order.includes(p.id) || t.has(p.id) || p === b.get(p.id)) continue;
    order.splice(i === 0 ? 0 : order.indexOf(mine[i - 1]!.id) + 1, 0, p.id);
  }
  const out = order.map((id) => (m.get(id) === b.get(id) ? t.get(id) : m.get(id))).filter((p) => p !== undefined);
  return out.length > 0 ? out : [para({ id: "first" })];
}

/** How all of `from` to `to` looks: each thing said only if it's so throughout. */
export function lookOver(paras: Paras, from: number, to: number): Look {
  const [i, a] = place(paras, from);
  const [j, b] = place(paras, to);
  let all: Record<string, unknown> | undefined;
  for (let k = i; k <= j; k++) {
    const p = paras[k]!;
    if (p.picture) continue;
    const runs = cutRuns(p.runs, k === i ? a : 0, k === j ? b : Infinity);
    for (const { look } of runs) {
      const is = full(p.style, look) as unknown as Record<string, unknown>;
      if (!all) all = { ...is };
      else for (const x of Object.keys(all)) if ((all[x] || undefined) !== (is[x] || undefined)) delete all[x];
    }
  }
  if (all) return all as Look;
  return full(paras[i]!.style, lookFor(paras, from));
}

/** "- " or "1. " typed at the start of a paragraph of body text makes it a list. `at` is
 * just after what was typed. */
export function listTyped(paras: Paras, at: number): Paras | null {
  const [i, off] = place(paras, at);
  const p = paras[i]!;
  if (p.list || p.style !== "body" || off > 3) return null;
  const lead = cut(textOf(p), 0, off);
  const list = lead === "- " || lead === "* " ? "bullet" : lead === "1. " || lead === "1) " ? "number" : null;
  return list && paras.with(i, { ...p, list, runs: cutRuns(p.runs, off) });
}

/** The first words of it, to know it by in a list. */
export function opening(paras: Paras): string {
  for (const p of paras) {
    const text = p.picture ? "" : textOf(p).trim();
    if (text) return Array.from(text.slice(0, 200)).slice(0, 80).join("");
  }
  return "";
}
export function titleOf(data: Record<string, unknown>): string {
  for (const t of [data.title, data.opening]) if (typeof t === "string" && t.trim()) return t.trim();
  return "Untitled";
}
