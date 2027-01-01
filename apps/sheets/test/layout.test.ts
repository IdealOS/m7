import assert from "node:assert/strict";
import { test } from "node:test";
import { COLUMNS, ROWS } from "../src/address.ts";
import { Calc, MAIN } from "../src/calc.ts";
import { edited, joined, redone, start, undone } from "../src/history.ts";
import { around, boxOf, colAt, drawn, edgesOf, inkOn, jump, keptOf, paneOf, partsOn, summed, toSum, usageFor, wantsCell, within, without } from "../src/layout.ts";
import { type Change, changeOf, empty, make, readSheet, type Sheet } from "../src/sheet.ts";

const on = (c: Change) => ({ tabs: new Map(), sheets: new Map([[MAIN, c]]) });
const sheet = (cells: Record<string, number | string | boolean>): Sheet => ({ ...empty(), cells: new Map(Object.entries(cells)) });
const show = (s: Sheet) => {
  const calc = Calc.one(s.cells);
  return drawn(s, (n) => calc.value(n), edgesOf(s.widths), { top: 0, left: 0, bottom: 9, right: 9 });
};
const all = { top: 0, left: 0, bottom: ROWS - 1, right: COLUMNS - 1 };

test("columns are found by where they are", () => {
  const edges = edgesOf(new Map([["B", 200]]));
  assert.deepEqual(edges.slice(0, 4), [0, 96, 296, 392]);
  assert.deepEqual([-5, 0, 95, 96, 295, 296, 1e9].map((x) => colAt(edges, x)), [0, 0, 0, 1, 1, 2, COLUMNS - 1]);
  assert.deepEqual(edgesOf(new Map(), { col: 0, w: 50 }).slice(0, 3), [0, 50, 146]);
  assert.deepEqual(boxOf(edges, { top: 1, left: 1, bottom: 2, right: 2 }), { x: 96, y: 24, w: 296, h: 48 });
});

test("the cells kept ready cover the view and stay the same over a short scroll", () => {
  const edges = edgesOf(new Map());
  const a = around(edges, 1000, 5000, 1200, 800);
  assert.ok(a.top * 24 <= 5000 && (a.bottom + 1) * 24 >= 5800);
  assert.ok(edges[a.left]! <= 1000 && edges[a.right + 1]! >= 2200);
  assert.deepEqual(around(edges, 1010, 5010, 1200, 800), a);
  const end = around(edges, 1e6, 1e6, 1200, 800);
  assert.deepEqual([end.bottom, end.right], [ROWS - 1, COLUMNS - 1]);
});

