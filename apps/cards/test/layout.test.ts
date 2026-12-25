// Where piles and cards go on the table.

import assert from "node:assert/strict";
import { test } from "node:test";

import { deck } from "../src/cards.ts";
import { type State, up } from "../src/game.ts";
import { GAMES } from "../src/games.ts";
import { klondike } from "../src/games/klondike.ts";
import { spider } from "../src/games/spider.ts";
import { ASPECT, cardWidth, layout } from "../src/layout.ts";

test("cards are as big as fits the table's columns and rows, however big it is", () => {
  const w = cardWidth(10, 860, 576);
  assert.ok(w * 10 + 9 * w * 0.14 <= 860 - 32, "ten columns fit across");
  assert.ok(cardWidth(7, 860, 300) < cardWidth(7, 860, 576), "a short table makes them smaller");
  assert.equal(cardWidth(7, 1080, 582), 110, "the window's first size");
  assert.equal(cardWidth(7, 1800, 962), 187, "a big window: its height is the limit");
  assert.equal(cardWidth(10, 1800, 962), 157, "a big window: its width is");
  assert.equal(cardWidth(7, 2160, 1164), Math.floor((1164 - 32) / (1.4 * 3.45 + 0.14)), "twice the first size");
});

/** `s` with every tableau pile a long one, of `n` face-up cards. */
function long(s: State, n: number): State {
  return { ...s, piles: s.piles.map((p) => (p.kind === "tableau" ? { ...p, cards: up(deck().slice(0, n)) } : p)) };
}

// The first size, big, very wide, very tall and small.
const TABLES = [[1080, 582], [1800, 962], [3440, 1360], [900, 1900], [640, 400]].map(([width, height]) => ({ width, height }));

test("in every game, no card or place leaves the table at any size, dealt or with long piles", () => {
  for (const rules of GAMES) {
    for (const variant of rules.variants.length > 0 ? rules.variants.map((v) => v.name) : [""]) {
      const places = rules.places(variant);
      const dealt = rules.deal(4, variant);
      const states = places.some((p) => p.fan === "down") ? [dealt, long(dealt, 19)] : [dealt];
      for (const size of TABLES) {
        for (const state of states) {
          const t = layout(state, places, rules.columns, size, null, [], rules.rows);
          for (const s of [...t.cards, ...t.piles]) {
            const at = `${rules.id} ${size.width}x${size.height}: ${s.x},${s.y} ${t.w}x${t.h}`;
            assert.ok(s.x >= 0 && s.y >= 0 && s.x + t.w <= size.width && s.y + t.h <= size.height, at);
          }
        }
      }
    }
  }
});

test("every game's cards grow with the window, and fan as they did at its first size", () => {
  for (const rules of GAMES) {
    const variant = rules.variants[0]?.name ?? "";
    const at = (width: number, height: number) => layout(rules.deal(4, variant), rules.places(variant), rules.columns, { width, height }, null, [], rules.rows);
    const first = at(1080, 582);
    const big = at(2160, 1164);
    assert.ok(big.w >= 2 * first.w, `${rules.id}: ${first.w} to ${big.w}`);
    const depth = (t: typeof big) => Math.max(...t.cards.map((c) => c.y)) / t.h;
    assert.ok(Math.abs(depth(big) - depth(first)) < 0.15, `${rules.id}: ${depth(first)} to ${depth(big)}`);
  }
});

test("outlines thicken with the cards, the cursor's outside the selection's", () => {
  const s = klondike.deal(4, "draw1");
  const at = { pile: 12, index: 6 };
  const t = layout(s, klondike.places("draw1"), 7, { width: 1800, height: 962 }, at, [], undefined, at);
  assert.equal(t.line, 5);
  assert.equal(t.highlight!.w, t.w + 10);
  assert.equal(t.cursor!.w, t.w + 20);
  // On an empty pile too.
  const empty = { ...s, piles: s.piles.map((p, i) => (i === 12 ? { ...p, cards: [] } : p)) };
  const e = layout(empty, klondike.places("draw1"), 7, { width: 1800, height: 962 }, null, [], undefined, { pile: 12, index: 0 });
  assert.equal(e.cursor!.w, e.w + 20);
});

test("each card has a spot, tableau piles fan down and the top card is last", () => {
  const s = klondike.deal(4, "draw1");
  const t = layout(s, klondike.places("draw1"), 7, { width: 860, height: 576 }, null, []);
  assert.equal(t.cards.length, 52);
  assert.equal(t.h, Math.round(t.w * ASPECT));
  const pile = s.piles[12].cards.map((c) => t.cards.find((x) => x.card.id === c.card.id)!);
  assert.ok(pile.every((c, i) => i === 0 || c.y > pile[i - 1].y), "fanned down");
  assert.ok(pile.every((c) => c.x === pile[0].x));
  assert.equal(t.highlight, null);
});

test("a long pile squeezes to stay on the table, and moved cards are drawn last", () => {
  let s = spider.deal(4, "1");
  for (let i = 0; i < 5; i++) s = spider.dealStock(s, "1")!;
  const size = { width: 860, height: 400 };
  const t = layout(s, spider.places("1"), 10, size, null, [s.piles[9].cards[0].card.id]);
  const lowest = Math.max(...t.cards.map((c) => c.y + t.h));
  assert.ok(lowest <= size.height, `the lowest card ends at ${lowest}`);
  assert.equal(t.cards[t.cards.length - 1].card.id, s.piles[9].cards[0].card.id);
});

test("the selection's outline covers the picked-up card and those on it", () => {
  const s = klondike.deal(4, "draw1");
  const t = layout(s, klondike.places("draw1"), 7, { width: 860, height: 576 }, { pile: 12, index: 6 }, []);
  const top = t.cards.find((c) => c.card.id === s.piles[12].cards[6].card.id)!;
  assert.deepEqual(t.highlight, { x: top.x - 3, y: top.y - 3, w: t.w + 6, h: t.h + 6 });
});
