import assert from "node:assert/strict";
import { test } from "node:test";
import { type Area, areaOf, placeOf, ROWS } from "../src/address.ts";
import { bookOf, cutTo, movedIn } from "../src/book.ts";
import { type Cell, MAIN } from "../src/calc.ts";
import { toCsv } from "../src/csv.ts";
import { fromExcel, toExcel } from "../src/excel.ts";
import { drawn, edgesOf, ROW, tallOf } from "../src/layout.ts";
import { asData, brought, changeOf, clipOf, empty, filled, joined, lined, type Look, lookOf, make, over, pasted, patchFor, type Puts, readSheet, restyled, restyledColumns, type Sheet, typed } from "../src/sheet.ts";

const area = (a: string, b = a): Area => areaOf(placeOf(a)!, placeOf(b)!);
const BOLD = { bold: true } as const;
const sheet = (columns: Record<string, Look>, looks: Record<string, Look> = {}, cells: Record<string, Cell> = {}): Sheet => ({ ...empty(), cells: new Map(Object.entries(cells)), looks: new Map(Object.entries(looks)), columns: new Map(Object.entries(columns)) });
const put = (s: Sheet, puts: Puts) => {
  const c = changeOf(s, puts);
  if (c) make(s, c);
  return c;
};
const both = (s: Sheet) => [Object.fromEntries(s.columns), Object.fromEntries(s.looks)];

test("a whole column is one look, and cells in it keep what else they have", () => {
  const s = sheet({}, { B2: { color: "#ff0000" }, B3: BOLD, C1: BOLD });
  const c = put(s, restyledColumns(s, 1, 1, (l) => ({ ...l, bold: true })))!;
  assert.deepEqual(both(s), [{ B: BOLD }, { B2: { color: "#ff0000", bold: true }, C1: BOLD }]);
  assert.deepEqual([lookOf(s, "B9999"), lookOf(s, "B2"), lookOf(s, "A1"), lookOf(s, "AB1")], [BOLD, { color: "#ff0000", bold: true }, undefined, undefined]);
  make(s, c, true);
  assert.deepEqual(both(s), [{}, { B2: { color: "#ff0000" }, B3: BOLD, C1: BOLD }]);
  make(s, c);
  put(s, restyledColumns(s, 0, 2, () => ({})));
  assert.deepEqual(both(s), [{}, {}]);
});

test("a cell can be plain in a column that isn't, and is saved so", () => {
  const s = sheet({ B: BOLD });
  put(s, restyled(s, area("B2", "C2"), (l) => ({ ...l, bold: undefined })));
  assert.deepEqual(both(s), [{ B: BOLD }, { B2: {} }]);
  assert.deepEqual(both(readSheet(JSON.parse(JSON.stringify(asData(s))))), both(s));
  put(s, restyled(s, area("B2"), () => BOLD));
  assert.deepEqual(both(s), [{ B: BOLD }, {}], "as its column is, it has none of its own");
  assert.deepEqual(both(readSheet({ looks: { A1: {}, B1: BOLD }, columns: { B: BOLD, IW: BOLD, b: BOLD, C: { color: "red" } } })), [{ B: BOLD }, {}]);
});

test("a column's look that's changed says what went", () => {
  const now = sheet({ B: { italic: true } });
  const names = { cells: new Set<string>(), looks: new Set<string>(), columns: new Set(["B", "C"]), widths: new Set<string>(), heights: new Set<string>(), frozen: new Set<string>(), merged: new Set<string>(), charts: new Set<string>() };
  assert.deepEqual(patchFor(now, names, sheet({ B: BOLD, C: BOLD })), { columns: { B: { bold: null, italic: true }, C: null } });
});

test("what's put in a column looks as it does", () => {
  const s = sheet({ B: { format: "money", symbol: "£", places: 2 } });
  assert.deepEqual(typed(s, "B5", "3").looks, undefined);
  put(s, { cells: [["B5", 3]] });
  const d = drawn(s, () => 3, edgesOf(s.widths), { top: 0, left: 0, bottom: 9, right: 3 });
  assert.equal(d.find((x) => x.key === "tB5")!.text, "£3.00");
  assert.match(toCsv(s, () => 3), /3/);
});

