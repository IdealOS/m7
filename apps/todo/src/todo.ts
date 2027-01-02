/// <reference path="../../../sdk/src/temporal.d.ts" />
// To-dos, projects and areas, apart from the widgets so they can be tested.
//
// Everything is a document. A `Todo` has a title, notes, a checklist, tags, a
// `when` (a day to start on) and a `deadline`, and links to the `Project` or
// `Area` it's in. Where it shows comes from those fields and `start`:
//
//   Inbox     not yet sorted: start "inbox", in no project or area, no day
//   Today     a `when` of today or before, or a deadline that's here
//   Upcoming  a `when` after today, by day
//   Anytime   sorted, and not put off: everything open but the Inbox,
//             Someday and Upcoming (Today's to-dos are here too)
//   Someday   start "someday": put off, with no day
//   Logbook   completed on an earlier day, newest first
//
// A to-do completed today stays, ticked, where it was until the day ends.
//
// Days are local calendar days, "YYYY-MM-DD", so they sort as text. Every list
// keeps one order, `order`: moving a to-do puts it between its new neighbours,
// which changes one document.

import type { Doc } from "moxonkit";
import { countText } from "../../../sdk/src/count.ts";
import { dateFormat, relativeDayText } from "../../../sdk/src/date.ts";
import { EVENT_DAYS, type DayEvent } from "./events.ts";

export const TODO = "Todo";
export const PROJECT = "Project";
export const AREA = "Area";

/** A calendar day, "YYYY-MM-DD". */
export type Day = string;
export type Start = "inbox" | "anytime" | "someday";

export interface ChecklistItem {
  /** Stable while the list changes, so rows follow their items. */
  id: string;
  text: string;
  done: boolean;
}

export interface Todo {
  id: string;
  title: string;
  notes: string;
  checklist: ChecklistItem[];
  tags: string[];
  start: Start;
  when: Day | null;
  deadline: Day | null;
  project: string | null;
  area: string | null;
  order: number;
  /** When it was completed (ms), or null while open. */
  completed: number | null;
  created: number;
}

export interface Project {
  id: string;
  title: string;
  notes: string;
  area: string | null;
  order: number;
  completed: number | null;
  created: number;
}

export interface Area {
  id: string;
  title: string;
  order: number;
  created: number;
}

/** What the main pane shows. */
export type View =
  | { kind: "inbox" }
  | { kind: "today" }
  | { kind: "upcoming" }
  | { kind: "anytime" }
  | { kind: "someday" }
  | { kind: "logbook" }
  | { kind: "project"; id: string }
  | { kind: "area"; id: string };

export type ListKind = "inbox" | "today" | "upcoming" | "anytime" | "someday" | "logbook";

/** The built-in lists, in the sidebar's order, with their Lucide icons. */
export const LISTS: { kind: ListKind; name: string; icon: string }[] = [
  { kind: "inbox", name: "Inbox", icon: "inbox" },
  { kind: "today", name: "Today", icon: "sun" },
  { kind: "upcoming", name: "Upcoming", icon: "calendar-days" },
  { kind: "anytime", name: "Anytime", icon: "layers" },
  { kind: "someday", name: "Someday", icon: "cloud" },
  { kind: "logbook", name: "Logbook", icon: "book-check" },
];

// --- Reading documents ------------------------------------------------------------

const str = (v: unknown) => (typeof v === "string" ? v : "");
const num = (v: unknown, or: number) => (typeof v === "number" && Number.isFinite(v) ? v : or);
const DAY_RE = /^\d{4}-\d{2}-\d{2}$/;
const day = (v: unknown): Day | null => (typeof v === "string" && DAY_RE.test(v) ? v : null);

/** The id a link (`{"$link": id}`) points to, or null. */
export function linkId(v: unknown): string | null {
  const id = typeof v === "object" && v !== null ? (v as { $link?: unknown }).$link : undefined;
  return typeof id === "string" && id !== "" ? id : null;
}

/** A link to document `id`, or null (which a patch takes as "none"). */
export const link = (id: string | null) => (id === null ? null : { $link: id });

function checklistOf(v: unknown): ChecklistItem[] {
  if (!Array.isArray(v)) return [];
  return v
    .filter((x): x is Record<string, unknown> => typeof x === "object" && x !== null)
    .map((x, i) => ({ id: str(x.id) || `item${i}`, text: str(x.text), done: x.done === true }));
}

