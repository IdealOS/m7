// Playing from the keyboard: the cursor, what the keys do, and that a key does
// what a click in the same place does.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { KeyEvent } from "@idealos/sdk";

import { clamp, type Direction, home, keyAction, move } from "../src/cursor.ts";
import type { State } from "../src/game.ts";
import { GAMES } from "../src/games.ts";
import { klondike } from "../src/games/klondike.ts";
import { layout } from "../src/layout.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";

// Klondike's piles: 0 stock, 1 waste, 2-5 foundations, 6-12 the tableau.
const places = klondike.places("draw1");
const run = (s: Session, ...actions: Action[]) => actions.reduce(reduce, s);
const arrow = (dir: Direction): Action => ({ type: "cursor", dir });

test("the first arrow shows the cursor on the tableau; the next ones move it between piles", () => {
  const s = start(klondike, 4);
  assert.equal(s.cursor, null);
  const shown = run(s, arrow("right"));
  assert.deepEqual(shown.cursor, { pile: 6, index: 0 }, "on the first tableau pile's top card");
  assert.deepEqual(run(shown, arrow("right")).cursor, { pile: 7, index: 1 });
  assert.deepEqual(run(shown, arrow("right"), arrow("up")).cursor, { pile: 1, index: 0 }, "up to the empty waste above");
  assert.deepEqual(run(shown, arrow("right"), arrow("up"), arrow("left")).cursor, { pile: 0, index: 23 }, "the stock's top card");
  assert.deepEqual(run(shown, arrow("left")).cursor, shown.cursor, "nothing further left: it stays");
});

test("up and down step through a fanned pile's face-up cards, then leave it", () => {
  const dealt = klondike.deal(4, "draw1");
  const allUp: State = { ...dealt, piles: dealt.piles.map((p, i) => (i === 12 ? { ...p, cards: p.cards.map((c) => ({ ...c, up: true })) } : p)) };
  let c = { pile: 12, index: 6 };
  for (let i = 5; i >= 0; i--) {
    c = move(allUp, places, c, "up");
    assert.deepEqual(c, { pile: 12, index: i });
  }
  assert.deepEqual(move(allUp, places, c, "up"), { pile: 5, index: 0 }, "past the top: the foundation above");
  assert.deepEqual(move(allUp, places, { pile: 12, index: 3 }, "down"), { pile: 12, index: 4 });
  assert.deepEqual(move(allUp, places, { pile: 12, index: 6 }, "down"), { pile: 12, index: 6 }, "nothing below");
  assert.deepEqual(move(dealt, places, { pile: 12, index: 6 }, "up"), { pile: 5, index: 0 }, "face-down cards are skipped");
});

test("every pile of every game can be reached with the arrows", () => {
  for (const rules of GAMES) {
    for (const variant of rules.variants.length ? rules.variants.map((v) => v.name) : [""]) {
      const state = rules.deal(7, variant);
      const where = rules.places(variant);
      const seen = new Set<number>();
      const todo = [home(state, null)];
      for (let c = todo.pop(); c; c = todo.pop()) {
        const key = c.pile * 100 + c.index;
        if (seen.has(key)) continue;
        seen.add(key);
        for (const dir of ["left", "right", "up", "down"] as const) todo.push(move(state, where, c, dir));
      }
      const piles = new Set([...seen].map((k) => Math.floor(k / 100)));
      assert.equal(piles.size, state.piles.length, `${rules.name} ${variant}`);
    }
  }
});

test("Space or Enter does what a click on the cursor's card does, and twice sends it on", () => {
  // A game where clicking a top card twice moves it somewhere.
  for (let seed = 1; seed < 50; seed++) {
    const s = run(start(klondike, seed), arrow("right"));
    for (let pile = 6; pile <= 12; pile++) {
      const index = pile - 6;
      const id = s.state.piles[pile].cards[index].card.id;
      const clicked = run(s, { type: "card", id }, { type: "card", id });
      if (clicked.state.moves === 0) continue;
      const pressed = run({ ...s, cursor: { pile, index } }, { type: "press" });
      assert.deepEqual(pressed.selected, { pile, index }, "the first press picks it up");
      const twice = run(pressed, { type: "press" });
      assert.deepEqual(twice.state, clicked.state);
      assert.deepEqual(twice.steps, clicked.steps);
      assert.equal(clicked.cursor, null, "a click hides the cursor");
      assert.deepEqual(twice.cursor, { pile, index: Math.max(0, index - 1) }, "the cursor stays on the pile");
      return;
    }
  }
  assert.fail("no game in 50 had a top card to send on");
});

test("pressing on an empty pile puts the picked-up cards there, as clicking it does", () => {
  const s = start(klondike, 4);
  const king = { pile: 12, index: 6 };
  const empty: State = { ...s.state, piles: s.state.piles.map((p, i) => (i === 6 ? { ...p, cards: [] } : p)) };
  const picked: Session = { ...s, state: empty, selected: king, cursor: { pile: 6, index: 0 } };
  const pressed = run(picked, { type: "press" });
  const clicked = run({ ...picked, cursor: null }, { type: "pile", pile: 6 });
  assert.deepEqual(pressed.state, clicked.state);
});

