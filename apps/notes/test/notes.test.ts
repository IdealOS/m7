// The notes' rules: what the list shows of them, finding them, and their tags.
// Run by ./check. (The Mac's Companion app uses the same ones.)

import assert from "node:assert/strict";
import { test } from "node:test";

import { archiving, changedTags, deletedTitle, findNotes, isArchived, isServerFile, noteFormats, noteSnippet, noteTagLine, noteTitle, suggestedTags, typedTags } from "../src/notes.ts";

const note = (title: string, body = "", tags: unknown = []) => ({ data: { title, body, tags } });

test("a note reads as its title, the start of its text on one line, and its tags", () => {
  const d = note("  Lisbon ", "# Lisbon\n\n  Three   days\n", ["travel", "spring", "travel"]);
  assert.equal(noteTitle(d), "Lisbon");
  assert.equal(noteSnippet(d), "# Lisbon Three days");
  assert.equal(noteTagLine(d), "#travel #spring");
});

test("a note with nothing in it, or fields that aren't text, still reads", () => {
  assert.equal(noteTitle(note("   ")), "Untitled");
  assert.equal(noteTitle({ data: {} }), "Untitled");
  assert.equal(noteSnippet({ data: { body: 4 } }), "");
  assert.equal(noteTagLine(note("A", "", "home")), "");
});

test("finding needs every word, in the title, text or tags, in any case", () => {
  const notes = [note("Groceries", "Milk", ["home"]), note("Lisbon trip", "Tram 28", ["travel"])];
  assert.deepEqual(findNotes(notes, "  "), notes);
  assert.deepEqual(findNotes(notes, "TRAM lisbon"), [notes[1]]);
  assert.deepEqual(findNotes(notes, "#home milk"), [notes[0]]);
  assert.deepEqual(findNotes(notes, "milk tram"), []);
});

test("a note is archived only when it says so", () => {
  assert.equal(isArchived(note("A")), false);
  assert.equal(isArchived({ data: archiving(true) }), true);
  // Taken out, the field goes.
  assert.deepEqual(archiving(false), { archived: null });
});

test("a note can be Markdown or plain text, or stay what it is", () => {
  assert.deepEqual(noteFormats("markdown").map(([f]) => f), ["plain", "markdown"]);
  assert.deepEqual(noteFormats("rust").map(([f]) => f), ["plain", "markdown", "rust"]);
});

test("changing tags leaves the others, and has each once", () => {
  const d = note("A", "", ["home", "work", "home"]);
  assert.deepEqual(changedTags(d, { add: ["work", "new"] }), ["home", "work", "new"]);
  assert.deepEqual(changedTags(d, { remove: ["home"] }), ["work"]);
  assert.deepEqual(changedTags(note("A", "", ["Home", "work"]), { add: ["HOME", "New"], remove: ["Work"] }), ["home", "new"]);
});

test("a comma ends a tag being typed", () => {
  assert.deepEqual(typedTags(" ho"), { add: [], left: "ho" });
  assert.deepEqual(typedTags("home,"), { add: ["home"], left: "" });
  assert.deepEqual(typedTags("home, work, tr"), { add: ["home", "work"], left: "tr" });
  assert.deepEqual(typedTags(","), { add: [], left: "" });
});

test("tags the note lacks are suggested while one is typed", () => {
  const known = ["home", "Homework", "travel", "phone"];
  assert.deepEqual(suggestedTags(known, [], ""), []);
  assert.deepEqual(suggestedTags(known, ["phone"], "Ho"), ["home", "Homework"]);
  // One typed in full needs no suggesting.
  assert.deepEqual(suggestedTags(known, [], "travel"), []);
  assert.deepEqual(suggestedTags(known, [], "o", 1), ["home"]);
});

test("a deleted note has the title it had, and a file on a server isn't a note", () => {
  assert.equal(deletedTitle({ title: " Lisbon " }), "Lisbon");
  assert.equal(deletedTitle({ title: null }), "Untitled");
  assert.equal(deletedTitle({}), "Untitled");
  assert.equal(isServerFile(note("A")), false);
  assert.equal(isServerFile({ data: { title: "nginx.conf", remote: { server: "s1" } } }), true);
});
