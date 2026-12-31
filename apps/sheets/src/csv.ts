// CSV files, in and out. Coming in, each cell is as if it were typed, but what only looks
// like a number (a postcode, a phone number) stays text, and numbers and dates written the
// way other countries write them are read their way.

import { COLUMNS, letters, nameOf, placeOf, ROWS } from "./address.ts";
import { type Cell, isFormula } from "./calc.ts";
import { read } from "./formula.ts";
import { draftOf, empty, type Look, type Sheet, WIDTH } from "./sheet.ts";
import { asTyped, isFault, type Scalar } from "./values.ts";

/** What may be between two cells, the likeliest first of those that would fit. */
const BETWEEN = ["\t", ";", ",", "|"] as const;
/** How many rows are looked at to see which it is. */
const LOOKED_AT = 20;

/** `text` as rows of cells with `between` between them, at most `most` rows. */
function split(text: string, between: string, most = Infinity): string[][] {
  const rows: string[][] = [];
  let row: string[] = [];
  let i = 0;
  while (i < text.length && rows.length < most) {
    let cell = "";
    if (text[i] === '"') {
      // Quoted: up to a quote that isn't doubled. One never closed goes on to the end.
      for (i++; ; ) {
        const end = text.indexOf('"', i);
        cell += text.slice(i, end < 0 ? text.length : end);
        i = end < 0 ? text.length : end + 1;
        if (end < 0 || text[i] !== '"') break;
        cell += '"';
        i++;
      }
    }
    let end = i;
    while (end < text.length && text[end] !== between && text[end] !== "\n" && text[end] !== "\r") end++;
    cell += text.slice(i, end);
    row.push(cell);
    i = end;
    if (text[i] === between) {
      i++;
      // The file ends in an empty cell.
      if (i === text.length) row.push("");
      continue;
    }
    i += text[i] === "\r" && text[i + 1] === "\n" ? 2 : 1;
    rows.push(row);
    row = [];
  }
  if (row.length && rows.length < most) rows.push(row);
  return rows;
}

/** What's between the cells of `text`: what makes its rows as long as each other, or else
 * what's in its first row most. */
function betweenIn(text: string): string {
  const found = BETWEEN.map((b) => ({ b, rows: split(text, b, LOOKED_AT).filter((r) => r.length > 1 || r[0] !== "") }));
  const even = found.find(({ rows }) => rows.length > 0 && rows[0]!.length > 1 && rows.every((r) => r.length === rows[0]!.length));
  if (even) return even.b;
  const most = found.reduce((a, x) => ((x.rows[0]?.length ?? 0) > (a.rows[0]?.length ?? 0) ? x : a));
  return (most.rows[0]?.length ?? 0) > 1 ? most.b : ",";
}

/** The rows of a CSV file, whichever way it's written. */
export function csvRows(text: string): string[][] {
  let t = text.replace(/^\ufeff/, "");
  // Excel's own way to say what's between the cells.
  const said = /^sep=(.)\r?\n/i.exec(t);
  if (said) t = t.slice(said[0].length);
  return split(t, said ? said[1]! : betweenIn(t));
}

/** A number with a comma for its point: `1.234,5`. */
const COMMA_POINT = /^[-+]?(?:\d+|\d{1,3}(?:\.\d{3})+),\d+$/;
const POINT = /^[-+]?[\d,]*\.\d+$/;
/** Digits that name something, and would lose some as a number. */
const NAMING = /^(?:0\d.*|\+\d.*|\d{16,}|\d+[eE]\d+)$/;
const SLASHED = /^(\d{1,2})\/(\d{1,2})\/(\d{4})$/;

const reads = (formula: string): boolean => {
  try {
    read(formula);
    return true;
  } catch {
    return false;
  }
};