test("D deals from the stock wherever the cursor is, and Escape puts cards back", () => {
  const s = run(start(klondike, 4), arrow("right"));
  const dealt = run(s, { type: "deal" });
  assert.equal(dealt.state.piles[1].cards.length, 1);
  assert.deepEqual(dealt.cursor, s.cursor);
  const picked = run(s, { type: "press" });
  assert.ok(picked.selected);
  assert.equal(run(picked, { type: "deselect" }).selected, null);
});

test("the cursor stays on its pile as cards leave it, and a new game keeps it shown", () => {
  const s = klondike.deal(4, "draw1");
  const short: State = { ...s, piles: s.piles.map((p, i) => (i === 12 ? { ...p, cards: p.cards.slice(0, 3) } : p)) };
  assert.deepEqual(clamp(short, { pile: 12, index: 6 }), { pile: 12, index: 2 });
  assert.deepEqual(clamp(short, { pile: 12, index: 1 }), { pile: 12, index: 2 }, "card 1 is face down: the top card");
  const allUp: State = { ...short, piles: short.piles.map((p, i) => (i === 12 ? { ...p, cards: p.cards.map((c) => ({ ...c, up: true })) } : p)) };
  assert.deepEqual(clamp(allUp, { pile: 12, index: 1 }), { pile: 12, index: 1 }, "a face-up card keeps it");
  const shown = run(start(klondike, 4), arrow("down"));
  assert.ok(run(shown, { type: "new", seed: 5 }).cursor);
  assert.equal(run(start(klondike, 4), { type: "new", seed: 5 }).cursor, null);
});

test("keys map to actions; others, and Alt, do nothing", () => {
  const key = (k: string, mods: Partial<KeyEvent["mods"]> = {}): KeyEvent => ({
    key: k,
    mods: { shift: false, ctrl: false, alt: false, logo: false, ...mods },
  });
  assert.deepEqual(keyAction(key("ArrowUp")), { type: "cursor", dir: "up" });
  assert.deepEqual(keyAction(key(" ")), { type: "press" });
  assert.deepEqual(keyAction(key("Enter")), { type: "press" });
  assert.deepEqual(keyAction(key("Escape")), { type: "deselect" });
  assert.deepEqual(keyAction(key("d")), { type: "deal" });
  assert.deepEqual(keyAction(key("z", { logo: true })), { type: "undo" });
  assert.deepEqual(keyAction(key("Z", { logo: true, shift: true })), { type: "redo" });
  assert.deepEqual(keyAction(key("z", { ctrl: true })), { type: "undo" });
  assert.equal(keyAction(key("d", { alt: true })), null);
  assert.equal(keyAction(key("q")), null);
  assert.equal(keyAction(key("z")), null, "Z alone isn't undo");
});

test("an undo that turns the cursor's card back over puts the cursor on the pile's top card", () => {
  // Klondike pile 7 is a face-down card under a face-up one; move the top card away.
  for (let seed = 1; seed < 200; seed++) {
    const s = run(start(klondike, seed), arrow("right"), arrow("right"));
    const moved = run(s, { type: "press" }, { type: "press" });
    if (moved.state.piles[7].cards.length !== 1) continue;
    assert.deepEqual(moved.cursor, { pile: 7, index: 0 }, "on the card turned up");
    assert.deepEqual(run(moved, { type: "undo" }).cursor, { pile: 7, index: 1 }, "undone: on the top card again");
    return;
  }
  assert.fail("no game in 200 could move pile 7's top card");
});

test("an outline ends at the pile's last card, past face-down cards too", () => {
  const s = klondike.deal(4, "draw1");
  const t = layout(s, places, 7, { width: 860, height: 576 }, null, [], 3, { pile: 12, index: 5 });
  const last = t.cards.find((c) => c.card.id === s.piles[12].cards[6].card.id);
  assert.ok(last && t.cursor);
  assert.equal(t.cursor.y + t.cursor.h, last.y + t.h + 6);
});

test("the cursor's outline goes round its card and the ones on it, outside the selection's", () => {
  const s = klondike.deal(4, "draw1");
  const at = { pile: 12, index: 6 };
  const t = layout(s, places, 7, { width: 860, height: 576 }, at, [], 3, at);
  assert.ok(t.highlight && t.cursor);
  assert.equal(t.cursor.x, t.highlight.x - 3);
  assert.equal(t.cursor.w, t.highlight.w + 6);
  const empty = layout(s, places, 7, { width: 860, height: 576 }, null, [], 3, { pile: 1, index: 0 });
  const waste = empty.piles[1];
  assert.deepEqual(empty.cursor, { x: waste.x - 6, y: waste.y - 6, w: empty.w + 12, h: empty.h + 12 });
});
