// The card images in assets/ are what tools/draw-cards.ts draws, and there's one
// for every card a game deals.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { inflateSync } from "node:zlib";

import { BACK_FILE, deck, faceFile } from "../src/cards.ts";
import { all, PIXELS } from "../tools/draw-cards.ts";

const ASSETS = join(dirname(fileURLToPath(import.meta.url)), "..", "assets");

// A PNG's header and its pixels, inflated. Compressed bytes aren't compared:
// zlib's output differs between machines (a Mac's Node and CI's Linux one give
// different bytes for the same pixels), and only the picture matters.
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
  for (const [name, png] of drawn) {
    assert.ok(pixels(png).equals(pixels(readFileSync(join(ASSETS, name)))), `${name} differs from what's drawn`);
  }
});

test("every card has a face, and they're all PNGs of one size", () => {
  const files = new Set(readdirSync(ASSETS));
  for (const c of deck()) assert.ok(files.has(faceFile(c)), faceFile(c));
  assert.ok(files.has(BACK_FILE));
  const png = readFileSync(join(ASSETS, "QH.png"));
  assert.equal(png.subarray(1, 4).toString(), "PNG");
  assert.equal(png.readUInt32BE(16), PIXELS.width);
  assert.equal(png.readUInt32BE(20), PIXELS.height);
});
