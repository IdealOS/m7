// Searches as Gmail has them: words, and terms such as from:rosa, is:unread and
// newer_than:7d. All of a search's terms must match, but for those with OR
// between them, of which one is enough; a minus means it must not match. So a
// search is a list of clauses joined by "and" and "or", "or" the tighter of the
// two: what the query editor shows a row for each of, and the text writes. Apart
// from the UI, so it can be tested.
//
// Conversations are matched here, in memory. What a conversation doesn't hold
// (who its messages are to, and all their text) is looked up in the database,
// and handed to `matcher` as `found`.

import { inMailbox, MAILBOXES, matches, type Thread } from "./mail.ts";

/** What a clause is about, as it's written before the colon ("text" is bare words). */
export type Field = "text" | "from" | "to" | "subject" | "body" | "label" | "in" | "is" | "has" | "after" | "before" | "newer_than" | "older_than";

export interface Clause {
  field: Field;
  value: string;
  /** It must not match. */
  not: boolean;
  /** Joined to the one before by "or" (never the first). */
  or: boolean;
}

/** Each field's name in the editor, in its order. */
export const FIELDS: readonly { field: Field; name: string; hint: string }[] = [
  { field: "text", name: "Words", hint: "In the subject, names or first lines" },
  { field: "from", name: "From", hint: "A name or address" },
  { field: "to", name: "To", hint: "An address, or a whole name" },
  { field: "subject", name: "Subject", hint: "Words" },
  { field: "body", name: "Whole message", hint: "Whole words" },
  { field: "label", name: "Label", hint: "" },
  { field: "in", name: "Mailbox", hint: "" },
  { field: "is", name: "Status", hint: "" },
  { field: "has", name: "Has", hint: "" },
  { field: "after", name: "On or after", hint: "2026-12-30" },
  { field: "before", name: "Before", hint: "2026-12-30" },
  { field: "newer_than", name: "Newer than", hint: "7d, 2w, 3m or 1y" },
  { field: "older_than", name: "Older than", hint: "7d, 2w, 3m or 1y" },
];
const isField = (s: string): s is Field => s !== "text" && FIELDS.some((f) => f.field === s);

/** The values a field has to be one of, if it does. */
export const CHOICES: Partial<Record<Field, readonly string[]>> = {
  in: ["inbox", "starred", "sent", "spam", "trash", "anywhere"],
  is: ["unread", "read", "starred"],
  has: ["attachment"],
};

/** The clauses of search `text`. A term still without its value is left out. */
export function parseQuery(text: string): Clause[] {
  const clauses: Clause[] = [];
  let or = false;
  // A minus, a field and its colon, then text in quotes (the last may be
  // unfinished) or up to a space.
  for (const m of text.matchAll(/(-?)(?:([A-Za-z_]+):)?(?:"([^"]*)(?:"|$)|([^\s"]*))/g)) {
    const [all, minus, name, quoted, plain] = m;
    if (all === "") continue;
    if (all === "OR") {
      or = clauses.length > 0;
      continue;
    }
    const field = name?.toLowerCase();
    let clause: Omit<Clause, "or">;
    if (field !== undefined && isField(field)) clause = { field, value: (quoted ?? plain ?? "").trim(), not: minus === "-" };
    else if (quoted !== undefined && name === undefined) clause = { field: "text", value: quoted.trim(), not: minus === "-" };
    // Not a term: words with a colon in them, or a minus alone.
    else if (all === "-") clause = { field: "text", value: "-", not: false };
    else clause = { field: "text", value: all.slice(minus!.length).replaceAll('"', ""), not: minus === "-" };
    if (clause.value === "") continue;
    clauses.push({ ...clause, or });
    or = false;
  }
  return clauses;
}

