import assert from "node:assert/strict";
import { test } from "node:test";

import {
  clausesText,
  condition,
  filterText,
  groups,
  plan,
  queriesFrom,
  queryText,
  suggestedName,
  tagCounts,
  tagFilter,
  toggleTag,
  valueCounts,
  where,
  withoutQuery,
  withQuery,
  type SavedQuery,
} from "../src/smart-lists.ts";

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
  assert.deepEqual(on, [other, { ...tagFilter("travel"), join: "and" }]);
  assert.deepEqual(toggleTag(on, "travel"), [other]);
  // Taking away the first clause leaves the next one first, with no join.
  assert.deepEqual(toggleTag(toggleTag([tagFilter("art")], "travel"), "art"), [tagFilter("travel")]);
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

test("and binds tighter than or; clauses not filled in are skipped", () => {
  const a = tagFilter("travel");
  const b = { field: "pages", op: ">" as const, value: "2", join: "and" as const };
  const c = { field: "author", op: "=" as const, value: "Rosa", join: "or" as const };
  const blank = { field: "title", op: "=" as const, value: " ", join: "or" as const };
  assert.deepEqual(groups([a, b, blank, c]), [[a, b], [c]]);
  assert.deepEqual(where([a, b, c]), {
    $or: [{ $and: [{ tags: { $contains: "travel" } }, { pages: { $gt: 2 } }] }, { author: "Rosa" }],
  });
  assert.deepEqual(where([a]), { tags: { $contains: "travel" } });
  assert.deepEqual(where([blank]), {});
  // `exists` needs no value.
  assert.deepEqual(where([{ field: "locked", op: "exists", value: "" }]), { locked: { $exists: true } });
  assert.equal(clausesText([a, b, c]), "(tags has travel and pages > 2) or author = Rosa");
  assert.equal(clausesText([a, { ...c, join: "and" }]), "tags has travel and author = Rosa");
});

test("looking in every type asks only the types that have the fields", () => {
  const fields: Record<string, Set<string>> = {
    Document: new Set(["type", "title", "tags"]),
    Image: new Set(["type", "caption"]),
    Email: new Set(["subject", "from"]),
  };
  const of = (t: string) => fields[t];
  const pdf = { field: "type", op: "=" as const, value: "application/pdf" };
  assert.deepEqual(plan([pdf], ["Document", "Email", "Image", "Unknown"], of), [
    { type: "Document", where: { type: "application/pdf" } },
    { type: "Image", where: { type: "application/pdf" } },
  ]);
  // A type with the fields of only one group is asked that group alone.
  const tagged = { ...tagFilter("travel"), join: "and" as const };
  const fromRosa = { field: "from", op: "contains" as const, value: "Rosa", join: "or" as const };
  assert.deepEqual(plan([pdf, tagged, fromRosa], ["Document", "Email", "Image"], of), [
    { type: "Document", where: { $and: [{ type: "application/pdf" }, { tags: { $contains: "travel" } }] } },
    { type: "Email", where: { from: { $contains: "Rosa" } } },
  ]);
  // A field's path counts by its top-level field.
  assert.deepEqual(plan([{ field: "title.length", op: "exists", value: "" }], ["Document", "Email"], of), [
    { type: "Document", where: { "title.length": { $exists: true } } },
  ]);
  assert.deepEqual(plan([], ["Document"], of), []);
});

test("a field's values are counted once a document, lists item by item", () => {
  const docs = [{ data: { type: "image/jpeg" } }, { data: { type: "image/jpeg" } }, { data: { type: "application/pdf" } }, { data: { type: { x: 1 } } }, { data: { pages: 3 } }];
  assert.deepEqual(valueCounts(docs, "type"), [
    ["image/jpeg", 2],
    ["application/pdf", 1],
  ]);
  assert.deepEqual(valueCounts(docs, "pages"), [["3", 1]]);
});

test("smart lists are read back, leaving out what doesn't make sense", () => {
  const stored = [
    { name: "Trips", type: "Document", search: "lisbon", filters: [tagFilter("travel"), { field: "x", op: "nonsense", value: "" }, { field: "pages", op: ">", value: "2" }] },
    { name: "Trips", type: "Track", filters: [] },
    { name: "", type: null },
    "not a query",
    { name: "Anything", type: 3, filters: "no" },
    { name: "Either", type: null, filters: [{ ...tagFilter("a"), join: "or" }, { ...tagFilter("b"), join: "or" }, { ...tagFilter("c"), join: "nope" }] },
  ];
  assert.deepEqual(queriesFrom(stored), [
    // Saved before `or`: clauses join by `and`, and the search words are left behind.
    { name: "Trips", type: "Document", filters: [tagFilter("travel"), { field: "pages", op: ">", value: "2", join: "and" }] },
    { name: "Anything", type: null, filters: [] },
    { name: "Either", type: null, filters: [tagFilter("a"), { ...tagFilter("b"), join: "or" }, { ...tagFilter("c"), join: "and" }] },
  ]);
  assert.deepEqual(queriesFrom(null), []);
});

test("saving replaces one of the same name, or the one renamed; deleting takes it out", () => {
  const a: SavedQuery = { name: "A", type: null, filters: [] };
  const b: SavedQuery = { name: "B", type: "Document", filters: [] };
  const b2: SavedQuery = { ...b, filters: [tagFilter("new")] };
  assert.deepEqual(withQuery([a, b], b2), [a, b2]);
  assert.deepEqual(withQuery([a], b), [a, b]);
  // Renaming A to C keeps its place.
  assert.deepEqual(withQuery([a, b], { ...a, name: "C" }, "A"), [{ ...a, name: "C" }, b]);
  // Renaming A to B takes the place of A, and the old B goes: names stay unique.
  assert.deepEqual(withQuery([a, b], { ...a, name: "B" }, "A"), [{ ...a, name: "B" }]);
  assert.deepEqual(withoutQuery([a, b], "A"), [b]);
});

test("a smart list is described, and a new one gets a name from what it finds", () => {
  const q: SavedQuery = { name: "x", type: "Document", filters: [tagFilter("travel")] };
  assert.equal(queryText(q), "Document where tags has travel");
  assert.equal(queryText({ type: null, filters: [] }), "every type");
  assert.equal(suggestedName("Document", [tagFilter("travel"), { ...tagFilter("art"), join: "and" }]), "Document #travel #art");
  assert.equal(suggestedName(null, [{ field: "type", op: "=", value: "application/pdf" }]), "type = application/pdf");
  assert.equal(suggestedName("Track", []), "Track");
  assert.equal(suggestedName(null, []), "New smart list");
});

test("a list's table layout stays with it, whoever saves it", () => {
  const table = { columns: [{ field: "title" }] };
  const kept = queriesFrom([{ name: "Trips", type: "Document", filters: [], table }, { name: "Odd", type: null, filters: [], table: [1] }]);
  assert.deepEqual(kept, [{ name: "Trips", type: "Document", filters: [], table }, { name: "Odd", type: null, filters: [] }]);
  const f = { field: "pages", op: "=" as const, value: "2" };
  // Database saves only the query, under a new name: the columns stay.
  assert.deepEqual(withQuery(kept, { name: "Travel", type: "Document", filters: [f] }, "Trips")[0], { name: "Travel", type: "Document", filters: [f], table });
  // Of another type, they'd be the wrong columns.
  assert.deepEqual(withQuery(kept, { name: "Trips", type: "Email", filters: [] })[0], { name: "Trips", type: "Email", filters: [] });
});
