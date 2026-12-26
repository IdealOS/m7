import assert from "node:assert/strict";
import { test } from "node:test";

import { FILE_LINES, code, compare, longFunctions, measure, updated } from "./size-limits.ts";

const body = (lines: number) => Array.from({ length: lines }, (_, i) => `    let x${i} = ${i};`).join("\n");

test("strings, character literals and comments are blanked, line breaks kept", () => {
  const text = ['let a = "{"; // }', "let b = '{'; /* {", "{ */ let c = r#\"}\"#;", "fn f<'a>(x: &'a str) {}", "const t = `}${x}`;"].join("\n");
  const out = code(text);
  assert.equal(out.split("\n").length, 5);
  assert.equal(out.replace(/[^{}]/g, ""), "{}", "only f's own braces are left");
  assert.match(out, /fn f<'a>\(x: &'a str\)/, "a lifetime is not a character literal");
});

test("a function's length is from its first line to its closing brace", () => {
  const rust = `impl Thing {\n    pub(crate) async fn long(&self) -> u32 {\n${body(8)}\n        if x { "}" } else { '}' }\n    }\n\n    fn short() {}\n}\nfn after() {\n${body(3)}\n}\n`;
  assert.deepEqual(longFunctions(rust, 4), [
    { name: "long", lines: 11 },
    { name: "after", lines: 5 },
  ]);
  const ts = `export async function build(a: { b: number }): Promise<void> {\n${body(6)}\n}\nfunction* each() {}\n`;
  assert.deepEqual(longFunctions(ts, 4), [{ name: "build", lines: 8 }]);
  const typed = `function check(a: string): { ok: boolean } {\n${body(6)}\n}\n`;
  assert.deepEqual(longFunctions(typed, 4), [{ name: "check", lines: 8 }]);
});

test("a declaration with no body isn't a function to measure", () => {
  const text = `trait T {\n    fn first(&self);\n    fn second(&self) -> u32;\n}\n${body(20)}\n`;
  assert.deepEqual(longFunctions(text, 4), []);
});

test("a file's lines and its long functions, the longer of two of one name", () => {
  const long = (name: string, n: number) => `fn ${name}() {\n${body(n)}\n}\n`;
  const found = measure("crates/a/src/lib.rs", long("draw", 210) + long("draw", 250) + long("small", 10) + body(FILE_LINES));
  assert.deepEqual(found, [
    { key: "crates/a/src/lib.rs", lines: 212 + 252 + 12 + FILE_LINES },
    { key: "crates/a/src/lib.rs::draw", lines: 252 },
  ]);
  assert.deepEqual(measure("a.rs", long("small", 10)), []);
});

test("new and grown ones are warned of; shrunk ones can come off the list", () => {
  const allowed = { "a.rs": 2500, "a.rs::run": 900, "b.rs::gone": 300, "c.rs::same": 250 };
  const today = [
    { key: "a.rs", lines: 2600 },
    { key: "a.rs::run", lines: 700 },
    { key: "c.rs::same", lines: 250 },
    { key: "d.rs::fresh", lines: 201 },
  ];
  const v = compare(today, allowed);
  assert.deepEqual(v.fresh, [{ key: "d.rs::fresh", lines: 201 }]);
  assert.deepEqual(v.grown, [{ key: "a.rs", lines: 2600, allowed: 2500 }]);
  assert.deepEqual(v.shrunk, [
    { key: "a.rs::run", allowed: 900, lines: 700 },
    { key: "b.rs::gone", allowed: 300, lines: 0 },
  ]);
});

test("--update only lowers the list, unless new ones are added on purpose", () => {
  const allowed = { "a.rs": 2500, "a.rs::run": 900, "b.rs::gone": 300 };
  const today = [
    { key: "a.rs::run", lines: 700 },
    { key: "a.rs", lines: 2600 },
    { key: "d.rs::fresh", lines: 201 },
  ];
  assert.deepEqual(updated(today, allowed, false), { "a.rs": 2500, "a.rs::run": 700 });
  assert.deepEqual(updated(today, allowed, true), { "a.rs": 2500, "a.rs::run": 700, "d.rs::fresh": 201 });
});
