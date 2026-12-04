// What the Logs tab shows, apart from drawing it: whose logs a window has, which
// records a filter keeps, and how a record reads in a row.

import type { InspectWindow, LogLevel, LogRecord } from "@idealos/sdk";

/** Most records the Inspector keeps while following; the oldest go first. */
export const MAX_RECORDS = 2000;

/** The app whose logs a window shows: its owner, if session runs it. */
export function appOf(w: InspectWindow | undefined): string | undefined {
  const owner = w?.owner;
  return owner && !owner.startsWith("conn:") ? owner : undefined;
}

/** Why a window has no logs to show, or "" when it has (an app's). */
export function noLogsReason(w: InspectWindow | undefined): string {
  if (!w) return "No other windows are open.";
  if (appOf(w)) return "";
  if (w.owner) return "This app was run by hand, so what it prints goes to the terminal it was started from.";
  return "This window is a system service's; session keeps logs only for apps.";
}

/** Why a window has no data to show, or "" when it has (an app's). */
export function noDataReason(w: InspectWindow | undefined): string {
  if (!w) return "No other windows are open.";
  if (appOf(w)) return "";
  if (w.owner) return "This app was run by hand, so the database treats it as a tool, not as an app with documents of its own.";
  return "This window is a system service's, which may read everything.";
}

/** `old`, then `incoming`, keeping the newest `MAX_RECORDS`. */
export function append(old: LogRecord[], incoming: LogRecord[]): LogRecord[] {
  const all = incoming.length === 0 ? old : old.concat(incoming);
  return all.length > MAX_RECORDS ? all.slice(all.length - MAX_RECORDS) : all;
}

export type Filter = "Everything" | "Info and up" | "Warnings and errors" | "Errors";
export const FILTERS: Filter[] = ["Everything", "Info and up", "Warnings and errors", "Errors"];

const RANK: Record<LogLevel, number> = { trace: 0, debug: 1, info: 2, print: 2, session: 2, warn: 3, error: 4 };
const LEAST: Record<Filter, number> = { Everything: 0, "Info and up": 2, "Warnings and errors": 3, Errors: 4 };

/**
 * Whether `filter` and `search` (any case) keep record `r`. session's notes
 * (started, exited) pass every filter, to show where the app restarted.
 */
export function kept(r: LogRecord, filter: Filter, search: string): boolean {
  if (r.level !== "session" && RANK[r.level] < LEAST[filter]) return false;
  return search === "" || r.text.toLowerCase().includes(search.toLowerCase());
}

/** A level's colour in the list. */
export function levelColor(level: LogLevel): string {
  switch (level) {
    case "error":
      return "$danger";
    case "warn":
      return "$warn";
    case "session":
      return "$accent";
    case "debug":
    case "trace":
      return "$muted";
    default:
      return "$text";
  }
}

/** `HH:MM:SS.mmm`, in this device's time. */
export function clock(ms: number): string {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(d.getHours())}:${two(d.getMinutes())}:${two(d.getSeconds())}.${String(d.getMilliseconds()).padStart(3, "0")}`;
}

/** A record's first line, with a mark when there are more (a stack trace). */
export function firstLine(text: string): string {
  const end = text.indexOf("\n");
  return end < 0 ? text : `${text.slice(0, end)} …`;
}
