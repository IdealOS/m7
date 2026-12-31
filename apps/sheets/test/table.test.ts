import assert from "node:assert/strict";
import { test } from "node:test";

import { type Area, areaOf, placeOf, ROWS } from "../src/address.ts";
import { bookOf, movedIn } from "../src/book.ts";
import { Calc, type Cell, MAIN } from "../src/calc.ts";
import { boxOf, drawn, edgesOf, jump, ROW, rowAt, rowsIn, without } from "../src/layout.ts";
import { changeOf, cleared, clipOf, empty, filled, type Look, make, pasted, pastedText, type Puts, shifted, shiftedBack } from "../src/sheet.ts";
import { columnName, filtered, followedBy, type How, sorted, tableAt, tableFor } from "../src/table.ts";

/** A sheet from A1 down, a row to a line and `|` between cells; numbers and formulas are read as such. */
const sheet = (text: string, looks: Record<string, Look> = {}) => {
  const s = empty();
  text.split("\n").forEach((line, r) =>
    line.split("|").forEach((c, i) => {
      const t = c.trim();
      if (t !== "") s.cells.set(String.fromCharCode(65 + i) + (r + 1), (/^-?[\d.]+$/.test(t) ? Number(t) : t) as Cell);
    }),
  );
  for (const [k, v] of Object.entries(looks)) s.looks.set(k, v);
  const calc = Calc.one(s.cells);
  return { s, value: (n: string) => calc.value(n) };
};
const place = (a: string) => placeOf(a)!;
const area = (a: string, b = a): Area => areaOf(place(a), place(b));
const after = (s: ReturnType<typeof empty>, puts: Puts) => {
  const c = changeOf(s, puts);
  if (c) make(s, c);
  return Object.fromEntries([...s.cells].sort(([a], [b]) => (a < b ? -1 : 1)));
};
const column = (s: ReturnType<typeof empty>, col: string, from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => s.cells.get(col + (from + i)));

const BUDGET = `Spring budget

Item | Count | Price | Cost
Soil | 18 | 7 | =B4*C4
Boards | 24 | 11 | =B5*C5
Paint | 2 | 9 | =B6*C6
Total |  |  | =SUM(D4:D6)`;

test("a table is found without its title, its heading or its total", () => {
  const { s, value } = sheet(BUDGET);
  assert.deepEqual(tableAt(s, value, place("B5")), { area: area("A4", "D6"), heading: 2 });
  assert.equal(columnName(s, value, 2, 3), "“Cost”");
  assert.equal(columnName(s, value, null, 3), "column D");
  assert.equal(tableAt(s, value, place("H20")), null);
  // A title with nothing between it and the heading.
  const t = sheet("My list\nName | Age\nAnn | 3\nBob | 4");
  assert.deepEqual(tableAt(t.s, t.value, place("A3")), { area: area("A3", "B4"), heading: 1 });
});
test("a heading is told by what's under it, or by being bold", () => {
  const words = "Name | Town\nAnn | Oslo\nBob | Rome";
  const plain = sheet(words);
  assert.equal(tableAt(plain.s, plain.value, place("A1"))!.heading, null);
  const bold = sheet(words, { A1: { bold: true }, B1: { bold: true } });
  assert.equal(tableAt(bold.s, bold.value, place("A1"))!.heading, 0);
  const numbers = sheet("3 | 4\n1 | 2");
  assert.equal(tableAt(numbers.s, numbers.value, place("A1"))!.heading, null);
});
test("a running total isn't a total", () => {
  const { s, value } = sheet("Day | Sum\n1 | =SUM(A$2:A2)\n2 | =SUM(A$2:A3)\n3 | =SUM(A$2:A4)");
  assert.deepEqual(tableAt(s, value, place("A2"))!.area, area("A2", "B4"));
});
test("what's sorted is the table, or the rows selected, all the way across", () => {
  const { s, value } = sheet(BUDGET);
  const table = { area: area("A4", "D6"), heading: 2 };
  assert.deepEqual(tableFor(s, value, area("C5"), place("C5")), table);
  assert.deepEqual(tableFor(s, value, { top: 0, bottom: ROWS - 1, left: 0, right: 0 }, place("A1")), table);
  assert.deepEqual(tableFor(s, value, area("A3", "D7"), place("A3")), table);
  assert.deepEqual(tableFor(s, value, area("B4", "B5"), place("B4")), { area: area("A4", "D5"), heading: null });
});

const sort = (x: ReturnType<typeof sheet>, a: Area, col: number, down = false, rows?: number[]) =>
  after(x.s, sorted(x.s, x.value, a, rows ?? rowsIn(without(new Set()), a), col, down, (n) => n === "Mine"));

