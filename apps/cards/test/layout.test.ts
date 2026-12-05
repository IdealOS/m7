// Where piles and cards go on the table.

import assert from "node:assert/strict";
import { test } from "node:test";

import { klondike } from "../src/games/klondike.ts";
import { spider } from "../src/games/spider.ts";
import { ASPECT, cardWidth, layout } from "../src/layout.ts";

test("cards fit the table's columns and get no bigger than 110 wide", () => {
  assert.equal(cardWidth(7, 2000, 2000), 110);
  const w = cardWidth(10, 860, 576);
  assert.ok(w * 10 + 9 * w * 0.14 <= 860 - 32, "ten columns fit across");
  assert.ok(cardWidth(7, 860, 300) < cardWidth(7, 860, 576), "a short table makes them smaller");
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
