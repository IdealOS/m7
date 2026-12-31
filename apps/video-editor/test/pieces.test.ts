import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { captioned, look, readCaptions, said as saying } from "../src/captions.ts";
import { boxIn, type Cover, dragged, endingAt, heldAt, over, placed, readCovers, startingAt } from "../src/covers.ts";
import { edited, redo, start, undo } from "../src/history.ts";
import { clock, endHere, type Film, indexAt, length, last, nearest, parts, type Pieces, playsFrom, read, second, sped, split, startHere, step, toggled, untouched, whole, written } from "../src/pieces.ts";

const film: Film = { frameRate: 30, frames: 100, points: [0, 30, 60, 90], exact: false };
const any: Film = { ...film, exact: true };
const said = (pieces: Pieces) => pieces.map((p) => `${p.from}-${p.to}${p.kept ? "" : " out"}`).join(", ");

test("cut points are found from anywhere", () => {
  assert.deepEqual([0, 14, 16, 74, 94, 99].map((f) => nearest(film, f)), [0, 0, 30, 60, 90, 100]);
  assert.deepEqual([0, 30, 45, 90].map((f) => step(film, f, 1)), [30, 60, 60, 90]);
  assert.deepEqual([0, 30, 45, 99].map((f) => step(film, f, -1)), [0, 0, 30, 90]);
});

test("any frame is a cut point where the device can code video", () => {
  assert.deepEqual([-3, 14.4, 99, 140].map((f) => nearest(any, f)), [0, 14, 99, 100]);
  assert.deepEqual([0, 45, 99].map((f) => step(any, f, 1)), [1, 46, 99]);
  assert.deepEqual([0, 45].map((f) => step(any, f, -1)), [0, 44]);
  assert.deepEqual([last(film), last(any)], [90, 99]);
  const out = startHere(whole(100), 17);
  assert.deepEqual(read(JSON.parse(JSON.stringify(written(out))), any), out);
  assert.equal(read(written(out), film), null);
});

test("a second is gone over at a time", () => {
  assert.deepEqual([0, 45, 80, 99].map((f) => second(any, f, 1)), [30, 75, 99, 99]);
  assert.deepEqual([0, 20, 45].map((f) => second(any, f, -1)), [0, 0, 15]);
  assert.deepEqual([0, 30, 90].map((f) => second(film, f, 1)), [30, 60, 90]);
  assert.equal(second({ ...film, points: [0, 90] }, 0, 1), 90, "keyframes far apart");
});

test("a piece splits once in a place, and not at its ends", () => {
  const two = split(whole(100), 30);
  assert.equal(said(two), "0-30, 30-100");
  assert.equal(split(two, 30), two);
  assert.equal(split(two, 0), two);
  assert.equal(split(two, 100), two);
});

test("a middle is taken out and put back", () => {
  const three = split(split(whole(100), 30), 60);
  const out = toggled(three, indexAt(three, 45));
  assert.equal(said(out), "0-30, 30-60 out, 60-100");
  assert.deepEqual(parts(out), [{ from: 0, to: 30 }, { from: 60, to: 100 }]);
  assert.equal(length(out), 70);
  assert.ok(!untouched(out));
  // Splits alone change nothing that's saved.
  assert.deepEqual(parts(toggled(out, 1)), [{ from: 0, to: 100 }]);
  assert.ok(untouched(toggled(out, 1)));
});

test("the ends are trimmed, and trimmed again wider", () => {
  const trimmed = endHere(startHere(whole(100), 30), 90);
  assert.equal(said(trimmed), "0-30 out, 30-90, 90-100 out");
  assert.deepEqual(parts(startHere(trimmed, 60)), [{ from: 60, to: 90 }]);
  assert.equal(startHere(trimmed, 0), trimmed);
  assert.equal(endHere(trimmed, 100), trimmed);
  // Starting in what was taken out brings it back from there.
  const later = startHere(whole(100), 60);
  assert.deepEqual(parts(startHere(later, 30)), [{ from: 30, to: 100 }]);
  assert.deepEqual(parts(endHere(endHere(whole(100), 30), 60)), [{ from: 0, to: 60 }]);
});

