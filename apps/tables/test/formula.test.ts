import assert from "node:assert/strict";
import { test } from "node:test";

import { compareValues, FormulaError, MAX_FORMULA, parseFormula, textOf, type Value } from "../src/formula.ts";

const NOW = Date.UTC(2026, 11, 29, 12);
const row: Record<string, unknown> = {
  title: "Dune",
  pages: 412,
  price: 9.5,
  tags: ["sand", "worms"],
  read: false,
  "from.name": "Rosa",
  "odd name": 3,
  bought: NOW - 3 * 86_400_000,
  cover: { $blob: "ab" },
};
const run = (text: string): Value => parseFormula(text).value((p) => row[p], NOW);
const wrong = (text: string, message: RegExp) => assert.throws(() => run(text), (e) => e instanceof FormulaError && message.test(e.message), text);

test("arithmetic binds as it's written on paper", () => {
  assert.equal(run("1 + 2 * 3"), 7);
  assert.equal(run("(1 + 2) * 3"), 9);
  assert.equal(run("10 - 4 - 3"), 3);
  assert.equal(run("-pages + 12"), -400);
  assert.equal(run("7 % 4"), 3);
  assert.equal(run("round(pages / 60, 1)"), 6.9);
});

test("fields, dotted fields and fields with odd names", () => {
  assert.equal(run("from.name"), "Rosa");
  assert.equal(run("[odd name] * 2"), 6);
  assert.deepEqual(parseFormula("pages * price + pages + $updated").fields, ["pages", "price", "$updated"]);
});

test("text joins with &, and comparisons and logic give yes or no", () => {
  assert.equal(run('title & ", " & pages & " pages"'), "Dune, 412 pages");
  assert.equal(run('"say \\"hi\\""'), 'say "hi"');
  assert.equal(run('title = "Dune" and pages > 400'), true);
  assert.equal(run("not read or false"), true);
  assert.equal(run('if(pages > 300, "long", "short")'), "long");
  assert.equal(run("if(read, 1)"), null);
});

test("what's missing stays missing, and dividing by 0 gives nothing", () => {
  assert.equal(run("missing * 2"), null);
  assert.equal(run("missing > 2"), null);
  assert.equal(run('"a" & missing'), "a");
  assert.equal(run("first(missing, 4)"), 4);
  assert.equal(run("pages / 0"), null);
  assert.equal(run("cover"), null, "a blob is nothing to a formula");
});

test("functions of lists, text and dates", () => {
  assert.equal(run("len(tags)"), 2);
  assert.equal(run('contains(tags, "worms")'), true);
  assert.equal(run('contains(title, "un")'), true);
  assert.equal(run("max(pages, price, missing)"), 412);
  assert.equal(run("sum(1, 2, 3)"), 6);
  assert.equal(run("days(bought, now())"), 3);
  assert.equal(run('days("2026-12-01", "2026-12-25")'), 24);
  assert.equal(run('date("2026-12-25T12:00:00")'), "2026-12-25");
});

test("mistakes say what's wrong", () => {
  wrong("", /Write a formula/);
  wrong("1 +", /ends too soon/);
  wrong("(1 + 2", /ends before its "\)"/);
  wrong("pages pages", /Didn't expect "pages"/);
  wrong('"open', /closing quote/);
  wrong("pages # 2", /Can't read "# 2"/);
  wrong("eval(1)", /no function eval/);
  wrong("round()", /round\(number, places\)/);
  wrong("title * 2", /"Dune" isn't a number/);
  wrong(`${"(".repeat(200)}1${")".repeat(200)}`, /too deep/);
  wrong("1".repeat(MAX_FORMULA + 1), /at most/);
});

test("values sort as the database sorts them", () => {
  const mixed: Value[] = ["b", 2, null, true, "a", 1, false];
  assert.deepEqual(mixed.sort(compareValues), [null, false, true, 1, 2, "a", "b"]);
});

test("numbers read without floating point's dust", () => {
  assert.equal(textOf(run("0.1 + 0.2")), "0.3");
});
