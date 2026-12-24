import assert from "node:assert/strict";
import { test } from "node:test";

import { commonFields, commonValues, listFields, matching, schemaFields } from "../src/suggest.ts";

const documentSchema = {
  properties: {
    blob: { "x-kind": "blob" },
    type: { enum: ["application/pdf"] },
    title: { type: "string" },
    tags: { type: "array", items: { type: "string" } },
    kinds: { type: "array", items: { enum: ["a", "b"] } },
  },
};

test("a schema gives its fields, without blobs, and the values it lists", () => {
  const f = schemaFields(documentSchema);
  assert.deepEqual([...f.fields], ["type", "title", "tags", "kinds"]);
  assert.deepEqual([...f.enums], [
    ["type", ["application/pdf"]],
    ["kinds", ["a", "b"]],
  ]);
  assert.deepEqual([...schemaFields(null).fields], []);
});

test("a list asks for the titles and a schema's fields, but not whole bodies", () => {
  const email = schemaFields({ properties: { subject: {}, date: {}, text: {}, html: {} } });
  assert.deepEqual(listFields(["title", "subject"], email), ["title", "subject", "date"]);
  assert.deepEqual(listFields(["title"], undefined), [], "no schema: whole documents");
});

test("common fields come first: in the most types, then the most documents", () => {
  const schemas: Record<string, ReturnType<typeof schemaFields>> = {
    Document: schemaFields(documentSchema),
    Image: schemaFields({ properties: { type: {}, caption: {} } }),
    Empty: schemaFields({ properties: { nothing: {} } }),
  };
  const fields = commonFields(
    [
      ["Document", 3],
      ["Image", 10],
      ["Empty", 0],
    ],
    (t) => schemas[t],
  );
  assert.deepEqual(fields, ["type", "caption", "kinds", "tags", "title"]);
});

test("values listed by a schema come first, then the most used, each once", () => {
  assert.deepEqual(
    commonValues(["application/pdf"], [
      ["image/jpeg", 9],
      ["application/pdf", 3],
    ]),
    ["application/pdf", "image/jpeg"],
  );
});

test("what's typed picks options that start with it, then those with it inside", () => {
  const options = ["title", "tags", "subject", "attachments", "type"];
  assert.deepEqual(matching(options, "t", 10), ["title", "tags", "type", "subject", "attachments"]);
  assert.deepEqual(matching(options, "TA", 10), ["tags", "attachments"]);
  assert.deepEqual(matching(options, "", 2), ["title", "tags"]);
  // An option typed in full has been chosen: nothing more to offer.
  assert.deepEqual(matching(options, "tags", 10), []);
});
