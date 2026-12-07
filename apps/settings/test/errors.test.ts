// Save errors are kept by setting, so each shows beside its own control.

import assert from "node:assert/strict";
import { test } from "node:test";

import { withError } from "../src/errors.ts";

test("an error is kept under its key, apart from the others", () => {
  const one = withError({}, "a", "Permission denied");
  const two = withError(one, "b", "Disk full");
  assert.deepEqual(two, { a: "Permission denied", b: "Disk full" });
});

test("a save that works clears only its own error", () => {
  const errors = { a: "Permission denied", b: "Disk full" };
  assert.deepEqual(withError(errors, "a", ""), { b: "Disk full" });
});

test("nothing changes when there's nothing to change", () => {
  const errors = { a: "Permission denied" };
  assert.equal(withError(errors, "b", ""), errors);
  assert.equal(withError(errors, "a", "Permission denied"), errors);
});
