import assert from "node:assert/strict";
import { test } from "node:test";

import { wentBackLine } from "../src/restore-points.ts";

test("what going back did, in words", () => {
  const line = (changed: number, brought_back: number) => wentBackLine({ taken: 0, changed, brought_back }, "9:00");
  assert.equal(line(0, 0), "Nothing has changed since 9:00.");
  assert.equal(line(1, 0), "Went back to 9:00: 1 document put back as it was.");
  assert.equal(line(3, 1), "Went back to 9:00: 3 documents put back as they were, 1 deleted document brought back.");
});