export function todoOf(d: Doc): Todo {
  const x = d.data;
  const start = x.start === "anytime" || x.start === "someday" ? x.start : "inbox";
  return {
    id: d.id,
    title: str(x.title),
    notes: str(x.notes),
    checklist: checklistOf(x.checklist),
    // Added on two devices at once, a tag is there twice. Older ones may have capitals.
    tags: Array.isArray(x.tags) ? [...new Set(x.tags.filter((t): t is string => typeof t === "string" && t.trim() !== "").map((t) => t.toLowerCase()))] : [],
    start,
    when: day(x.when),
    deadline: day(x.deadline),
    project: linkId(x.project),
    area: linkId(x.area),
    order: num(x.order, d.created),
    completed: typeof x.completed === "number" ? x.completed : null,
    created: d.created,
  };
}

export function projectOf(d: Doc): Project {
  const x = d.data;
  return {
    id: d.id,
    title: str(x.title),
    notes: str(x.notes),
    area: linkId(x.area),
    order: num(x.order, d.created),
    completed: typeof x.completed === "number" ? x.completed : null,
    created: d.created,
  };
}

export function areaOf(d: Doc): Area {
  return { id: d.id, title: str(d.data.title), order: num(d.data.order, d.created), created: d.created };
}

/** By `order`, then oldest first. */
export function byOrder<T extends { order: number; created: number }>(items: T[]): T[] {
  return [...items].sort((a, b) => a.order - b.order || a.created - b.created);
}

// --- Days ---------------------------------------------------------------------------

const MONTH_NAMES = ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
const DAY_NAMES = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];

/** The local day of time `ms`. */
export function dayOf(ms: number): Day {
  return Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO(Temporal.Now.timeZoneId()).toPlainDate().toString();
}

/** Day `d` as a Temporal day, for arithmetic. */
const plain = (d: Day) => Temporal.PlainDate.from(d);

export function addDays(d: Day, n: number): Day {
  return plain(d).add({ days: n }).toString();
}

/** Days from `a` to `b` (negative if `b` is before `a`). */
export function daysBetween(a: Day, b: Day): number {
  return plain(a).until(b).days;
}

/** 0 for Sunday to 6 for Saturday. */
export const weekday = (d: Day) => plain(d).dayOfWeek % 7;

/** The day `year`-`month`-`date`, or undefined if there's no such day. */
function dayAt(year: number, month: number, date: number): Day | undefined {
  try {
    return Temporal.PlainDate.from({ year, month, day: date }, { overflow: "reject" }).toString();
  } catch {
    return undefined;
  }
}

/** A day briefly, from `today`: "Today", "Tomorrow", "Wed" this week, "Fri 11 Dec", "4 Jan 2028". */
export function dayText(d: Day, today: Day, locale?: string): string {
  const n = daysBetween(today, d);
  if (n >= -1 && n <= 1) return relativeDayText(n, locale);
  const t = plain(d).toZonedDateTime("UTC").epochMilliseconds;
  const fields: Intl.DateTimeFormatOptions =
    n > 1 && n < 7
      ? { weekday: "short" }
      : d.slice(0, 4) === today.slice(0, 4)
        ? { weekday: "short", day: "numeric", month: "short" }
        : { day: "numeric", month: "short", year: "numeric" };
  return dateFormat(locale, { ...fields, timeZone: "UTC" }).format(t);
}

/** A day in full: "Monday, November 30", or "Montag, 30. November" in German. */
export function longDay(d: Day, locale?: string): string {
  const t = plain(d).toZonedDateTime("UTC").epochMilliseconds;
  return dateFormat(locale, { weekday: "long", month: "long", day: "numeric", timeZone: "UTC" }).format(t);
}

/** A deadline from `today`: "Due today", "3 days left", "2 days late". */
export function deadlineText(d: Day, today: Day, locale?: string): string {
  const n = daysBetween(today, d);
  if (n === 0) return "Due today";
  if (n === 1) return "Due tomorrow";
  const days = countText(Math.abs(n), "day", "days", locale);
  return n > 0 ? `${days} left` : `${days} late`;
}

/**
 * A day from what someone typed, from `today`: "today", "tomorrow", a weekday
 * ("fri", the next one after today), "next week" (next Monday), "in 3 days",
 * "+3", "2w", "4 dec", "dec 4" (the next one), "2026-12-04". "someday" when
 * `someday` is allowed. null for empty (no day); undefined when not understood.
 */
