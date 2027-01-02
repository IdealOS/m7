// The document list's logic: names, tags, and what a search and filters show.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import { formatNamed, formatOf, isCode, nextAfter, shown, syntaxOf, titleOf } from "../src/library.ts";
import { allTags, parseTags, retagged, tagsOf } from "../src/tags.ts";

const doc = (id: string, data: Record<string, unknown> = {}): Doc => ({ id, type: "TextDocument", created: 1, updated: 1, data });

test("documents without a title, format or tags get sensible ones", () => {
  assert.equal(titleOf(doc("a")), "Untitled");
  assert.equal(titleOf(doc("a", { title: "   " })), "Untitled");
  assert.equal(titleOf(doc("a", { title: " Letters " })), "Letters");
  assert.equal(formatOf(doc("a")), "plain");
  assert.equal(formatOf(doc("a", { format: "markdown" })), "markdown");
  assert.equal(formatOf(doc("a", { format: "rtf" })), "plain");
  assert.equal(formatOf(doc("a", { format: "rust" })), "rust");
  assert.equal(formatNamed("JavaScript"), "javascript");
  // How each is styled as it's typed, and which are code.
  assert.equal(syntaxOf("plain"), null);
  assert.equal(syntaxOf("markdown"), "markdown");
  assert.equal(syntaxOf("python"), "python");
  assert.equal(syntaxOf("xml"), null);
  assert.equal(isCode("xml"), true);
  assert.deepEqual([isCode("plain"), isCode("markdown"), isCode("go")], [false, false, true]);
  assert.deepEqual(tagsOf(doc("a", { tags: ["x", 3, "", "y", "x"] })), ["x", "y"]);
  assert.deepEqual(tagsOf(doc("a", { tags: ["Home", "home", "HOME"] })), ["home"]);
  assert.deepEqual(tagsOf(doc("a", { tags: "x" })), []);
  assert.equal(formatNamed("Markdown"), "markdown");
  assert.equal(formatNamed("Any format"), undefined);
});

test("typed tags are trimmed, without blanks or repeats; the list's tags are sorted", () => {
  assert.deepEqual(parseTags(" draft, Letters,,Draft , "), ["draft", "letters"]);
  assert.deepEqual(parseTags(""), []);
  assert.deepEqual(allTags([doc("a", { tags: ["b", "a"] }), doc("b", { tags: ["c", "a"] })]), ["a", "b", "c"]);
});

test("changing the tags leaves a tag that synced in meanwhile", () => {
  assert.deepEqual(retagged(["a", "b"], ["a", "b"], ["b", "a", "c"]), ["b", "a", "c"]);
  assert.deepEqual(retagged(["a", "b", "theirs"], ["a", "b"], ["b", "mine"]), ["b", "theirs", "mine"]);
  // Gone on the other device, and added on both.
  assert.deepEqual(retagged(["b"], ["a", "b"], ["a", "b", "c"]), ["b", "c"]);
  assert.deepEqual(retagged(["a", "c"], ["a"], ["a", "c"]), ["a", "c"]);
});

test("search results, format and tag all narrow the list, which keeps its order", () => {
  const docs = [
    doc("1", { format: "markdown", tags: ["draft"] }),
    doc("2", { tags: ["draft"] }),
    doc("3", { format: "markdown" }),
  ];
  const ids = (f: Parameters<typeof shown>[1]) => shown(docs, f).map((d) => d.id);
  assert.deepEqual(ids({ found: null, format: null, tag: null }), ["1", "2", "3"]);
  assert.deepEqual(ids({ found: new Set(["3", "1"]), format: null, tag: null }), ["1", "3"]);
  assert.deepEqual(ids({ found: null, format: "markdown", tag: null }), ["1", "3"]);
  assert.deepEqual(ids({ found: null, format: "plain", tag: "draft" }), ["2"]);
  assert.deepEqual(ids({ found: new Set(["2"]), format: "markdown", tag: null }), []);
});

test("after a delete, the next document is chosen, else the one before", () => {
  const list = [doc("a"), doc("b"), doc("c")];
  assert.equal(nextAfter(list, "b"), "c");
  assert.equal(nextAfter(list, "c"), "b");
  assert.equal(nextAfter([doc("a")], "a"), null);
  assert.equal(nextAfter(list, "gone"), "a");
});
