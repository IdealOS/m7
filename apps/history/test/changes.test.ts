import assert from "node:assert/strict";
import { test } from "node:test";

import type { ChangeKind, TimelineEntry, VersionInfo } from "@idealos/sdk";
import { appNames, aroundChange, changesOf, deletionOf, detail, fieldRows, headline, makerName, merged, RUN_GAP, typeName, valueText, versionBefore, versionsOf } from "../src/changes.ts";

const NOTES = "org.idealos.notes";
const entry = (id: number, at: number, more: Partial<TimelineEntry> & { doc?: string; kind?: ChangeKind } = {}): TimelineEntry => {
  const { doc = "a", kind = "update", ...rest } = more;
  return { id, at, origin: NOTES, docs: [{ id: doc, type: "Note", title: `Note ${doc}`, kind }], count: 1, ...rest };
};
const version = (change_set: number, kind: ChangeKind, more: Partial<VersionInfo> = {}): VersionInfo => ({ change_set, at: change_set * RUN_GAP * 2, origin: NOTES, kind, pinned: false, ...more });

test("a run of edits to one document is one row, whatever its length", () => {
  const rows = changesOf([entry(5, 5 * RUN_GAP), entry(4, 4 * RUN_GAP), entry(3, 3 * RUN_GAP), entry(2, RUN_GAP)]);
  assert.deepEqual(rows.map((r) => [r.first, r.last, r.edits, r.at]), [
    [3, 5, 3, 5 * RUN_GAP],
    [2, 2, 1, RUN_GAP],
  ]);
});

test("another document, app, kind or an undo ends a run", () => {
  const edits = (more: Parameters<typeof entry>[2]) => changesOf([entry(3, 3), entry(2, 2, more), entry(1, 1)]).length;
  assert.equal(edits({}), 1);
  for (const more of [{ doc: "b" }, { origin: "maild" }, { kind: "create" as const }, { undoes: 1 }, { undone: true }]) assert.equal(edits(more), 3, JSON.stringify(more));
});

test("a run undone as one is still one row", () => {
  const [run, ...rest] = changesOf([entry(3, 3, { undone: true }), entry(2, 2, { undone: true })]);
  assert.deepEqual([run!.edits, run!.undone, rest.length], [2, true, 0]);
});

test("a run that goes on keeps its key, so it stays chosen", () => {
  assert.equal(changesOf([entry(3, 3), entry(2, 2)])[0]!.key, changesOf([entry(4, 4), entry(3, 3), entry(2, 2)])[0]!.key);
});

test("new entries go before the older ones known, in place of those they repeat", () => {
  const known = [entry(3, 3), entry(2, 2), entry(1, 1)];
  assert.deepEqual(merged([entry(4, 4), entry(3, 3, { undone: true })], known).map((e) => [e.id, e.undone ?? false]), [[4, false], [3, true], [2, false], [1, false]]);
  assert.deepEqual(merged([], known), known);
});

test("a document's versions, newest first, say which are undone", () => {
  const doc = { id: "a", type: "Note", title: "Trip", deleted: false };
  const base = [version(1, "create"), version(2, "update", { undone: true }), version(3, "update", { undoes: 2 })];
  assert.deepEqual(versionsOf(doc, base).map((c) => c.undone), [false, true, false]);
  assert.deepEqual(versionsOf(doc, base).map((c) => c.last), [3, 2, 1]);
});

test("rows say what was done, to what and by whom", () => {
  const names = appNames([{ id: "x", type: "App", created: 0, updated: 0, data: { id: NOTES, name: "Notes" } }]);
  const [one] = changesOf([entry(1, 1)]);
  assert.equal(headline(one!), "Edited Note a");
  assert.equal(detail(one!, names), "Note · Notes");
  assert.equal(detail({ ...one!, edits: 4 }, names), "Note · Notes · 4 edits");
  const photo = (id: string) => ({ id, type: "Photo", title: id, kind: "create" as const });
  const [many] = changesOf([entry(1, 1, { docs: ["a", "b", "c", "d", "e"].map(photo), count: 312, origin: "importd" })]);
  assert.equal(headline(many!, "en"), "Added 312 photos");
  assert.equal(detail(many!, names), "Import");
  const [mixed] = changesOf([entry(1, 1, { docs: [photo("a"), { id: "n", type: "Note", kind: "update" }], count: 2 })]);
  assert.equal(headline(mixed!, "en"), "Changed 2 items");
  const [undo] = changesOf([entry(2, 2, { undoes: 1 })]);
  assert.equal(headline(undo!), "Undid a change to Note a");
  const gone = deletionOf({ id: "a", type: "TextDocument", at: 1, origin: NOTES, change_set: 9 });
  assert.equal(headline(gone), "Deleted Untitled text document");
  assert.equal(makerName("conn 4", names), "Command line");
  assert.equal(makerName("org.example.my-app", names), "My app");
  assert.equal(typeName("PageVisit"), "Page visit");
});

test("values in words", () => {
  assert.equal(valueText(true), "Yes");
  assert.equal(valueText(3.5), "3.5");
  assert.equal(valueText(""), null);
  assert.equal(valueText([]), null);
  assert.equal(valueText(["a", 2]), "a, 2");
  assert.equal(valueText({ $blob: "ab" }), "A file");
  assert.match(valueText(1_796_040_000_000, "en-GB")!, /2026/);
});

test("a long text is cut to where it changed", () => {
  const [was, is] = aroundChange(`${"a".repeat(500)}old${"b".repeat(500)}`, `${"a".repeat(500)}new${"b".repeat(500)}`);
  assert.equal(was, `…${"a".repeat(60)}old${"b".repeat(60)}…`);
  assert.equal(is, `…${"a".repeat(60)}new${"b".repeat(60)}…`);
  assert.deepEqual(aroundChange("one two", "one three"), ["one two", "one three"]);
  assert.deepEqual(aroundChange("", "x"), [null, "x"]);
  assert.deepEqual(aroundChange("aa", "aaa"), ["aa", "aaa"]);
});

test("fields that came or went have one side", () => {
  assert.deepEqual(fieldRows([{ path: "dueDate", after: "2026-12-04" }, { path: "from.name", before: "Rosa" }]), [
    { field: "Due date", before: null, after: "2026-12-04" },
    { field: "From name", before: "Rosa", after: null },
  ]);
});

test("a change is compared with the version before it, if that's kept", () => {
  const all = [version(1, "create"), version(4, "update"), version(6, "update")];
  assert.deepEqual(versionBefore(all, { first: 6 }), { from: 4, lost: false });
  assert.deepEqual(versionBefore(all, { first: 1 }), { from: 0, lost: false });
  assert.deepEqual(versionBefore(all.slice(1), { first: 4 }), { from: 0, lost: true });
});
