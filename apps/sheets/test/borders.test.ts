import assert from "node:assert/strict";
import { test } from "node:test";
import { areaOf, placeOf, ROWS } from "../src/address.ts";
import { ALL, drawn, edgesOf, ROW } from "../src/layout.ts";
import { seen, tableOf, toPrint } from "../src/print.ts";
import { asData, changeOf, empty, type Lined, lined, type Look, make, patchFor, readSheet, type Sheet } from "../src/sheet.ts";

const area = (a: string, b = a) => areaOf(placeOf(a)!, placeOf(b)!);
const from = (top: number, bottom: number) => Array.from({ length: bottom - top + 1 }, (_, i) => top + i);
const put = (s: Sheet, a: string, b: string, where: Lined, line?: string, rows = from(area(a, b).top, area(a, b).bottom)) => {
  const change = changeOf(s, lined(s, area(a, b), rows, where, line));
  if (change) make(s, change);
  return s;
};
const looks = (s: Sheet) => Object.fromEntries(s.looks);
const none = () => null;
/** Each line drawn: across or down, and where. */
const drawnIn = (s: Sheet) => drawn(s, none, edgesOf(s.widths), { top: 0, left: 0, bottom: 5, right: 5 }).filter((d) => d.h !== undefined).map((d) => [d.w > d.h! ? "across" : "down", d.x, d.y]);

test("lines go round every cell, each once", () => {
  const s = put(empty(), "B2", "C3", "all");
  const lines = drawnIn(s);
  assert.equal(lines.length, 12);
  assert.equal(new Set(lines.map(String)).size, 12);
  assert.deepEqual(looks(put(s, "B2", "C3", "none")), {});
});

test("lines go outside, at the top or at the foot of what's selected", () => {
  const s = put(empty(), "B2", "C3", "outside", "2");
  assert.deepEqual(looks(s), { B2: { top: "2", left: "2" }, C2: { top: "2", right: "2" }, B3: { bottom: "2", left: "2" }, C3: { right: "2", bottom: "2" } });
  assert.deepEqual(looks(put(empty(), "B2", "C3", "top")), { B2: { top: "1" }, C2: { top: "1" } });
  assert.deepEqual(looks(put(empty(), "B2", "C3", "bottom")), { B3: { bottom: "1" }, C3: { bottom: "1" } });
  // At the sheet's own edges there's no cell beyond.
  assert.deepEqual(looks(put(empty(), "A1", "A1", "outside")), { A1: { top: "1", right: "1", bottom: "1", left: "1" } });
  const last = `A${ROWS}`;
  assert.deepEqual(looks(put(empty(), last, last, "bottom")), { [last]: { bottom: "1" } });
});

test("a line between two cells is the last one put there, and goes from either side", () => {
  const s = put(put(empty(), "B2", "B2", "bottom", "3"), "B3", "B3", "top");
  assert.deepEqual(looks(s), { B3: { top: "1" } });
  assert.deepEqual(looks(put(s, "B2", "B2", "none")), {});
});

test("other looks stay, and rows out of sight are left alone", () => {
  const s: Sheet = { ...empty(), looks: new Map<string, Look>([["B2", { bold: true }], ["B3", { italic: true }]]) };
  put(s, "B2", "B4", "outside", "1", [1, 3]);
  assert.deepEqual(looks(s), { B2: { bold: true, top: "1", right: "1", left: "1" }, B3: { italic: true }, B4: { right: "1", bottom: "1", left: "1" } });
});

test("lines are drawn on the edge, as thick as they are", () => {
  const s: Sheet = { ...empty(), looks: new Map<string, Look>([["B2", { bottom: "2 #c92a2a", right: "1" }], ["A1", { top: "3" }]]) };
  const at = (key: string) => { const d = drawn(s, none, edgesOf(s.widths), { top: 0, left: 0, bottom: 5, right: 5 }).find((x) => x.key === key)!; return [d.x, d.y, d.w, d.h, d.color]; };
  assert.deepEqual(at("BB2"), [95, 2 * ROW - 1, 98, 2, "#c92a2a"]);
  assert.deepEqual(at("RB2"), [192, ROW, 1, ROW + 1, "$text"]);
  assert.deepEqual(at("TA1").slice(0, 2), [0, 0]);
});

test("lines are saved, and what isn't one is left out", () => {
  const s = put(empty(), "B2", "B2", "outside", "1 #1971c2");
  assert.deepEqual(readSheet(asData(s)).looks, s.looks);
  assert.deepEqual(readSheet({ looks: { A1: { top: "9", left: "1 red", right: 2, bottom: "2" } } }).looks.get("A1"), { bottom: "2" });
  // One that's gone is said to be.
  const now = put(readSheet(asData(s)), "B3", "B3", "top");
  const names = { cells: new Set<string>(), looks: new Set(["B2", "B3"]), columns: new Set<string>(), widths: new Set<string>(), heights: new Set<string>(), frozen: new Set<string>(), merged: new Set<string>(), charts: new Set<string>() };
  assert.deepEqual(patchFor(now, names, s), { looks: { B2: { bottom: null, top: "1 #1971c2", right: "1 #1971c2", left: "1 #1971c2" }, B3: { top: "1" } } });
});

test("lines are printed, also round cells with nothing in them", () => {
  const s = put(empty(), "B2", "C3", "outside", "2 #c92a2a");
  assert.deepEqual(seen(s, none), area("A1", "C3"));
  const t = tableOf(s, none, toPrint(s, none, area("B2", "C3"), ALL)!, { fit: true, sideways: false });
  const line = { width: 2, color: "#c92a2a" };
  assert.deepEqual(t.cells.find((c) => c.row === 1 && c.column === 1), { row: 1, column: 1, borders: { right: line, bottom: line } });
  assert.equal(t.cells.length, 4);
});
