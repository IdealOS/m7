import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc, Grant } from "@idealos/sdk";
import { copyText, docFields, fieldsOf, grantsLine, hasFields, MAX_VALUE, summary, typeName, typeRows, valueText } from "../src/data.ts";
import { noDataReason } from "../src/logs.ts";

const doc = (data: Record<string, unknown>): Doc => ({ id: "0190-a", type: "Note", created: 0, updated: 0, data });
const grant = (rule: object): Grant => ({ id: 1, app: "a.b", granted: 0, by: "t", ...rule }) as Grant;

test("a document's line is a naming field, else its first text, else its id", () => {
  assert.equal(summary(doc({ body: "later", title: "Groceries\nmilk" })), "Groceries");
  assert.equal(summary(doc({ count: 3, note: "  hello " })), "hello");
  assert.equal(summary(doc({ title: "", n: 1 })), "0190-a");
});

test("a document's fields are a tree: its id, type and data, opening into objects and arrays", () => {
  const top = docFields(doc({ tags: ["a", "b"], "a/b~c": { x: null }, empty: {}, n: 3 }));
  assert.deepEqual(top.map((f) => [f.path, f.name]), [["/id", "id"], ["/type", "type"], ["/data", "data"]]);
  assert.deepEqual(top.map(hasFields), [false, false, true]);
  const data = fieldsOf(top[2]!);
  assert.deepEqual(data.map((f) => f.path), ["/data/tags", "/data/a~1b~0c", "/data/empty", "/data/n"], "paths are JSON Pointers");
  assert.deepEqual(data.map(hasFields), [true, true, false, false], "an empty object doesn't open");
  assert.deepEqual(fieldsOf(data[0]!).map((f) => [f.path, f.name, f.value]), [["/data/tags/0", "0", "a"], ["/data/tags/1", "1", "b"]]);
  assert.deepEqual(fieldsOf(data[3]!), []);
});

test("a field's value is copied as its text, or as indented JSON", () => {
  assert.equal(copyText("two\nlines"), "two\nlines");
  assert.equal(copyText(3), "3");
  assert.equal(copyText(null), "null");
  assert.equal(copyText({ a: [1] }), '{\n  "a": [\n    1\n  ]\n}');
});

test("a field's value reads as a line, and its type as JSON's", () => {
  assert.equal(valueText("Groceries\nmilk"), "Groceries …");
  assert.equal(valueText("x".repeat(MAX_VALUE * 2)), `${"x".repeat(MAX_VALUE)}…`);
  assert.equal(valueText(3.5), "3.5");
  assert.equal(valueText(null), "null");
  assert.equal(valueText(false), "false");
  assert.equal(valueText([1]), "[1 item]");
  assert.equal(valueText({ a: 1, b: 2 }), "{2 fields}");
  assert.deepEqual([null, [], {}, "", 0, true].map(typeName), ["null", "array", "object", "string", "number", "boolean"]);
});

test("grants read as capabilities and types with their access", () => {
  assert.match(grantsLine([]), /only what it created/);
  assert.equal(
    grantsLine([
      grant({ capability: "network" }),
      grant({ type: "Photo", access: ["read"], filter: { album: "Family" } }),
      grant({ type: "*", access: ["read"] }),
    ]),
    "Grants: network · Photo: read (some) · every type: read",
  );
});

test("types are sorted by name with their counts", () => {
  assert.deepEqual(typeRows({ Photo: 2, Note: 5 }), [
    { type: "Note", count: 5 },
    { type: "Photo", count: 2 },
  ]);
});

test("only an app's window has data of its own", () => {
  const w = (owner?: string) => ({
    window: 1,
    owner,
    title: "t",
    rect: { x: 0, y: 0, w: 1, h: 1 },
    workspace: 0,
    active: false,
    memory: { nodes: 0, buffer: 0, images: 0, surfaces: 0 },
  });
  assert.equal(noDataReason(w("org.idealos.notes")), "");
  assert.match(noDataReason(w("conn:2")), /run by hand/);
  assert.match(noDataReason(w()), /system service/);
});
