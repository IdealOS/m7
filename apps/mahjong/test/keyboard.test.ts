// Playing from the keyboard: the keys, and a cursor that stays on free tiles.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { KeyEvent } from "@idealos/sdk";

import { isFree } from "../src/board.ts";
import { keyAction } from "../src/cursor.ts";
import { LAYOUTS } from "../src/layouts.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";

const key = (k: string, mods: Partial<KeyEvent["mods"]> = {}): KeyEvent =>
  ({ key: k, mods: { shift: false, ctrl: false, alt: false, logo: false, ...mods } }) as KeyEvent;
const run = (s: Session, ...actions: Action[]) => actions.reduce(reduce, s);

test("the keys", () => {
  assert.deepEqual(keyAction(key("ArrowLeft")), { type: "cursor", dir: "left" });
  assert.deepEqual(keyAction(key(" ")), { type: "press" });
  assert.deepEqual(keyAction(key("Enter")), { type: "press" });
  assert.deepEqual(keyAction(key("Escape")), { type: "deselect" });
  assert.deepEqual(keyAction(key("h")), { type: "hint" });
  assert.deepEqual(keyAction(key("s")), { type: "shuffle" });
  assert.deepEqual(keyAction(key("z", { logo: true })), { type: "undo" });
  assert.deepEqual(keyAction(key("z", { logo: true, shift: true })), { type: "redo" });
  assert.equal(keyAction(key("q")), null);
});

test("the arrows move the cursor between free tiles, and Space picks and matches", () => {
  const layout = LAYOUTS[0];
  let s = run(start(layout, 9), { type: "cursor", dir: "right" });
  assert.notEqual(s.cursor, null, "the first arrow shows it");
  const seen = new Set<number>();
  for (const dir of ["right", "right", "down", "left", "up", "right"] as const) {
    s = run(s, { type: "cursor", dir });
    assert.ok(isFree(layout, s.board, s.cursor!), "always on a free tile");
    seen.add(s.cursor!);
  }
  assert.ok(seen.size > 1, "it moved");
  const at = s.cursor!;
  s = run(s, { type: "press" });
  assert.equal(s.selected, at);
  // A click hides the cursor.
  assert.equal(run(s, { type: "tile", spot: at }).cursor, null);
});
