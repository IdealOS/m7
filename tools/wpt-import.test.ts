import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { asHtml, unsupported, withIds } from "./wpt-import.ts";

const page = (style: string, body = "<div>x</div>") =>
  `<!DOCTYPE html><html><head><style>${style}</style></head><body>${body}</body></html>`;

test("a test using only supported CSS is taken", () => {
  assert.equal(unsupported(page("div { margin: 1em; border: 2px solid; display: table-cell }")), null);
  assert.equal(unsupported(page("body > div p, #a .b { width: 50% }")), null);
  assert.equal(unsupported(page("", `<p style="padding-left: 3px; line-height: 2">x</p>`)), null);
});

test("a test using what simplehtml doesn't is left out, with why", () => {
  assert.equal(unsupported(page("div { float: left }")), "float");
  assert.equal(unsupported(page("div { display: flex }")), "display: flex");
  assert.equal(unsupported(page("div:before { content: 'x' }")), "selector div:before");
  assert.equal(unsupported(page("@media print { div { color: red } }")), "an @-rule");
  assert.equal(unsupported(page("div { width: calc(1px + 2px) }")), "width: calc(1px + 2px)");
  assert.equal(unsupported(page("", "<script>x()</script>")), "<script>");
  assert.equal(unsupported(page("", `<span style="position: absolute">x</span>`)), "position");
});

test("an XHTML test's CDATA wrapper comes off its style sheet, and nothing else", () => {
  const html = `<style><![CDATA[\n div { color: red }\n]]></style><p>a ]]> b</p>`;
  assert.equal(asHtml(html), `<style>\n div { color: red }\n</style><p>a ]]> b</p>`);
  assert.equal(unsupported(asHtml(html)), null);
});

test("each element in the body without an id gets one, and only those", () => {
  const html = `<head><meta charset="utf-8"/></head><body><div id="keep"><span class="a">x</span><br/><img/></div></body>`;
  assert.equal(
    withIds(html),
    `<head><meta charset="utf-8"/></head><body id="wpt-1"><div id="keep"><span id="wpt-2" class="a">x</span><br/><img id="wpt-3"/></div></body>`,
  );
});

test("every imported area has its expectations and a score", () => {
  const dir = new URL("../crates/simplehtml/tests/wpt/", import.meta.url);
  const areas = readdirSync(dir, { withFileTypes: true }).filter((e) => e.isDirectory());
  assert.ok(areas.length >= 6);
  for (const a of areas) {
    const files = readdirSync(new URL(`${a.name}/`, dir));
    assert.ok(files.includes("expectations.txt"), a.name);
    const pages = files.filter((f) => f.endsWith(".html"));
    for (const p of pages) assert.ok(files.includes(p.replace(/\.html$/, ".json")), `${a.name}/${p}`);
  }
});
