import assert from "node:assert/strict";
import { test } from "node:test";

import { BACKGROUND_KEY, photoBackground } from "../src/background.ts";

test("a photo background fills the screen, as Settings writes it", () => {
  assert.equal(BACKGROUND_KEY, "desktop.background");
  const hash = "ab".repeat(32);
  assert.deepEqual(photoBackground(hash), {
    kind: "photo",
    blob: { $blob: hash },
    fit: "cover",
    fill: "#000000",
    day: null,
    night: null,
  });
});
