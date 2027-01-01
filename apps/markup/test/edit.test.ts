import assert from "node:assert/strict";
import { test } from "node:test";
import { around, captionOf, cropped, edited, EMPTY, holdAt, LEAST_CROP, type Mark, opened, redo, restored, saved, smallOf, start, undo, upright, whole, samePicture, worked } from "../src/edit.ts";

const HASH = "ab".repeat(32);
const picture = { blob: HASH, w: 800, h: 600, turn: 0 };
const all = whole(picture);

test("a drag in an uncropped picture draws the part to keep, either way round", () => {
  const hold = holdAt(all, 400, 300, 12, picture);
  assert.deepEqual(hold, { kind: "new" });
  const want = { x: 100, y: 50, w: 300, h: 250 };
  assert.deepEqual(cropped(all, hold, [400, 300], [100.2, 49.8], picture), want);
  assert.deepEqual(cropped(all, hold, [100, 50], [400, 300], picture), want);
});

test("a crop's edges and corners are dragged, and the rest of it moves it", () => {
  const c = { x: 100, y: 100, w: 200, h: 100 };
  const right = holdAt(c, 302, 150, 12, picture);
  assert.deepEqual(right, { kind: "edges", right: true });
  assert.deepEqual(cropped(c, right, [302, 150], [352, 190], picture), { ...c, w: 250 });
  const corner = holdAt(c, 95, 104, 12, picture);
  assert.deepEqual(corner, { kind: "edges", left: true, top: true });
  assert.deepEqual(cropped(c, corner, [95, 104], [85, 114], picture), { x: 90, y: 110, w: 210, h: 90 });
  const middle = holdAt(c, 200, 150, 12, picture);
  assert.deepEqual(middle, { kind: "move" });
  assert.deepEqual(cropped(c, middle, [200, 150], [2000, -900], picture), { x: 600, y: 0, w: 200, h: 100 });
  assert.deepEqual(holdAt(c, 500, 500, 12, picture), { kind: "new" });
});

test("a crop stays in the picture and is never too small to take hold of", () => {
  const far = cropped(all, { kind: "new" }, [700, 500], [5000, 5000], picture);
  assert.deepEqual(far, { x: 700, y: 500, w: 100, h: 100 });
  const tiny = cropped(all, { kind: "new" }, [799, 599], [800, 600], picture);
  assert.deepEqual(tiny, { x: 800 - LEAST_CROP, y: 600 - LEAST_CROP, w: LEAST_CROP, h: LEAST_CROP });
  const past = cropped({ x: 100, y: 100, w: 50, h: 50 }, { kind: "edges", left: true }, [100, 120], [300, 120], picture);
  assert.deepEqual(past, { x: 150, y: 100, w: 150, h: 50 });
});

test("what hides the rest leaves a hole where the crop is", () => {
  const a = around({ x: 10, y: 20, w: 30, h: 40 }, picture, 100);
  assert.deepEqual([a.x, a.y, a.w, a.h], [-100, -100, 1000, 800]);
  assert.equal(a.d, "M0 0H1000V800H0ZM110 120V160H140V120Z");
});

test("nothing can be read from the copy that's blurred with", () => {
  assert.deepEqual(smallOf(picture), { w: 57, h: 43 });
  // A picture twice as fine has letters twice as large.
  assert.deepEqual(smallOf({ ...picture, w: 2800, h: 2100 }), { w: 100, h: 75 });
  assert.deepEqual(smallOf({ ...picture, w: 5, h: 5 }), { w: 1, h: 1 });
});

test("opening another picture can be undone, marks and all", () => {
  const mark: Mark = { id: "a", kind: "rect", x: 1, y: 2, w: 3, h: 4, blur: true };
  const first = { ...opened(picture, "One"), marks: [mark] };
  let h = edited(start(first), opened({ ...picture, blob: "cd".repeat(32) }, "Two"));
  h = undo(h);
  assert.equal(h.now, first);
  assert.equal(redo(h).now.name, "Two");
});

test("words typed are one step", () => {
  const at = (name: string) => ({ ...EMPTY, name });
  let h = edited(start(EMPTY), at("a"), "words", 100);
  h = edited(h, at("ab"), "words", 400);
  assert.equal(h.past.length, 1);
  assert.equal(edited(h, at("abc"), "words", 5000).past.length, 2);
  assert.equal(edited(h, h.now).past.length, 1);
});

test("an edit comes back from its document as it was", () => {
  const marks: Mark[] = [
    { id: "a", kind: "rect", x: 1, y: 2, w: 3, h: 4, blur: true },
    { id: "b", kind: "text", x: 5, y: 6, w: 70, h: 30, text: "Here", textSize: 24, textColor: "#e03131" },
  ];
  const e = { ...opened(picture, "Desk"), crop: { x: 10, y: 20, w: 300, h: 200 }, marks };
  assert.deepEqual(restored(JSON.parse(JSON.stringify(saved(e)))), e);
});

test("a document that isn't right opens as far as it can", () => {
  assert.deepEqual(restored({}), EMPTY);
  assert.deepEqual(restored(saved(EMPTY)), EMPTY);
  const odd = restored({ picture: { blob: { $blob: HASH }, w: 800, h: 600, turn: 5 }, crop: { x: 790, y: -5, w: 900, h: "no" }, marks: [null, { kind: "?" }, 3] });
  assert.deepEqual(odd, { picture: { ...picture, turn: 1 }, name: "", crop: { x: 790, y: 0, w: 10, h: 600 }, marks: [] });
});

test("a saved picture is named after the one it came from, once", () => {
  assert.equal(captionOf(opened(picture, "Desk")), "Desk (marked up)");
  assert.equal(captionOf(opened(picture, "Desk (marked up)")), "Desk (marked up)");
  assert.equal(captionOf(opened(picture)), "");
});

test("a blur isn't turned", () => {
  const blur: Mark = { id: "a", kind: "rect", x: 1, y: 2, w: 3, h: 4, rotate: 30, blur: true };
  assert.equal(upright(blur).rotate, 0);
  const { blur: _, ...rect } = blur;
  assert.equal(upright(rect).rotate, 30);
});

test("a picture counts as worked on once it's marked or cropped", () => {
  const p = { blob: "b3:aa", w: 100, h: 50, turn: 0 };
  const e = opened(p);
  assert.equal(worked(e), false);
  assert.equal(worked({ ...e, crop: { x: 0, y: 0, w: 99, h: 50 } }), true);
  assert.equal(worked({ ...e, marks: [{ id: "m", kind: "rect", x: 0, y: 0, w: 5, h: 5 }] }), true);
  assert.equal(samePicture(p, { ...p }), true);
  assert.equal(samePicture(p, { ...p, turn: 1 }), false);
  assert.equal(samePicture(null, null), false);
});