test("text runs on over empty cells, and a number too wide says so", () => {
  const s = sheet({ A1: "A long heading for the whole table", A2: "A long heading for the whole table", B2: 1, A3: 123456789012345 });
  const [a1, a2, b2, a3] = ["tA1", "tA2", "tB2", "tA3"].map((k) => show(s).find((d) => d.key === k)!);
  assert.ok(a1!.w > 200);
  assert.equal(a2!.w, 86);
  assert.deepEqual([b2!.align, b2!.text], ["right", "1"]);
  assert.match(a3!.text!, /^#+$/);
});

test("nothing's drawn under the cell being typed in, and text stops at it", () => {
  const s = sheet({ A1: "A long heading for the whole table", C1: 5, D1: 6 });
  const calc = Calc.one(s.cells);
  const d = drawn(s, (n) => calc.value(n), edgesOf(s.widths), { top: 0, left: 0, bottom: 1, right: 5 }, { row: 0, col: 1, to: 250 });
  assert.deepEqual(d.map((x) => [x.key, x.w]), [["tA1", 86], ["tD1", 86]]);
});

test("a filled cell's text can be read, unless its colour was chosen", () => {
  const s = sheet({ A1: "x", A2: "x" });
  s.looks.set("A1", { fill: "#202020" });
  s.looks.set("A2", { fill: "#202020", color: "#303030" });
  const d = show(s);
  assert.deepEqual(d.map((x) => [x.key, x.color]), [["fA1", "#202020"], ["fA2", "#202020"], ["tA1", "#ffffff"], ["tA2", "#303030"]]);
  assert.equal(inkOn("#ffe08a"), "#1f2328");
});

test("Command and an arrow go to the end of what's filled, or on to the next", () => {
  const { cells } = sheet({ A1: 1, A2: 1, A3: 1, A7: 1 });
  const down = (row: number) => jump(cells, { row, col: 0 }, 1, 0).row;
  assert.deepEqual([0, 2, 3, 6].map(down), [2, 6, 6, ROWS - 1]);
  assert.equal(jump(cells, { row: 6, col: 0 }, -1, 0).row, 2);
  assert.deepEqual(jump(cells, { row: 0, col: 0 }, -1, 0), { row: 0, col: 0 });
});

test("a whole column is as far as it's used", () => {
  const s = sheet({ A1: 1, C5: 1 });
  assert.deepEqual(within(s, { ...all, left: 1, right: 1 }), { top: 0, left: 1, bottom: 4, right: 1 });
  assert.deepEqual(within(s, all), { top: 0, left: 0, bottom: 4, right: 2 });
  const small = { top: 20, left: 0, bottom: 30, right: 0 };
  assert.deepEqual(within(s, small), small);
});

test("a total is of the numbers above, or before", () => {
  const { cells } = sheet({ A1: "Cost", A2: 1, A3: 2, B4: 5, C4: 6 });
  const value = (n: string) => cells.get(n) ?? null;
  assert.deepEqual(toSum(value, { row: 3, col: 0 }), { top: 1, bottom: 2, left: 0, right: 0 });
  assert.deepEqual(toSum(value, { row: 3, col: 3 }), { top: 3, bottom: 3, left: 1, right: 2 });
  assert.equal(toSum(value, { row: 8, col: 8 }), null);
  assert.deepEqual(summed(value, ["A1", "A2", "A3"]), { sum: 3, numbers: 2, count: 3 });
});

test("a cell clicked goes into a formula that wants one", () => {
  assert.deepEqual(["=", "=SUM(", "=A1+", "=IF(A1>"].map(wantsCell), [true, true, true, true]);
  assert.deepEqual(["", "a+", "=A1", "=SUM(A1)", '="a+'].map(wantsCell), [false, false, false, false, false]);
});

test("a function says how it's used while it's typed", () => {
  assert.match(usageFor("=SUM(A1,")!, /^SUM\(/);
  assert.match(usageFor("=IF(SUM(A1)>2,")!, /^IF\(/);
  assert.match(usageFor("=IF(A1=(2+")!, /^IF\(/);
  assert.deepEqual(["=SUM(A1)", "SUM(", "=NOPE("].map(usageFor), [null, null, null]);
});

test("edits are undone and redone, and a run of them as one", () => {
  const s = empty();
  const area = { top: 0, left: 0, bottom: 0, right: 0 };
  let h = start;
  const edit = (value: number, run?: string) => {
    const change: Change = changeOf(s, { cells: [["A1", value]] })!;
    make(s, change);
    h = edited(h, { change: on(change), tab: MAIN, area, run });
  };
  edit(1);
  edit(2, "drag");
  edit(3, "drag");
  assert.equal(h.past.length, 2);
  const [last, before] = undone(h)!;
  make(s, last.change.sheets.get(MAIN)!, true);
  assert.equal(s.cells.get("A1"), 1);
  const [again, after] = redone(before)!;
  make(s, again.change.sheets.get(MAIN)!);
  assert.equal(s.cells.get("A1"), 3);
  h = after;
  edit(4, "drag");
  assert.equal(h.past.length, 3);
  assert.equal(redone(h), null);
  assert.deepEqual(joined(on({ cells: new Map([["A1", [1, 2]]]) }), on({ cells: new Map([["A1", [2, 3]]]) })).sheets.get(MAIN)!.cells!.get("A1"), [1, 3]);
});

test("what's kept in view leaves room for the rest, and hidden rows take none", () => {
  const edges = edgesOf(new Map());
  const room = { width: 1180, height: 780 };
  assert.deepEqual(keptOf(edges, 3, 1, room), { rows: 3, cols: 1 });
  assert.deepEqual(keptOf(edges, 3, 0, room, without(new Set([0, 5]))), { rows: 2, cols: 0 });
  const most = keptOf(edges, 500, 90, room);
  assert.ok(most.rows * 24 < 500 && most.rows > 10 && most.cols > 4 && most.cols < 9, JSON.stringify(most));
  assert.deepEqual(keptOf(edges, 3, 3, { width: 200, height: 200 }), { rows: 0, cols: 0 });
});

test("each pane draws its own cells, and between them they draw all once", () => {
  const a = { top: 0, left: 0, bottom: 31, right: 11 };
  const k = { rows: 3, cols: 1 };
  assert.deepEqual(paneOf(a, k, true, true), { top: 0, left: 0, bottom: 2, right: 0 });
  assert.deepEqual(paneOf(a, k, true, false), { top: 0, left: 1, bottom: 2, right: 11 });
  assert.deepEqual(paneOf({ ...a, top: 16, left: 4 }, k, false, false), { top: 16, left: 4, bottom: 31, right: 11 });
  const none = { rows: 0, cols: 0 };
  assert.deepEqual(paneOf(a, none, false, false), a);
  const s = sheet({ A1: 1, B1: 2 });
  assert.deepEqual(drawn(s, () => 1, edgesOf(new Map()), paneOf(a, none, true, true)), []);
});

test("a chart dragged out of the rows kept in view is still held there", () => {
  const [tops, rest] = [{ top: true, left: false }, { top: false, left: false }];
  const past = { x: 150, y: 72 };
  const was = { x: 800, y: 24, w: 480, h: 280 };
  const is = { ...was, y: 400 };
  assert.deepEqual(partsOn(tops, past, was, was), { drawn: true, held: true });
  assert.deepEqual(partsOn(tops, past, is, was), { drawn: false, held: true }, "the drag goes on there");
  assert.deepEqual(partsOn(rest, past, is, was), { drawn: true, held: true });
  assert.deepEqual(partsOn(tops, past, is, is), { drawn: false, held: false }, "it's let go");
});

test("text that runs on over cells filled otherwise is in a colour that reads on each", () => {
  const s = readSheet({ cells: { A1: "Everything the allotment society spent before the spring" }, looks: { B1: { fill: "#ffe08a" }, C1: { fill: "#223962" } } });
  const text = () => drawn(s, (n) => s.cells.get(n) ?? null, edgesOf(s.widths), { top: 0, left: 0, bottom: 0, right: 5 }).filter((d) => d.text !== null);
  const [a, b, c, d] = text();
  assert.deepEqual([a, b, c, d].map((x) => [x?.key, x?.color, x?.part]), [
    ["tA1@0", "$text", { x: 0, w: 96 }], ["tA1@1", "#1f2328", { x: 96, w: 96 }], ["tA1@2", "#ffffff", { x: 192, w: 96 }], ["tA1@3", "$text", { x: 288, w: a!.w + 10 - 288 }],
  ]);
  assert.ok([b, c, d].every((x) => x!.x === a!.x && x!.w === a!.w && x!.text === a!.text), "the same text in the same place");
  // One with a colour of its own keeps it all along.
  s.looks.set("A1", { color: "#c92a2a" });
  assert.deepEqual(text().map((x) => [x.key, x.color, x.part]), [["tA1", "#c92a2a", undefined]]);
  // From a dark cell it's white only there.
  s.looks.clear();
  s.looks.set("A1", { fill: "#223962" });
  assert.deepEqual(text().map((x) => x.color), ["#ffffff", "$text"]);
});