test("playing goes over what's taken out", () => {
  const out = toggled(split(split(whole(100), 30), 60), 1);
  assert.deepEqual(playsFrom(out, 10), { from: 10, to: 30, speed: 1 });
  assert.deepEqual(playsFrom(out, 30), { from: 60, to: 100, speed: 1 });
  assert.deepEqual(playsFrom(out, 45), { from: 60, to: 100, speed: 1 });
  assert.equal(playsFrom(out, 100), null);
  assert.equal(playsFrom(toggled(whole(100), 0), 0), null);
});

test("an edit is kept in a document, for the same video only", () => {
  const out = toggled(split(whole(100), 30), 0);
  assert.deepEqual(read(JSON.parse(JSON.stringify(written(out))), film), out);
  assert.equal(read(written(out), { ...film, frames: 120 }), null);
  assert.equal(read(written(out), { ...film, points: [0, 25] }), null);
  for (const broken of [undefined, [], [null], [{ from: 0, to: 100 }], [{ from: 30, to: 100, kept: true }], "x"]) assert.equal(read(broken, film), null);
});

test("edits are undone and redone", () => {
  const all = whole(100);
  let h = edited(start({ pieces: all, covers: [], captions: [] }), { pieces: split(all, 30) });
  assert.equal(edited(h, h.now), h);
  h = undo(h);
  assert.equal(h.now.pieces, all);
  assert.equal(undo(h), h);
  assert.equal(said(redo(h).now.pieces), "0-30, 30-100");
  assert.equal(edited(h, { pieces: split(all, 60) }).future.length, 0);
});

test("a piece can be faster: it's a part of its own, shorter, and kept so", () => {
  const three = split(split(whole(100), 30), 60);
  const p = sped(three, 1, 4);
  assert.equal(sped(p, 1, 4), p);
  assert.deepEqual(parts(p), [{ from: 0, to: 30 }, { from: 30, to: 60, speed: 4 }, { from: 60, to: 100 }]);
  assert.equal(length(p), 30 + 8 + 40);
  assert.equal(untouched(p), false);
  assert.deepEqual(parts(split(p, 45)), parts(p), "split, it's as fast on both sides");
  assert.deepEqual(playsFrom(p, 40), { from: 40, to: 60, speed: 4 });
  assert.deepEqual(playsFrom(p, 60), { from: 60, to: 100, speed: 1 });
  assert.deepEqual(read(JSON.parse(JSON.stringify(written(p))), any), p);
  assert.equal(read(written(p), film), null, "not where it can't be");
  assert.equal(read([{ from: 0, to: 100, kept: true, speed: 3 }], any), null);
  assert.deepEqual(parts(sped(p, 1, 1)), [{ from: 0, to: 100 }]);
});

test("a cover is placed, timed, and kept in a document", () => {
  const c = placed(any, 20, "a");
  assert.deepEqual([c.from, c.to, c.kind], [20, 100, "fill"], "to the end, if that's sooner");
  const five: Cover = { ...c, to: 40 };
  assert.deepEqual([19, 20, 39, 40].map((f) => over([five], f).length), [0, 1, 1, 0]);
  assert.deepEqual(startingAt(five, 30, any), { from: 30, to: 40 });
  assert.deepEqual(startingAt(five, 50, any), { from: 50, to: 70 });
  assert.deepEqual(startingAt(five, 95, any), { from: 95, to: 100 });
  assert.deepEqual(endingAt(five, 59), { from: 20, to: 60 });
  assert.deepEqual(endingAt(five, 9), { from: 0, to: 10 });
  assert.deepEqual(readCovers(JSON.parse(JSON.stringify([five])), any), [five]);
  for (const broken of [null, {}, { ...five, to: 20 }, { ...five, to: 101 }, { ...five, x: 2 }, { ...five, w: 0 }, { ...five, kind: "x" }]) assert.deepEqual(readCovers([broken, five], any), [five]);
  assert.deepEqual(readCovers("x", any), []);
});

