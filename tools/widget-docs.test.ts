import assert from "node:assert/strict";
import { test } from "node:test";

import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { cell, parseExample, SECTIONS } from "./widget-docs.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const names = readdirSync(join(REPO, "sdk", "widget-examples"))
  .filter((f) => f.endsWith(".ts"))
  .map((f) => f.slice(0, -3));

test("an example's first line names its builder and says what it is", () => {
  const e = parseExample("button", '// button: A push button.\nimport { button } from "@idealos/sdk";\n\nexport const height = 90;\n\nexport default () => button({});\n');
  assert.equal(e.description, "A push button.");
  assert.equal(e.code, 'import { button } from "@idealos/sdk";\n\nexport default () => button({});');
  assert.throws(() => parseExample("button", "// label: Text.\n"), /first line/);
});

test("table cells are one line, with pipes escaped", () => {
  assert.equal(cell('"a" | "b"\n  | "c"'), '"a" \\| "b" \\| "c"');
});

test("every example is in a section, has its picture, and is on the page", () => {
  const listed = SECTIONS.flatMap(([, n]) => n);
  const page = readFileSync(join(REPO, "docs", "sdk", "widgets.md"), "utf8");
  for (const name of names) {
    assert.ok(listed.includes(name), `${name} isn't in SECTIONS`);
    assert.ok(existsSync(join(REPO, "docs", "sdk", "widgets", `${name}.png`)), `no picture of ${name}: run make widget-docs`);
    assert.ok(page.includes(`![${name}](widgets/${name}.png)`), `widgets.md doesn't show ${name}: run make widget-docs`);
  }
});
