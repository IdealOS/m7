import assert from "node:assert/strict";
import { test } from "node:test";

import { type Attached, keptPictures, MOST_PICTURES, postedPictures, sentOf, triesFor, within, withPicture } from "../src/pictures.ts";

const attached = (blob: string, more: Partial<Attached> = {}): Attached => ({ key: blob, picture: { blob, w: 3440, h: 1440, turn: 0 }, sharp: true, alt: "", ...more });

test("pictures are made to fit, never larger", () => {
  assert.deepEqual(within({ w: 3440, h: 1440 }, 2000), { w: 2000, h: 837 });
  assert.deepEqual(within({ w: 800, h: 600 }, 2000), { w: 800, h: 600 });
  assert.deepEqual(within({ w: 10_000, h: 1 }, 2000), { w: 2000, h: 1 }, "at least a pixel");
});

test("a screenshot is tried as a PNG first, and a photo only as smaller and smaller JPEGs", () => {
  const shot = triesFor(attached("a"));
  assert.deepEqual(shot.map((t) => [t.format, t.w]), [["png", 2000], ["jpeg", 2000], ["jpeg", 1400], ["jpeg", 1000], ["jpeg", 700]]);
  assert.equal(triesFor(attached("a", { sharp: false }))[0]!.format, "jpeg");
  const small = triesFor(attached("a", { picture: { blob: "a", w: 900, h: 300, turn: 0 } }));
  assert.deepEqual(small.map((t) => [t.format, t.w]), [["png", 900], ["jpeg", 900], ["jpeg", 700]], "no size twice");
});

test("a post takes four pictures, each once", () => {
  let list: readonly Attached[] = [];
  for (let i = 0; i < MOST_PICTURES; i++) list = withPicture(list, attached(`b${i}`)).list;
  assert.equal(list.length, MOST_PICTURES);
  assert.deepEqual(withPicture(list, attached("more")), { list, full: true });
  assert.deepEqual(withPicture(list, attached("b1")), { list, full: false }, "it's there already");
});

test("pictures are kept so db holds on to them, and read back", () => {
  const sent = [{ blob: "b1", w: 10, h: 20, alt: "A gull" }];
  assert.deepEqual(keptPictures(sent), [{ blob: { $blob: "b1" }, w: 10, h: 20, alt: "A gull" }]);
  assert.deepEqual(sentOf(keptPictures(sent)), sent);
  assert.deepEqual(sentOf([null, {}, { blob: "b1", w: 1, h: 1 }, { blob: { $blob: "b" }, w: 0, h: 1 }]), []);
  assert.deepEqual(sentOf(undefined), []);
  assert.deepEqual(postedPictures(sent), [{ blob: "b1", alt: "A gull", width: 10, height: 20 }]);
});
