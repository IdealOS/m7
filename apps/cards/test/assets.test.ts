// The card images in assets/ are what tools/draw-cards.ts draws, and there's one
// for every card a game deals.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

import { BACK_FILE, deck, faceFile } from "../src/cards.ts";
import { all, HEIGHT, WIDTH } from "../tools/draw-cards.ts";

const ASSETS = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");

test("the committed images are up to date: run npm run draw after changing the drawing", () => {
  const drawn = all();
  assert.deepEqual(readdirSync(ASSETS).sort(), drawn.map(([n]) => n).sort());
  for (const [name, png] of drawn) {
    assert.ok(Buffer.from(png).equals(readFileSync(join(ASSETS, name))), `${name} differs from what's drawn`);
  }
});

test("every card has a face, and they're all PNGs of one size", () => {
  const files = new Set(readdirSync(ASSETS));
  for (const c of deck()) assert.ok(files.has(faceFile(c)), faceFile(c));
  assert.ok(files.has(BACK_FILE));
  const png = readFileSync(join(ASSETS, "QH.png"));
  assert.equal(png.subarray(1, 4).toString(), "PNG");
  assert.equal(png.readUInt32BE(16), WIDTH);
  assert.equal(png.readUInt32BE(20), HEIGHT);
});
