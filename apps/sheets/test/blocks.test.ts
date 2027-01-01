import assert from "node:assert/strict";
import { test } from "node:test";
import { type Area, areaName, areaOf, placeOf } from "../src/address.ts";
import { blocksOf, readMerged, whole } from "../src/blocks.ts";
import { bookOf, cutTo, movedIn } from "../src/book.ts";
import { Calc, type Cell, MAIN } from "../src/calc.ts";
import { fromExcel, toExcel } from "../src/excel.ts";
import { ALL, drawn, edgesOf, LINE, ROW, tallOf, without } from "../src/layout.ts";
import { tableOf, toPrint } from "../src/print.ts";
import { brought, changeOf, clipOf, empty, filled, joined, lined, type Look, make, over, pasted, type Puts, readSheet, type Sheet, split } from "../src/sheet.ts";
import { held, sorted } from "../src/table.ts";

const area = (name: string): Area => {
  const [a, b] = name.split(":") as [string, string?];
  return areaOf(placeOf(a)!, placeOf(b ?? a)!);
};
const sheet = (cells: Record<string, Cell>, merged: Record<string, string> = {}, looks: Record<string, Look> = {}): Sheet => ({ ...empty(), cells: new Map(Object.entries(cells)), looks: new Map(Object.entries(looks)), merged: new Map(Object.entries(merged)) });
const put = (s: Sheet, puts: Puts) => {
  const c = changeOf(s, puts);
  if (c) make(s, c);
  return c;
};
const all = (s: Sheet) => [Object.fromEntries(s.cells), Object.fromEntries(s.merged)];
const show = (s: Sheet, hidden: number[] = []) => {
  const calc = Calc.one(s.cells);
  const value = (n: string) => calc.value(n);
  const edges = edgesOf(s.widths);
  return drawn(s, value, edges, { top: 0, left: 0, bottom: 9, right: 9 }, null, without(new Set(hidden), tallOf(s, value, edges)));
};

test("merging keeps the first thing there is, and splitting leaves it", () => {
  const s = sheet({ B1: "title", C2: 5, D9: 1 }, {}, { B1: { bold: true } });
  const { puts, lost } = joined(s, area("A1:C2"));
  const c = put(s, puts)!;
  assert.equal(lost, 1);
  assert.deepEqual(all(s), [{ D9: 1, A1: "title" }, { A1: "C2" }]);
  assert.deepEqual(s.looks.get("A1"), { bold: true });
  make(s, c, true);
  assert.deepEqual(all(s), [{ B1: "title", C2: 5, D9: 1 }, {}]);
  make(s, c);
  put(s, split(s, area("C2")));
  assert.deepEqual(all(s), [{ D9: 1, A1: "title" }, {}]);
  assert.equal(joined(sheet({}), area("A1:B2")).lost, 0);
});

test("blocks that can't be are left out, the same ones in whatever order they come", () => {
  const good = { A1: "B2", C1: "C3", B3: "B9" };
  const bad = { B2: "D4", D4: "D4", E5: "A1", x: "B2", F1: 3, A9999: "B99999" };
  const sorted = (m: Map<string, string>) => Object.fromEntries([...m].sort());
  assert.deepEqual(sorted(readMerged({ ...good, ...bad })), sorted(new Map(Object.entries(good))));
  assert.deepEqual(readMerged(Object.fromEntries(Object.entries({ ...good, ...bad }).reverse())), readMerged({ ...good, ...bad }));
  assert.deepEqual([...readSheet({ merged: { A1: "B1" } }).merged], [["A1", "B1"]]);
});

test("what's selected takes all of each block, and of those that brings in", () => {
  const blocks = blocksOf(new Map([["B2", "C3"], ["C4", "D4"], ["D5", "E9"], ["H1", "H2"]]));
  const grown = (a: string) => areaName(whole(blocks, area(a)));
  assert.deepEqual(["A1", "B2", "A3:B3", "C3:C4", "A4:D5", "H2"].map(grown), ["A1", "B2:C3", "A2:C3", "B2:D4", "A4:E9", "H1:H2"]);
  assert.deepEqual([blocks.at(2, 2)?.top, blocks.at(0, 0)], [1, undefined]);
});

