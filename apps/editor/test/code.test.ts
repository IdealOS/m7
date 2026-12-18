// A document's indent, and where "Go to line" goes.

import assert from "node:assert/strict";
import { test } from "node:test";

import { chosenIndent, guessIndent, indentNamed, indentUnit, indexAt, parseLineCol } from "../src/code.ts";
import type { Doc } from "@idealos/sdk";

const doc = (data: Record<string, unknown>) => ({ id: "d", type: "TextDocument", data }) as unknown as Doc;

test("the indent is guessed from the text: tabs, or the commonest step of spaces", () => {
  assert.equal(guessIndent("fn a() {\n\tb();\n\tif x {\n\t\tc();\n\t}\n}", "rust"), "tabs");
  assert.equal(guessIndent("a:\n  b:\n    c: 1\n  d: 2\n", "plain"), 2);
  assert.equal(guessIndent("def f():\n    if x:\n        return 1\n    return 2\n", "python"), 4);
  // Continuation lines lined up oddly don't outvote the rest.
  assert.equal(guessIndent("x = f(a,\n      b)\ny {\n    z\n    w {\n        v\n    }\n}", "c"), 4);
  // Nothing indented: what the language usually has.
  assert.equal(guessIndent("package main\n", "go"), "tabs");
  assert.equal(guessIndent("", "rust"), 4);
});

test("a document keeps the indent chosen for it", () => {
  assert.equal(chosenIndent(doc({ indent: 2 })), 2);
  assert.equal(chosenIndent(doc({ indent: "tabs" })), "tabs");
  assert.equal(chosenIndent(doc({ indent: "nonsense" })), undefined, "then it's guessed");
  assert.equal(chosenIndent(doc({})), undefined);
  assert.equal(indentUnit("tabs"), "\t");
  assert.equal(indentUnit(4), "    ");
  assert.equal(indentNamed("2 spaces"), 2);
  assert.equal(indentNamed("Elsewhere"), undefined);
});

test("go to line takes a line, or a line and column", () => {
  assert.deepEqual(parseLineCol("42"), { line: 42, col: 1 });
  assert.deepEqual(parseLineCol(" 42:7 "), { line: 42, col: 7 });
  assert.deepEqual(parseLineCol("3, 2"), { line: 3, col: 2 });
  assert.equal(parseLineCol("0"), null);
  assert.equal(parseLineCol("x"), null);
  assert.equal(parseLineCol(""), null);
});

test("a line and column become a character, kept within the text", () => {
  const t = "one\ntwo 👋 x\nthree";
  assert.equal(indexAt(t, 1, 1), 0);
  assert.equal(indexAt(t, 2, 1), 4);
  assert.equal(indexAt(t, 2, 6), 9, "the emoji counts as one character");
  assert.equal(indexAt(t, 2, 99), 11, "to the line's end");
  assert.equal(indexAt(t, 99, 1), 12, "to the last line");
});
