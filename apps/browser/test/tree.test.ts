import assert from "node:assert/strict";
import { test } from "node:test";

import { initiallyOpen, MAX_ITEMS, summary, toggled, treeRows, valueText } from "../src/tree.ts";

const doc = {
  title: "Trip",
  meta: { tags: ["a", "b"], size: 3 },
  owner: { $link: "c1" },
  cover: { $blob: "f".repeat(64) },
};
const none = () => false;
const brief = (rows: ReturnType<typeof treeRows>) => rows.map((r) => `${"  ".repeat(r.depth)}${r.key}:${r.kind}${r.open ? "+" : ""}`);

test("each field's object or array is open to begin with, one level down", () => {
  const rows = treeRows(doc, initiallyOpen(doc), none);
  assert.deepEqual(brief(rows), ["title:value", "meta:object+", "  tags:array", "  size:value", "owner:value", "cover:value"]);
  assert.equal(summary(rows[2]), "[2]");
  assert.equal(summary(rows[1]), "{2}");
});

test("opening and closing shows and hides what's inside", () => {
  let open = toggled(initiallyOpen(doc), JSON.stringify(["meta", "tags"]));
  assert.deepEqual(brief(treeRows(doc, open, none)).slice(1, 6), ["meta:object+", "  tags:array+", "    0:value", "    1:value", "  size:value"]);
  open = toggled(open, JSON.stringify(["meta"]));
  assert.deepEqual(brief(treeRows(doc, open, none)), ["title:value", "meta:object", "owner:value", "cover:value"], "closed, its contents go");
  assert.ok(open.has(JSON.stringify(["meta", "tags"])), "and stay open inside for when it opens again");
});

test("rows have stable, distinct paths, even for keys with dots and slashes", () => {
  const data = { "a.b": { "c/d": 1 }, a: { b: { "c/d": 2 } } };
  const open = new Set([JSON.stringify(["a.b"]), JSON.stringify(["a"]), JSON.stringify(["a", "b"])]);
  const paths = treeRows(data, open, none).map((r) => r.path);
  assert.equal(new Set(paths).size, paths.length);
});

test("a picture field is one row, and a long array shows the first items and a count", () => {
  assert.deepEqual(brief(treeRows(doc, new Set(), (f) => f === "cover")).at(-1), "cover:pictures");
  const long = { items: Array.from({ length: MAX_ITEMS + 7 }, (_, i) => i) };
  const rows = treeRows(long, initiallyOpen(long), none);
  assert.equal(rows.length, 1 + MAX_ITEMS + 1);
  assert.deepEqual(rows.at(-1), { path: JSON.stringify(["items", "…"]), depth: 1, key: "", kind: "more", value: null, open: false, size: 7 });
});

test("values read as text, links and blobs briefly", () => {
  assert.equal(valueText("hi"), "hi");
  assert.equal(valueText("x".repeat(400)).length, 301);
  assert.equal(valueText(42), "42");
  assert.equal(valueText(null), "null");
  assert.equal(valueText(false), "false");
  assert.equal(valueText({ $link: "c1" }), "→ c1");
  assert.equal(valueText({ $blob: "f".repeat(64) }), "blob ffffffffffff…");
  assert.equal(valueText([]), "[]", "an empty array reads as one");
});
