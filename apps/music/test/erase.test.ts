// What the "Delete permanently" dialog says.

import assert from "node:assert/strict";
import { test } from "node:test";

import { eraseText } from "../src/library.ts";

test("it says what goes, that it can't be undone, and what it frees once known", () => {
  assert.equal(eraseText(6, null), "The songs and their files are deleted from this device and its restore points. This can’t be undone.");
  assert.match(eraseText(6, 84_200_000), /^The songs and .* This can’t be undone\. It frees 84 MB\.$/);
  assert.match(eraseText(1, 7_400_000), /^The song and its file are .* It frees 7\.4 MB\.$/);
  assert.match(eraseText(1, 0), /It frees no space: something else uses the files too\.$/);
});
