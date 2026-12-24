// Converting plain-text notes to Markdown, once.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import { convertNotes, TO_CONVERT, type NotesDb } from "../src/convert.ts";

/** Documents in memory, with as much of the database's queries as this needs. */
function memory(notes: Record<string, unknown>[]) {
  let clock = 1000;
  let n = 0;
  const docs: Doc[] = [];
  const add = (type: string, data: Record<string, unknown>) => {
    const d: Doc = { id: `${type}${++n}`, type, created: ++clock, updated: clock, data: structuredClone(data) };
    docs.push(d);
    return d;
  };
  notes.forEach((data) => add("TextDocument", data));
  const holds = (d: Doc, where: Record<string, unknown>): boolean =>
    Object.entries(where).every(([k, v]) => {
      if (k === "$or") return (v as Record<string, unknown>[]).some((w) => holds(d, w));
      if (k === "$id") return d.id === v;
      if (typeof v === "object" && v !== null && "$exists" in v) return k in d.data === v.$exists;
      return d.data[k] === v;
    });
  let updatesLeft = Infinity;
  const db: NotesDb = {
    query: async (q) => {
      const found = docs.filter((d) => d.type === q.type && holds(d, q.where));
      if (q.orderBy) found.sort((a, b) => a.updated - b.updated);
      return structuredClone(found.slice(0, q.limit));
    },
    put: async (type, data) => structuredClone(add(type, data)),
    update: async (id, patch) => {
      if (updatesLeft-- <= 0) throw new Error("the app was closed");
      const d = docs.find((x) => x.id === id)!;
      Object.assign(d.data, structuredClone(patch));
      d.updated = ++clock;
      return structuredClone(d);
    },
  };
  const note = (title: string) => docs.find((d) => d.data.title === title)!;
  return {
    db,
    docs,
    note,
    add,
    formats: () => Object.fromEntries(docs.filter((d) => d.type === "TextDocument").map((d) => [d.data.title, d.data.format])),
    newestFirst: () => docs.filter((d) => d.type === "TextDocument").sort((a, b) => b.updated - a.updated).map((d) => d.data.title),
    closeAfter: (updates: number) => (updatesLeft = updates),
  };
}

test("plain notes become Markdown, their text and order as they were", async () => {
  const m = memory([
    { title: "a", body: "# not a heading before", format: "plain" },
    { title: "b", body: "* two\r\n", tags: ["x"] },
    { title: "c", body: "", format: "plain" },
  ]);
  await m.db.update(m.note("a").id, { body: "changed last" });
  const order = m.newestFirst();
  assert.deepEqual(order, ["a", "c", "b"]);
  assert.equal(await convertNotes(m.db), 3);
  assert.deepEqual(m.formats(), { a: "markdown", b: "markdown", c: "markdown" });
  assert.deepEqual(m.newestFirst(), order);
  assert.deepEqual(m.note("a").data, { title: "a", body: "changed last", format: "markdown" });
  assert.deepEqual(m.note("b").data, { title: "b", body: "* two\r\n", tags: ["x"], format: "markdown" });
});

test("other formats, files on servers and imported documents are left alone", async () => {
  const m = memory([
    { title: "code", format: "rust" },
    { title: "markdown", format: "markdown" },
    { title: "server", format: "plain", remote: { server: "s", path: "/etc/hosts", hash: "00" } },
    { title: "imported", format: "plain", source: { hash: "00" } },
  ]);
  const before = structuredClone(m.docs);
  assert.equal(await convertNotes(m.db), 0);
  assert.deepEqual(m.docs.slice(0, 4), before);
});

test("it's done once: a note set back to plain, and a new one, stay plain", async () => {
  const m = memory([{ title: "a", format: "plain" }]);
  await convertNotes(m.db);
  await m.db.update(m.note("a").id, { format: "plain" });
  m.add("TextDocument", { title: "new", format: "plain" });
  assert.equal(await convertNotes(m.db), 0);
  assert.deepEqual(m.formats(), { a: "plain", new: "plain" });
  assert.equal(m.docs.filter((d) => d.data.key === TO_CONVERT).length, 1);
});

test("one cut short is finished the next time, wherever it stopped", async () => {
  // Each note is two updates: its own, and taking it off the list.
  for (let updates = 0; updates < 8; updates++) {
    const m = memory(["a", "b", "c", "d"].map((title) => ({ title, format: "plain" })));
    m.closeAfter(updates);
    await assert.rejects(convertNotes(m.db), /closed/);
    m.closeAfter(Infinity);
    const done = Math.floor(updates / 2);
    // Meanwhile: one that's done is set back, one still to do is deleted, and there's a new one.
    if (done > 0) await m.db.update(m.note("a").id, { format: "plain" });
    m.docs.splice(m.docs.indexOf(m.note("d")), 1);
    m.add("TextDocument", { title: "new", format: "plain" });
    await convertNotes(m.db);
    assert.deepEqual(m.formats(), { a: done > 0 ? "plain" : "markdown", b: "markdown", c: "markdown", new: "plain" }, `after ${updates}`);
    assert.equal(await convertNotes(m.db), 0);
  }
});