/** The search that `clauses` are, as text: `parseQuery` reads the same ones back. */
export function queryText(clauses: readonly Clause[]): string {
  return clauses
    .map((c) => ({ ...c, value: c.value.replaceAll('"', "").trim() }))
    .filter((c) => c.value !== "")
    .map((c, i) => {
      const alone = parseQuery(c.value);
      // Bare words that would read as something else are quoted too.
      const quote = /\s/.test(c.value) || (c.field === "text" && !(alone.length === 1 && alone[0]!.field === "text" && !alone[0]!.not && alone[0]!.value === c.value));
      const value = quote ? `"${c.value}"` : c.value;
      return `${i > 0 && c.or ? "OR " : ""}${c.not ? "-" : ""}${c.field === "text" ? "" : `${c.field}:`}${value}`;
    })
    .join(" ");
}

const DAY = 86_400_000;

/** The start of a day written 2026-12-30 or 2026/12/30, here, or null. */
export function dayFrom(text: string): number | null {
  const m = /^(\d{4})[-/](\d{1,2})[-/](\d{1,2})$/.exec(text.trim());
  if (!m) return null;
  const [y, mo, d] = [Number(m[1]), Number(m[2]), Number(m[3])];
  const at = new Date(y, mo - 1, d);
  return at.getMonth() === mo - 1 && at.getDate() === d ? at.getTime() : null;
}

/** The time a length written 7d, 2w, 3m or 1y before `now`, or null. */
export function ago(text: string, now: number): number | null {
  const m = /^(\d{1,4})([dwmy])$/i.exec(text.trim());
  if (!m) return null;
  const n = Number(m[1]);
  const unit = m[2]!.toLowerCase();
  if (unit === "d" || unit === "w") return now - n * (unit === "w" ? 7 : 1) * DAY;
  const at = new Date(now);
  if (unit === "m") at.setMonth(at.getMonth() - n);
  else at.setFullYear(at.getFullYear() - n);
  return at.getTime();
}

/** What's wrong with a clause's value, or "". */
export function clauseProblem(c: Clause): string {
  const name = FIELDS.find((f) => f.field === c.field)!.name;
  if (c.value.trim() === "") return `“${name}” needs a value.`;
  const choices = CHOICES[c.field];
  if (choices && !choices.includes(c.value.toLowerCase())) return `“${name}” is one of: ${choices.join(", ")}.`;
  if ((c.field === "after" || c.field === "before") && dayFrom(c.value) === null) return `“${name}” needs a day, such as 2026-12-30.`;
  if ((c.field === "newer_than" || c.field === "older_than") && ago(c.value, 0) === null) return `“${name}” needs a length of time: 7d, 2w, 3m or 1y.`;
  return "";
}

/** The clauses whose conversations are found in the database, as keys for `found`. */
export const lookupKey = (c: Clause): string => `${c.field}:${c.value.trim().toLowerCase()}`;
export const lookups = (clauses: readonly Clause[]): string[] => [...new Set(clauses.filter((c) => c.field === "to" || c.field === "body").map(lookupKey))];

/** Whether an email (its `to` and `cc`) went to someone whose address or name has
 * `who` (in lower case) in it: the database finds it anywhere in an email. */
export function sentTo(data: Record<string, unknown>, who: string): boolean {
  return [data.to, data.cc].flat().some((a) => {
    const { address, name } = (a ?? {}) as Record<string, unknown>;
    return [address, name].some((s) => typeof s === "string" && s.toLowerCase().includes(who));
  });
}

/** Whether the search says which mailbox itself, so it isn't only of the one shown. */
export const choosesMailbox = (clauses: readonly Clause[]): boolean => clauses.some((c) => c.field === "in" && !c.not);

export interface Known {
  /** The ids of the labels with this name (in lower case). */
  labelIds: (name: string) => readonly string[];
  /** The threads (by `threadId`) a lookup found, or undefined while it's under way. */
  found: (key: string) => ReadonlySet<string> | undefined;
  /** The account's address, for "me". */
  me: string;
  now: number;
}

