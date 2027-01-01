import assert from "node:assert/strict";
import { test } from "node:test";
import { areaName, areaOf, placeOf, ROWS } from "../src/address.ts";
import { bookOf, copyOf, cutTo, movedIn } from "../src/book.ts";
import { type Cell, MAIN } from "../src/calc.ts";
import { type ChartData, KINDS, laidOut, type Laid, type Mark, slicesOf, ticksFor, wide } from "../src/chart.ts";
import { areaTyped, dataOf, kindFor, layChart, titleOf } from "../src/charts.ts";
import { ALL, without } from "../src/layout.ts";
import { asData, type Chart, changeOf, clipOf, empty, type Look, make, patchFor, readSheet, type Sheet } from "../src/sheet.ts";
import type { Scalar } from "../src/values.ts";

const area = (name: string) => {
  const [a, b] = name.split(":") as [string, string?];
  return areaOf(placeOf(a)!, placeOf(b ?? a)!);
};
/** A sheet of these rows, from A1. */
const sheetOf = (rows: readonly (readonly (Cell | null)[])[], looks: Record<string, Look> = {}, charts: Record<string, Chart> = {}): Sheet => ({
  ...empty(),
  cells: new Map(rows.flatMap((r, i) => r.flatMap((c, j) => (c === null ? [] : [[String.fromCharCode(65 + j) + (i + 1), c] as const])))),
  looks: new Map(Object.entries(looks)),
  charts: new Map(Object.entries(charts)),
});
const of = (s: Sheet, name: string, hidden: readonly number[] = []) => dataOf(s, (n) => (s.cells.get(n) ?? null) as Scalar, area(name), hidden.length ? without(new Set(hidden)) : ALL);
const plainly = (d: ChartData | null) => d && { labels: d.labels, series: d.series.map((s) => [s.name, ...s.values]) };
const CHART: Chart = { kind: "column", of: "A1:B4", at: "D2", x: 5, y: 6, w: 480, h: 300 };
const SALES = [["Month", "Tea", "Cake"], ["Jan", 3, 5], ["Feb", 4, null], ["Mar", 6, 7]] as const;

test("names come from the first row and column, if they're not numbers", () => {
  const s = sheetOf(SALES);
  assert.deepEqual(plainly(of(s, "A1:C4")), { labels: ["Jan", "Feb", "Mar"], series: [["Tea", 3, 4, 6], ["Cake", 5, null, 7]] });
  assert.deepEqual(plainly(of(s, "B2:C4")), { labels: ["1", "2", "3"], series: [["Column B", 3, 4, 6], ["Column C", 5, null, 7]] });
  assert.deepEqual(plainly(of(s, "A1:C4", [2])), { labels: ["Jan", "Mar"], series: [["Tea", 3, 6], ["Cake", 5, 7]] }, "rows that are hidden aren't in it");
  assert.deepEqual(plainly(of(s, `A1:C${ROWS}`)), plainly(of(s, "A1:C4")), "whole columns go as far as they're used");
  assert.equal(of(s, "A1:A4"), null);
  assert.equal(of(s, "F9"), null);
});

test("years are names with an empty corner, and dates always are", () => {
  assert.deepEqual(plainly(of(sheetOf([[null, 2025, 2026, 2027], ["Tea", 1, 2, 3], ["Cake", 4, 5, 6]]), "A1:D3")), { labels: ["2025", "2026", "2027"], series: [["Tea", 1, 2, 3], ["Cake", 4, 5, 6]] });
  const dated = sheetOf([["Day", "Rain"], [46000, 1], [46001, 2]], { A2: { format: "date" }, A3: { format: "date" } });
  const d = of(dated, "A1:B3")!;
  assert.deepEqual(d.labels, ["2025-12-09", "2025-12-10"]);
  assert.equal(kindFor(dated, area("A1:B3"), d), "line");
  assert.equal(titleOf(CHART, d), "Rain");
  assert.equal(titleOf({ ...CHART, title: "" }, d), "");
});

test("columns of words aren't drawn, and numbers are said as their cells say them", () => {
  const s = sheetOf([["Item", "Shop", "Cost"], ["Soil", "Dale", 1250.5], ["Paint", "Market", 30]], { C2: { format: "money", symbol: "£" } });
  const d = of(s, "A1:C3")!;
  assert.deepEqual(plainly(d), { labels: ["Soil", "Paint"], series: [["Cost", 1250.5, 30]] });
  assert.equal(d.series[0]!.say(1250.5), "£1,250.50");
  assert.deepEqual([d.tick(1000, 500), d.tick(20000, 5000), d.tick(-2500000, 500000), d.tick(0, 5000), d.tick(0.5, 0.5)], ["£1,000", "£20K", "-£2.5M", "£0", "£0.5"]);
  const p = of(sheetOf([["a", 0.5], ["b", 0.25]], { B1: { format: "percent" } }), "A1:B2")!;
  assert.deepEqual([p.tick(0.5, 0.1), p.tick(0.005, 0.005)], ["50%", "0.5%"]);
});

