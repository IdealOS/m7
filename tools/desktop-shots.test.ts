import assert from "node:assert/strict";
import { test } from "node:test";

import { appsIn, chosen, parse } from "./desktop-shots.ts";

test("every scene, unless some are named", () => {
  const all = ["shader-lab-wave", "candy-cane-snow"];
  assert.deepEqual(chosen(all, []), ["candy-cane-snow", "shader-lab-wave"]);
  assert.deepEqual(chosen(all, ["shader-lab-wave"]), ["shader-lab-wave"]);
  assert.throws(() => chosen(all, ["beach"]), /no scene named beach/);
});

test("options, with 2x pictures in target/desktop-shots by default", () => {
  assert.deepEqual(parse([]), { out: "target/desktop-shots", scale: "2", scenes: [] });
  assert.deepEqual(parse(["--scale", "1", "--out", "x", "a"]), { out: "x", scale: "1", scenes: ["a"] });
  assert.throws(() => parse(["--scale"]), /needs a value/);
  assert.throws(() => parse(["--fast"]), /unknown option/);
});

test("the apps a scene shows, each once", () => {
  assert.deepEqual(appsIn({ windows: [{ app: "music" }, { app: "notes" }, { app: "music" }] }), ["music", "notes"]);
  assert.deepEqual(appsIn({}), []);
});
