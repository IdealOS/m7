// The changes as History shows them: a run of edits as one row, and each row and
// each field that changed in words.

import type { ChangeKind, DeletedDoc, Doc, FieldChangeInfo, TimelineEntry, VersionInfo } from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";
import { dateTimeText } from "../../../sdk/src/date.ts";

/** Edits closer together than this are one row: typing saves every moment. */
export const RUN_GAP = 10 * 60_000;

/** A document a row's change touched. */
export interface Touched {
  id: string;
  type: string;
  title: string;
  kind: ChangeKind;
  deleted: boolean;
}

/** One row: a change set, or a run of edits one app made to one document. */
export interface Change {
  key: string;
  /** The first and last change sets of the run: the same for a single one. */
  first: number;
  last: number;
  /** How many change sets it is. */
  edits: number;
  at: number;
  origin: string;
  undoes: boolean;
  undone: boolean;
  /** The documents it touched, the first few of `count`. */
  docs: Touched[];
  count: number;
}

/** What a document with no title is called: "Untitled note". */
const untitled = (type: string) => `Untitled ${typeName(type).toLowerCase()}`;

/** The rows of `entries` (newest first), runs of edits joined. */
export function changesOf(entries: readonly TimelineEntry[]): Change[] {
  const out: Change[] = [];
  /** When the run in the last row began. */
  let began = 0;
  for (const e of entries) {
    const docs = e.docs.map((d) => ({ id: d.id, type: d.type, title: d.title ?? untitled(d.type), kind: d.kind, deleted: d.deleted ?? false }));
    const c: Change = { key: "", first: e.id, last: e.id, edits: 1, at: e.at, origin: e.origin, undoes: e.undoes != null, undone: e.undone ?? false, docs, count: e.count };
    const later = out.at(-1);
    if (later && joins(later, c) && began - c.at <= RUN_GAP) {
      later.first = c.first;
      later.edits += 1;
    } else {
      out.push(c);
    }
    began = c.at;
  }
  // By where it begins, so a run going on is still the same row.
  for (const c of out) c.key = `${c.first}`;
  return out;
}

function joins(later: Change, c: Change): boolean {
  const edit = (x: Change) => x.count === 1 && x.docs[0]?.kind === "update" && !x.undoes;
  return later.undone === c.undone && edit(later) && edit(c) && later.origin === c.origin && later.docs[0]!.id === c.docs[0]!.id;
}

/** Document `doc`'s versions (oldest first) as rows, newest first. */
export function versionsOf(doc: Pick<Touched, "id" | "type" | "title" | "deleted">, versions: readonly VersionInfo[]): Change[] {
  return changesOf(
    [...versions].reverse().map((v) => ({
      id: v.change_set,
      at: v.at,
      origin: v.origin,
      undoes: v.undoes ?? null,
      undone: v.undone ?? false,
      docs: [{ id: doc.id, type: doc.type, title: doc.title, kind: v.kind, deleted: doc.deleted }],
      count: 1,
    })),
  );
}

/** A deleted document as a row. */
export function deletionOf(d: DeletedDoc): Change {
  const doc: Touched = { id: d.id, type: d.type, title: d.title ?? untitled(d.type), kind: "delete", deleted: true };
  return { key: `deleted:${d.id}`, first: d.change_set, last: d.change_set, edits: 1, at: d.at, origin: d.origin, undoes: false, undone: false, docs: [doc], count: 1 };
}

/** `fresh`, the newest entries, before what's known already of older ones. */
export function merged(fresh: readonly TimelineEntry[], known: readonly TimelineEntry[]): TimelineEntry[] {
  const oldest = fresh.at(-1)?.id;
  return oldest === undefined ? [...known] : [...fresh, ...known.filter((e) => e.id < oldest)];
}

const VERBS: Record<ChangeKind, string> = { create: "Added", update: "Edited", delete: "Deleted", restore: "Brought back" };

/** What a row did: "Edited Lisbon trip", "Added 312 photos". */
export function headline(c: Change, locale?: string): string {
  const [doc] = c.docs;
  if (!doc) return "Changed something";
  const same = c.docs.every((d) => d.kind === doc.kind);
  const verb = c.undoes ? "Undid a change to" : same ? VERBS[doc.kind] : "Changed";
  return c.count === 1 ? `${verb} ${doc.title}` : `${verb} ${what(c, locale)}`;
}

/** How many of what: "312 photos", or "5 items" of several types. */
function what(c: Change, locale?: string): string {
  const type = c.docs[0]!.type;
  const known = c.docs.length === c.count || c.docs.length >= 5;
  const one = known && c.docs.every((d) => d.type === type) ? typeName(type).toLowerCase() : "item";
  return countText(c.count, one, plural(one), locale);
}

