import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { edited, redo, start, undo } from "../src/history.ts";
import { clock, endHere, type Film, indexAt, length, last, nearest, parts, type Pieces, playsFrom, read, second, split, startHere, step, toggled, untouched, whole, written } from "../src/pieces.ts";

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
  assert.deepEqual(playsFrom(out, 10), { from: 10, to: 30 });
  assert.deepEqual(playsFrom(out, 30), { from: 60, to: 100 });
  assert.deepEqual(playsFrom(out, 45), { from: 60, to: 100 });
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
  let h = edited(start(all), split(all, 30));
  assert.equal(edited(h, h.now), h);
  h = undo(h);
  assert.equal(h.now, all);
  assert.equal(undo(h), h);
  assert.equal(said(redo(h).now), "0-30, 30-100");
  assert.equal(edited(h, split(all, 60)).future.length, 0);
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
