import assert from "node:assert/strict";
import { test } from "node:test";

import { pictures } from "../src/pictures.ts";

const a = "a".repeat(64);
const b = "b".repeat(64);

test("picture fields give their blobs' hashes", () => {
  assert.deepEqual(pictures("Image", "blob", { $blob: a }), [a]);
  assert.deepEqual(pictures("Track", "artwork", { $blob: b }), [b]);
  assert.deepEqual(pictures("TextDocument", "images", [{ $blob: a }, { $blob: b }, "x"]), [a, b], "each of a list's");
});

test("other fields, and things that aren't blobs, give none", () => {
  assert.deepEqual(pictures("Track", "audio", { $blob: a }), [], "a song's audio isn't fetched");
  assert.deepEqual(pictures("Message", "attachments", [{ $blob: a }]), [], "attachments may be anything");
  assert.deepEqual(pictures("Note", "blob", { $blob: a }), [], "a type with no picture fields");
  assert.deepEqual(pictures("Image", "blob", { $blob: "../../etc/passwd" }), [], "only a hash");
  assert.deepEqual(pictures("Image", "blob", null), []);
  assert.deepEqual(pictures("Image", "blob", "plain text"), []);
});
