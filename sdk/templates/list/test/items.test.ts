import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { sortFrom, sorted, titleOf } from "../src/items.ts";

const doc = (title: unknown, created: number): Doc => ({ id: `d${created}`, type: "Item", created, updated: created, data: { title } });

test("a stored sort is checked", () => {
  assert.equal(sortFrom("title"), "title");
  assert.equal(sortFrom("bogus"), "newest");
  assert.equal(sortFrom(undefined), "newest");
});

test("empty titles get a stand-in", () => {
  assert.equal(titleOf(doc("  ", 1)), "(untitled)");
  assert.equal(titleOf(doc(7, 1)), "(untitled)");
  assert.equal(titleOf(doc("Milk", 1)), "Milk");
});

test("items sort newest first, or by title", () => {
  const docs = [doc("b", 1), doc("c", 3), doc("a", 2)];
  assert.deepEqual(sorted(docs, "newest").map(titleOf), ["c", "a", "b"]);
  assert.deepEqual(sorted(docs, "title").map(titleOf), ["a", "b", "c"]);
});
