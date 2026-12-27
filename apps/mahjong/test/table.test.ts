// Where tiles go on the table.

import assert from "node:assert/strict";
import { test } from "node:test";

import { deal } from "../src/board.ts";
import { LAYOUTS } from "../src/layouts.ts";
import { FACE_H, FACE_W, layOut, SIDE, tileWidth } from "../src/table.ts";

// The window's first size, small, big, very wide and very tall, less the toolbar.
const SIZES = [[1100, 656], [700, 500], [1800, 956], [3440, 1316], [900, 1900]].map(([width, height]) => ({ width, height }));

test("every layout fits the table, drawn layer by layer", () => {
  for (const size of SIZES) {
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

test("tiles grow with the window until its width or height limits them", () => {
  for (const l of LAYOUTS) {
    const extent = (axis: "x" | "y") => {
      const at = l.spots.map((s) => s[axis]);
      return (Math.max(...at) + 2 - Math.min(...at)) / 2;
    };
    const layers = Math.max(...l.spots.map((s) => s.z)) + 1;
    for (const { width, height } of SIZES) {
      const w = tileWidth(l, width, height);
      const side = (layers * w * SIDE) / FACE_W;
      const [across, down] = [extent("x") * w + side, (extent("y") * w * FACE_H) / FACE_W + side];
      const left = Math.min(width - 36 - across, height - 36 - down);
      assert.ok(Math.abs(left) < 0.01, `${l.id} ${width}x${height}: ${left} px to spare`);
    }
    assert.ok(tileWidth(l, 2200, 1312) >= 2 * tileWidth(l, 1100, 656), l.id);
  }
});

test("outlines are 3 px on small tiles and thicken with big ones, the cursor's outside", () => {
  const l = LAYOUTS[0];
  const at = (width: number, height: number) => layOut(l, deal(l, 1), { width, height }, 0, null, 0);
  assert.equal(at(700, 500).line, 3);
  assert.equal(at(1100, 656).line, 3);
  const big = at(2200, 1312);
  assert.equal(big.line, 6);
  assert.equal(big.cursor!.w, big.w + 14);
});

test("outlines go round the selected tile, the hinted pair and the cursor", () => {
  const l = LAYOUTS[4];
  const t = layOut(l, deal(l, 1), { width: 900, height: 600 }, 0, [0, 1], 2);
  const first = t.tiles.find((x) => x.spot === 0)!;
  assert.deepEqual(t.selected, { x: first.x, y: first.y, w: t.w, h: t.h });
  assert.equal(t.hint.length, 2);
  assert.ok(t.cursor && t.cursor.w > t.w);
});
