import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { cellText, columnKey, computedText, computer, fieldsOf, fieldTitle, firstColumns, layoutFrom, neededFields, sortComputed, valueAt, withColumn } from "../src/columns.ts";

const doc = (data: Record<string, unknown>, id = "d1"): Doc => ({ id, type: "Book", created: 1, updated: 2, data });
const schema = (type: string): unknown => JSON.parse(readFileSync(new URL(`../../../schemas/${type}.json`, import.meta.url), "utf8"));

test("a new column goes before the times at the end", () => {
  const keys = (paths: string[]) => withColumn(paths.map((field) => ({ field })), { title: "Hours", formula: "pages / 40" }).map(columnKey);
  assert.deepEqual(keys(["title", "$updated", "$created"]), ["title", "=Hours", "$updated", "$created"]);
  assert.deepEqual(keys(["$updated", "title"]), ["$updated", "title", "=Hours"]);
});

test("a type's fields come from its schema, with what names it first", () => {
  const fields = fieldsOf(schema("Track"), []);
  const at = (p: string) => fields.find((f) => f.path === p);
  assert.equal(fields[0]!.path, "title");
  assert.deepEqual(at("title"), { path: "title", kind: "text", required: true });
  assert.deepEqual(at("rating"), { path: "rating", kind: "number", whole: true });
  assert.equal(at("lastPlayed")!.kind, "time");
  assert.equal(at("replayGain.trackGain")!.kind, "number");
  assert.equal(at("audio"), undefined, "a file's bytes aren't a column");
  assert.deepEqual(fields.slice(-2).map((f) => f.path), ["$updated", "$created"]);
  assert.deepEqual(fieldsOf(schema("Document"), []).find((f) => f.path === "tags"), { path: "tags", kind: "list" });
  assert.deepEqual(firstColumns(fields).map(columnKey), ["title", "artist", "album", "albumArtist", "trackNumber", "$updated"]);
});

test("a type with no schema has the fields its documents do", () => {
  const fields = fieldsOf(undefined, [doc({ pages: 3, name: "A", mixed: 1 }), doc({ pages: 4, name: "B", mixed: "x", at: { $blob: "ff" } })]);
  assert.deepEqual(fields.slice(0, 3), [
    { path: "name", kind: "text" },
    { path: "pages", kind: "number" },
    { path: "mixed", kind: "other" },
  ]);
});

test("a stored layout keeps the columns that make sense", () => {
  const columns = [{ field: "title", width: 200 }, { field: "title" }, { title: "Minutes", formula: "duration / 60" }, { title: " ", formula: "1" }, 7];
  assert.deepEqual(layoutFrom({ columns, sort: { key: "=Minutes", dir: "desc" } }), {
    columns: [{ field: "title", width: 200 }, { title: "Minutes", formula: "duration / 60" }],
    sort: { key: "=Minutes", dir: "desc" },
  });
  assert.deepEqual(layoutFrom({ columns: [{ field: "a", width: 2 }], sort: { key: "gone", dir: "asc" } }), { columns: [{ field: "a" }] });
  assert.equal(layoutFrom({ columns: [] }), null);
  assert.equal(layoutFrom("x"), null);
});

test("a query asks for the fields the columns and their formulas use, never for whole documents", () => {
  assert.deepEqual(neededFields([{ field: "from.name" }, { title: "T", formula: "price * count" }, { field: "$updated" }]), ["count", "from", "price"]);
  assert.notEqual(neededFields([{ field: "$updated" }, { title: "Bad", formula: "1 +" }]).length, 0);
});

test("computed cells, and sorting by them", () => {
  const cell = computer("price * count");
  const docs = [doc({ price: 2, count: 5 }, "ten"), doc({ price: "x", count: 1 }, "wrong"), doc({ price: 3, count: 1 }, "three"), doc({ count: 1 }, "none")];
  assert.deepEqual(docs.map((d) => computedText(cell(d, 0))), ["10", '"x" isn\'t a number.', "3", ""]);
  const order = (dir: "asc" | "desc") => sortComputed(docs, (d) => cell(d, 0), dir).map((d) => d.id);
  assert.deepEqual(order("asc"), ["none", "three", "ten", "wrong"]);
  assert.deepEqual(order("desc"), ["ten", "three", "none", "wrong"]);
  assert.deepEqual(computer("1 +")(docs[0]!, 0), { problem: "It ends too soon." });
});

test("cells read briefly, and titles as words", () => {
  const time = (ms: number) => `t${ms}`;
  assert.equal(cellText("two\nlines", "text", time), "two lines");
  assert.equal(cellText(5, "time", time), "t5");
  assert.equal(cellText(["a", "b"], "list", time), "a, b");
  assert.equal(cellText([{}, {}], "other", time), "2 items");
  assert.equal(cellText({ $link: "x" }, "other", time), "Link");
  assert.equal(cellText(undefined, "text", time), "");
  assert.equal(fieldTitle("playCount"), "Play count");
  assert.equal(fieldTitle("from.name"), "From name");
  assert.equal(valueAt(doc({ from: { name: "Rosa" } }), "from.name"), "Rosa");
  assert.equal(valueAt(doc({ from: null }), "from.name"), undefined);
});
