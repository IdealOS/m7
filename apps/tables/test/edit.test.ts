import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import type { Field } from "../src/columns.ts";
import { changeOf, draftOf, parseCell, patchFor, reversed, stillApplies, whyNot, writeOf } from "../src/edit.ts";

const doc = (type: string, data: Record<string, unknown>): Doc => ({ id: "d1", type, created: 1, updated: 2, data });
const text = (path: string): Field => ({ path, kind: "text" });

test("what services and apps look after isn't edited", () => {
  assert.match(whyNot(doc("Email", { subject: "Hi" }), text("subject"))!, /server/);
  assert.match(whyNot(doc("Setting", { key: "a" }), text("key"))!, /Settings/);
  assert.match(whyNot(doc("Contact", { name: "Rosa" }), text("name"))!, /Contacts/);
  assert.match(whyNot(doc("Event", { start: "2026-12-24" }), text("start"))!, /Calendar/);
  assert.match(whyNot(doc("Track", {}), { path: "duration", kind: "number" })!, /file itself/);
  assert.match(whyNot(doc("Book", {}), { path: "$updated", kind: "time" })!, /recorded/);
  assert.equal(whyNot(doc("Contact", { name: "Rosa" }), text("notes")), null);
  assert.equal(whyNot(doc("Book", {}), text("title")), null);
});

test("a cell that would lose something isn't edited", () => {
  assert.match(whyNot(doc("Book", { title: "a\nb" }), text("title"))!, /several lines/);
  assert.match(whyNot(doc("Book", { title: 4 }), text("title"))!, /other than/);
  assert.match(whyNot(doc("Book", { tags: ["a, b"] }), { path: "tags", kind: "list" })!, /comma/);
  assert.match(whyNot(doc("Book", {}), { path: "x", kind: "other" })!, /more than a cell/);
});

test("typed text becomes the field's kind of value", () => {
  const n: Field = { path: "n", kind: "number", whole: true };
  assert.deepEqual(parseCell(" 12 ", n), { value: 12 });
  assert.deepEqual(parseCell("1.5", n), { problem: "This is a whole number." });
  assert.deepEqual(parseCell("lots", n), { problem: '"lots" isn\'t a number.' });
  assert.deepEqual(parseCell("", n), { value: null });
  assert.deepEqual(parseCell(" ", { ...text("title"), required: true }), { problem: "This can't be empty." });
  assert.deepEqual(parseCell("a, b,, a", { path: "tags", kind: "list" }), { value: ["a", "b"] });
  assert.deepEqual(parseCell("x", { ...text("s"), options: ["on", "off"] }), { problem: "This is one of: on, off." });
  assert.deepEqual(parseCell("007", text("code")), { value: "007" }, "text that looks like a number stays text");
  assert.equal(draftOf(["a", "b"]), "a, b");
  assert.equal(draftOf(undefined), "");
});

test("a change writes only its field, and syncs what's synced", () => {
  assert.deepEqual(patchFor("from.name", "Rosa"), { from: { name: "Rosa" } });
  const book = doc("Book", { pages: 3 });
  const c = changeOf(book, { path: "pages", kind: "number" }, 4)!;
  assert.deepEqual(writeOf(c), { pages: 4 });
  assert.deepEqual(writeOf(reversed(c)), { pages: 3 });
  assert.equal(changeOf(book, { path: "pages", kind: "number" }, 3), null);
  assert.equal(changeOf(book, text("title"), null), null, "emptying what's empty changes nothing");
  const contact = changeOf(doc("Contact", { name: "Rosa" }), text("notes"), "Met in Lisbon")!;
  assert.deepEqual(writeOf(contact), { notes: "Met in Lisbon", pending: true, syncError: null });
});

test("undoing doesn't overwrite what someone else wrote since", () => {
  const c = changeOf(doc("Book", { pages: 3 }), { path: "pages", kind: "number" }, 4)!;
  assert.equal(stillApplies(reversed(c), doc("Book", { pages: 4 })), true);
  assert.equal(stillApplies(reversed(c), doc("Book", { pages: 9 })), false);
});
