// The images in assets/ are what tools/draw-creatures.ts draws, and there's one
// for every creature.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { inflateSync } from "node:zlib";

import { CREATURES, creatureFile, TEA_FILE } from "../src/garden.ts";
import { all } from "../tools/draw-creatures.ts";

const ASSETS = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");

// A PNG's header and its pixels, inflated: compressed bytes differ between
// machines for the same picture.
function pixels(png: Uint8Array): Buffer {
  const b = Buffer.from(png);
  const header: Buffer[] = [];
  const data: Buffer[] = [];
  for (let at = 8; at < b.length; ) {
    const length = b.readUInt32BE(at);
    const type = b.toString("latin1", at + 4, at + 8);
    const body = b.subarray(at + 8, at + 8 + length);
    if (type === "IHDR") header.push(body);
    if (type === "IDAT") data.push(body);
    at += 12 + length;
  }
  return Buffer.concat([...header, inflateSync(Buffer.concat(data))]);
}

test("the committed images are up to date: run npm run draw after changing the drawing", () => {
  const drawn = all();
  assert.deepEqual(readdirSync(ASSETS).sort(), drawn.map(([n]) => n).sort());
  for (const [name, png] of drawn) assert.ok(pixels(png).equals(pixels(readFileSync(join(ASSETS, name)))), `${name} differs from what's drawn`);
});

test("every creature has a picture, and so has tea", () => {
  const files = new Set(readdirSync(ASSETS));
  for (const f of [...CREATURES.map((_, i) => creatureFile(i + 1)), TEA_FILE]) assert.ok(files.has(f), f);
});
