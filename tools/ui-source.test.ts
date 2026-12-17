import assert from "node:assert/strict";
import { test } from "node:test";

import { mkdirSync, mkdtempSync, rmSync, utimesSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { excerpt, source } from "./ui-source.ts";

/** A scratch repository with apps/x, its source, and a map whose line 1 col 1 is src/main.ts 3:5. */
function scratch(sources = ["../src/main.ts"]) {
  const repo = mkdtempSync(join(tmpdir(), "ui-source-"));
  const app = join(repo, "apps", "x");
  mkdirSync(join(app, "dist"), { recursive: true });
  mkdirSync(join(app, "src"));
  writeFileSync(join(app, "src", "main.ts"), "one\ntwo\n  label({ text: \"Hi\" }),\nfour\n");
  // AAEI: col 0, source 0, line +2, col +4.
  writeFileSync(join(app, "dist", "app.js.map"), JSON.stringify({ version: 3, sources, mappings: "AAEI" }));
  const old = new Date(Date.now() - 60_000);
  utimesSync(join(app, "src", "main.ts"), old, old);
  return { repo, app };
}

test("a bundle place leads to the source file, line and text", () => {
  const { repo, app } = scratch();
  try {
    const s = source(app, "1:1", repo);
    assert.deepEqual({ ...s, text: undefined }, { file: "src/main.ts", line: 3, col: 5, stale: false, text: undefined });
    assert.ok(s.text.startsWith("one\n"));
    assert.equal(excerpt(s, 1), "  2  two\n> 3    label({ text: \"Hi\" }),\n  4  four");
    writeFileSync(join(app, "src", "main.ts"), "changed\n");
    assert.equal(source(app, "1:1", repo).stale, true, "edited since the build");
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

test("a place in the app's sources is the place itself, no map needed", () => {
  const { repo, app } = scratch();
  try {
    writeFileSync(join(app, "dist", "sources.json"), "{}");
    // Built 30 s ago, after the source (60 s ago): an edit now is newer, even
    // where writing both takes less than the file system's clock resolution.
    const built = new Date(Date.now() - 30_000);
    utimesSync(join(app, "dist", "sources.json"), built, built);
    const s = source(app, "apps/x/src/main.ts:3:3", repo);
    assert.deepEqual({ ...s, text: undefined }, { file: "src/main.ts", line: 3, col: 3, stale: false, text: undefined });
    writeFileSync(join(app, "src", "main.ts"), "changed\n");
    assert.equal(source(app, "apps/x/src/main.ts:1:1", repo).stale, true, "edited since the build");
    assert.throws(() => source(app, "../outside.ts:1:1", repo), /outside the repository/);
    assert.throws(() => source(app, "apps/x/src/gone.ts:1:1", repo), /gone/);
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

test("a place the map doesn't know, a bad place, or a file outside the repository is refused", () => {
  const { repo, app } = scratch(["../../../../etc/passwd"]);
  try {
    assert.throws(() => source(app, "1:1", repo), /outside the repository/);
    assert.throws(() => source(app, "9:1", repo), /nothing at 9:1/);
    assert.throws(() => source(app, "x", repo), /isn't a place/);
    assert.throws(() => source(join(repo, "apps", "none"), "1:1", repo), /is missing/);
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

test("with the node's kinds, the place is the call that made it, not the last one in its arguments", () => {
  const repo = mkdtempSync(join(tmpdir(), "ui-source-"));
  const app = join(repo, "apps", "x");
  try {
    mkdirSync(join(app, "dist"), { recursive: true });
    mkdirSync(join(app, "src"));
    writeFileSync(join(app, "src", "main.ts"), 'hstack(\n  { gap: 4 },\n  button({ label: "Go" }),\n);\n');
    // Line 1 col 1 is src/main.ts 3:3, the `button(` QuickJS gives the hstack too.
    writeFileSync(join(app, "dist", "app.js.map"), JSON.stringify({ version: 3, sources: ["../src/main.ts"], mappings: "AAEE" }));
    assert.deepEqual([source(app, "1:1", repo, ["button"]).line, source(app, "1:1", repo, ["button"]).col], [3, 3]);
    assert.deepEqual([source(app, "1:1", repo, ["button", "hstack"]).line, source(app, "1:1", repo, ["button", "hstack"]).col], [1, 1]);
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});