export function parseDay(text: string, today: Day, someday = false): Day | "someday" | null | undefined {
  const t = text.trim().toLowerCase().replace(/\s+/g, " ");
  if (t === "" || t === "none" || t === "no date") return null;
  if (someday && t === "someday") return "someday";
  if (t === "today" || t === "tod" || t === "now") return today;
  if (t === "tomorrow" || t === "tom" || t === "tmr") return addDays(today, 1);
  if (t === "next week") return addDays(today, ((8 - weekday(today)) % 7) || 7);
  if (t === "this weekend" || t === "weekend") {
    const w = weekday(today);
    return w === 6 || w === 0 ? today : addDays(today, 6 - w);
  }
  const rel = /^(?:in |\+)?(\d+) ?(d|days?|w|weeks?)?$/.exec(t);
  if (rel && (t.startsWith("+") || t.startsWith("in ") || rel[2] !== undefined)) {
    const n = Number(rel[1]) * (rel[2]?.startsWith("w") ? 7 : 1);
    return addDays(today, n);
  }
  const wd = DAY_NAMES.findIndex((name) => t.length >= 3 && name.startsWith(t.replace(/^next /, "")));
  if (wd >= 0) return addDays(today, ((wd - weekday(today) + 7) % 7) || 7);
  if (DAY_RE.test(t)) return dayAt(Number(t.slice(0, 4)), Number(t.slice(5, 7)), Number(t.slice(8, 10)));
  const md = /^(\d{1,2}) ([a-z]+)(?: (\d{4}))?$/.exec(t) ?? swap(/^([a-z]+) (\d{1,2})(?:,? (\d{4}))?$/.exec(t));
  if (md) {
    const month = MONTH_NAMES.findIndex((m) => md[2].length >= 3 && m.startsWith(md[2]));
    const date = Number(md[1]);
    if (month < 0 || date < 1 || date > 31) return undefined;
    const make = (year: number) => dayAt(year, month + 1, date);
    if (md[3]) return make(Number(md[3]));
    // The next one from today: 29 February can be up to 8 years away.
    const year = Number(today.slice(0, 4));
    for (let y = year; y <= year + 8; y++) {
      const d = make(y);
      if (d !== undefined && d >= today) return d;
    }
    return undefined;
  }
  return undefined;
}

/** A "month date" match as "date month", so both orders read the same. */
function swap(m: RegExpExecArray | null): [string, string, string, string | undefined] | null {
  return m ? [m[0], m[2], m[1], m[3]] : null;
}

// --- Where a to-do shows ------------------------------------------------------------

export const isOpen = (t: Todo) => t.completed === null;

/** When day `d` starts here, in milliseconds since the epoch. */
const startOf = (d: Day) => plain(d).toZonedDateTime(Temporal.Now.timeZoneId()).epochMilliseconds;

export const inInbox = (t: Todo) => t.start === "inbox" && t.project === null && t.area === null && t.when === null;

export const inToday = (t: Todo, today: Day) =>
  (t.when !== null && t.when <= today) || (t.deadline !== null && t.deadline <= today);

export const isUpcoming = (t: Todo, today: Day) => t.when !== null && t.when > today;

export const inSomeday = (t: Todo) => t.start === "someday" && t.when === null;

export const inAnytime = (t: Todo, today: Day) => !inInbox(t) && !inSomeday(t) && !isUpcoming(t, today);

/** Whether to-do `t` belongs in list or project or area `v` (open or not). */
export function belongs(t: Todo, v: View, today: Day): boolean {
  switch (v.kind) {
    case "inbox":
      return inInbox(t);
    case "today":
      return inToday(t, today);
    case "upcoming":
      return isUpcoming(t, today);
    case "anytime":
      return inAnytime(t, today);
    case "someday":
      return inSomeday(t);
    case "logbook":
      return !isOpen(t);
    case "project":
      return t.project === v.id;
    case "area":
      return t.area === v.id && t.project === null;
  }
}

/**
 * The to-dos view `v` lists, in order: those that belong there and are open, or
 * were completed today. The Logbook has those completed on earlier days, newest
 * first; Upcoming is by day.
 */
