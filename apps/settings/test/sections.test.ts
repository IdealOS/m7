// The links that open Settings' sections.

import assert from "node:assert/strict";
import { test } from "node:test";

import { SECTIONS, sectionFor, slugOf } from "../src/sections.ts";

test("each section has a link of its own", () => {
  assert.equal(slugOf("Date & Time"), "date-time");
  assert.equal(new Set(SECTIONS.map(slugOf)).size, SECTIONS.length);
  for (const s of SECTIONS) assert.equal(sectionFor(`settings:${slugOf(s)}`), s);
});

test("anything else opens no section", () => {
  assert.equal(sectionFor("settings:BLUETOOTH"), "Bluetooth", "case doesn't matter");
  assert.equal(sectionFor("settings:input"), "Keyboard", "its old name");
  for (const bad of ["settings:", "settings:nope", "https://x.example/", "bluetooth", "settings:date & time"]) {
    assert.equal(sectionFor(bad), undefined, bad);
  }
});
