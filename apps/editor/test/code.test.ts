// A document's indent, and where "Go to line" goes.

import assert from "node:assert/strict";
import { test } from "node:test";

import { chosenIndent, guessIndent, indentNamed, indentUnit, indexAt, parseLineCol, symbolsOf } from "../src/code.ts";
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

test("symbols are the things code defines, each on its line", () => {
  const names = (text: string, format: Parameters<typeof symbolsOf>[1]) =>
    symbolsOf(text, format).map((s) => `${s.kind} ${s.name} ${s.line}`);
  assert.deepEqual(
    names("use x;\npub struct Point {\n    x: i32,\n}\nimpl Point {\n    pub fn new() -> Self {\n        make(1)\n    }\n}\n// fn not_this()\nasync fn go() {}\nmacro_rules! m {}", "rust"),
    ["struct Point 2", "impl Point 5", "function new 6", "function go 11", "macro m 12"],
  );
  assert.deepEqual(
    names("export function a() {}\nconst b = async (x) => x;\nclass C {\n  method(y) {\n    if (y) {\n      call(y);\n    }\n  }\n}\n/*\nfunction hidden() {}\n*/\nexport interface D {}", "typescript"),
    ["function a 1", "function b 2", "class C 3", "method method 4", "interface D 13"],
  );
  assert.deepEqual(names("import os\nclass A:\n    def f(self):\n        pass\n# def no():\nasync def g():\n    pass", "python"), [
    "class A 2",
    "function f 3",
    "function g 6",
  ]);
  assert.deepEqual(names("go() {\n  x\n}\nfunction stop {\n}", "shell"), ["function go 1", "function stop 4"]);
  assert.deepEqual(names("func (s *S) Run() error {\n}\ntype S struct{}", "go"), ["function Run 1", "type S 3"]);
  assert.deepEqual(names("#define MAX 3\nstruct p {\n};\nstatic int add(int a, int b) {\n  if (a) {\n    return a;\n  }\n}", "c"), [
    "macro MAX 1",
    "struct p 2",
    "function add 4",
  ]);
  assert.deepEqual(names("a, b {\n  color: red;\n}\n@media print {\n}", "css"), ["rule a, b 1"]);
  assert.deepEqual(names("# One\ntext\n## Two\n```\n# not a heading\n```", "markdown"), ["heading 1 One 1", "heading 2 Two 3"]);
  assert.deepEqual(symbolsOf("{}", "json"), []);
  assert.equal(symbolsOf("class A {\n  m() {\n  }\n}", "javascript")[1].depth, 2, "methods sit under their class");
});