test("typing in a caption is one step to undo, and what's done between isn't in it", () => {
  const c = captioned(any, [], 0, "a");
  const text = (t: string) => ({ captions: [{ ...c, text: t }] });
  let h = edited(start({ pieces: whole(100), covers: [], captions: [c] }), text("H"), "words a");
  h = edited(edited(h, text("Hi"), "words a"), text("Hi!"), "words a");
  assert.equal(h.past.length, 1);
  assert.equal(undo(h).now.captions[0]?.text, "");
  h = edited(edited(h, { pieces: split(whole(100), 50) }), text("Hi"), "words a");
  assert.equal(h.past.length, 3);
  assert.equal(edited(undo(h), text("Ho"), "words a").past.length, 3, "nor after an undo");
});

test("a caption is placed, kept, and fits its video", () => {
  const c = { ...captioned(any, [], 20, "a"), text: "Press Save" };
  assert.deepEqual([c.from, c.to, c.at], [20, Math.min(100, 20 + 3 * any.frameRate), "bottom"]);
  assert.equal(captioned(any, [{ ...c, from: 30, to: 40 }], 20, "b").to, 30, "up to the next");
  assert.equal(captioned(any, [c], 30, "b").at, "top", "not over another");
  const [size, small] = [{ w: 1920, h: 1080 }, { w: 640, h: 360 }];
  const l = look(c, size);
  assert.deepEqual(l.lines, ["Press Save"]);
  assert.ok([l.x, l.y, l.w, l.h].every((n) => n % 2 === 0) && l.y > 900 && l.y + l.h < 1080);
  assert.ok(look({ ...c, at: "top" }, size).y < 100);
  for (const s of [size, small, { w: 1080, h: 1920 }]) {
    const long = look({ ...c, text: "word ".repeat(60) }, s);
    assert.ok(long.lines.length > 1 && long.x >= 0 && long.y >= 0 && long.x + long.w <= s.w && long.y + long.h <= s.h, JSON.stringify(long));
  }
  assert.deepEqual(readCaptions(JSON.parse(JSON.stringify([c])), any), [c]);
  assert.deepEqual(readCaptions([null, { ...c, to: 20 }, { ...c, text: 4 }, { ...c, at: "left" }, c], any), [c]);
  assert.equal(saying([c, { ...c, text: "  " }]).length, 1);
});

test("a cover is moved, and pulled at its edges, within the picture", () => {
  const size = { w: 200, h: 100 };
  const c: Cover = { id: "a", from: 0, to: 9, x: 0.25, y: 0.2, w: 0.5, h: 0.4, kind: "blur" };
  assert.equal(heldAt([c], 20, 5, size, 8), null);
  assert.equal(heldAt([c, { ...c, id: "b" }], 100, 40, size, 8)?.cover.id, "b", "the one on top");
  const pull = (from: [number, number], to: [number, number]) => boxIn(dragged(c, heldAt([c], ...from, size, 8)!.hold, from, to, size), size);
  assert.deepEqual(pull([100, 40], [110, 30]), { x: 60, y: 10, w: 100, h: 40 });
  assert.deepEqual(pull([100, 40], [500, 40]), { x: 100, y: 20, w: 100, h: 40 });
  assert.deepEqual(pull([150, 60], [170, 80]), { x: 50, y: 20, w: 120, h: 60 });
});

test("places are said to a tenth of a second", () => {
  assert.deepEqual([0, 5.34, 59.97, 3723].map(clock), ["0:00.0", "0:05.3", "1:00.0", "1:02:03.0"]);
});

test("a video opened from elsewhere plays in Videos, not here", () => {
  // Of the apps that open a type, session picks the first by id.
  const id = (app: string) => JSON.parse(readFileSync(new URL(`../../${app}/package.json`, import.meta.url), "utf8")).moxon.id as string;
  assert.ok(id("videos") < id("video-editor"));
});

test("the keys ask for the app's own actions, named after its id", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  const name = (JSON.parse(read("../package.json")) as { moxon: { id: string } }).moxon.id.split(".").at(-1);
  const declared = [...read("../src/editor.ts").matchAll(/\{ id: "([^"]+)"/g)].map((m) => m[1]);
  for (const id of Object.values(JSON.parse(read("../keymap.json")) as Record<string, string>)) {
    assert.ok(id.startsWith(`${name}.`), id);
    assert.ok(declared.includes(id), `${id} is declared`);
  }
});
