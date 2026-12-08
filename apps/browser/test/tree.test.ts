import assert from "node:assert/strict";
import { test } from "node:test";

import { flattenTree } from "../../../sdk/src/tree.ts";
import { cellText, documentTree, initiallyOpen, MAX_ITEMS, summary, typeText, valueText, type Field } from "../src/tree.ts";

const doc = {
  title: "Trip",
  meta: { tags: ["a", "b"], size: 3 },
  owner: { $link: "c1" },
  cover: { $blob: "f".repeat(64) },
};
const none = () => false;

/** The rows shown for `data` with `open` open, as the tree table has them. */
function rows(data: Record<string, unknown>, open: Iterable<string>, isPicture: (f: string) => boolean = none) {
  const keys = new Set(open);
  return flattenTree(documentTree(() => data, isPicture), (k) => keys.has(k)).map((r) => {
    assert.equal(r.kind, "item");
    return r as { depth: number; open: boolean; item: Field };
  });
}
const brief = (rs: ReturnType<typeof rows>) => rs.map((r) => `${"  ".repeat(r.depth)}${r.item.key}:${r.item.kind}${r.open ? "+" : ""}`);

test("each field's object or array is open to begin with, one level down", () => {
  const rs = rows(doc, initiallyOpen(doc));
  assert.deepEqual(brief(rs), ["title:value", "meta:object+", "  tags:array", "  size:value", "owner:value", "cover:value"]);
  assert.equal(summary(rs[2]!.item), "[2]");
  assert.equal(summary(rs[1]!.item), "{2}");
});

test("opening a row shows what's inside, and its contents keep their paths", () => {
  const open = [...initiallyOpen(doc), JSON.stringify(["meta", "tags"])];
  assert.deepEqual(brief(rows(doc, open)).slice(1, 6), ["meta:object+", "  tags:array+", "    0:value", "    1:value", "  size:value"]);
  assert.deepEqual(brief(rows(doc, [JSON.stringify(["meta", "tags"])])), ["title:value", "meta:object", "owner:value", "cover:value"], "closed, its contents go");
});

test("rows have stable, distinct paths, even for keys with dots and slashes", () => {
  const data = { "a.b": { "c/d": 1 }, a: { b: { "c/d": 2 } } };
  const open = [JSON.stringify(["a.b"]), JSON.stringify(["a"]), JSON.stringify(["a", "b"])];
  const paths = rows(data, open).map((r) => r.item.path);
  assert.equal(paths.length, 5);
  assert.equal(new Set(paths).size, paths.length);
});

test("empty objects and arrays don't open", () => {
  const data = { none: [], nothing: {} };
  assert.deepEqual(brief(rows(data, initiallyOpen(data))), ["none:array", "nothing:object"]);
});

test("a picture field is one row, and a long array shows the first items and a count", () => {
  const rs = rows(doc, [], (f) => f === "cover");
  assert.deepEqual(brief(rs).at(-1), "cover:pictures");
  assert.equal(cellText(rs.at(-1)!.item, 3), "3 pictures (below)");
  const long = { items: Array.from({ length: MAX_ITEMS + 7 }, (_, i) => i) };
  const ls = rows(long, initiallyOpen(long));
  assert.equal(ls.length, 1 + MAX_ITEMS + 1);
  assert.deepEqual(ls.at(-1)!.item, { path: JSON.stringify(["items", "…"]), key: "", kind: "more", value: null, size: 7 });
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

test("the Type column names a value's JSON type, or a link or blob", () => {
  const types = rows(doc, initiallyOpen(doc)).map((r) => typeText(r.item));
  assert.deepEqual(types, ["string", "object", "array", "number", "link", "blob"]);
});