/** What `text` in a file puts in a cell. */
function cellOf(text: string, commaPoint: boolean, dayFirst: boolean): { cell?: Cell; look?: Look } {
  if (text === "") return {};
  if (isFormula(text) && reads(text)) return { cell: text };
  const t = text.trim();
  const slashed = dayFirst ? SLASHED.exec(t) : null;
  if (slashed) {
    const iso = asTyped(`${slashed[3]}-${slashed[2]}-${slashed[1]}`);
    if (typeof iso.value === "number") return { cell: iso.value, look: { format: "date" } };
  }
  const { value, format, symbol, places } = NAMING.test(t) && !SLASHED.test(t) && !(commaPoint && COMMA_POINT.test(t)) && !/^0?\d[-/]/.test(t)
    ? { value: text }
    : asTyped(commaPoint && COMMA_POINT.test(t) ? t.replaceAll(".", "").replace(",", ".") : text);
  if (value === null) return {};
  // Text that would be read as a formula, or lose its first quote, says it's text.
  if (typeof value === "string") return { cell: /^[=']/.test(value) ? `'${value}` : value };
  return { cell: value, ...(format ? { look: { format, ...(symbol ? { symbol } : {}), ...(places === undefined ? {} : { places }) } } : {}) };
}

/** About how wide `chars` characters are, with the room round them. */
const wide = (chars: number) => Math.round(chars * 7.2 + 16);
const WIDEST = 320;

/** The sheet a CSV file makes, and how many of its rows and columns there's no room for. */
export function fromCsv(text: string): { sheet: Sheet; rows: number; cols: number } {
  const rows = csvRows(text);
  const sheet = empty();
  const cols = rows.reduce((n, r) => Math.max(n, r.length), 0);
  const kept = rows.slice(0, ROWS);
  const commaPoint = rows.some((r) => r.some((c) => COMMA_POINT.test(c.trim()))) && !rows.some((r) => r.some((c) => POINT.test(c.trim())));
  // `1,500` and `2,250` could be either: only ones no thousands would be written as say so.
  const sure = commaPoint && rows.some((r) => r.some((c) => COMMA_POINT.test(c.trim()) && !/^[-+]?\d{1,3},\d{3}$/.test(c.trim())));
  for (let col = 0; col < Math.min(cols, COLUMNS); col++) {
    const dates = kept.map((r) => SLASHED.exec((r[col] ?? "").trim())).filter((d) => d !== null);
    const dayFirst = dates.some((d) => Number(d[1]) > 12) && !dates.some((d) => Number(d[2]) > 12);
    let longest = 0;
    kept.forEach((r, row) => {
      const given = r[col] ?? "";
      const { cell, look } = cellOf(given, sure, dayFirst);
      if (cell === undefined) return;
      const name = nameOf(row, col);
      sheet.cells.set(name, cell);
      if (look) sheet.looks.set(name, look);
      longest = Math.max(longest, given.length);
    });
    if (wide(longest) > WIDTH) sheet.widths.set(letters(col), Math.min(WIDEST, wide(longest)));
  }
  return { sheet, rows: Math.max(0, rows.length - ROWS), cols: Math.max(0, cols - COLUMNS) };
}

/** A sheet as a CSV file: what its cells come to, with every digit they have. */
export function toCsv(s: Sheet, value: (name: string) => Scalar): string {
  const rows: string[][] = [];
  let width = 0;
  for (const name of s.cells.keys()) {
    const { row, col } = placeOf(name)!;
    const v = value(name);
    const look = s.looks.get(name);
    // 0.1 + 0.2 is written 0.3.
    const n = typeof v === "number" ? Number(v.toPrecision(15)) : v;
    // A date with a time in it has a day all the same.
    const text = n === null ? "" : isFault(n) ? n.code : typeof n === "string" ? n : draftOf(typeof n === "number" && look?.format === "date" ? Math.floor(n) : n, look);
    if (text === "") continue;
    (rows[row] ??= [])[col] = text;
    width = Math.max(width, col + 1);
  }
  const quoted = (c: string) => (/[",\r\n]|^\s|\s$/.test(c) ? `"${c.replaceAll('"', '""')}"` : c);
  const out = Array.from(rows, (r) => `${Array.from({ length: width }, (_, i) => quoted(r?.[i] ?? "")).join(",")}\r\n`).join("");
  // Excel takes a file for UTF-8 only if it says so.
  return /[^\x00-\x7f]/.test(out) ? `\ufeff${out}` : out;
}

/** A name for the file that a USB drive takes. */
export function fileName(title: string): string {
  const name = title.replace(/[\\/:*?"<>|\x00-\x1f]/g, "-").replace(/\.csv$/i, "").replace(/^[.\s]+|[.\s]+$/g, "").slice(0, 100).trim();
  return `${name || "Untitled"}.csv`;
}
