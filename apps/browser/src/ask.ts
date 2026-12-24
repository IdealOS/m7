// Asking the database in plain words: the on-device model writes a SQLite query
// (modeld's write_sql), and dbd runs it over its read-only emails, contacts and
// tracks views (dbd's sql). What's shown of the answer.

import { isOne, numberText } from "../../../sdk/src/count.ts";

/** What dbd's sql answers. */
export interface SqlResult {
  columns: string[];
  rows: unknown[][];
  truncated: boolean;
}

/** Where an asked question is. */
export type Asking =
  | { kind: "idle" }
  | { kind: "writing" }
  | { kind: "running"; sql: string }
  | { kind: "done"; sql: string; result: SqlResult; seconds: number }
  | { kind: "failed"; sql: string; message: string };

/** Examples for an empty box. */
export const EXAMPLES = [
  "jazz songs from before 1960",
  "how many emails did I get today?",
  "contacts with a birthday in March",
];

/** A value as a cell shows it. */
export function cellText(v: unknown): string {
  if (v === null || v === undefined) return "";
  if (typeof v === "string") return v.replace(/\s+/g, " ");
  if (typeof v === "number") return Number.isInteger(v) ? String(v) : String(Math.round(v * 100) / 100);
  return JSON.stringify(v);
}

/** Where the result's document ids are: its `id` column, if it has one. */
export function idColumn(r: SqlResult): number {
  return r.columns.findIndex((c) => c.toLowerCase() === "id");
}

/** The document a row is, if its result has ids. */
export function rowDoc(r: SqlResult, row: number): string | null {
  const at = idColumn(r);
  const v = at < 0 ? undefined : r.rows[row]?.[at];
  return typeof v === "string" && v ? v : null;
}

/** Each column's width: its title's and its longest value's, within bounds. */
export function columnWidths(r: SqlResult): number[] {
  return r.columns.map((c, i) => {
    const longest = r.rows.slice(0, 50).reduce((n, row) => Math.max(n, cellText(row[i]).length), c.length);
    return Math.max(60, Math.min(260, longest * 8 + 16));
  });
}

/** A line about what was found. */
export function summary(r: SqlResult, seconds: number, locale?: string): string {
  const n = r.rows.length;
  const found = n === 0 ? "Nothing found" : `${numberText(n, locale)}${r.truncated ? "+" : ""} ${isOne(n, locale) ? "row" : "rows"}`;
  return `${found} · ${seconds < 10 ? seconds.toFixed(1) : Math.round(seconds)} s`;
}

/** What to say when writing the query fails, by its error code. */
export function writeFailure(code: string | undefined, message: string): string {
  switch (code) {
    case "no_model":
      return "No language model is installed, so questions can't be turned into queries.";
    case "low_memory":
      return "There isn't enough free memory to load the language model now.";
    case "not_found":
    case "no_such_service":
      return "The model service isn't running.";
    default:
      return `The model couldn't write a query: ${message}`;
  }
}

/** What to say when the query it wrote doesn't run. The model is small: it's
 * sometimes wrong, so say so. */
export function runFailure(message: string): string {
  return `The query the model wrote didn't work: ${message}. Try asking another way.`;
}
