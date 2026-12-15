import assert from "node:assert/strict";
import { test } from "node:test";

import { applySplice } from "../src/sheet.ts";
import { PAUSE, PER_SECOND, writer } from "../src/writes.ts";

/** A document, its change sets numbered, and what can be undone. */
function store(text = "a") {
  const s = { text, sets: 0, undo: [] as number[][], failed: [] as string[] };
  const write = writer({
    text: async () => s.text,
    splice: async (_id, splice) => {
      s.text = applySplice(s.text, splice);
      return ++s.sets;
    },
    undoable: (sets) => s.undo.push(sets),
    failed: (e) => s.failed.push(e.message),
  });
  const set = (value: string, dragging = false, key = "k") =>
    write("doc", key, (now) => ({ at: 0, del: Array.from(now).length, insert: value }), dragging);
  return { s, write, set };
}
const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));

test("a drag changes the sheet a few times a second, ends where it was let go, and is undone as one", async () => {
  const { s, set } = store();
  const started = Date.now();
  let moves = 0;
  while (Date.now() - started < 400) {
    void set(`move ${++moves}`, true);
    await wait(2);
  }
  await set("the end", true);
  const most = ((Date.now() - started) / 1000) * PER_SECOND + 2;
  assert.ok(moves > most * 2, `${moves} moves`);
  assert.ok(s.sets <= most, `${s.sets} changes, at most ${most}`);
  assert.ok(s.sets > 2, "it's live");
  assert.equal(s.text, "the end");
  assert.deepEqual(s.undo, [], "not while it's going on");
  await wait(PAUSE + 50);
  assert.deepEqual(s.undo, [Array.from({ length: s.sets }, (_, i) => i + 1)]);
});

test("another change ends a drag first, so each is undone in order", async () => {
  const { s, set } = store();
  void set("one", true, "size");
  await set("two", false, "font");
  await set("three", true, "size");
  await set("four", true, "color");
  await wait(PAUSE + 50);
  assert.deepEqual(s.undo, [[1], [2], [3], [4]]);
});

test("a change that changes nothing isn't made, and one that fails doesn't stop the next", async () => {
  const { s, write, set } = store("same");
  await set("same");
  await write("doc", "k", () => null);
  assert.equal(s.sets, 0);
  await write("doc", "k", () => {
    throw new Error("no");
  });
  await set("next");
  assert.deepEqual([s.failed, s.text, s.undo], [["no"], "next", [[1]]]);
});
