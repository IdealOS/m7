// Where an opened document goes, and the windows kept between runs.

import assert from "node:assert/strict";
import { test } from "node:test";

import { parseSaved, routeOpen } from "../src/windows.ts";

test("a document goes to the window showing it, a free one, or a new one", () => {
  const windows = [
    { key: 1, doc: "a", claimable: false },
    { key: 2, doc: "b", claimable: false },
  ];
  assert.deepEqual(routeOpen(windows, "b"), { to: "raise", key: 2 });
  assert.deepEqual(routeOpen(windows, "c"), { to: "new" });
  assert.deepEqual(routeOpen([...windows, { key: 3, doc: null, claimable: true }], "c"), { to: "show", key: 3 });
  // A window that shows it wins over a free one.
  assert.deepEqual(routeOpen([{ key: 3, doc: null, claimable: true }, ...windows], "a"), { to: "raise", key: 1 });
  assert.deepEqual(routeOpen([], "a"), { to: "new" });
});

test("the kept windows are checked as they're read", () => {
  assert.deepEqual(parseSaved([{ doc: "a" }, { doc: null }, { doc: "b" }]), [{ doc: "a" }, { doc: null }, { doc: "b" }]);
  assert.deepEqual(parseSaved([{ doc: "a" }, { doc: "a" }, { doc: 3 }, "x", null, { doc: "" }]), [{ doc: "a" }], "repeats and junk left out");
  assert.deepEqual(parseSaved(undefined), []);
  assert.deepEqual(parseSaved({ doc: "a" }), []);
  assert.equal(parseSaved(Array.from({ length: 50 }, (_, i) => ({ doc: `d${i}` }))).length, 20, "at most twenty");
});