test("percentages aren't on an axis with other numbers", () => {
  const cells = [["Item", "Cost", "Share"], ["Soil", 30, 0.75], ["Paint", 10, 0.25]] as const;
  const looks = { C2: { format: "percent" }, C3: { format: "percent" } } as const;
  const d = of(sheetOf(cells, looks), "A1:C3")!;
  assert.deepEqual([d.series.map((s) => s.name), d.out], [["Cost"], ["Share"]]);
  const only = of(sheetOf(cells, looks), "C1:C3")!;
  assert.deepEqual([only.series.map((s) => s.name), only.out, only.tick(0.5, 0.25)], [["Share"], undefined, "50%"]);
});

test("an axis has round numbers, with 0 and every value among them", () => {
  assert.deepEqual(ticksFor(0, 97, 5).all, [0, 20, 40, 60, 80, 100]);
  assert.deepEqual(ticksFor(-3, 7, 5).all, [-4, -2, 0, 2, 4, 6, 8]);
  assert.deepEqual(ticksFor(0.1, 0.3, 3).all, [0, 0.1, 0.2, 0.3]);
  assert.deepEqual(ticksFor(0, 0, 5).from, 0);
  for (const [low, high] of [[0, 1e-300], [-1e300, 1e300], [0, 5e-324], [-5, -4], [1e15, 1e15 + 1]] as const) {
    const t = ticksFor(low, high, 6);
    assert.ok(t.all.length >= 2 && t.all.length < 20 && t.all.every(Number.isFinite), `${low} to ${high}: ${t.all}`);
    assert.ok(t.from <= low && t.to >= high * 0.999999 && t.all.includes(0));
  }
});

/** That nothing's drawn that isn't a number, and that no words are outside it. */
function fine(l: Laid, w: number, h: number, what: string) {
  for (const m of l.marks) {
    if (m.kind === "shape") assert.ok(!/NaN|Infinity|e[+-]/.test(m.d), `${what}: ${m.d.slice(0, 80)}`);
    else assert.ok(m.x >= -0.5 && m.x + m.w <= w + 0.5 && m.y >= -1 && m.y <= h && m.w > 0, `${what}: ${JSON.stringify(m)}`);
  }
}
const words = (l: Laid) => l.marks.flatMap((m) => (m.kind === "words" ? [m.text] : []));
const shapes = (l: Laid) => l.marks.filter((m): m is Extract<Mark, { kind: "shape" }> => m.kind === "shape");

test("charts of any size and any numbers stay inside themselves", () => {
  const sets: (number | null)[][] = [[1, 2, 3], [0, 0, 0], [-5, 3, null], [null, 4, null], [1e300, -1e300, 1], [1e-9, 2e-9, 0], [1.7e308, 1.7e308, 1.7e308], Array.from({ length: 2000 }, (_, i) => Math.sin(i) * 50)];
  for (const values of sets) {
    for (const many of [1, 3, 8]) {
      const rows = values.map((v, i) => [`A name that's rather long ${i}`, ...Array.from({ length: many }, () => v)]);
      const s = sheetOf([["", ...Array.from({ length: many }, (_, i) => `Series number ${i}`)], ...rows]);
      const d = of(s, `A1:${String.fromCharCode(65 + many)}${rows.length + 1}`);
      if (!d) continue;
      for (const kind of KINDS) for (const [w, h] of [[160, 120], [480, 300], [2000, 200], [200, 900]] as const) fine(laidOut(kind, d, "A title that's longer than the smallest chart is wide", w, h), w, h, `${kind} ${values.slice(0, 3)} ×${many} ${w}×${h}`);
    }
  }
});

test("each series is one shape in its own colour, and is named if there are several", () => {
  const s = sheetOf(SALES);
  const l = laidOut("column", of(s, "A1:C4")!, "Sales", 480, 300);
  assert.deepEqual(words(l).filter((t) => /[A-Z]/.test(t)), ["Sales", "Tea", "Cake", "Jan", "Feb", "Mar"]);
  assert.equal(shapes(l).filter((m) => m.fill === 0 && m.d.includes("A")).length, 1);
  assert.deepEqual(l.spots.map((p) => [p.title, ...p.lines.map((x) => `${x.name} ${x.value}`)]), [["Jan", "Tea 3", "Cake 5"], ["Feb", "Tea 4"], ["Mar", "Tea 6", "Cake 7"]]);
  assert.ok(!words(laidOut("column", of(s, "A1:B4")!, "", 480, 300)).includes("Tea"), "one series needs no key");
  const line = shapes(laidOut("line", of(s, "A1:C4")!, "", 480, 300)).filter((m) => m.stroke !== undefined);
  assert.deepEqual(line.map((m) => m.d.replace(/[^ML]/g, "")), ["MLL"], "a line stops at a gap");
});

