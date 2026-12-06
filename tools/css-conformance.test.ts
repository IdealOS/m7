import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { HEIGHT, WIDTH, page, readCases } from "./css-conformance.ts";

const CASES = new URL("../crates/compositor/tests/css-conformance/cases.json", import.meta.url);

test("the checked-in cases read, and each has its reference", () => {
  const cases = readCases(readFileSync(CASES, "utf8"));
  assert.ok(cases.length >= 40);
  for (const c of cases) {
    const png = new URL(`../crates/compositor/tests/css-conformance/chromium/${c.name}.png`, import.meta.url);
    assert.doesNotThrow(() => readFileSync(png), `${c.name}.png`);
  }
});

test("a case takes the default size, or its own", () => {
  const [a, b] = readCases(
    JSON.stringify([
      { name: "a", background: "red" },
      { name: "b", background: "blue", w: 30, h: 40 },
    ]),
  );
  assert.deepEqual([a.w, a.h, b.w, b.h], [WIDTH, HEIGHT, 30, 40]);
  assert.match(page(b), /width:30px;height:40px;background:blue;\}/);
});

test("a case may add declarations, drawn inside the box", () => {
  const [c] = readCases(JSON.stringify([{ name: "c", background: "red", style: "border: 4px solid blue" }]));
  assert.equal(c.style, "border: 4px solid blue");
  assert.match(page(c), /box-sizing:border-box;.*background:red;border: 4px solid blue\}/);
});

test("bad cases are refused", () => {
  for (const bad of [
    "{}",
    `[{"name": "Bad Name", "background": "red"}]`,
    `[{"name": "a", "background": "red"}, {"name": "a", "background": "blue"}]`,
    `[{"name": "a", "background": "red</style><script>"}]`,
    `[{"name": "a", "background": "red", "w": 0}]`,
    `[{"name": "a", "background": "red", "h": 1.5}]`,
    `[{"name": "a"}]`,
    `[{"name": "a", "background": "red", "style": "} body { color: red"}]`,
    `[{"name": "a", "background": "red", "style": 3}]`,
  ]) {
    assert.throws(() => readCases(bad), bad);
  }
});
