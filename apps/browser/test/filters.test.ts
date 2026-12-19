import assert from "node:assert/strict";
import { test } from "node:test";

import {
  condition,
  filterText,
  queriesFrom,
  queryText,
  suggestedName,
  tagCounts,
  tagFilter,
  toggleTag,
  withoutQuery,
  withQuery,
  type SavedQuery,
} from "../src/filters.ts";

test("a filter row becomes the query language's condition", () => {
  assert.deepEqual(condition({ field: "pages", op: ">", value: "3" }), { pages: { $gt: 3 } });
  assert.deepEqual(condition({ field: "title", op: "=", value: "Trip" }), { title: "Trip" });
  assert.deepEqual(condition({ field: "locked", op: "exists", value: "false" }), { locked: { $exists: false } });
});

test("a tag is looked for as text, even one that reads as a number", () => {
  assert.deepEqual(condition(tagFilter("2026")), { tags: { $contains: "2026" } });
  assert.deepEqual(condition({ field: "tags", op: "contains", value: "2026" }), { tags: { $contains: 2026 } });
  assert.equal(filterText(tagFilter("travel")), "tags has travel");
  assert.equal(filterText({ field: "author", op: "exists", value: "" }), "author exists");
});

test("picking a tag adds its filter, and picking it again takes it away", () => {
  const other = { field: "pages", op: ">" as const, value: "2" };
  const on = toggleTag([other], "travel");
  assert.deepEqual(on, [other, tagFilter("travel")]);
  assert.deepEqual(toggleTag(on, "travel"), [other]);
});

test("tags are counted once a document, most used first", () => {
  const docs = [
    { data: { tags: ["travel", "lisbon", "travel"] } },
    { data: { tags: ["travel", "  ", 3] } },
    { data: { tags: "not a list" } },
    { data: {} },
    { data: { tags: ["art"] } },
  ];
  assert.deepEqual(tagCounts(docs), [
    ["travel", 2],
    ["art", 1],
    ["lisbon", 1],
  ]);
});

test("saved queries are read back, leaving out what doesn't make sense", () => {
  const stored = [
    { name: "Trips", type: "Document", search: "lisbon", filters: [tagFilter("travel"), { field: "x", op: "nonsense", value: "" }] },
    { name: "Trips", type: "Track", search: "", filters: [] },
    { name: "", type: null },
    "not a query",
    { name: "Anything", type: 3, filters: "no" },
  ];
  assert.deepEqual(queriesFrom(stored), [
    { name: "Trips", type: "Document", search: "lisbon", filters: [tagFilter("travel")] },
    { name: "Anything", type: null, search: "", filters: [] },
  ]);
  assert.deepEqual(queriesFrom(null), []);
});

test("saving under a name that's there replaces it in place; deleting takes it out", () => {
  const a: SavedQuery = { name: "A", type: null, search: "", filters: [] };
  const b: SavedQuery = { name: "B", type: "Document", search: "", filters: [] };
  const b2: SavedQuery = { ...b, search: "new" };
  assert.deepEqual(withQuery([a, b], b2), [a, b2]);
  assert.deepEqual(withQuery([a], b), [a, b]);
  assert.deepEqual(withoutQuery([a, b], "A"), [b]);
});

test("a saved query is described, and a new one gets a name from what it finds", () => {
  const q: SavedQuery = { name: "x", type: "Document", search: " lisbon ", filters: [tagFilter("travel")] };
  assert.equal(queryText(q), 'Document, "lisbon", tags has travel');
  assert.equal(queryText({ ...q, type: null, search: "", filters: [] }), "every type");
  assert.equal(suggestedName("Document", "", [tagFilter("travel"), tagFilter("art")]), "Document #travel #art");
  assert.equal(suggestedName(null, "lisbon", []), '"lisbon"');
  assert.equal(suggestedName("Track", "", []), "Track");
  assert.equal(suggestedName(null, "", []), "Everything");
});
