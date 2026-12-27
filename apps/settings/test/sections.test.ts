// The links that open Settings' sections.

import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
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
  assert.equal(sectionFor("settings:messages"), "Chat", "its old name");
  for (const bad of ["settings:", "settings:nope", "https://x.example/", "bluetooth", "settings:date & time"]) {
    assert.equal(sectionFor(bad), undefined, bad);
  }
});

test("the docs show every section, in order, with a picture app-shots takes", () => {
  const page = readFileSync(new URL("../../../docs/settings.md", import.meta.url), "utf8");
  const parts = page.split(/^## /m).slice(1);
  assert.deepEqual(parts.map((p) => p.split("\n")[0]), [...SECTIONS]);
  for (const part of parts) {
    const picture = /\(screenshots\/apps\/settings(?:-([a-z-]+))?\.png\)/.exec(part);
    assert.ok(picture, part);
    // settings.png is the app as it opens, which needs no setup.
    if (picture[1]) assert.ok(existsSync(new URL(`../screenshot-${picture[1]}.json`, import.meta.url)), picture[1]);
  }
});
