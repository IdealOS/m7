import assert from "node:assert/strict";
import { test } from "node:test";
import { areaOf, placeOf } from "../src/address.ts";
import { Calc } from "../src/calc.ts";
import { ALL, without } from "../src/layout.ts";
import { howFor, seen, tableOf, toPrint } from "../src/print.ts";
import { empty, type Look, type Sheet } from "../src/sheet.ts";

const sheet = (cells: Record<string, number | string | boolean>, looks: Record<string, Look> = {}, frozen: Record<string, number> = {}): Sheet =>
  ({ ...empty(), cells: new Map(Object.entries(cells)), looks: new Map(Object.entries(looks)), frozen: new Map(Object.entries(frozen)) });
const area = (a: string, b = a) => areaOf(placeOf(a)!, placeOf(b)!);
const valueOf = (s: Sheet) => {
  const calc = Calc.one(s.cells);
  return (name: string) => calc.value(name);
};
const table = (s: Sheet, a = area("A1"), rows = ALL, how = { fit: false, sideways: false }) => {
  const value = valueOf(s);
  return tableOf(s, value, toPrint(s, value, a, rows)!, how);
};
/** Each cell's text by its row and column on paper. */
const texts = (t: ReturnType<typeof table>) => Object.fromEntries(t.cells.filter((c) => c.text).map((c) => [`${c.row},${c.column}`, c.text]));

test("one cell selected prints all there is, and more prints those", () => {
  const s = sheet({ A1: "Item", B3: 2, C2: "=B3*2" });
  assert.deepEqual(texts(table(s)), { "0,0": "Item", "2,1": "2", "1,2": "4" });
  assert.deepEqual([table(s).rows, table(s).columns], [3, [96, 96, 96]]);
  assert.deepEqual(texts(table(s, area("B2", "C3"))), { "1,0": "2", "0,1": "4" });
  assert.equal(toPrint(empty(), () => null, area("A1"), ALL), null);
  assert.equal(toPrint(empty(), () => null, area("A1", "D9"), ALL), null);
});

test("there are no pages of empty cells, and no text is cut off at the last column", () => {
  const s = sheet({ A1: "a", B2: 2 });
  const part = table(s, area("A1", "Z900"));
  assert.deepEqual([part.rows, part.columns.length], [2, 2]);
  assert.equal(toPrint(s, valueOf(s), area("D1", "F9"), ALL), null);
  assert.equal(toPrint(s, valueOf(s), area("A5", "B9"), ALL), null);
  const long = table(sheet({ A1: "A long line of text over three" }));
  assert.equal(long.columns.length, long.cells[0]!.span);
  assert.ok(long.columns.length > 1);
});

test("a colour with nothing in the cell is something to see", () => {
  const s = sheet({ A1: 1 }, { B4: { fill: "#1971c2" }, D9: { bold: true } });
  assert.deepEqual(seen(s, valueOf(s)), area("A1", "B4"));
  assert.deepEqual(table(s).cells.find((c) => c.fill), { row: 3, column: 1, fill: "#1971c2" });
});

test("what's frozen heads every page, also of a part further on", () => {
  const s = sheet({ A1: "Title", A2: "No.", C2: "Cost", A50: 48, C50: 9.5, D50: "x" }, {}, { rows: 2, cols: 1 });
  const all = table(s);
  assert.deepEqual([all.headRows, all.headColumns, all.rows, all.columns.length], [2, 1, 50, 4]);
  const part = table(s, area("C50", "D50"));
  assert.deepEqual([part.headRows, part.headColumns, part.rows, part.columns.length], [2, 1, 3, 3]);
  assert.deepEqual(texts(part), { "0,0": "Title", "1,0": "No.", "1,1": "Cost", "2,0": "48", "2,1": "9.5", "2,2": "x" });
  const inside = table(s, area("A2", "C3"));
  assert.deepEqual([inside.headRows, inside.rows], [2, 3]);
});

test("rows out of sight aren't printed", () => {
  const s = sheet({ A1: "a", A2: "b", A3: "c", A4: "d" }, {}, { rows: 1 });
  assert.deepEqual(texts(table(s, area("A1"), without(new Set([1, 2])))), { "0,0": "a", "1,0": "d" });
  assert.deepEqual(texts(table(s, area("A2", "A4"), without(new Set([0, 2])))), { "0,0": "b", "1,0": "d" });
  assert.equal(table(s, area("A2", "A4"), without(new Set([0, 2]))).headRows, 0);
});

test("cells keep their looks, and text goes on over empty ones beside it", () => {
  const long = "A long line of text over three";
  const s = sheet({ A1: long, A2: long, B2: 5, A3: "=1/0", B3: true, A4: 12.5 }, { A4: { format: "money", symbol: "£", bold: true, color: "#00aa00" }, B2: { fill: "#000000" } });
  const of = (row: number, column: number) => table(s, area("A1", "D4")).cells.find((c) => c.text && c.row === row && c.column === column);
  assert.ok(of(0, 0)!.span! >= 2);
  assert.equal(of(1, 0)!.span, undefined);
  assert.equal(of(1, 1)!.color?.toLowerCase(), "#ffffff", "light on dark");
  assert.deepEqual([of(2, 0)!.text, of(2, 0)!.align], ["#DIV/0!", "center"]);
  assert.match(of(2, 0)!.color!, /^#/);
  assert.deepEqual(of(3, 0), { row: 3, column: 0, text: "£12.50", align: "right", bold: true, color: "#00aa00" });
  // Nothing of it goes over what's printed next to it but isn't on the sheet.
  const apart = sheet({ A1: long, F1: "far" }, {}, { cols: 1 });
  assert.equal(table(apart, area("F1", "G2")).cells.find((c) => c.column === 0)!.span, undefined);
});

test("it's fitted and turned only as it needs", () => {
  const wide = (to: string) => { const s = sheet({ A1: 1, [`${to}1`]: 2 }); return howFor(s, toPrint(s, valueOf(s), area("A1"), ALL)!); };
  assert.deepEqual(wide("F"), { fit: true, sideways: false });
  assert.deepEqual(wide("I"), { fit: true, sideways: true });
  assert.deepEqual(wide("Z"), { fit: false, sideways: true }, "26 columns would be too small to read");
});
