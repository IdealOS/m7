import assert from "node:assert/strict";
import { test } from "node:test";

import { bookOf, copyOf, movedIn } from "../src/book.ts";
import { drawn, edgesOf, ROW, rowsOf, tallOf, without } from "../src/layout.ts";
import { howFor, tableOf, toPrint } from "../src/print.ts";
import { asData, changeOf, type Lines, make, MAX_HEIGHT, MIN_HEIGHT, type Puts, readSheet, type Sheet } from "../src/sheet.ts";

const LONG = "Seedlings saved from last year, and a few more that were bought";
const wraps = { wrap: true as const };
const sheet = (f: object): Sheet => readSheet({ cells: {}, ...f });
const value = (s: Sheet) => (name: string) => s.cells.get(name) ?? null;
/** What puts rows or columns in or takes them out. */
const after = (s: Sheet, l: Lines): Puts => new Map(movedIn(bookOf(s), "main", l)!.sheets).get("main")!;
const put = (s: Sheet, puts: Puts) => void make(s, changeOf(s, puts)!);

test("heights are read, saved and copied, and bad ones aren't", () => {
  const s = sheet({ heights: { "2": 40, "3": 1, "4": 9000, "0": 30, A: 30, "10001": 30, "5": "6" } });
  assert.deepEqual([...s.heights], [["2", 40], ["3", MIN_HEIGHT], ["4", MAX_HEIGHT]]);
  assert.deepEqual(asData(s)["heights"], { "2": 40, "3": MIN_HEIGHT, "4": MAX_HEIGHT });
  const copy = copyOf(bookOf(s)).sheets.values().next().value!;
  s.heights.clear();
  assert.equal(copy.heights.get("2"), 40);
});

test("a row's set height wins over its text's, which is cut off at whole lines", () => {
  const s = sheet({ cells: { A1: LONG, A2: LONG }, looks: { A1: wraps, A2: wraps }, heights: { "1": 45, "3": 60 } });
  const tall = tallOf(s, value(s), edgesOf(s.widths));
  assert.deepEqual([tall.get(0), tall.get(2)], [45, 60]);
  assert.ok(tall.get(1)! > 60);
  const lines = (row: number) => drawn(s, value(s), edgesOf(s.widths), { top: 0, left: 0, bottom: 2, right: 0 }, null, without(new Set(), tall)).filter((d) => d.text !== null && d.key.startsWith(`tA${row}`)).length;
  assert.equal(lines(1), 2);
  for (const [h, n] of [[30, 1], [40, 2], [60, 3]] as const) {
    tall.set(0, h);
    assert.equal(lines(1), n, `${h} px, as Excel has it for ${n}`);
  }
  assert.ok(lines(2) > 3);
});

test("merged cells make a row that isn't set taller, and none if all are", () => {
  const s = sheet({ cells: { A1: LONG }, looks: { A1: wraps }, merged: { A1: "A2" }, heights: { "2": 30 } });
  const tall = () => tallOf(s, value(s), edgesOf(s.widths));
  assert.equal(tall().get(1), 30);
  assert.ok(tall().get(0)! > ROW);
  put(s, { heights: [["1", 20]] });
  assert.deepEqual([...tall()], [[1, 30], [0, 20]]);
});

test("text is in the middle of a row that's shorter than usual", () => {
  const s = sheet({ cells: { A1: "a" }, heights: { "1": 16 } });
  const rows = without(new Set(), tallOf(s, value(s), edgesOf(s.widths)));
  const [d] = drawn(s, value(s), edgesOf(s.widths), { top: 0, left: 0, bottom: 0, right: 0 }, null, rows);
  assert.equal(d!.y, (16 - ROW) / 2);
});

test("heights go along with their rows, and come back", () => {
  const s = sheet({ cells: { A1: 1 }, heights: { "2": 40, "5": 50, "10000": 60 } });
  const was = structuredClone(asData(s));
  put(s, after(s, { axis: "row", at: 2, count: 1 }));
  assert.deepEqual([...s.heights].sort(), [["2", 40], ["6", 50]], "one pushed off the end is gone");
  const c = changeOf(s, after(s, { axis: "row", at: 1, count: -1 }))!;
  make(s, c);
  assert.deepEqual([...s.heights], [["5", 50]]);
  make(s, c, true);
  assert.deepEqual([...s.heights].sort(), [["2", 40], ["6", 50]]);
  assert.deepEqual(was["heights"], { "2": 40, "5": 50, "10000": 60 });
  put(s, after(s, { axis: "col", at: 0, count: 1 }));
  assert.equal(s.heights.size, 2);
});

test("rows are printed as tall as they're set", () => {
  const s = sheet({ cells: { A1: 1, A2: 2, A3: 3 }, heights: { "2": 50, "3": 14 } });
  const p = toPrint(s, value(s), { top: 0, left: 0, bottom: 0, right: 0 }, rowsOf([0, 1, 2]))!;
  assert.deepEqual(tableOf(s, value(s), p, howFor(s, p)).tallRows, [{ row: 1, height: 50 }, { row: 2, height: 14 }]);
});
