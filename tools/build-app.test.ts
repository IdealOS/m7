import assert from "node:assert/strict";
import { test } from "node:test";

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

import { assets, esbuildArgs, helpAssets, manifest } from "./build-app.ts";

test("the manifest comes from package.json's idealos section", () => {
  const m = manifest(JSON.stringify({ version: "1.2.0", idealos: { id: "org.idealos.notes", name: "Notes", autostart: true } }));
  assert.deepEqual(m, { id: "org.idealos.notes", name: "Notes", version: "1.2.0", autostart: true });
  assert.equal(manifest(JSON.stringify({ idealos: { id: "a.b", name: "X" } })).autostart, false);
});

test("opens passes through, and must be a list of document types", () => {
  const m = manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", opens: ["Document"] } }));
  assert.deepEqual(m.opens, ["Document"]);
  assert.equal(manifest(JSON.stringify({ idealos: { id: "a.b", name: "X" } })).opens, undefined);
  for (const bad of ["Document", ["9lives"], ["a b"], [7]]) {
    assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", opens: bad } })), /document types/);
  }
});

test("permissions pass through, and must be a list of rules", () => {
  const rules = [{ type: "Note", access: ["read", "create"] }, { capability: "network" }];
  const m = manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", permissions: rules } }));
  assert.deepEqual(m.permissions, rules);
  assert.equal(manifest(JSON.stringify({ idealos: { id: "a.b", name: "X" } })).permissions, undefined);
  assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", permissions: ["read:Note"] } })), /list of rules/);
});

test("category passes through, and must be a short name", () => {
  const m = manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", category: "Games" } }));
  assert.equal(m.category, "Games");
  assert.equal(manifest(JSON.stringify({ idealos: { id: "a.b", name: "X" } })).category, undefined);
  for (const bad of ["", "  ", 7, ["Games"], "x".repeat(33)]) {
    assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", category: bad } })), /submenu/);
  }
});

test("bad manifests are refused", () => {
  assert.throws(() => manifest("{}"), /idealos/);
  assert.throws(() => manifest(JSON.stringify({ idealos: { id: "notes", name: "N" } })), /reverse-DNS/);
  assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b c", name: "N" } })), /reverse-DNS/);
});

test("esbuild bundles main.ts and the SDK into one ES module", () => {
  const args = esbuildArgs("/r/apps/x", "/r/sdk/src/index.ts");
  assert.equal(args[0], "/r/apps/x/src/main.ts");
  assert.ok(args.includes("--bundle") && args.includes("--format=esm"));
  assert.ok(args.includes("--alias:@idealos/sdk=/r/sdk/src/index.ts"));
  assert.ok(args.includes("--outfile=/r/apps/x/dist/app.js"));
  assert.ok(args.includes("--loader:.css=text"), "style sheets import as text");
  assert.ok(args.includes("--sourcemap=external"), "a source map beside the bundle, for tools/ui-save.ts");
});

test("an app's assets are its files by name, with their SHA-256s built into the bundle", () => {
  const dir = mkdtempSync(join(tmpdir(), "build-app-assets-"));
  try {
    assert.deepEqual(assets(join(dir, "none")), [], "no folder, no assets");
    writeFileSync(join(dir, "back.png"), "abc");
    writeFileSync(join(dir, "AS.png"), "");
    writeFileSync(join(dir, ".DS_Store"), "x");
    const found = assets(dir);
    assert.deepEqual(found.map((a) => a.name), ["AS.png", "back.png"], "in name order, hidden files left out");
    assert.equal(found[1].hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", "sha-256 of abc");
    mkdirSync(join(dir, "nested"));
    assert.throws(() => assets(dir), /files, not folders/);
    rmSync(join(dir, "nested"), { recursive: true });
    writeFileSync(join(dir, "with space.png"), "");
    assert.throws(() => assets(dir), /asset names/);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  const args = esbuildArgs("/r/apps/x", "/r/sdk/src/index.ts", { "back.png": "ab" });
  assert.ok(args.includes('--define:__IDEALOS_ASSETS__={"back.png":"ab"}'));
  assert.ok(esbuildArgs("/r/apps/x", "/r/sdk/src/index.ts").includes("--define:__IDEALOS_ASSETS__={}"), "always defined");
});

test("an app's help pages are assets named help- and their name", () => {
  const dir = mkdtempSync(join(tmpdir(), "build-app-help-"));
  try {
    writeFileSync(join(dir, "index.html"), "<h1>Help</h1>");
    writeFileSync(join(dir, "pane.png"), "");
    assert.deepEqual(helpAssets(dir).map((a) => a.name), ["help-index.html", "help-pane.png"]);
    assert.deepEqual(helpAssets(join(dir, "none")), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("schemes pass through, and may be only https and http", () => {
  const m = manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", schemes: ["https", "http"] } }));
  assert.deepEqual(m.schemes, ["https", "http"]);
  for (const bad of ["https", ["mailto"], ["javascript"], [1]]) {
    assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", schemes: bad } })), /URL schemes/);
  }  // settings: is Settings' alone.
  const settings = manifest(JSON.stringify({ idealos: { id: "org.idealos.settings", name: "Settings", schemes: ["settings"] } }));
  assert.deepEqual(settings.schemes, ["settings"]);
  assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b", name: "X", schemes: ["settings"] } })), /URL schemes/);
});