export function todosIn(all: Todo[], v: View, today: Day): Todo[] {
  const dayStart = startOf(today);
  const logged = (t: Todo) => t.completed !== null && t.completed < dayStart;
  if (v.kind === "logbook") return all.filter(logged).sort((a, b) => (b.completed ?? 0) - (a.completed ?? 0));
  const shown = byOrder(all.filter((t) => !logged(t) && belongs(t, v, today)));
  if (v.kind === "upcoming") return shown.sort((a, b) => (a.when ?? "").localeCompare(b.when ?? "") || a.order - b.order);
  return shown;
}

/** How many open to-dos each built-in list has (the sidebar's counts). */
export function counts(all: Todo[], today: Day): { inbox: number; today: number; late: number } {
  const open = all.filter(isOpen);
  return {
    inbox: open.filter(inInbox).length,
    today: open.filter((t) => inToday(t, today)).length,
    late: open.filter((t) => t.deadline !== null && t.deadline < today).length,
  };
}

/** A project's to-dos done and in all. */
export function progress(projectId: string, all: Todo[]): { done: number; total: number } {
  const mine = all.filter((t) => t.project === projectId);
  return { done: mine.filter((t) => !isOpen(t)).length, total: mine.length };
}

/** "3 of 7", or "" for an empty project. */
export function progressText(p: { done: number; total: number }): string {
  return p.total === 0 ? "" : `${p.done} of ${p.total}`;
}

// --- The rows a list shows ------------------------------------------------------------

/** A row of the main list: a to-do, a project (in an area), a day's heading,
 * or a calendar event on a day of Upcoming (read-only). */
export type Row =
  | { kind: "todo"; todo: Todo }
  | { kind: "project"; project: Project }
  | { kind: "heading"; text: string; key: string }
  | { kind: "event"; event: DayEvent; day: Day };

/**
 * The rows view `v` shows. Upcoming has a heading for each day, with the day's
 * calendar events (from `events`, by day) before its to-dos: every day with
 * events for the next week, and after that the days that have to-dos. An area
 * lists its projects, then its own to-dos; the Logbook its completed projects too.
 */
export function rowsFor(v: View, todos: Todo[], projects: Project[], today: Day, events?: Map<Day, DayEvent[]>): Row[] {
  const items = todosIn(todos, v, today);
  const todoRows = (ts: Todo[]): Row[] => ts.map((todo) => ({ kind: "todo", todo }));
  if (v.kind === "upcoming") {
    const byDay = new Map<Day, Todo[]>();
    for (const t of items) {
      const d = t.when ?? "";
      const list = byDay.get(d);
      if (list) list.push(t);
      else byDay.set(d, [t]);
    }
    const week = addDays(today, EVENT_DAYS);
    const days = new Set(byDay.keys());
    for (const d of events?.keys() ?? []) if (d > today && (d <= week || byDay.has(d))) days.add(d);
    const rows: Row[] = [];
    for (const d of [...days].sort()) {
      rows.push({ kind: "heading", text: dayText(d, today), key: d });
      for (const event of events?.get(d) ?? []) rows.push({ kind: "event", event, day: d });
      rows.push(...todoRows(byDay.get(d) ?? []));
    }
    return rows;
  }
  if (v.kind === "area") {
    const ps = byOrder(projects.filter((p) => p.area === v.id && p.completed === null));
    return [...ps.map((project): Row => ({ kind: "project", project })), ...todoRows(items)];
  }
  if (v.kind === "logbook") {
    const done = projects.filter((p) => p.completed !== null).map((project): Row => ({ kind: "project", project }));
    const all = [...done, ...todoRows(items)];
    const when = (r: Row) => (r.kind === "todo" ? r.todo.completed : r.kind === "project" ? r.project.completed : 0) ?? 0;
    return all.sort((a, b) => when(b) - when(a));
  }
  return todoRows(items);
}

/** Whether the rows of view `v` are in the order `order` gives, so they can be dragged. */
export const reorderable = (v: View) => v.kind !== "upcoming" && v.kind !== "logbook";

// --- Search -------------------------------------------------------------------------

/** Text folded for matching: lower case, without accents. */
export const fold = (s: string) => s.normalize("NFD").replace(/[̀-ͯ]/g, "").toLowerCase();

export const words = (s: string) => fold(s).split(/\s+/).filter((w) => w !== "");

