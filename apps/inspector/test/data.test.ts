import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc, Grant } from "@idealos/sdk";
import { docJson, grantsLine, MAX_JSON, summary, typeRows } from "../src/data.ts";
import { noDataReason } from "../src/logs.ts";

const doc = (data: Record<string, unknown>): Doc => ({ id: "0190-a", type: "Note", created: 0, updated: 0, data });
const grant = (rule: object): Grant => ({ id: 1, app: "a.b", granted: 0, by: "t", ...rule }) as Grant;

test("a document's line is a naming field, else its first text, else its id", () => {
  assert.equal(summary(doc({ body: "later", title: "Groceries\nmilk" })), "Groceries");
  assert.equal(summary(doc({ count: 3, note: "  hello " })), "hello");
  assert.equal(summary(doc({ title: "", n: 1 })), "0190-a");
});

test("a document's JSON is indented and cut when long", () => {
  assert.equal(docJson(doc({ a: 1 })), '{\n  "id": "0190-a",\n  "type": "Note",\n  "data": {\n    "a": 1\n  }\n}');
  const long = docJson(doc({ text: "x".repeat(MAX_JSON * 2) }));
  assert.ok(long.length < MAX_JSON + 100 && /more characters\)$/.test(long));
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