function plural(word: string): string {
  if (/[^aeiou]y$/.test(word)) return `${word.slice(0, -1)}ies`;
  return /(s|x|ch|sh)$/.test(word) ? `${word}es` : `${word}s`;
}

/** "Note · Notes · 5 edits". */
export function detail(c: Change, names: ReadonlyMap<string, string>, locale?: string): string {
  const type = c.count === 1 && c.docs[0] ? typeName(c.docs[0].type) : "";
  return [type, makerName(c.origin, names), c.edits > 1 ? countText(c.edits, "edit", "edits", locale) : ""].filter(Boolean).join(" · ");
}

/** A type's name as words: "TextDocument" is "Text document". */
export function typeName(type: string): string {
  return sentence(type);
}

/** `dueDate`, `due_date` and `DueDate` as "Due date". */
function sentence(name: string): string {
  const words = name.replace(/([a-z0-9])([A-Z])/g, "$1 $2").replace(/[_.-]+/g, " ").trim().toLowerCase();
  return words === "" ? name : words[0]!.toUpperCase() + words.slice(1);
}

/** What makes changes besides apps, by the names of the services. */
const SERVICES: Record<string, string> = {
  backupd: "Backup",
  compositor: "Desktop",
  feedd: "Feeds",
  importd: "Import",
  maild: "Mail",
  session: "System",
};

/** Who made a change: an app by name, or a part of the system. */
export function makerName(origin: string, names: ReadonlyMap<string, string>): string {
  const known = names.get(origin) ?? SERVICES[origin];
  if (known) return known;
  if (origin.startsWith("conn ")) return "Command line";
  return sentence(origin.split(".").pop() || origin);
}

/** The app names by id, from the installed apps' `App` documents. */
export function appNames(apps: readonly Doc[]): Map<string, string> {
  const names = new Map<string, string>();
  for (const { data } of apps) if (typeof data.id === "string" && typeof data.name === "string") names.set(data.id, data.name);
  return names;
}

/** One field that changed, to show: a side is null where there was nothing. */
export interface FieldRow {
  field: string;
  before: string | null;
  after: string | null;
}

/** The most of one value shown, and the unchanged text kept on each side of a change. */
const MOST = 4000;
const AROUND = 60;

/** What changed, field by field, in words. */
export function fieldRows(changes: readonly FieldChangeInfo[], locale?: string): FieldRow[] {
  return changes.map((c) => {
    const { before = null, after = null } = c;
    const [was, is] = typeof before === "string" && typeof after === "string" ? aroundChange(before, after) : [valueText(before, locale), valueText(after, locale)];
    return { field: sentence(c.path), before: was, after: is };
  });
}

/** A value in words; null for none. */
export function valueText(v: unknown, locale?: string): string | null {
  if (v === null || v === undefined || v === "") return null;
  if (typeof v === "boolean") return v ? "Yes" : "No";
  if (typeof v === "string") return cut(v);
  if (typeof v === "number") {
    // Moments are kept in milliseconds: a number in this century that size is one.
    return Number.isInteger(v) && v > 978e9 && v < 4102e9 ? dateTimeText(v, locale) : String(v);
  }
  if (Array.isArray(v)) return v.length === 0 ? null : cut(v.map((x) => valueText(x, locale) ?? "none").join(", "));
  if (typeof v === "object") {
    if ("$blob" in v) return "A file";
    if ("$link" in v) return "A link to another document";
    return cut(JSON.stringify(v));
  }
  return String(v);
}

function cut(text: string): string {
  return text.length > MOST ? `${text.slice(0, MOST)}…` : text;
}

/** Two texts cut down to where they differ, with a little of what's round it. */
export function aroundChange(before: string, after: string): [string | null, string | null] {
  const a = [...before];
  const b = [...after];
  const short = Math.min(a.length, b.length);
  let start = 0;
  while (start < short && a[start] === b[start]) start++;
  let end = 0;
  while (end < short - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++;
  const from = start > AROUND * 1.5 ? start - AROUND : 0;
  const kept = end > AROUND * 1.5 ? AROUND : end;
  const side = (s: string[]) => {
    if (s.length === 0) return null;
    return cut(`${from > 0 ? "…" : ""}${s.slice(from, s.length - end + kept).join("")}${kept < end ? "…" : ""}`);
  };
  return [side(a), side(b)];
}

/** The change set to compare row `c` with: the version before it. None when it made
 * the document (0: compared with nothing), or `lost` when the ones before are gone. */
export function versionBefore(versions: readonly VersionInfo[], c: Pick<Change, "first">): { from: number; lost: boolean } {
  const i = versions.findIndex((v) => v.change_set === c.first);
  const before = versions[i - 1];
  if (before) return { from: before.change_set, lost: false };
  return { from: 0, lost: versions[i]?.kind !== "create" };
}