test("rows and columns put in or taken out keep blocks whole", () => {
  const after = (axis: "row" | "col", at: number, count: number, keep: number[] = []) => {
    const s = sheet({ B2: "both", D5: "=B2" }, { B2: "C4" });
    const p = movedIn(bookOf(s), MAIN, { axis, at, count, keep });
    if (!p) return null;
    put(s, new Map(p.sheets).get(MAIN)!);
    return all(s);
  };
  assert.deepEqual(after("row", 2, 2), [{ B2: "both", D7: "=B2" }, { B2: "C6" }]);
  assert.deepEqual(after("row", 1, 1), [{ B3: "both", D6: "=B3" }, { B3: "C5" }]);
  assert.deepEqual(after("col", 2, -1), [{ B2: "both", C5: "=B2" }, { B2: "B4" }]);
  assert.deepEqual(after("row", 2, -2), [{ B2: "both", D3: "=B2" }, { B2: "C2" }]);
  // Its first line goes, and what it says stays.
  assert.deepEqual(after("col", 1, -1), [{ B2: "both", C5: "=#REF!" }, { B2: "B4" }]);
  assert.deepEqual(after("row", 0, -3), [{ B1: "both", D2: "=#REF!" }, { B1: "C1" }]);
  assert.deepEqual(after("row", 1, -3), [{ D2: "=#REF!" }, {}]);
  assert.deepEqual(after("row", 1, -3, [2]), [{ B2: "both", D3: "=#REF!" }, { B2: "C2" }]);
  const last = sheet({}, { A9999: "B10000" });
  assert.equal(movedIn(bookOf(last), MAIN, { axis: "row", at: 0, count: 1 }), null, "it'd be pushed off");
});

test("blocks are copied, as often as they're pasted, and split those in the way", () => {
  const s = sheet({ A1: "x", A2: 1, B2: 2 }, { A1: "B1", D2: "D3", F1: "F2" });
  const clip = clipOf(s, area("A1:B2"), false, "");
  const to = area("D1:E4");
  put(s, over(s, pasted(clip, to), to, brought(clip, to)));
  assert.deepEqual(all(s), [{ A1: "x", A2: 1, B2: 2, D1: "x", D2: 1, E2: 2, D3: "x", D4: 1, E4: 2 }, { A1: "B1", F1: "F2", D1: "E1", D3: "E3" }]);
  // One cell goes in the blocks there are.
  const cell = clipOf(s, area("A2"), false, "");
  put(s, over(s, pasted(cell, area("D1:E1")), area("D1:E1"), brought(cell, area("D1:E1"))));
  assert.deepEqual([s.cells.get("D1"), s.cells.has("E1"), s.merged.get("D1")], [1, false, "E1"]);
});

test("a block over several rows isn't pasted over hidden ones", () => {
  const s = sheet({ A1: "x" }, { A1: "A2" });
  const clip = clipOf(s, area("A1:A2"), false, "");
  assert.deepEqual(brought(clip, area("C1:C4"), [0, 2]), []);
  assert.equal(brought(clip, area("C1:C4"), [0, 2, 3, 4])!.length, 1);
  assert.deepEqual(clipOf(sheet({}, { A1: "A3" }), area("A1:A3"), false, "", [0, 2]).merged, []);
});

test("what's cut moves with its blocks, to another place that overlaps too", () => {
  const s = sheet({ A1: "x", C5: "=A1" }, { A1: "B2" });
  const clip = clipOf(s, area("A1:B2"), true, "");
  put(s, { cells: [["A1", undefined]], merged: [["A1", undefined]] });
  const at = { row: 1, col: 1 };
  const again = sheet({ A1: "x", C5: "=A1" }, { A1: "B2" });
  for (const one of [s, again]) {
    put(one, new Map(cutTo(bookOf(one), clip, MAIN, MAIN, at).sheets).get(MAIN)!);
    assert.deepEqual(all(one), [{ C5: "=B2", B2: "x" }, { B2: "C3" }]);
  }
});

test("filling down copies blocks across, and sorting takes them along", () => {
  const s = sheet({ A1: "x", C1: 3 }, { A1: "B1" });
  put(s, filled(s, area("A1:C3"), false));
  assert.deepEqual(Object.fromEntries(s.merged), { A1: "B1", A2: "B2", A3: "B3" });
  assert.deepEqual([...s.cells.keys()].sort(), ["A1", "A2", "A3", "C1", "C2", "C3"]);

  const t = sheet({ A1: "b", C1: 2, A2: "a", B2: "-", C2: 1, A3: "c", C3: 0 }, { A1: "B1", A3: "B3" });
  const calc = Calc.one(t.cells);
  put(t, sorted(t, (n) => calc.value(n), area("A1:C3"), [0, 1, 2], 0, false, () => true));
  assert.deepEqual(all(t), [{ A1: "a", B1: "-", C1: 1, A2: "b", C2: 2, A3: "c", C3: 0 }, { A2: "B2", A3: "B3" }]);
  assert.deepEqual([held(t, area("A1:C3")), held(t, area("B1:C3")), held(sheet({}, { A2: "A3" }), area("A1:C3"))], [false, true, true]);
});