test("rows go with their looks, and formulas stay about their own row", () => {
  const x = sheet(BUDGET, { A5: { fill: "#ffee00" } });
  sort(x, area("A4", "D6"), 1);
  assert.deepEqual(column(x.s, "A", 4, 7), ["Paint", "Soil", "Boards", "Total"]);
  assert.deepEqual(column(x.s, "D", 4, 7), ["=B4*C4", "=B5*C5", "=B6*C6", "=SUM(D4:D6)"]);
  assert.deepEqual([...x.s.looks.keys()], ["A6"]);
  sort(x, area("A4", "D6"), 0, true);
  assert.deepEqual(column(x.s, "A", 4, 6), ["Soil", "Paint", "Boards"]);
});
test("a sorted formula goes on naming what's outside the rows", () => {
  const x = sheet("2 | =A1/A4 | =A1/SUM(A1:A2) | =Costs!A1 | =Mine!A1\n1 | =A2/$A$4 | =A2/SUM(A1:A2) | =Costs!A2 | =A:A\n\n10");
  sort(x, area("A1", "E2"), 0);
  assert.deepEqual(column(x.s, "B", 1, 2), ["=A1/$A$4", "=A2/A4"]);
  assert.deepEqual(column(x.s, "C", 1, 2), ["=A1/SUM(A1:A2)", "=A2/SUM(A1:A2)"]);
  assert.deepEqual(column(x.s, "D", 1, 2), ["=Costs!A2", "=Costs!A1"]);
  assert.deepEqual(column(x.s, "E", 1, 2), ["=A:A", "=Mine!A2"]);
});
test("a running balance still runs", () => {
  const x = sheet("3 | =SUM(A$1:A1)\n1 | =SUM(A$1:A2)\n2 | =SUM(A$1:A3)");
  sort(x, area("A1", "B3"), 0);
  assert.deepEqual(column(x.s, "B", 1, 3), ["=SUM(A$1:A1)", "=SUM(A$1:A2)", "=SUM(A$1:A3)"]);
});
test("numbers come before text, and faults and empty cells last either way", () => {
  const text = "b | 1\n | 2\n10 | 3\n=1/0 | 4\nA | 5\n9 | 6\n9 | 7";
  const up = sheet(text);
  sort(up, area("A1", "B7"), 0);
  assert.deepEqual(column(up.s, "B", 1, 7), [6, 7, 3, 5, 1, 4, 2]);
  const down = sheet(text);
  sort(down, area("A1", "B7"), 0, true);
  assert.deepEqual(column(down.s, "B", 1, 7), [1, 5, 3, 6, 7, 4, 2]);
});
test("hidden rows stay where they are as the others are sorted", () => {
  const x = sheet("4\n3\n2\n1");
  sort(x, area("A1", "A4"), 0, false, [0, 2, 3]);
  assert.deepEqual(column(x.s, "A", 1, 4), [1, 3, 2, 4]);
});
test("a sort is undone", () => {
  const x = sheet(BUDGET);
  const was = new Map(x.s.cells);
  const c = changeOf(x.s, sorted(x.s, x.value, area("A4", "D6"), [3, 4, 5], 1, false, () => false))!;
  make(x.s, c);
  assert.notDeepEqual(x.s.cells, was);
  make(x.s, c, true);
  assert.deepEqual(x.s.cells, was);
});

const show = (x: ReturnType<typeof sheet>, col: number, how: How, text = "") => filtered(x.s, x.value, place("A3"), [{ id: "a", col, how, text }]);
test("rows that don't match are hidden, but not the heading or the total", () => {
  const x = sheet(BUDGET, { C4: { format: "money" }, D5: { format: "money" } });
  const hidden = (...a: Parameters<typeof show> extends [unknown, ...infer R] ? R : never) => [...show(x, ...a).hidden].map((r) => r + 1);
  assert.deepEqual(hidden(0, "contains", "OI"), [5, 6]);
  assert.deepEqual(hidden(0, "is", "paint"), [4, 5]);
  assert.deepEqual(hidden(0, "isn’t", "paint"), [6]);
  assert.deepEqual(hidden(1, "is over", "2"), [6]);
  assert.deepEqual(hidden(1, "is under", "18"), [4, 5]);
  assert.deepEqual(hidden(2, "is", "$7.00"), [5, 6]);
  assert.deepEqual(hidden(3, "is over", "$126"), [4, 6]);
  assert.deepEqual(hidden(0, "is over", "2"), [4, 5, 6]);
  assert.deepEqual(hidden(1, "is empty"), [4, 5, 6]);
  assert.deepEqual(hidden(1, "isn’t empty"), []);
  assert.deepEqual(hidden(1, "contains", " "), []);
  assert.equal(show(x, 1, "is over", "2").of, 3);
  assert.equal(show(x, 1, "is over", "2").heading, true);
  const both = filtered(x.s, x.value, place("A3"), [{ id: "a", col: 1, how: "is over", text: "2" }, { id: "b", col: 0, how: "contains", text: "b" }]);
  assert.deepEqual([...both.hidden], [3, 5]);
});

