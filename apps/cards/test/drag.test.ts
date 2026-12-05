// Dragging cards: a drag makes the move clicking the card, then the pile, makes.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { State } from "../src/game.ts";
import { freecell } from "../src/games/freecell.ts";
import { klondike } from "../src/games/klondike.ts";
import { layout } from "../src/layout.ts";
import { type Action, reduce, type Session, start } from "../src/session.ts";

const run = (s: Session, ...actions: Action[]) => actions.reduce(reduce, s);

test("a drag to a pile the cards go on is the move two clicks make", () => {
  let checked = 0;
  for (let seed = 1; seed <= 20; seed++) {
    const s = start(freecell, seed);
    const { piles } = s.state;
    for (let from = 0; from < piles.length; from++) {
      const index = piles[from].cards.length - 1;
      if (index < 0 || !s.rules.canPick(s.state, from, index)) continue;
      const id = piles[from].cards[index].card.id;
      for (let to = 0; to < piles.length; to++) {
        if (to === from) continue;
        const dragged = run(s, { type: "drag", id, to });
        const clicked = run(s, { type: "card", id }, { type: "pile", pile: to });
        assert.deepEqual(dragged.state, clicked.state, `seed ${seed}: ${id} to ${to}`);
        assert.deepEqual(dragged.steps, clicked.steps);
        checked++;
      }
    }
  }
  assert.ok(checked > 1000);
});

test("a drag the rules refuse, or onto nothing, moves nothing and puts down what was picked up", () => {
  const s = start(klondike, 4);
  const king = s.state.piles[12].cards[6].card.id;
  const picked = run(s, { type: "card", id: king });
  assert.ok(picked.selected);
  for (const to of [null, 12, 99, Number.NaN]) {
    const after = run(picked, { type: "drag", id: king, to });
    assert.deepEqual(after.state, s.state, `to ${to}`);
    assert.equal(after.selected, null);
    assert.equal(after.steps.length, 0);
  }
  const faceDown = s.state.piles[12].cards[0].card.id;
  const empty: State = { ...s.state, piles: s.state.piles.map((p, i) => (i === 6 ? { ...p, cards: [] } : p)) };
  assert.deepEqual(run({ ...s, state: empty }, { type: "drag", id: faceDown, to: 6 }).state, empty, "a face-down card stays");
});

test("a drag takes the cards on the one dragged, and hides the keyboard's cursor", () => {
  // Pile 7 is K♥ with Q♠ on it; pile 6 is empty.
  const s = start(klondike, 4);
  const all = s.state.piles.flatMap((p) => p.cards);
  const up = (id: string) => {
    const c = all.find((x) => x.card.id === id);
    if (!c) throw new Error(`no card ${id}`);
    return { ...c, up: true };
  };
  const run2 = [up("KH"), up("QS")];
  const state: State = {
    ...s.state,
    piles: s.state.piles.map((p, i) =>
      i === 6 ? { ...p, cards: [] } : i === 7 ? { ...p, cards: run2 } : { ...p, cards: p.cards.filter((c) => c.card.id !== "KH" && c.card.id !== "QS") },
    ),
  };
  const shown: Session = { ...s, state, cursor: { pile: 7, index: 1 } };
  const after = run(shown, { type: "drag", id: "KH", to: 6 });
  assert.deepEqual(after.state.piles[6].cards.map((c) => c.card.id), ["KH", "QS"]);
  assert.equal(after.state.piles[7].cards.length, 0);
  assert.equal(after.cursor, null);
  assert.deepEqual(after.state, run({ ...shown, cursor: null }, { type: "card", id: "KH" }, { type: "pile", pile: 6 }).state);
});

test("each card's spot names its pile and its place in it", () => {
  const s = klondike.deal(4, "draw1");
  const t = layout(s, klondike.places("draw1"), 7, { width: 860, height: 576 }, null, []);
  for (const spot of t.cards) {
    assert.equal(s.piles[spot.pile].cards[spot.index].card.id, spot.card.id);
  }
});
