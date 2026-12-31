import assert from "node:assert/strict";
import { test } from "node:test";
import { ASCENT, CAPITAL, captionsOf, FIRST, lookedAt, nudged, pageOf, placed, restored, saved, titleOf, viewOf, widthOf, withPicture, wrapped, type Meme } from "../src/meme.ts";
import { pictureOf } from "../../../sdk/src/picture.ts";

const HASH = "ab".repeat(32);
const cat = { blob: HASH, w: 1280, h: 960, turn: 0 };
const meme: Meme = withPicture(FIRST, cat);

test("the page is as large as the picture, up to a limit", () => {
  assert.deepEqual(pageOf(cat), { w: 1280, h: 960 });
  assert.deepEqual(pageOf({ ...cat, w: 3024, h: 4032 }), { w: 1536, h: 2048 });
  assert.deepEqual(pageOf({ ...cat, w: 9000, h: 1 }), { w: 2048, h: 1 });
});

test("a picture always covers its page", () => {
  assert.deepEqual(placed(meme, 100, 80), { x: 0, y: 0, w: 100, h: 80 });
  const corner = { ...meme, zoom: 3, x: 1, y: 0 };
  assert.deepEqual(placed(corner, 100, 80), { x: -200, y: 0, w: 300, h: 240 });
});

test("panning goes to a view and back", () => {
  const m = { ...meme, zoom: 2, x: 0.25, y: 1 };
  const v = viewOf(m, 400, 300);
  assert.deepEqual(v, { x: 50, y: 150, zoom: 2 });
  assert.deepEqual(lookedAt(meme, v, 400, 300), m);
  // The same part at another size of window.
  assert.deepEqual(lookedAt(meme, viewOf(m, 800, 600), 800, 600), m);
  const out = lookedAt(m, { x: 0, y: 0, zoom: 1 }, 400, 300);
  assert.deepEqual([out.zoom, out.x, out.y], [1, 0.5, 0.5]);
});

test("arrow keys stop at the edges, and do nothing with all of it showing", () => {
  assert.equal(nudged({ ...meme, zoom: 2, x: 0.5 }, 0.02, 0).x, 0.52);
  assert.equal(nudged({ ...meme, zoom: 1.01, x: 0.5 }, 0.02, 0).x, 1);
  assert.equal(nudged(meme, 0.02, 0), meme);
});

test("captions are in capitals, broken where they're typed so and where they don't fit", () => {
  assert.deepEqual(wrapped("one\n\n two  three", 100), ["ONE", "TWO THREE"]);
  assert.deepEqual(wrapped("one two three", widthOf("ONE TWO") + 0.01), ["ONE TWO", "THREE"]);
  assert.deepEqual(wrapped("incomprehensible cat", 1), ["INCOMPREHENSIBLE", "CAT"]);
  assert.deepEqual(wrapped("  \n ", 10), []);
  assert.equal(widthOf("É"), widthOf("E"));
});

test("the top caption goes down from the top and the bottom one ends at the bottom", () => {
  const { size, lines } = captionsOf({ ...meme, top: "a\nb", bottom: "c\nd" }, 1000, 800);
  assert.equal(size, 100);
  assert.deepEqual(lines.map((l) => l.text), ["A", "B", "C", "D"]);
  const [a, b, c, d] = lines.map((l) => l.y) as [number, number, number, number];
  assert.ok(a < b && b < c && c < d);
  assert.equal(Math.round(b - a), Math.round(d - c));
  // As far from the edges at the top as at the bottom.
  assert.equal(Math.round(a + (ASCENT - CAPITAL) * size), 32);
  assert.equal(Math.round(d + ASCENT * size), 768);
});

test("a word too long for the picture makes the captions smaller", () => {
  const word = "supercalifragilisticexpialidocious";
  const { size, lines } = captionsOf({ ...meme, top: word, bottom: "" }, 1000, 800);
  assert.ok(size < 100);
  assert.equal(lines.length, 1);
  assert.ok(widthOf(word.toUpperCase()) * size <= 881);
  assert.deepEqual(captionsOf({ ...meme, top: "", bottom: " " }, 1000, 800).lines, []);
});

test("a lolcat comes back from its document, whatever is in it", () => {
  const m = { ...meme, top: "oh hai", zoom: 2, x: 0, size: 1.2 };
  assert.deepEqual(restored(saved(m)), m);
  assert.deepEqual((saved(m).picture as { blob: unknown }).blob, { $blob: HASH });
  assert.deepEqual(restored(saved(FIRST)), FIRST);
  assert.deepEqual(restored({}), FIRST);
  const odd = restored({ zoom: 99, x: -4, size: "big", picture: { blob: HASH, w: 10, h: 10 } });
  assert.deepEqual([odd.zoom, odd.x, odd.size, odd.picture], [3, 0, 1, null]);
});

test("a photo is as Photos shows it: upright, turned, and from its copy if it has one", () => {
  const data = { blob: { $blob: HASH }, width: 400, height: 300 };
  assert.deepEqual(pictureOf(data), { blob: HASH, w: 400, h: 300, turn: 0 });
  assert.deepEqual(pictureOf({ ...data, orientation: 6 }), { blob: HASH, w: 300, h: 400, turn: 0 });
  assert.deepEqual(pictureOf({ ...data, turn: 1 }), { blob: HASH, w: 300, h: 400, turn: 1 });
  assert.deepEqual(pictureOf({ ...data, orientation: 6, turn: 3 }), { blob: HASH, w: 400, h: 300, turn: 3 });
  assert.equal(pictureOf({ ...data, display: { $blob: "cd".repeat(32) } })?.blob, "cd".repeat(32));
  assert.equal(pictureOf({ blob: { $blob: HASH } }), null);
});

test("it's called what it says", () => {
  assert.equal(titleOf({ ...meme, top: " i can\nhaz ", bottom: "nap?" }), "i can haz nap?");
  assert.equal(titleOf({ ...meme, top: "", bottom: "" }), "Lolcat");
});