test("rows in sight are drawn one under another, and found there", () => {
  const { s, value } = sheet("1\n2\n3\n4\n5");
  const rows = without(new Set([1, 2]));
  assert.equal(rows.count, ROWS - 2);
  assert.deepEqual([0, 1, 2, -5, ROWS].map(rows.at), [0, 3, 4, 0, ROWS - 1]);
  assert.equal(rows.place(2), 1);
  assert.equal(rowAt(ROW * 1.5, rows), 3);
  assert.deepEqual(rowsIn(rows, area("A1", "A4")), [0, 3]);
  const edges = edgesOf(s.widths);
  assert.deepEqual(boxOf(edges, area("A2", "A5"), rows), { x: 0, y: ROW, w: 96, h: 2 * ROW });
  assert.deepEqual(drawn(s, value, edges, { top: 0, left: 0, bottom: 2, right: 0 }, null, rows).map((d) => [d.text, d.y]), [["1", 0], ["4", ROW], ["5", 2 * ROW]]);
  assert.deepEqual(jump(s.cells, place("A1"), 1, 0, without(new Set([4]))), place("A4"));
  assert.deepEqual(jump(s.cells, place("A1"), -1, 0, rows), place("A1"));
});
test("an edit leaves hidden rows alone", () => {
  const x = sheet("1 | =A1\n2\n3\n4");
  const hidden = new Set([1]);
  assert.deepEqual(after(x.s, cleared(x.s, area("A1", "A3"), hidden)), { A2: 2, A4: 4, B1: "=A1" });
  after(x.s, { cells: [["A1", 1]] });
  after(x.s, filled(x.s, area("A1", "B3"), false, [0, 2]));
  assert.deepEqual(after(x.s, { cells: [] }), { A1: 1, A2: 2, A3: 1, A4: 4, B1: "=A1", B3: "=A3" });
  after(x.s, pastedText(x.s, [["7"], ["8"]], area("C1"), [0, 2]));
  assert.deepEqual(column(x.s, "C", 1, 3), [7, undefined, 8]);
  // Rows copied without the one between them go in next to each other.
  after(x.s, pasted(clipOf(x.s, area("B1", "C3"), false, "", [0, 2]), area("E1", "F2")));
  assert.deepEqual(column(x.s, "F", 1, 2), [7, 8]);
  assert.deepEqual(column(x.s, "E", 1, 2), ["=D1", "=D2"]);
});
test("deleting rows keeps the hidden ones among them, and formulas follow", () => {
  const { s } = sheet("1\n2\n3\n4\n5\n=SUM(A1:A5)\n=SUM(A2:A3)\n=A3\n=A2\n=SUM(A4:A4)");
  const l = { axis: "row", at: 1, count: -3, keep: [2] } as const;
  const got = after(s, new Map(movedIn(bookOf(s), MAIN, l)!.sheets).get(MAIN)!);
  assert.deepEqual(got, { A1: 1, A2: 3, A3: 5, A4: "=SUM(A1:A3)", A5: "=SUM(A2:A2)", A6: "=A2", A7: "=#REF!", A8: "=SUM(#REF!)" });
  for (const n of [0, 2, 4, 9]) assert.equal(shiftedBack(l)(shifted(l)(n)!), n);
  assert.equal(shifted(l)(3), null);
});
test("a filter goes along with rows and columns put in and taken out", () => {
  const x = sheet(BUDGET);
  const f = show(x, 1, "is over", "18");
  assert.deepEqual([...f.hidden], [3, 5]);
  const down = followedBy(f, { axis: "row", at: 0, count: 2 })!;
  assert.deepEqual([down.at.row, ...down.hidden], [4, 5, 7]);
  assert.deepEqual(followedBy(down, { axis: "row", at: 0, count: 2 }, true), f);
  const l = { axis: "row", at: 3, count: -3, keep: [3, 5] } as const;
  const gone = followedBy(f, l)!;
  assert.deepEqual([...gone.hidden], [3, 4]);
  assert.deepEqual([...followedBy(gone, l, true)!.hidden], [3, 5]);
  assert.equal(followedBy(f, { axis: "col", at: 0, count: 1 })!.conditions[0]!.col, 2);
  assert.equal(followedBy(f, { axis: "col", at: 1, count: -1 }), null);
});
