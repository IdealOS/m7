// The cards that light up under the pointer: the ones a click would act on.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { State } from "../src/game.ts";
import { freecell } from "../src/games/freecell.ts";
import { klondike } from "../src/games/klondike.ts";
import { boxOf, lit } from "../src/hover.ts";
import { layout } from "../src/layout.ts";
import { reduce, type Session, start } from "../src/session.ts";

const STOCK = 0;
/** The pointer on card `index` of pile `pile`. */
const on = (s: Session, pile: number, index: number) => ({ id: s.state.piles[pile].cards[index].card.id, pile });

/** Klondike game 4, with K♥ and Q♠ on it on pile 7, and pile 6 empty. */
function withRun(): Session {
  const s = start(klondike, 4);
  const all = s.state.piles.flatMap((p) => p.cards);
  const run = ["KH", "QS"].map((id) => ({ ...all.find((c) => c.card.id === id)!, up: true }));
  const state: State = {
    ...s.state,
    piles: s.state.piles.map((p, i) => ({ ...p, cards: i === 6 ? [] : i === 7 ? run : p.cards.filter((c) => c.card.id !== "KH" && c.card.id !== "QS") })),
  };
  return { ...s, state };
}

test("a card that can be picked up lights with the cards on it; a face-down one doesn't", () => {
  const s = withRun();
  assert.deepEqual(lit(s, on(s, 7, 0)), { pile: 7, index: 0 });
  assert.deepEqual(lit(s, on(s, 7, 1)), { pile: 7, index: 1 });
  assert.equal(lit(s, on(s, 12, 0)), null, "face down");
  assert.equal(lit(s, null), null, "the pointer's on no card");
});

test("the stock's top lights while it deals", () => {
  const s = start(klondike, 4);
  const last = s.state.piles[STOCK].cards.length - 1;
  assert.deepEqual(lit(s, on(s, STOCK, last)), { pile: STOCK, index: last });
});

test("with cards picked up, where they'd go lights, and they don't themselves", () => {
  let checked = 0;
  for (let seed = 1; seed <= 20; seed++) {
    const s = start(freecell, seed);
    for (const [from, p] of s.state.piles.entries()) {
      if (p.cards.length === 0) continue;
      const picked = reduce(s, { type: "card", id: p.cards.at(-1)!.card.id });
      if (!picked.selected) continue;
      assert.equal(lit(picked, on(picked, from, p.cards.length - 1)), null, "picked up already");
      for (const [to, q] of s.state.piles.entries()) {
        if (to === from || q.cards.length === 0) continue;
        // The pointer low in the pile: a click there still puts them on top.
        const hovered = on(picked, to, 0);
        if (reduce(picked, { type: "card", id: hovered.id }).steps.length === 0) continue;
        assert.deepEqual(lit(picked, hovered), { pile: to, index: q.cards.length - 1 });
        checked++;
      }
    }
  }
  assert.ok(checked > 10);
});

test("a card that went to another pile isn't under the pointer any more", () => {
  const s = withRun();
  const hovered = on(s, 7, 0);
  const moved = reduce(s, { type: "drag", id: hovered.id, to: 6 });
  assert.equal(moved.state.piles[6].cards.length, 2);
  assert.equal(lit(moved, hovered), null);
});

test("the box goes round the card and those on it, and not those under it", () => {
  const s = withRun();
  const t = layout(s.state, klondike.places(s.variant), 7, { width: 860, height: 576 }, null, []);
  const [king, queen] = t.cards.filter((c) => c.pile === 7);
  assert.deepEqual(boxOf(t, { pile: 7, index: 0 }, 3), { x: king.x - 3, y: king.y - 3, w: t.w + 6, h: queen.y + t.h - king.y + 6 });
  assert.deepEqual(boxOf(t, { pile: 7, index: 1 }, 0), { x: queen.x, y: queen.y, w: t.w, h: t.h });
  assert.equal(boxOf(t, { pile: 7, index: 2 }, 0), null);
});
