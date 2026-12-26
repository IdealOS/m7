// The web host's pieces that need no browser: the in-memory database's queries
// and live queries, the style dialect's translation, seeding a setup, and which
// files the server hands out.

import assert from "node:assert/strict";
import { mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import { type Doc, MemDb, matches, mergePatch } from "./page/db.ts";
import { chord, color, gradient, length, padding, size, toCss } from "./page/style.ts";
import { SEEDED, docId, hash, seed } from "./seed.ts";
import { appInfo, appNames, asModule, parseArgs, servedFile } from "./serve.ts";

const doc = (id: string, data: Record<string, unknown>, created = 0): Doc => ({ id, type: "Note", created, updated: created, data });

test("where: equality keeps types apart, and null matches a missing field", () => {
  const d = doc("a", { n: 1, b: true, s: "x", tags: ["red", "blue"], from: { name: "Rosa" } });
  assert.ok(matches(d, { n: 1 }));
  assert.ok(!matches(d, { n: "1" }));
  assert.ok(!matches(d, { b: 1 }));
  assert.ok(matches(d, { missing: null }));
  assert.ok(matches(d, { "from.name": "Rosa" }));
  assert.ok(matches(d, { tags: { $contains: "red" } }));
  assert.ok(!matches(d, { tags: { $contains: "green" } }));
  assert.ok(matches(d, { n: { $gte: 1, $lt: 2 } }));
  assert.ok(matches(d, { s: { $in: ["x", "y"] } }));
  assert.ok(matches(d, { s: { $nin: ["y"] } }));
  assert.ok(matches(d, { missing: { $exists: false } }));
  assert.ok(matches(d, { $or: [{ n: 2 }, { s: "x" }] }));
  assert.ok(!matches(d, { $not: { s: "x" } }));
  assert.ok(matches(d, { $id: ["a", "b"] }));
  assert.throws(() => matches(d, { $nope: 1 }), /unknown filter operator/);
});

test("where: links to and from a document", () => {
  const db = new MemDb(() => 1000);
  db.load([doc("album", {}), { ...doc("track", { album: { $link: "album" } }), type: "Track" }]);
  assert.deepEqual(db.query({ type: "Track", where: { $linksTo: "album" } }).map((d) => d.id), ["track"]);
  assert.deepEqual(db.query({ type: "Note", where: { $linkedFrom: "track" } }).map((d) => d.id), ["album"]);
  assert.deepEqual(db.query({ type: "Track", where: { album: { $link: "album" } } }).map((d) => d.id), ["track"]);
});

test("query orders, pages and picks fields", () => {
  const db = new MemDb();
  db.load([doc("a", { n: 2, t: "x" }, 1), doc("b", { n: 1, t: "y" }, 2), doc("c", { t: "z" }, 3), doc("d", { n: 1, t: "w" }, 4)]);
  assert.deepEqual(db.query({ type: "Note", orderBy: [["n", "asc"]] }).map((d) => d.id), ["c", "b", "d", "a"]);
  assert.deepEqual(db.query({ type: "Note", orderBy: [["n", "desc"]] }).map((d) => d.id), ["a", "d", "b", "c"], "ties newest first");
  assert.deepEqual(db.query({ type: "Note", orderBy: [["$created", "desc"]], limit: 2, offset: 1 }).map((d) => d.id), ["c", "b"]);
  assert.deepEqual(db.query({ type: "Note", where: { $id: "a" }, fields: ["t"] })[0]!.data, { t: "x" });
});

test("writes: create, merge-patch update, splice, delete and undo", () => {
  let now = 5000;
  const db = new MemDb(() => now);
  const made = db.create("Note", { title: "Hi", body: "abc", meta: { a: 1, b: 2 } });
  now = 6000;
  const changed = db.update(made.id, { meta: { a: null, c: 3 }, title: "Hey" });
  assert.deepEqual(changed.data, { title: "Hey", body: "abc", meta: { b: 2, c: 3 } });
  assert.equal(changed.updated, 6000);
  db.splice(made.id, "body", 1, 1, "XY");
  assert.equal(db.get(made.id).data.body, "aXYc");
  const removed = db.remove(made.id);
  assert.throws(() => db.get(made.id), /no document/);
  db.undo(removed);
  assert.equal(db.get(made.id).data.body, "aXYc");
  assert.deepEqual(mergePatch({ a: [1] }, { a: [2, 3] }), { a: [2, 3] });
});

test("a live query hears its result, then each change after the write", async () => {
  const db = new MemDb();
  db.load([doc("a", { done: false })]);
  const parts: { kind: string; docs: Doc[] }[] = [];
  const stop = db.watch({ type: "Note", where: { done: false } }, (p) => parts.push(p as { kind: string; docs: Doc[] }));
  assert.deepEqual(parts.map((p) => p.docs.length), [1]);
  db.create("Note", { done: false });
  assert.equal(parts.length, 1, "parts come after the write's answer");
  await Promise.resolve();
  assert.deepEqual(parts.map((p) => p.docs.length), [1, 2]);
  db.update("a", { done: true });
  await Promise.resolve();
  assert.deepEqual(parts.map((p) => p.docs.length), [1, 2, 1]);
  stop();
  db.create("Note", { done: false });
  await Promise.resolve();
  assert.equal(parts.length, 3);
});

test("the style dialect: states, themes and scopes", () => {
  assert.equal(toCss("button:pressed { color: red }"), "button:active { color: red }");
  assert.equal(toCss(".list-row:selected, .x:odd {}"), ".list-row[data-selected], .x[data-odd] {}");
  assert.equal(toCss("@dark { :root { --a: 1 } }"), "@media (prefers-color-scheme: dark) { :root { --a: 1 } }");
  assert.equal(toCss("@dark { a {} } @light { b {} }", undefined, "dark"), "@media all { a {} } @media not all { b {} }");
  assert.equal(toCss(":root { --a: 1 } .b {}", '[data-window="2"]'), '@scope ([data-window="2"]) {\n:scope { --a: 1 } .b {}\n}');
});

test("props as CSS", () => {
  assert.equal(color("$accent"), "var(--accent)");
  assert.equal(color("#fff"), "#fff");
  assert.equal(color(""), undefined);
  assert.equal(size(12), "12px");
  assert.equal(size("50%"), "50%");
  assert.equal(size("fill"), undefined);
  assert.equal(padding([4, 8]), "4px 8px");
  assert.equal(padding([1, 2, 3]), undefined);
  assert.equal(padding("0.5rem"), "0.5rem");
  assert.equal(padding([4, "1rem"]), "4px 1rem");
  assert.equal(padding([4, "wide"]), undefined);
  assert.equal(length("8px"), "8px");
  assert.equal(length("2em"), undefined);
  assert.equal(gradient("#000", "#fff", undefined, undefined), "linear-gradient(180deg, #000, #fff)");
  assert.equal(gradient("#000", ["$accent", "red", "blue"], "radial", 0), "radial-gradient(var(--accent), red, blue)");
});

test("key events as the keymap's chords", () => {
  const e = (key: string, code: string, mods: Partial<Record<"metaKey" | "ctrlKey" | "altKey" | "shiftKey", boolean>> = {}) => ({
    key,
    code,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    ...mods,
  });
  assert.equal(chord(e("Z", "KeyZ", { metaKey: true, shiftKey: true })), "Mod+Shift+Z");
  assert.equal(chord(e("π", "KeyP", { altKey: true })), "Alt+P");
  assert.equal(chord(e("ArrowUp", "ArrowUp", { ctrlKey: true })), "Sys+Up");
  assert.equal(chord(e(" ", "Space")), "Space");
});

test("seeding a setup: ids and times as app-shot gives them, blobs and links", () => {
  const dir = mkdtempSync(join(tmpdir(), "web-host-"));
  writeFileSync(join(dir, "a.txt"), "file bytes");
  const { docs, blobs } = seed(
    {
      docs: [
        { type: "Album", as: "dawn", data: { title: "Dawn", cover: { $blob: { file: "a.txt" } } } },
        { type: "Track", data: { album: { $link: "@dawn" }, notes: { $blob: { text: "hi" } }, art: { $cached: { text: "c" } } } },
      ],
      steps: ["Dawn"],
    },
    dir,
  );
  assert.equal(docs[0]!.id, docId(0));
  assert.equal(docs[1]!.id, "01960000-0000-7000-8000-000000000002");
  assert.equal(docs[1]!.created, SEEDED + 60_000);
  assert.deepEqual(docs[1]!.data.album, { $link: docId(0) });
  const fileHash = hash(Buffer.from("file bytes"));
  assert.deepEqual(docs[0]!.data.cover, { $blob: fileHash });
  assert.equal(docs[1]!.data.art, hash(Buffer.from("c")));
  assert.equal(blobs.get(fileHash)!.name, "a.txt");
  assert.equal(blobs.size, 3);
  assert.throws(() => seed({ docs: [{ type: "T", data: { x: { $link: "@nope" } } }] }, dir), /no document made "as": "nope"/);
});

test("the server serves only the folders apps load from", () => {
  assert.ok(servedFile("/sdk/src/ui.ts")?.endsWith("sdk/src/ui.ts"));
  assert.ok(servedFile("/apps/clock/src/main.ts"));
  assert.equal(servedFile("/apps/../tools/build-app.ts"), null);
  assert.equal(servedFile("/apps/%2e%2e/Cargo.toml"), null);
  assert.equal(servedFile("/Cargo.toml"), null);
  assert.equal(servedFile("/crates/protocol/src/scene.rs"), null);
  assert.equal(servedFile("/sdk/src/nope.ts"), null);
});

test("modules as the browser runs them", () => {
  assert.equal(asModule("a.ts", "const x: number = 1;").trim(), "const x         = 1;");
  assert.equal(asModule("a.css", "a { color: red }"), 'export default "a { color: red }";\n');
});

test("every app has what the page needs to run it", () => {
  const names = appNames();
  assert.ok(names.includes("clock"));
  for (const name of names) {
    const info = appInfo(name);
    assert.ok(info.manifest.id, `${name} has an id`);
    assert.equal(info.main, `/apps/${name}/src/main.ts`);
  }
  assert.ok(appInfo("clock").setups.includes("default"));
  assert.equal(appInfo("clock").setups[0], "default");
});

test("the command line: an app, test data of your own, and opening the browser", () => {
  const dir = mkdtempSync(join(tmpdir(), "web-host-"));
  writeFileSync(join(dir, "testdata.json"), JSON.stringify({ docs: [{ type: "ClockAlarm", data: { time: "07:00" } }] }));
  assert.deepEqual(parseArgs([]), { port: 8710, open: false });
  assert.deepEqual(parseArgs(["--app", "clock", "--data", "testdata.json", "--open", "--port", "9000"], dir), {
    port: 9000,
    app: "clock",
    data: join(dir, "testdata.json"),
    open: true,
  });
  assert.throws(() => parseArgs(["--app", "nope"]), /no app named nope/);
  assert.throws(() => parseArgs(["--data", "missing.json"], dir), /no file/);
  assert.throws(() => parseArgs(["--open"]), /--open needs --app/);
  writeFileSync(join(dir, "bad.json"), JSON.stringify({ docs: [{ data: {} }] }));
  assert.throws(() => parseArgs(["--data", "bad.json"], dir), /has no type/);
});
