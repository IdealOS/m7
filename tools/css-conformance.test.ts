import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { HEIGHT, WIDTH, formatted, measuringPage, page, readCases, resultOf } from "./css-conformance.ts";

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

test("a layout case's page measures itself once Ahem is in", () => {
  const page = measuringPage("<html><head><title>x</title></head><body><p id=a>Hi</p></body></html>", "file:///A.ttf");
  assert.match(page, /<head><style>@font-face\{font-family:Ahem;src:url\("file:\/\/\/A.ttf"\)\}/);
  assert.match(page, /<script>[\s\S]*ahem-result[\s\S]*<\/script><\/body>/);
  assert.match(measuringPage("<p id=a>Hi</p>", "f"), /^<style>[\s\S]*<p id=a>Hi<\/p><script>/);
});

test("the measurements come back from the dumped page", () => {
  const json = '{"width":600,"boxes":{"a":[8,8,10,20]},"texts":[{"text":"a &amp; b","rects":[]}]}';
  const dom = `<html><body><pre id="ahem-result">${json.replace(/&/g, "&amp;").replace(/"/g, "&quot;")}</pre></body></html>`;
  assert.deepEqual(resultOf(dom), JSON.parse(json));
  assert.throws(() => resultOf("<html></html>"));
  assert.equal(formatted({ r: [1, 2.5, 3, 4] }), '{\n "r": [1, 2.5, 3, 4]\n}\n');
});
