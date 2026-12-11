// The About section's lines.

import assert from "node:assert/strict";
import { test } from "node:test";

import { builtFrom, displayLine, sortPrograms, stampLine } from "../src/about.ts";
import { dateTimeText } from "../../../sdk/src/date.ts";

const stamp = { version: "0.1.0", branch: "main", commit: "1063a22ef8", committed: Date.UTC(2026, 11, 8, 20, 30) };

test("what a program was built from", () => {
  assert.equal(builtFrom(stamp), "main @ 1063a22ef8");
  assert.equal(builtFrom({ ...stamp, branch: "" }), "1063a22ef8");
  assert.equal(builtFrom({ ...stamp, commit: "" }), "main");
  assert.equal(builtFrom(null), "build not known");
  assert.equal(builtFrom({ ...stamp, branch: "", commit: "" }), "build not known");
});

test("the system's build in a line", () => {
  assert.equal(stampLine(stamp), `Built from main @ 1063a22ef8, committed ${dateTimeText(stamp.committed)}`);
  assert.equal(stampLine({ ...stamp, committed: 0 }), "Built from main @ 1063a22ef8");
  assert.equal(stampLine({ ...stamp, branch: "", commit: "" }), "");
});

test("a display in a line", () => {
  assert.equal(displayLine({ connector: "HDMI-A-1", name: "DELL U2720Q", mode: "3840x2160" }), "HDMI-A-1: DELL U2720Q, 3840x2160");
  assert.equal(displayLine({ connector: "HDMI-A-2" }), "HDMI-A-2: connected");
});

test("the programs sorted as the table is", () => {
  const list = [
    { name: "busd", bytes: 300, modified: 2, deployed: false },
    { name: "audiod", bytes: 100, modified: 3, deployed: false },
    { name: "compositor", bytes: 200, modified: 1, deployed: false },
  ];
  const names = (s?: { key: string; dir: "asc" | "desc" }) => sortPrograms(list, s).map((b) => b.name);
  assert.deepEqual(names(), ["busd", "audiod", "compositor"], "unsorted: as they come");
  assert.deepEqual(names({ key: "name", dir: "asc" }), ["audiod", "busd", "compositor"]);
  assert.deepEqual(names({ key: "size", dir: "desc" }), ["busd", "compositor", "audiod"]);
  assert.deepEqual(names({ key: "built", dir: "asc" }), ["compositor", "busd", "audiod"]);
});
