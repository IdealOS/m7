import assert from "node:assert/strict";
import { test } from "node:test";

import { wentBackLine } from "../src/restore-points.ts";

test("what going back did, in words", () => {
  const line = (changed: number, brought_back: number, deleted = 0) => wentBackLine({ taken: 0, changed, brought_back, deleted }, "9:00");
  assert.equal(line(0, 0), "Nothing has changed since 9:00.");
  assert.equal(line(1, 0), "Went back to 9:00: 1 document put back as it was.");
  assert.equal(line(3, 1), "Went back to 9:00: 3 documents put back as they were, 1 document brought back.");
  assert.equal(line(0, 5, 2), "Went back to 9:00: 5 documents brought back, 2 documents replaced.");
});
