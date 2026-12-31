import assert from "node:assert/strict";
import { test } from "node:test";

import { keysText, SECOND_KEY, shortcutReader, SHORTCUTS, shortcutsOn } from "../src/shortcuts.ts";

const press = (key: string, mods: Partial<{ shift: boolean; ctrl: boolean; alt: boolean; logo: boolean }> = {}) => ({
  key,
  mods: { shift: false, ctrl: false, alt: false, logo: false, ...mods },
});

test("they're off unless turned on", () => {
  assert.equal(shortcutsOn(undefined), false);
  assert.equal(shortcutsOn("yes"), false);
  assert.equal(shortcutsOn(true), true);
});

test("a key alone does what it does in Gmail, by the character typed", () => {
  const read = shortcutReader();
  assert.equal(read(press("e"), 0), "archive");
  assert.equal(read(press("#", { shift: true }), 1), "trash");
  assert.equal(read(press("u"), 2), "close");
  assert.equal(read(press("U", { shift: true }), 3), "unread");
  assert.equal(read(press("q"), 4), null);
  assert.equal(read(press("ArrowDown"), 5), null);
});

test("with Ctrl, Alt or Command it's another shortcut's", () => {
  const read = shortcutReader();
  for (const mod of ["ctrl", "alt", "logo"] as const) assert.equal(read(press("e", { [mod]: true }), 0), null, mod);
});

test("g then a letter goes to a mailbox, if it's soon enough", () => {
  const read = shortcutReader();
  assert.equal(read(press("g"), 0), null);
  assert.equal(read(press("s"), 300), "starred", "not the star");
  assert.equal(read(press("s"), 600), "star", "the g is used up");
  read(press("g"), 1000);
  assert.equal(read(press("s"), 1001 + SECOND_KEY), "star", "too late");
  read(press("g"), 5000);
  assert.equal(read(press("e"), 5100), "archive", "no such pair: the key alone");
  read(press("g"), 6000);
  read(press("g"), 6100);
  assert.equal(read(press("i"), 6200), "inbox");
});

test("no two shortcuts have the same keys, and none is the start of another", () => {
  const all = SHORTCUTS.map((s) => s.keys.join(" "));
  assert.equal(new Set(all).size, all.length);
  for (const s of SHORTCUTS.filter((s) => s.keys.length > 1)) assert.ok(!all.includes(s.keys[0]!));
  assert.deepEqual(SHORTCUTS.slice(-3).map(keysText), ["g then t", "g then a", "?"]);
  assert.equal(keysText({ keys: ["I"], command: "read", text: "" }), "Shift I");
});