/** Whether every word is in the to-do's title, notes, checklist, tags or project's title. */
export function matches(t: Todo, ws: string[], projectTitle = ""): boolean {
  if (ws.length === 0) return true;
  const hay = fold([t.title, t.notes, ...t.checklist.map((c) => c.text), ...t.tags.map((g) => `#${g}`), projectTitle].join("\n"));
  return ws.every((w) => hay.includes(w));
}

/** Every to-do that matches `text`: open ones first, by order, then the completed. */
export function search(all: Todo[], text: string, projectTitle: (id: string | null) => string): Todo[] {
  const ws = words(text);
  if (ws.length === 0) return [];
  const found = all.filter((t) => matches(t, ws, projectTitle(t.project)));
  return [...byOrder(found.filter(isOpen)), ...found.filter((t) => !isOpen(t)).sort((a, b) => (b.completed ?? 0) - (a.completed ?? 0))];
}

// --- Changes ----------------------------------------------------------------------------

export type Patch = Record<string, unknown>;

/** Tags from what someone typed: separated by commas (or spaces), without `#`, in lower case, each once. */
export function tagsFrom(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(/[,\s]+/)) {
    const tag = raw.replace(/^#+/, "").trim().toLowerCase();
    if (tag !== "" && !seen.has(fold(tag))) {
      seen.add(fold(tag));
      out.push(tag);
    }
  }
  return out;
}