test("a column's fill, lines and wrapped text are all down it", () => {
  const s = sheet({ B: { fill: "#fff3bf", left: "1", wrap: true } }, { B2: {} }, { B1: "a", B2: "a", B3: "a" });
  const long = "Seedlings saved from last year, and a few more";
  const keys = drawn(s, () => null, edgesOf(s.widths), { top: 0, left: 0, bottom: 3, right: 3 }).map((d) => d.key);
  assert.deepEqual(keys, ["fB1", "fB3", "fB4", "LB1", "LB3", "LB4"]);
  const tall = tallOf(s, () => long, edgesOf(s.widths));
  assert.deepEqual([...tall.keys()].sort(), [0, 2]);
  assert.ok(tall.get(0)! > ROW);
  put(s, lined(s, area("B1", "B4"), [0, 1, 2, 3], "none"));
  assert.deepEqual([lookOf(s, "B1"), lookOf(s, "B2"), s.columns.get("B")?.left], [{ fill: "#fff3bf", wrap: true }, {}, "1"]);
});

test("columns take their looks along, and one put in is as the one before it", () => {
  const s = sheet({ B: BOLD, D: { italic: true } }, { B2: {} });
  const move = (at: number, count: number) => put(s, new Map(movedIn(bookOf(s), MAIN, { axis: "col", at, count })!.sheets).get(MAIN)!);
  move(2, 1);
  assert.deepEqual(both(s), [{ B: BOLD, C: BOLD, E: { italic: true } }, { B2: {}, C2: {} }]);
  move(0, -2);
  assert.deepEqual(both(s), [{ A: BOLD, C: { italic: true } }, { A2: {} }]);
  put(s, new Map(movedIn(bookOf(s), MAIN, { axis: "row", at: 0, count: 2 })!.sheets).get(MAIN)!);
  assert.deepEqual(both(s), [{ A: BOLD, C: { italic: true } }, { A4: {} }]);
});

test("cells copied or moved keep how they look in another column", () => {
  const s = sheet({ B: BOLD }, { B2: {} }, { A1: 1, B1: 2, B2: 3 });
  const copy = (from: Area, to: Area) => {
    const clip = clipOf(s, from, false, "");
    put(s, over(s, pasted(clip, to), to, brought(clip, to)));
  };
  copy(area("B1", "B2"), area("C1", "C2"));
  copy(area("A1"), area("B9"));
  copy(area("B1"), area("B8"));
  assert.deepEqual(both(s), [{ B: BOLD }, { B2: {}, C1: BOLD, B9: {} }]);
  put(s, filled(s, area("B5", "D5"), true));
  assert.deepEqual([s.looks.get("C5"), s.looks.has("B5")], [BOLD, false]);
  put(s, new Map(cutTo(bookOf(s), clipOf(s, area("B1", "B2"), true, ""), MAIN, MAIN, { row: 0, col: 5 }).sheets).get(MAIN)!);
  assert.deepEqual([s.looks.get("F1"), s.looks.has("F2"), s.looks.has("B2")], [BOLD, false, false]);
  const t = sheet({ B: BOLD }, {}, { B1: "x" });
  put(t, joined(t, area("A1", "B1")).puts);
  assert.deepEqual(t.looks.get("A1"), BOLD);
});

test("all the columns can be set at once, quickly", () => {
  const names = Array.from({ length: ROWS }, (_, i) => `C${i + 1}`);
  const s = sheet({}, Object.fromEntries(names.map((n) => [n, { italic: true as const }])), Object.fromEntries(names.map((n) => [n, "some text that wraps"])));
  const from = performance.now();
  put(s, restyledColumns(s, 0, 255, (l) => ({ ...l, wrap: true })));
  tallOf(s, () => "some text that wraps", edgesOf(s.widths));
  const took = performance.now() - from;
  console.log(`measured in ${took.toFixed(1)} ms`);
  assert.equal(s.columns.size, 256);
  assert.ok(took < 1000);
});

test("Excel files have them both ways", () => {
  const { book } = fromExcel({ sheets: [{ name: "A", cells: { B1: { v: 1 } }, looks: { B1: {} }, columns: { B: BOLD }, widths: {} }] });
  const s = book.sheets.get(MAIN)!;
  assert.deepEqual(both(s), [{ B: BOLD }, { B1: {} }]);
  s.columns.set("C", { fill: "#223962" });
  assert.deepEqual((toExcel(book, () => null)["sheets"] as Record<string, unknown>[])[0]!["columns"], { B: BOLD, C: { fill: "#223962", color: "#ffffff" } });
});
