// Where tiles go on the table.

import assert from "node:assert/strict";
import { test } from "node:test";

import { deal } from "../src/board.ts";
import { LAYOUTS } from "../src/layouts.ts";
import { layOut } from "../src/table.ts";

test("every layout fits the table, drawn layer by layer", () => {
  for (const size of [{ width: 1100, height: 656 }, { width: 700, height: 500 }]) {
    for (const l of LAYOUTS) {
      const t = layOut(l, deal(l, 1), size);
      assert.equal(t.tiles.length, l.spots.length);
      for (const x of t.tiles) {
        assert.ok(x.x >= 0 && x.y >= 0, `${l.id}: tile ${x.spot} on the table`);
        assert.ok(x.x + t.imageW <= size.width + 1 && x.y + t.imageH <= size.height + 1, `${l.id}: tile ${x.spot} inside it`);
      }
      const z = t.tiles.map((x) => l.spots[x.spot].z);
      assert.deepEqual(z, [...z].sort((a, b) => a - b));
    }
  }
});

test("outlines go round the selected tile, the hinted pair and the cursor", () => {
  const l = LAYOUTS[4];
  const t = layOut(l, deal(l, 1), { width: 900, height: 600 }, 0, [0, 1], 2);
  const first = t.tiles.find((x) => x.spot === 0)!;
  assert.deepEqual(t.selected, { x: first.x, y: first.y, w: t.w, h: t.h });
  assert.equal(t.hint.length, 2);
  assert.ok(t.cursor && t.cursor.w > t.w);
});