/** A quick entry's title, with `#tags` taken out of it into tags. */
export function quickEntry(text: string): { title: string; tags: string[] } {
  const tags = tagsFrom((text.match(/(^|\s)#[^\s#,]+/g) ?? []).join(" "));
  const title = text.replace(/(^|\s)#[^\s#,]+/g, " ").replace(/\s+/g, " ").trim();
  return { title, tags };
}

/** To-dos as text for the clipboard: a line each, its title and then its
 * tags as quick entry reads them, so pasting the text makes them again. */
export function todosText(todos: Todo[]): string {
  return todos.map((t) => [t.title, ...t.tags.map((tag) => `#${tag}`)].join(" ")).join("\n");
}

/** The to-dos pasted text makes: one for each line with a title (see `quickEntry`). */
export function pastedTodos(text: string): string[] {
  return text.split(/\r?\n/).filter((line) => quickEntry(line).title !== "");
}

/** The data of a new to-do typed into view `v`'s quick entry: it goes where it was typed. */
export function newTodo(text: string, v: View, today: Day, order: number): Patch | null {
  const { title, tags } = quickEntry(text);
  return title === "" ? null : { ...blankTodo(v, today, order), title, tags };
}

/** The data of a to-do made in view `v` before it has a title (New Task). */
export function blankTodo(v: View, today: Day, order: number): Patch {
  const data: Patch = { title: "", notes: "", checklist: [], tags: [], start: "anytime", order };
  switch (v.kind) {
    case "inbox":
    case "logbook":
      data.start = "inbox";
      break;
    case "today":
      data.when = today;
      break;
    case "upcoming":
      data.when = addDays(today, 1);
      break;
    case "someday":
      data.start = "someday";
      break;
    case "project":
      data.project = link(v.id);
      break;
    case "area":
      data.area = link(v.id);
      break;
  }
  return data;
}

/** An order after every other's: where a new project or area goes. */
export const orderAfter = (items: { order: number }[]) => items.reduce((m, t) => Math.max(m, t.order), 0) + 1;

/** An order before every other's: where a new to-do goes, or the first of `count` new ones. */
export const orderBefore = (items: { order: number }[], count = 1) => items.reduce((m, t) => Math.min(m, t.order), 1) - count;

/** Setting a to-do's day (or Someday, or none). A day takes it out of the Inbox and Someday. */
export function scheduled(t: Todo, when: Day | "someday" | null): Patch {
  if (when === "someday") return { when: null, start: "someday" };
  if (when === null) return { when: null, start: t.start === "inbox" && t.project === null && t.area === null ? "inbox" : "anytime" };
  return { when, start: "anytime" };
}

/** Where a to-do can be moved: a built-in list, a project or an area. */
export type Place = View;

/**
 * Moving to-do `t` to place `p`: into a project or area (out of the Inbox), back
 * to the Inbox (out of its project or area, without a day), onto Today (today),
 * Anytime (no longer put off), Someday, or the Logbook (completed, at `now`).
 * null when it's already there.
 */
export function movedTo(t: Todo, p: Place, today: Day, now: number): Patch | null {
  const out = t.start === "inbox" ? "anytime" : t.start;
  switch (p.kind) {
    case "inbox":
      return inInbox(t) ? null : { start: "inbox", when: null, project: null, area: null };
    case "today":
      return t.when === today ? null : { when: today, start: "anytime" };
    case "upcoming":
      return isUpcoming(t, today) ? null : { when: addDays(today, 1), start: "anytime" };
    case "anytime":
      return inAnytime(t, today) && t.start === "anytime" ? null : { start: "anytime", when: isUpcoming(t, today) ? null : t.when };
    case "someday":
      return inSomeday(t) ? null : { start: "someday", when: null };
    case "logbook":
      return isOpen(t) ? { completed: now } : null;
    case "project":
      return t.project === p.id ? null : { project: link(p.id), area: null, start: out };
    case "area":
      return t.area === p.id && t.project === null ? null : { area: link(p.id), project: null, start: out };
  }
}

/** Taking a to-do out of its project or area, keeping its day: null if it's in neither. */
export function unfiled(t: Todo): Patch | null {
  return t.project === null && t.area === null ? null : { project: null, area: null };
}

/** Completing or reopening. */
export const completedPatch = (done: boolean, now: number): Patch => ({ completed: done ? now : null });

/** A checklist with item `id` changed (or removed, for null). */
export function checklistWith(list: ChecklistItem[], id: string, change: Partial<ChecklistItem> | null): ChecklistItem[] {
  if (change === null) return list.filter((c) => c.id !== id);
  return list.map((c) => (c.id === id ? { ...c, ...change } : c));
}

/** A checklist with what's been typed and not yet saved: items' new texts by
 * their ids, and the text of one being added, which gets `id`. Null when that
 * changes nothing. */
export function checklistTyped(list: ChecklistItem[], typed: ReadonlyMap<string, string>, adding: string, id: string): ChecklistItem[] | null {
  const text = adding.trim();
  if (text === "" && !list.some((c) => (typed.get(c.id) ?? c.text) !== c.text)) return null;
  const now = list.map((c) => ({ ...c, text: typed.get(c.id) ?? c.text }));
  return text === "" ? now : [...now, { id, text, done: false }];
}

/** "2/5" for a checklist with some of five done, or "" without one. */
export function checklistText(list: ChecklistItem[]): string {
  return list.length === 0 ? "" : `${list.filter((c) => c.done).length}/${list.length}`;
}

// --- Order ------------------------------------------------------------------------------

/** The smallest gap kept between neighbours before a list is numbered again. */
const MIN_GAP = 1e-6;

/**
 * New orders for moving the item at `from` in `items` (in their order) to
 * `to`, as removing it and inserting it at `to` would put it: usually just the
 * moved one, between its new neighbours; every item, numbered 1, 2, 3..., when
 * they're too close (or out of order) for a number between them.
 */
export function reorder(items: { id: string; order: number }[], from: number, to: number): [string, number][] {
  if (from < 0 || from >= items.length || to < 0 || to >= items.length || from === to) return [];
  const rest = items.filter((_, i) => i !== from);
  const moved = items[from];
  return placeAt(rest, to, moved.id, () => {
    const all = [...rest];
    all.splice(to, 0, moved);
    return all;
  });
}

/**
 * An order for item `id` at index `at` among `siblings` (in order, without it):
 * between its neighbours, or a fresh numbering of all of them (from `all`) when
 * there's no room.
 */
function placeAt(
  siblings: { id: string; order: number }[],
  at: number,
  id: string,
  all: () => { id: string; order: number }[],
): [string, number][] {
  const before = siblings[at - 1]?.order;
  const after = siblings[at]?.order;
  let order: number;
  if (before === undefined && after === undefined) order = 1;
  else if (before === undefined) order = after! - 1;
  else if (after === undefined) order = before + 1;
  else order = (before + after) / 2;
  if (before !== undefined && after !== undefined && after - before < MIN_GAP * 2) {
    return all()
      .map((x, i): [string, number] => [x.id, i + 1])
      .filter(([xid, o]) => xid === id || o !== (siblings.find((s) => s.id === xid)?.order ?? NaN));
  }
  return [[id, order]];
}

// --- The sidebar's projects and areas -----------------------------------------------------

/** A row of the sidebar's tree: an area, or a project (in an area, or on its own above them). */
export type TreeRow = { kind: "area"; area: Area } | { kind: "project"; project: Project };

/** Projects in no area first, then each area followed by its open projects. */
export function tree(areas: Area[], projects: Project[]): TreeRow[] {
  const open = byOrder(projects.filter((p) => p.completed === null));
  const known = new Set(areas.map((a) => a.id));
  const rows: TreeRow[] = open.filter((p) => p.area === null || !known.has(p.area)).map((project) => ({ kind: "project", project }));
  for (const area of byOrder(areas)) {
    rows.push({ kind: "area", area });
    for (const project of open.filter((p) => p.area === area.id)) rows.push({ kind: "project", project });
  }
  return rows;
}

/**
 * Dragging tree row `from` to `to`: an area moves among the areas (its
 * projects with it); a project goes into the area above where it's dropped (no
 * area, above them all) and between the projects there. Each change is a
 * document and its patch.
 */
export function treeMove(rows: TreeRow[], from: number, to: number): [string, Patch][] {
  const moved = rows[from];
  if (!moved || to < 0 || to >= rows.length || from === to) return [];
  const rest = rows.filter((_, i) => i !== from);
  const above = rest.slice(0, to);
  if (moved.kind === "area") {
    const areas = rows.flatMap((r) => (r.kind === "area" ? [r.area] : []));
    const fromA = areas.findIndex((a) => a.id === moved.area.id);
    // Dropped among the projects at the top, it's first.
    const toA = above.filter((r) => r.kind === "area").length;
    return reorder(areas, fromA, toA).map(([id, order]) => [id, { order }]);
  }
  const lastArea = [...above].reverse().find((r) => r.kind === "area");
  const area = lastArea?.kind === "area" ? lastArea.area.id : null;
  const group = (rs: TreeRow[]) => rs.flatMap((r) => (r.kind === "project" && inGroup(rows, r, area) ? [r.project] : []));
  const siblings = group(rest);
  const at = group(above).length;
  const placed = placeAt(siblings, at, moved.project.id, () => {
    const all = [...siblings];
    all.splice(at, 0, moved.project);
    return all;
  });
  return placed.map(([id, order]): [string, Patch] =>
    id === moved.project.id && moved.project.area !== area ? [id, { order, area: link(area) }] : [id, { order }],
  );
}

/** Whether a project row is shown in `area`'s group (a project of an unknown area shows at the top). */
function inGroup(rows: TreeRow[], r: TreeRow, area: string | null): boolean {
  if (r.kind !== "project") return false;
  if (area !== null) return r.project.area === area;
  const known = new Set(rows.flatMap((x) => (x.kind === "area" ? [x.area.id] : [])));
  return r.project.area === null || !known.has(r.project.area);
}

/** The title of a view, for the main pane's heading. */
export function viewTitle(v: View, projects: Project[], areas: Area[]): string {
  if (v.kind === "project") return projects.find((p) => p.id === v.id)?.title || "New project";
  if (v.kind === "area") return areas.find((a) => a.id === v.id)?.title || "New area";
  return LISTS.find((l) => l.kind === v.kind)?.name ?? "";
}

/** The same view? */
export const sameView = (a: View, b: View) =>
  a.kind === b.kind && (a.kind === "project" || a.kind === "area" ? a.id === (b as { id: string }).id : true);

/**
 * Dragging main-list row `from` to `to`: a to-do moves among the to-dos, a
 * project among the projects (an area shows both), each as `reorder` does.
 * Headings don't move. Each change is a document and its patch.
 */
export function rowMove(rows: Row[], from: number, to: number): [string, Patch][] {
  const moved = rows[from];
  if (!moved || moved.kind === "heading" || moved.kind === "event" || to < 0 || to >= rows.length || from === to) return [];
  const rest = rows.filter((_, i) => i !== from);
  const at = rest.slice(0, to).filter((r) => r.kind === moved.kind).length;
  const items = rows.flatMap((r) => (r.kind === "todo" && moved.kind === "todo" ? [r.todo] : r.kind === "project" && moved.kind === "project" ? [r.project] : []));
  const id = moved.kind === "todo" ? moved.todo.id : moved.project.id;
  return reorder(items, items.findIndex((x) => x.id === id), at).map(([x, order]) => [x, { order }]);
}
