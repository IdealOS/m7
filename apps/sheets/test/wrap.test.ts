import assert from "node:assert/strict";
import { test } from "node:test";
import { areaOf, placeOf, ROWS } from "../src/address.ts";
import { Calc } from "../src/calc.ts";
import { ALL, around, boxOf, drawn, edgesOf, keptOf, LINE, ROW, rowsIn, tallOf, without } from "../src/layout.ts";
import { tableOf, toPrint } from "../src/print.ts";
import { empty, type Look, type Sheet } from "../src/sheet.ts";
import { MOST_LINES, wrapped } from "../src/wrap.ts";

const area = (a: string, b = a) => areaOf(placeOf(a)!, placeOf(b)!);
const LONG = "Seedlings saved from last year, and a few more";
const sheet = (cells: Record<string, string | number>, looks: Record<string, Look>): Sheet => ({ ...empty(), cells: new Map(Object.entries(cells)), looks: new Map(Object.entries(looks)) });
const shown = (s: Sheet) => {
  const calc = Calc.one(s.cells);
  const value = (n: string) => calc.value(n);
  const edges = edgesOf(s.widths);
  const tall = tallOf(s, value, edges);
  const rows = without(new Set(), tall);
  return { value, edges, tall, rows, drawn: drawn(s, value, edges, { top: 0, left: 0, bottom: 9, right: 5 }, null, rows) };
};

test("text is broken between words, and nothing of it is lost", () => {
  const lines = wrapped(LONG, 86);
  assert.ok(lines.length > 2);
  assert.equal(lines.join(" "), LONG);
  assert.deepEqual(wrapped("short", 86), ["short"]);
  assert.deepEqual(wrapped("", 86), [""]);
  assert.ok(wrapped(LONG, 86, true).length >= lines.length, "bold is wider");
  assert.deepEqual(wrapped("well-known thing", 60), ["well-", "known", "thing"]);
});

test("lines end where they were ended, and a word with no room is broken", () => {
  assert.deepEqual(wrapped("one\ntwo\r\n\nfour", 200), ["one", "two", "", "four"]);
  const word = "x".repeat(40);
  const lines = wrapped(word, 86);
  assert.ok(lines.length > 2 && lines.every((l) => l.length * 7.7 <= 86.1));
  assert.equal(lines.join(""), word);
  assert.equal(wrapped("字".repeat(10), 31).length, 5, "two to a line");
  assert.deepEqual(wrapped("👩‍🌾", 1).join(""), "👩‍🌾");
  assert.equal(wrapped("a ".repeat(5000), 20).length, MOST_LINES);
});

test("a row is as tall as the most lines in it, and those after it are further down", () => {
  const s = sheet({ A2: LONG, B2: "a\nb", C2: 123456789012, A3: "next" }, { A2: { wrap: true }, B2: { wrap: true }, C2: { wrap: true }, D9: { wrap: true } });
  const { tall, rows, drawn: all, edges } = shown(s);
  const lines = wrapped(LONG, 86).length;
  assert.deepEqual([...tall], [[1, ROW + (lines - 1) * LINE]]);
  const of = (name: string) => all.filter((d) => d.text !== null && d.key.slice(1).split(":")[0] === name);
  assert.deepEqual(of("A2").map((d) => d.text).join(" "), LONG);
  assert.deepEqual(of("A2").map((d) => d.y), Array.from({ length: lines }, (_, i) => ROW + i * LINE));
  assert.equal(of("A3")[0]!.y, ROW + tall.get(1)!);
  assert.match(of("C2")[0]!.text!, /^#+$/, "numbers don't wrap");
  assert.deepEqual(boxOf(edges, area("A2", "A3"), rows), { x: 0, y: ROW, w: 96, h: tall.get(1)! + ROW });
  assert.equal(new Set(all.map((d) => d.key)).size, all.length);
});

test("rows of any height are found by where they are", () => {
  const rows = without(new Set([3]), new Map([[1, 58], [3, 75], [4, 41]]));
  assert.deepEqual([0, 1, 2, 3, 4].map((i) => rows.top(i)), [0, 24, 82, 106, 147]);
  assert.deepEqual([-5, 0, 23, 24, 81, 82, 106, 146, 147].map((y) => rows.at(rows.down(y))), [0, 0, 0, 1, 1, 2, 4, 4, 5]);
  assert.equal(rows.at(rows.down(1e9)), ROWS - 1);
  assert.deepEqual(rowsIn(rows, area("A2", "A5")), [1, 2, 4]);
  for (const y of [0, 23.5, 24, 100, 1e9]) assert.equal(ALL.down(y), without(new Set(), new Map([[ROWS - 1, 25]])).down(y));
});

test("enough is ready for a view among tall rows, and what's frozen leaves room", () => {
  const tall = new Map(Array.from({ length: 100 }, (_, r) => [r, 200] as const));
  const rows = without(new Set(), tall);
  const a = around(edgesOf(new Map()), 0, 5000, 900, 600, rows);
  assert.ok(a.top <= 25 && a.bottom >= 28 && a.bottom < 80);
  assert.equal(keptOf(edgesOf(new Map()), 5, 0, { width: 1200, height: 800 }, rows).rows, 2);
});

test("wrapped text is printed on the same lines", () => {
  const s = sheet({ A1: "top", A2: LONG, B2: "\nb\n\nc" }, { A2: { wrap: true }, B2: { wrap: true } });
  const { value, tall } = shown(s);
  const t = tableOf(s, value, toPrint(s, value, area("A1"), ALL)!, { fit: true, sideways: false });
  assert.deepEqual(t.tallRows, [{ row: 1, height: tall.get(1)! }]);
  assert.deepEqual(t.cells.map((c) => c.text), ["top", wrapped(LONG, 86).join("\n"), "\nb\n\nc"]);
});

test("5,000 cells of wrapped text are measured quickly", () => {
  const names = Array.from({ length: 5000 }, (_, i) => `A${i + 1}`);
  const s = sheet(Object.fromEntries(names.map((n) => [n, LONG])), Object.fromEntries(names.map((n) => [n, { wrap: true as const }])));
  const [value, edges] = [() => LONG, edgesOf(s.widths)];
  const from = performance.now();
  tallOf(s, value, edges);
  const took = performance.now() - from;
  console.log(`measured in ${took.toFixed(1)} ms`);
  assert.ok(took < 1000);
});