/** Whether a conversation matches `clauses`. While something is still being
 * looked up, none does. */
export function matcher(clauses: readonly Clause[], known: Known): (t: Thread) => boolean {
  if (lookups(clauses).some((k) => known.found(k) === undefined)) return () => false;
  const groups: ((t: Thread) => boolean)[][] = [];
  for (const c of clauses) {
    const is = test(c, known);
    const one = c.not ? (t: Thread) => !is(t) : is;
    if (c.or && groups.length > 0) groups[groups.length - 1]!.push(one);
    else groups.push([one]);
  }
  return (t) => groups.every((g) => g.some((is) => is(t)));
}

const none = () => false;

function test(c: Clause, known: Known): (t: Thread) => boolean {
  const value = c.value.trim().toLowerCase();
  switch (c.field) {
    case "text":
      return (t) => matches(t, [value]);
    case "from": {
      const who = value === "me" && known.me !== "" ? known.me.toLowerCase() : value;
      return (t) => t.from.some((a) => a.address.toLowerCase().includes(who) || (a.name ?? "").toLowerCase().includes(who));
    }
    case "subject":
      return (t) => t.subject.toLowerCase().includes(value);
    case "to":
    case "body": {
      const threads = known.found(lookupKey(c));
      return threads ? (t) => threads.has(t.threadId) : none;
    }
    case "label": {
      const ids = known.labelIds(value);
      return (t) => t.labels.some((l) => ids.includes(l));
    }
    case "in": {
      if (value === "anywhere") return () => true;
      const box = MAILBOXES.find((b) => b.key.toLowerCase() === value);
      return box && CHOICES.in!.includes(value) ? (t) => inMailbox(t, box) : none;
    }
    case "is":
      if (value === "unread") return (t) => t.unread > 0;
      if (value === "read") return (t) => t.unread === 0;
      return value === "starred" ? (t) => t.labels.includes("STARRED") : none;
    case "has":
      return value === "attachment" ? (t) => t.attachments : none;
    case "after":
    case "before": {
      const day = dayFrom(value);
      if (day === null) return none;
      return c.field === "after" ? (t) => t.date >= day : (t) => t.date < day;
    }
    case "newer_than":
    case "older_than": {
      const at = ago(value, known.now);
      if (at === null) return none;
      return c.field === "newer_than" ? (t) => t.date >= at : (t) => t.date < at;
    }
  }
}

// --- Saved ones ----------------------------------------------------------------------

/** The setting with the saved searches, which the sidebar lists. */
export const QUERIES_KEY = "mail.queries";

export interface SavedQuery {
  name: string;
  query: string;
}

/** The saved searches in a stored value, by name, each name once. */
export function queriesFrom(v: unknown): SavedQuery[] {
  if (!Array.isArray(v)) return [];
  const byName = new Map<string, SavedQuery>();
  for (const q of v as unknown[]) {
    const { name, query } = (q ?? {}) as Record<string, unknown>;
    if (typeof name === "string" && name.trim() !== "" && typeof query === "string") byName.set(name.trim(), { name: name.trim(), query });
  }
  return [...byName.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** What's wrong with saving `clauses` as `name`, or "". `was` is the name it had. */
export function saveProblem(name: string, clauses: readonly Clause[], all: readonly SavedQuery[], was: string | null): string {
  if (name.trim() === "") return "Give it a name to save it.";
  const taken = all.some((q) => q.name !== was && q.name.toLowerCase() === name.trim().toLowerCase());
  if (taken) return `There's already one named “${name.trim()}”.`;
  return clauses.map(clauseProblem).find((p) => p !== "") ?? "";
}

/** The saved searches with this one saved, in place of the one that was named `was`. */
export const withQuery = (all: readonly SavedQuery[], q: SavedQuery, was: string | null): SavedQuery[] =>
  queriesFrom([...all.filter((o) => o.name !== was), q]);
