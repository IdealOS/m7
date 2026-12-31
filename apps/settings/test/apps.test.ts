// The Apps section's list.

import assert from "node:assert/strict";
import { test } from "node:test";

import { appDetail, appRows, removeWarning } from "../src/apps.ts";

const docs = [
  { data: { id: "org.moxon-os.notes", name: "Notes", version: "1.2.0", system: true } },
  { data: { id: "org.example.cards", name: "Cards", version: "0.1.0" } },
  { data: { id: "org.moxon-os.settings", name: "Settings" } },
  { data: { id: "org.example.bare" } },
  { data: { name: "No id" } },
];

test("by name, and only what was added later can be removed", () => {
  const rows = appRows(docs);
  assert.deepEqual(
    rows.map((r) => [r.name, r.removable]),
    [
      ["Cards", true],
      ["Notes", false],
      ["org.example.bare", true],
      ["Settings", false],
    ],
  );
});

test("a row says its version and where it came from", () => {
  const [cards, notes, , settings] = appRows(docs);
  assert.equal(appDetail(cards), "Version 0.1.0");
  assert.equal(appDetail(notes), "Version 1.2.0 · Came with the system");
  assert.equal(appDetail(settings), "Came with the system", "Settings always did");
});

test("the warning says what goes and what stays", () => {
  const text = removeWarning(appRows(docs)[0]);
  assert.match(text, /^Cards is closed and removed/);
  assert.match(text, /documents it worked on stay/);
});
