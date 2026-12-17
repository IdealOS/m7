import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { parse, sceneNames } from "./demo-videos.ts";
import { appsIn } from "./desktop-shots.ts";

const TOOLS = dirname(fileURLToPath(import.meta.url));

test("options, with videos in target/demos by default", () => {
  assert.deepEqual(parse([]), { out: "target/demos", scenes: [] });
  assert.deepEqual(parse(["--out", "x", "mail"]), { out: "x", scenes: ["mail"] });
  assert.throws(() => parse(["--out"]), /needs a value/);
  assert.throws(() => parse(["--fast"]), /unknown option/);
});

test("every demo shows apps there are, and films something", () => {
  assert.ok(sceneNames().length > 0);
  for (const name of sceneNames()) {
    const scene = JSON.parse(readFileSync(join(TOOLS, "demos", `${name}.json`), "utf8"));
    assert.ok(appsIn(scene).length > 0, name);
    for (const app of appsIn(scene)) assert.ok(existsSync(join(TOOLS, "..", "apps", app, "package.json")), `${name}: ${app}`);
    assert.ok(Array.isArray(scene.film) && scene.film.length > 0, name);
  }
});
