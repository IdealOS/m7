import assert from "node:assert/strict";
import { test } from "node:test";

import type { InspectNode } from "@idealos/sdk";
import { lineRange, noSourceReason, sourceKey, sourceTitle } from "../src/source.ts";

const style = { color: "#000000ff", font_family: ["Inter"], font_size: 14, font_weight: 400 };
const node = (props: Record<string, unknown>, system = false): InspectNode =>
  ({ id: 4, type: "label", props, style, system }) as InspectNode;

test("a node's source is asked for by where it was made", () => {
  assert.deepEqual(sourceKey(3, node({ debug_src: "40:12" })), { window: 3, node: 4, src: "40:12" });
  assert.equal(sourceKey(undefined, node({ debug_src: "40:12" })), undefined);
  assert.equal(sourceKey(3, node({})), undefined);
  assert.equal(sourceKey(3, node({ debug_src: "40:12" }, true)), undefined);
  assert.equal(sourceKey(3, undefined), undefined);
});

test("why there's no source to show", () => {
  assert.match(noSourceReason(false, node({ debug_src: "1:1" })), /devd/);
  assert.match(noSourceReason(true, undefined), /Choose a node/);
  assert.match(noSourceReason(true, node({ debug_src: "1:1" }, true)), /compositor drew/);
  assert.match(noSourceReason(true, node({})), /wasn't built/);
  assert.equal(noSourceReason(true, node({ debug_src: "1:1" })), "");
});

test("the title says the file and line, and whether it's stale", () => {
  const s = { app: "apps/notes", file: "src/main.ts", line: 7, col: 3, text: "", stale: false };
  assert.equal(sourceTitle(s), "apps/notes/src/main.ts:7");
  assert.match(sourceTitle({ ...s, stale: true }), /line may be off/);
});

test("a line's place in the text, in characters", () => {
  const text = "one\ntwo 😀\nthree";
  assert.deepEqual(lineRange(text, 1), [0, 3]);
  assert.deepEqual(lineRange(text, 2), [4, 9], "the emoji is one character");
  assert.deepEqual(lineRange(text, 3), [10, 15]);
  assert.deepEqual(lineRange(text, 9), [15, 15]);
});