test("the smallest slices of a pie go together, and what's under 0 isn't in it", () => {
  const data = (values: (number | null)[]): ChartData => ({ labels: values.map((_, i) => `n${i}`), series: [{ name: "x", values, say: String }], tick: String });
  assert.deepEqual(slicesOf(data([3, null, -2, 0, 5])).map((s) => [s.name, s.value, s.ink]), [["n0", 3, 0], ["n4", 5, 1]]);
  const ten = slicesOf(data([1, 20, 30, 40, 50, 2, 60, 70, 3, 80]));
  assert.deepEqual(ten.map((s) => s.name), ["n1", "n2", "n3", "n4", "n6", "n7", "n9", "Other (3)"]);
  assert.equal(ten.at(-1)!.value, 6);
  assert.deepEqual(words(laidOut("pie", data([-1, 0]), "", 480, 300)), ["A pie needs numbers over 0."]);
  assert.ok(words(laidOut("pie", data([7]), "", 480, 300)).includes("100%"));
});

test("a chart is saved with its sheet, and what can't be one is left out", () => {
  const s = sheetOf(SALES, {}, { a: CHART, b: { ...CHART, kind: "pie", title: "Share" } });
  assert.deepEqual(Object.fromEntries(readSheet(JSON.parse(JSON.stringify(asData(s)))).charts), Object.fromEntries(s.charts));
  const bad = readSheet({ charts: { a: { ...CHART, kind: "ring" }, b: { ...CHART, of: "A1:B" }, c: { ...CHART, at: "?" }, d: 4, e: { ...CHART, of: "A1:B2:C3" }, f: { ...CHART, of: "B4:A1", w: 9, h: 1e9, x: -4 } } });
  assert.deepEqual(Object.fromEntries(bad.charts), { f: { ...CHART, w: 160, h: 2000, x: 0 } });
  const names = { cells: new Set<string>(), looks: new Set<string>(), columns: new Set<string>(), widths: new Set<string>(), heights: new Set<string>(), frozen: new Set<string>(), merged: new Set<string>(), charts: new Set(["a", "b"]) };
  const { title: _, ...rest } = s.charts.get("b")!;
  assert.deepEqual(patchFor({ ...s, charts: new Map([["b", rest]]) }, names, s), { charts: { a: null, b: { title: null, ...rest } } });
});

test("rows and columns put in or taken out take charts along, and it's undone", () => {
  const s = sheetOf(SALES, {}, { a: CHART });
  const before = copyOf(bookOf(s)).sheets.get(MAIN)!;
  const moved = (axis: "row" | "col", at: number, count: number) => {
    const c = changeOf(s, new Map(movedIn(bookOf(s), MAIN, { axis, at, count })!.sheets).get(MAIN)!)!;
    make(s, c);
    const now = s.charts.get("a");
    make(s, c, true);
    assert.deepEqual(s.charts, before.charts);
    return now && [now.of, now.at, now.x, now.y];
  };
  assert.deepEqual(moved("row", 2, 2), ["A1:B6", "D2", 5, 6]);
  assert.deepEqual(moved("row", 0, 1), ["A2:B5", "D3", 5, 6]);
  assert.deepEqual(moved("row", 1, -1), ["A1:B3", "D2", 5, 0], "where it was went, so it's at the next");
  assert.deepEqual(moved("col", 0, -1), ["A1:A4", "C2", 5, 6]);
  assert.equal(moved("col", 0, -2), undefined, "nothing's left to chart");
});

test("a chart goes on being of cells that are cut and pasted", () => {
  const s = sheetOf(SALES, {}, { a: CHART, b: { ...CHART, of: "A1:C4" } });
  const puts = new Map(cutTo(bookOf(s), clipOf(s, area("A1:B4"), true, ""), MAIN, MAIN, { row: 9, col: 4 }).sheets).get(MAIN)!;
  make(s, changeOf(s, puts)!);
  assert.deepEqual([s.charts.get("a")!.of, s.charts.get("b")!.of, s.charts.get("a")!.at], ["E10:F13", "A1:C4", "D2"]);
});

test("one with no numbers says so, and a large one is quick", () => {
  const value = (s: Sheet) => (n: string) => (s.cells.get(n) ?? null) as Scalar;
  assert.deepEqual(words(layChart(empty(), () => null, CHART, ALL)), ["There are no numbers in A1:B4."]);
  const s = sheetOf(Array.from({ length: 2000 }, (_, i) => [`r${i}`, i, i * 2, i % 7]));
  const from = performance.now();
  for (const kind of KINDS) layChart(s, value(s), { ...CHART, kind, of: "A1:D2000" }, ALL);
  const took = performance.now() - from;
  console.log(`measured in ${took.toFixed(1)} ms`);
  assert.ok(took < 500);
  assert.ok(wide("WWW", 13) > wide("iii", 13));
});

test("the cells for a chart can be typed", () => {
  const named = (text: string) => { const a = areaTyped(text); return a && areaName(a); };
  assert.deepEqual(["A3:E10", " a3 : e10 ", "$E$10:$A$3", "b2", "", "A3:", "A:C", "A1:B2:C3", "A99999"].map(named), ["A3:E10", "A3:E10", "A3:E10", "B2", null, null, null, null, null]);
});
