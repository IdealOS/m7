// Editing a cell: which cells can be changed, what the text typed in one means,
// and the change it makes to the document. A cell edits a real document that
// other apps and services use, so what they look after themselves is left to them.

import type { Doc } from "moxonkit";
import { kindOf, valueAt, type Field } from "./columns.ts";

export type Data = Record<string, unknown>;

/** Types a table doesn't change, and why. */
const LOOKED_AFTER: Record<string, string> = {
  App: "An app's document changes only when it's installed.",
  Setting: "Change settings in Settings.",
  StyleSheet: "Change style sheets in Style Editor.",
  ClockAlarm: "Change alarms in Clock, which sets them to ring.",
  ClockTimer: "Change timers in Clock, which sets them to ring.",
  ClockStopwatch: "Use the stopwatch in Clock.",
};
for (const t of ["MailAccount", "Email", "Thread", "Label", "Calendar", "ChatAccount", "Conversation", "Message", "JellyfinServer", "JellyfinItem"]) {
  LOOKED_AFTER[t] = "This is a copy of what's on a server, which a change here wouldn't reach.";
}
for (const t of ["DocumentText", "DocumentOcr", "PageVisit", "SentFile", "SheetFile", "WordFile"]) LOOKED_AFTER[t] = "The system writes these itself.";

/** Types synced with Google: the fields that are only text of their own, and the
 * marks that have maild send a change there. The rest are worked out from each
 * other (a name from its parts, an event's times), so their apps change them. */
const SYNCED: Record<string, { fields: readonly string[]; app: string }> = {
  Contact: { fields: ["organization", "title", "notes"], app: "Contacts" },
  Event: { fields: ["title", "location", "notes"], app: "Calendar" },
};
const TO_SYNC: Data = { pending: true, syncError: null };

/** Fields that say how a document came to be, which editing would make untrue. */
const RECORDED: Record<string, readonly string[]> = {
  Track: ["duration", "playCount"],
  Image: ["type", "width", "height", "orientation", "turn", "displayType"],
  Video: ["type", "width", "height", "duration", "frameRate"],
  Document: ["type", "pages", "textPages", "locked"],
  Feed: ["url", "error"],
  FeedItem: ["key", "link", "articleError"],
};

/** Why `field` of `d` can't be changed in a cell, or null if it can. */
export function whyNot(d: Doc, field: Field): string | null {
  const after = LOOKED_AFTER[d.type];
  if (after) return after;
  if (field.path.startsWith("$") || field.kind === "time") return "Times are recorded, not typed.";
  const synced = SYNCED[d.type];
  if (synced && !synced.fields.includes(field.path)) return `Change this in ${synced.app}, which keeps it right for syncing.`;
  if (RECORDED[d.type]?.includes(field.path)) return "This describes the file itself.";
  if (field.kind === "other") return "This holds more than a cell can edit.";
  const v = valueAt(d, field.path);
  if (v === undefined || v === null) return null;
  if (kindOf(v) !== field.kind) return "This holds something other than the rest of its column.";
  if (typeof v === "string" && /[\r\n]/.test(v)) return "This has several lines: open it to change it.";
  if (Array.isArray(v) && v.some((t) => String(t).includes(","))) return "An item here has a comma in it: open it to change it.";
  return null;
}

/** A field's value as it's typed in its cell. */
export function draftOf(v: unknown): string {
  if (v === undefined || v === null) return "";
  return Array.isArray(v) ? v.join(", ") : String(v);
}

/** What `text` typed in a cell of `field` means: its new value (null takes the
 * field away), or what's wrong with it. */
export function parseCell(text: string, field: Field): { value: unknown } | { problem: string } {
  const t = text.trim();
  if (t === "") return field.required ? { problem: "This can't be empty." } : { value: null };
  if (field.options && !field.options.includes(t)) return { problem: `This is one of: ${field.options.join(", ")}.` };
  if (field.kind === "number") {
    const n = Number(t);
    if (!Number.isFinite(n)) return { problem: `"${t.slice(0, 20)}" isn't a number.` };
    return field.whole && !Number.isInteger(n) ? { problem: "This is a whole number." } : { value: n };
  }
  if (field.kind === "list") return { value: [...new Set(t.split(",").map((s) => s.trim()).filter(Boolean))] };
  if (field.kind === "flag") return { value: t.toLowerCase() === "true" || t.toLowerCase() === "yes" };
  return { value: text };
}

/** The merge patch that sets `path` to `value`. */
export function patchFor(path: string, value: unknown): Data {
  return path.split(".").reduceRight<unknown>((inner, part) => ({ [part]: inner }), value) as Data;
}

const same = (a: unknown, b: unknown) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

/** One change made here, to undo and do again. */
export interface Change {
  doc: string;
  type: string;
  path: string;
  before: unknown;
  after: unknown;
}

/** The change that sets `field` of `d` to `value`, or null if it's that already. */
export function changeOf(d: Doc, field: Field, value: unknown): Change | null {
  const before = valueAt(d, field.path) ?? null;
  return same(before, value) ? null : { doc: d.id, type: d.type, path: field.path, before, after: value };
}

/** What's written for `c`: its value, and what has a synced type sent on. */
export function writeOf(c: Change): Data {
  return { ...patchFor(c.path, c.after), ...(SYNCED[c.type] ? TO_SYNC : {}) };
}

/** `c` the other way round. */
export const reversed = (c: Change): Change => ({ ...c, before: c.after, after: c.before });

/** Whether `d` still has what `c` found there, so making `c` loses nobody's change. */
export const stillApplies = (c: Change, d: Doc): boolean => same(valueAt(d, c.path), c.before);
