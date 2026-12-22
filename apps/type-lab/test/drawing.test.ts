import assert from "node:assert/strict";
import { test } from "node:test";

import { duplicated, edited, item, redo, start, undo } from "../src/drawing.ts";

const doc = start([item("a", 0, 0, 10, 10), item("b", 50, 0, 10, 10)]);

test("an edit of several objects is one step to undo", () => {
  const h = edited(doc, [{ object: "a", x: 5 }, { object: "b", rotate: 30, scale_x: 2 }]);
  assert.deepEqual(h.now.map((i) => [i.x, i.rotate, i.scale_x]), [[5, 0, 1], [50, 30, 2]]);
  assert.equal("object" in h.now[0], false);
  const back = undo(h);
  assert.deepEqual(back.now, doc.now);
  assert.deepEqual(redo(back).now, h.now);
});

test("copies are new objects over the rest, in one step to undo", () => {
  const { history, names } = duplicated(doc, [{ object: "b", x: 60 }, { object: "a", y: 5 }]);
  assert.deepEqual(names, ["a 2", "b 2"]);
  assert.deepEqual(history.now.map((i) => [i.name, i.looks, i.x, i.y]), [["a", "a", 0, 0], ["b", "b", 50, 0], ["a 2", "a", 0, 5], ["b 2", "b", 60, 0]]);
  assert.deepEqual(undo(history).now, doc.now);
  assert.deepEqual(duplicated(history, [{ object: "a 2", x: 1 }]).names, ["a 3"], "a copy of a copy");
  assert.equal(duplicated(doc, [{ object: "gone", x: 1 }]).history, doc);
});

test("a new edit forgets what was undone, and one of nothing here changes nothing", () => {
  const h = edited(undo(edited(doc, [{ object: "a", x: 5 }])), [{ object: "a", y: 5 }]);
  assert.equal(redo(h), h);
  assert.equal(edited(h, [{ object: "gone", x: 1 }]), h);
  assert.equal(undo(doc), doc);
});