test("a block is drawn as one cell, over the lines in it", () => {
  const s = sheet({ A1: 123456789012, A3: "runs on past its own cell", C4: "under" }, { A1: "B2", C3: "D3" }, { A1: { fill: "#223962" }, B2: { fill: "#ffffff" } });
  const d = show(s);
  const of = (key: string) => d.find((x) => x.key === key);
  assert.deepEqual([of("fA1")!.w, of("fA1")!.h, of("fB2")], [193, 2 * ROW + 1, undefined]);
  assert.equal(of("tA1")!.text, "123456789012", "there's room in two columns");
  assert.deepEqual([of("mC3")!.x, of("mC3")!.w, of("mC3")!.color], [193, 191, "$surface"]);
  assert.equal(of("tA3")!.w, 182, "text stops at a block");
  put(s, lined(s, area("A1:B2"), [0, 1], "all"));
  const lines = show(s).filter((x) => /^[TRBL]/.test(x.key)).map((x) => x.key).sort();
  assert.deepEqual(lines, ["BA2", "BB2", "LA1", "LA2", "RB1", "RB2", "TA1", "TB1"], "none inside");
});

test("a block with rows hidden is drawn on those that aren't", () => {
  const s = sheet({ A2: "x" }, { A2: "A4" });
  const at = (hidden: number[]) => show(s, hidden).filter((d) => d.key === "mA2").map((d) => [d.y, d.h]);
  assert.deepEqual(at([]), [[ROW + 1, 3 * ROW - 1]]);
  assert.deepEqual(at([1]), [[ROW + 1, 2 * ROW - 1]]);
  assert.deepEqual(at([1, 2, 3]), []);
  assert.equal(show(s, [1]).find((d) => d.key === "tA2")!.y, ROW);
});

test("wrapped text has the room of its block", () => {
  const long = "Seedlings saved from last year, and a few more";
  const height = (merged: Record<string, string>, row: number) => tallOf(sheet({ A1: long }, merged, { A1: { wrap: true } }), () => long, edgesOf(new Map())).get(row) ?? ROW;
  assert.ok(height({ A1: "C1" }, 0) < height({}, 0));
  assert.equal(height({ A1: "A9" }, 8), ROW);
  const all = height({}, 0);
  assert.equal(height({ A1: "A2" }, 0) + height({ A1: "A2" }, 1), Math.max(2 * ROW, all));
  assert.ok(all > ROW + LINE);
});

test("blocks are printed as they're seen", () => {
  const s = sheet({ A1: "Title", A2: 1 }, { A1: "C1", A3: "B4" }, { A1: { fill: "#223962", align: "center" }, A3: { fill: "#eeeeee" } });
  const calc = Calc.one(s.cells);
  const value = (n: string) => calc.value(n);
  const print = (a: string) => tableOf(s, value, toPrint(s, value, area(a), ALL)!, { fit: true, sideways: false });
  const t = print("A1");
  assert.deepEqual([t.rows, t.columns.length], [4, 3]);
  assert.deepEqual(print("A1:C1").rows, 4, "a block by itself is one cell");
  assert.deepEqual(t.cells.filter((c) => c.fill).map((c) => `${c.row},${c.column}`), ["0,0", "0,1", "0,2", "2,0", "2,1", "3,0", "3,1"]);
  const title = t.cells.find((c) => c.text === "Title")!;
  assert.deepEqual([title.span, title.align], [3, "center"]);
  // With a column in view on each page that it begins in, it's there once.
  s.frozen.set("cols", 1);
  assert.equal(print("B2:C4").cells.filter((c) => c.text === "Title").length, 0);
  assert.equal(tableOf(s, value, { rows: [0], cols: [0, 2], headRows: 0, headCols: 1, charts: [] }, { fit: true, sideways: false }).cells.filter((c) => c.text === "Title").length, 1);
});

test("Excel files have them both ways", () => {
  const { book } = fromExcel({ sheets: [{ name: "A", cells: { A1: { v: "x" } }, looks: {}, widths: {}, merged: { A1: "C1", B1: "B2" } }] });
  assert.deepEqual(Object.fromEntries(book.sheets.get(MAIN)!.merged), { A1: "C1" });
  assert.deepEqual((toExcel(book, () => null)["sheets"] as Record<string, unknown>[])[0]!["merged"], { A1: "C1" });
});
