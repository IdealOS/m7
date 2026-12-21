import assert from "node:assert/strict";
import { test } from "node:test";

import { edited, item, redo, start, undo } from "../src/drawing.ts";

const doc = start([item("a", 0, 0, 10, 10), item("b", 50, 0, 10, 10)]);

test("an edit of several objects is one step to undo", () => {
  const h = edited(doc, [{ object: "a", x: 5 }, { object: "b", rotate: 30, scale_x: 2 }]);
  assert.deepEqual(h.now.map((i) => [i.x, i.rotate, i.scale_x]), [[5, 0, 1], [50, 30, 2]]);
  assert.equal("object" in h.now[0], false);
  const back = undo(h);
  assert.deepEqual(back.now, doc.now);
  assert.deepEqual(redo(back).now, h.now);
});

test("a new edit forgets what was undone, and one of nothing here changes nothing", () => {
  const h = edited(undo(edited(doc, [{ object: "a", x: 5 }])), [{ object: "a", y: 5 }]);
  assert.equal(redo(h), h);
  assert.equal(edited(h, [{ object: "gone", x: 1 }]), h);
  assert.equal(undo(doc), doc);
});
