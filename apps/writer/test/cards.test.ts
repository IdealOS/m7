import assert from "node:assert/strict";
import { test } from "node:test";
import type { ExportSheet, PagePlace } from "../../../sdk/src/protocol.ts";
import { canHaveBacks, canMark, cardPage, CARDS, kindsFor, pagesOf, sheetsOf, sideName, sidesOf } from "../src/cards.ts";
import { type Card, CARD_IDS, type CardId, PAPERS, readPage, sheet } from "../src/paper.ts";

/** The room place `p` takes on its sheet. */
function box(id: CardId, p: PagePlace) {
  const { w, h } = CARDS[id];
  const [across, down] = (p.turn ?? 0) % 2 ? [h, w] : [w, h];
  return { x: p.x, y: p.y, r: p.x + across, b: p.y + down };
}
const near = (a: number, b: number) => Math.abs(a - b) < 0.01;

test("every kind of card is on its sheet, none over another, and centred", () => {
  for (const id of CARD_IDS) {
    for (const s of sheetsOf({ id, back: canHaveBacks(id) }, pagesOf({ id, back: true }))) {
      const all = s.places.map((p) => box(id, p));
      assert.ok(all.every((a) => a.x > -0.01 && a.y > -0.01 && a.r < s.w + 0.01 && a.b < s.h + 0.01), id);
      for (const [i, a] of all.entries()) {
        for (const b of all.slice(i + 1)) assert.ok(a.r <= b.x + 0.01 || b.r <= a.x + 0.01 || a.b <= b.y + 0.01 || b.b <= a.y + 0.01, id);
      }
      const [x, r] = [Math.min(...all.map((a) => a.x)), Math.max(...all.map((a) => a.r))];
      assert.ok(near(x, s.w - r), `${id}: the same on the left and the right`);
    }
  }
});

test("a card's page is its own size, and is kept with the document", () => {
  for (const id of CARD_IDS) {
    const page = readPage(JSON.parse(JSON.stringify(cardPage(id))));
    assert.deepEqual(page, cardPage(id));
    const { w, h, margins } = sheet(page);
    assert.ok(Math.abs(w - CARDS[id].w) <= 0.5 && Math.abs(h - CARDS[id].h) <= 0.5, id);
    assert.ok(margins.every((m) => near(m, CARDS[id].margin)), `${id}: ${margins}`);
  }
  assert.equal(readPage({ card: { id: "poster" } }).card, undefined);
  assert.equal(readPage({ card: { id: "half" }, facing: true }).facing, undefined);
});

test("business cards fill a sheet, and several are shared out over it", () => {
  const pages = (s: ExportSheet) => s.places.map((p) => p.page);
  const [one, ...more] = sheetsOf({ id: "business" }, 1);
  assert.equal(more.length, 0);
  assert.deepEqual(pages(one!), Array.from({ length: 10 }, () => 0));
  assert.deepEqual([one!.places[0], one!.places[9]], [{ page: 0, x: 72, y: 48 }, { page: 0, x: 408, y: 816 }]);
  assert.equal(one!.lines, undefined);
  assert.deepEqual(pages(sheetsOf({ id: "business" }, 3)[0]!), [0, 1, 2, 0, 1, 2, 0, 1, 2, 0]);
  const twelve = sheetsOf({ id: "business" }, 12);
  assert.deepEqual(twelve.map(pages), [[0, 1, 2, 3, 4, 5, 6, 7, 8, 9], [10, 11, 0, 1, 2, 3, 4, 5, 6, 7]]);
});

test("a card's back is behind its front once the sheet is turned over", () => {
  for (const id of CARD_IDS.filter(canHaveBacks)) {
    const card: Card = { id, back: true };
    const [front, back] = sheetsOf(card, 4);
    for (const p of front!.places) {
      const a = box(id, p);
      const behind = back!.places.map((q) => [q, box(id, q)] as const).find(([, b]) => near(b.x, back!.w - a.r) && near(b.y, a.y));
      assert.equal(behind?.[0].page, p.page + 1, id);
      // Its top is at the same edge of the card, seen from the other side.
      assert.equal(((p.turn ?? 0) + (behind![0].turn ?? 0)) % 4, 0, id);
    }
    assert.equal(sidesOf(card), "long");
  }
});

test("a sheet folded in half reads as a card does", () => {
  const [outside, inside] = sheetsOf({ id: "half" }, 4);
  assert.deepEqual([outside!.w, outside!.h], [PAPERS.letter.h, PAPERS.letter.w]);
  const [back, front] = outside!.places;
  assert.deepEqual([back!.page, front!.page, front!.x], [3, 0, 528], "the front is on the right, its fold on the left");
  // Turned over like a book's page, the inside left is behind the front.
  assert.deepEqual(inside!.places.map((p) => [p.page, p.x]), [[1, 0], [2, 528]]);
  assert.equal(sidesOf({ id: "half" }), "short");
});

test("a sheet folded in quarters reads as a card does", () => {
  const [only, ...more] = sheetsOf({ id: "quarter" }, 4);
  assert.equal(more.length, 0);
  const { w: W, h: H } = only!;
  const at = (page: number) => only!.places.find((p) => p.page === page)!;
  const [front, left, right, back] = [at(0), at(1), at(2), at(3)];
  assert.deepEqual([front.x, front.y, back.x, back.y], [W / 2, H / 2, 0, H / 2]);
  // The top half folds back over the middle: each inside page goes behind the one under it.
  assert.deepEqual([left.x, left.y, right.x, right.y], [front.x, 0, back.x, 0]);
  assert.deepEqual([front.turn ?? 0, back.turn ?? 0, left.turn, right.turn], [0, 0, 2, 2], "folding turns the inside up the right way");
  assert.equal(sidesOf({ id: "quarter" }), "one");
});

test("marks to cut by are off the cards and on the sheet", () => {
  for (const id of CARD_IDS.filter(canMark)) {
    const [s] = sheetsOf({ id, marks: true }, 1);
    assert.ok(s!.lines!.length >= 14, id);
    for (const [x1, y1, x2, y2] of s!.lines!) {
      assert.ok(Math.min(x1, y1) >= 0 && x2 <= s!.w && y2 <= s!.h, `${id} on the sheet`);
      const over = s!.places.map((p) => box(id, p)).some((b) => x2 > b.x + 0.01 && x1 < b.r - 0.01 && y2 > b.y + 0.01 && y1 < b.b - 0.01);
      assert.ok(!over, `${id} off the cards`);
    }
  }
  assert.equal(sheetsOf({ id: "address", marks: true }, 1)[0]!.lines, undefined, "label sheets come cut");
});

test("each side has a name, and the paper here comes first", () => {
  assert.deepEqual([1, 2, 3, 4].map((n) => sideName({ id: "half" }, n, 4)), ["Front", "Inside left", "Inside right", "Back"]);
  assert.match(sideName({ id: "half" }, 5, 5), /^Not on the card/);
  assert.equal(sideName({ id: "business", back: true }, 4, 5), "Card 2 of 3, back");
  assert.equal(sideName({ id: "business" }, 1, 1), "Card");
  assert.equal(kindsFor("a4")[0], "business_a4");
  assert.deepEqual([...kindsFor("a4")].sort(), [...CARD_IDS].sort());
});
