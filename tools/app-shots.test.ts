import assert from "node:assert/strict";
import { test } from "node:test";

import { chosen, parse } from "./app-shots.ts";

test("every app but the web browser and Videos, unless named", () => {
  const all = ["web", "music", "videos", "gallery", "editor"];
  assert.deepEqual(chosen(all, []), ["editor", "gallery", "music"]);
  assert.deepEqual(chosen(all, ["web"]), ["web"], "named, it's captured");
  assert.throws(() => chosen(all, ["mail"]), /no app named mail/);
});

test("options, with 2x light pictures in target/app-shots by default", () => {
  assert.deepEqual(parse([]), { out: "target/app-shots", scale: "2", theme: "light", apps: [] });
  assert.deepEqual(parse(["--theme", "dark", "--scale", "1", "--out", "x", "music"]), { out: "x", scale: "1", theme: "dark", apps: ["music"] });
  assert.throws(() => parse(["--theme", "blue"]), /light or dark/);
  assert.throws(() => parse(["--scale"]), /needs a value/);
  assert.throws(() => parse(["--fast"]), /unknown option/);
});
