// The Display section's window shadows toggle: on unless turned off.

import assert from "node:assert/strict";
import { test } from "node:test";

import { CANDY_CANE_KEY, shadowsOn, WINDOW_SHADOWS_KEY } from "../src/display.ts";

test("window shadows are on until a setting says otherwise", () => {
  assert.equal(shadowsOn(undefined), true);
});

test("a setting turns them on or off as the compositor reads it", () => {
  assert.equal(shadowsOn({ data: { value: true } }), true);
  assert.equal(shadowsOn({ data: { value: false } }), false);
  // The compositor takes anything but `true` as off, so the toggle must too.
  assert.equal(shadowsOn({ data: { value: "yes" } }), false);
  assert.equal(shadowsOn({ data: {} }), false);
});

test("the key is the one the compositor follows", () => {
  assert.equal(WINDOW_SHADOWS_KEY, "display.window_shadows");
});

test("the candy-cane title bar key is the one the compositor follows", () => {
  assert.equal(CANDY_CANE_KEY, "appearance.candy_cane_title_bars");
});

test("Settings may write both keys (its manifest grants them)", async () => {
  const { readFile } = await import("node:fs/promises");
  const manifest = JSON.parse(await readFile(new URL("../package.json", import.meta.url), "utf8"));
  const grant = JSON.stringify(manifest);
  for (const key of [WINDOW_SHADOWS_KEY, CANDY_CANE_KEY]) {
    assert.ok(grant.includes(JSON.stringify(key)), `${key} isn't in package.json's Setting permission`);
  }
});
