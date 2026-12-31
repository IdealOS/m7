import assert from "node:assert/strict";
import { test } from "node:test";

import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { basename, join } from "node:path";

import { assets, codeFile, crateName, gather, helpAssets, importsOf, isRust, keymap, manifest } from "./build-app.ts";

test("the manifest comes from package.json's moxon section", () => {
  const m = manifest(JSON.stringify({ version: "1.2.0", moxon: { id: "org.moxon-os.notes", name: "Notes", autostart: true } }));
  assert.deepEqual(m, { id: "org.moxon-os.notes", name: "Notes", version: "1.2.0", autostart: true });
  assert.equal(manifest(JSON.stringify({ moxon: { id: "a.b", name: "X" } })).autostart, false);
});

test("an app with a Cargo.toml and no main.ts is Rust, and its code is WebAssembly", () => {
  const dir = mkdtempSync(join(tmpdir(), "build-app-"));
  try {
    mkdirSync(join(dir, "src"));
    mkdirSync(join(dir, "dist"));
    assert.equal(isRust(dir), false);
    writeFileSync(join(dir, "Cargo.toml"), "");
    assert.equal(isRust(dir), true);
    assert.equal(codeFile(dir), undefined, "not built");
    writeFileSync(join(dir, "dist", "app.wasm"), "");
    assert.equal(codeFile(dir), join(dir, "dist", "app.wasm"));
    writeFileSync(join(dir, "src", "main.ts"), "");
    assert.equal(isRust(dir), false, "TypeScript, whatever else is there");
  } finally {
    rmSync(dir, { recursive: true });
  }
  assert.equal(crateName('[package]\nversion = "1"\nname = "a-b"\n[lib]\nname = "c"\n'), "a_b");
  assert.throws(() => crateName('[dependencies]\nname = "x"\n'), /no package name/);
});

test("opens passes through, and must be a list of document types", () => {
  const m = manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", opens: ["Document"] } }));
  assert.deepEqual(m.opens, ["Document"]);
  assert.equal(manifest(JSON.stringify({ moxon: { id: "a.b", name: "X" } })).opens, undefined);
  for (const bad of ["Document", ["9lives"], ["a b"], [7]]) {
    assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", opens: bad } })), /document types/);
  }
});

test("permissions pass through, and must be a list of rules", () => {
  const rules = [{ type: "Note", access: ["read", "create"] }, { capability: "network" }];
  const m = manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", permissions: rules } }));
  assert.deepEqual(m.permissions, rules);
  assert.equal(manifest(JSON.stringify({ moxon: { id: "a.b", name: "X" } })).permissions, undefined);
  assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", permissions: ["read:Note"] } })), /list of rules/);
});

test("category passes through, and must be a short name", () => {
  const m = manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", category: "Games" } }));
  assert.equal(m.category, "Games");
  assert.equal(manifest(JSON.stringify({ moxon: { id: "a.b", name: "X" } })).category, undefined);
  for (const bad of ["", "  ", 7, ["Games"], "x".repeat(33)]) {
    assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", category: bad } })), /submenu/);
  }
});

test("widgets pass through, each with an id and a name, ids different", () => {
  const widgets = [{ id: "digital-clock", name: "Digital Clock", extra: 1 }];
  const m = manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", widgets } }));
  assert.deepEqual(m.widgets, [{ id: "digital-clock", name: "Digital Clock" }]);
  for (const bad of ["clock", [{ id: "Clock", name: "C" }], [{ id: "c" }], [{ id: "c", name: "C" }, { id: "c", name: "D" }]]) {
    assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", widgets: bad } })), /desktop widgets/);
  }
});

test("bad manifests are refused", () => {
  assert.throws(() => manifest("{}"), /moxon/);
  assert.throws(() => manifest(JSON.stringify({ idealos: { id: "a.b", name: "N" } })), /called "moxon" since SDK 0\.2/);
  assert.throws(() => manifest(JSON.stringify({ moxon: { id: "notes", name: "N" } })), /reverse-DNS/);
  assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b c", name: "N" } })), /reverse-DNS/);
});

test("an app's sources are its entry and every file it imports, named from the folder they share", () => {
  const repo = mkdtempSync(join(tmpdir(), "build-app-gather-"));
  try {
    mkdirSync(join(repo, "apps", "x", "src"), { recursive: true });
    mkdirSync(join(repo, "sdk", "src"), { recursive: true });
    mkdirSync(join(repo, "shaders"));
    const write = (path: string, text: string) => writeFileSync(join(repo, path), text);
    write("apps/x/src/main.ts", 'import { label } from "moxonkit";\nimport { type V, view } from "./view.ts";\nimport style from "./style.css";\n');
    write("apps/x/src/view.ts", 'import type { Only } from "./types.ts";\nimport code from "../../../shaders/wave.wgsl";\nexport type V = Only;\nexport const view = code;\n');
    write("apps/x/src/types.ts", "export type Only = number;\n");
    write("apps/x/src/style.css", "a {}");
    write("shaders/wave.wgsl", "fn main() {}");
    write("sdk/src/index.ts", 'export * from "./ui.ts";\n');
    write("sdk/src/ui.ts", "export const label = 1;\n");
    write("apps/x/src/unused.ts", "");
    const s = gather(join(repo, "apps/x/src/main.ts"), join(repo, "sdk/src/index.ts"), { "back.png": "ab" });
    assert.equal(s.entry, "apps/x/src/main.ts");
    assert.deepEqual(s.imports, { "moxonkit": "sdk/src/index.ts" });
    assert.deepEqual(s.assets, { "back.png": "ab" });
    assert.deepEqual(Object.keys(s.files), [
      "apps/x/src/main.ts",
      "apps/x/src/style.css",
      "apps/x/src/view.ts",
      "sdk/src/index.ts",
      "sdk/src/ui.ts",
      "shaders/wave.wgsl",
    ], "type-only imports and files nothing imports are left out");
    assert.equal(s.files["apps/x/src/style.css"], "a {}", "as written");
    // The SDK's protocol version goes with the app, though the app imports none
    // of protocol.ts; an SDK from before there was one leaves it out.
    assert.equal(s.protocol, undefined);
    assert.ok(!("protocol" in s));
    write("sdk/src/protocol.ts", "export type A = 1;\n/** The version. */\nexport const PROTOCOL_VERSION = 7;\n");
    const versioned = gather(join(repo, "apps/x/src/main.ts"), join(repo, "sdk/src/index.ts"));
    assert.equal(versioned.protocol, 7);
    assert.ok(!("sdk/src/protocol.ts" in versioned.files), "read, not packed");
    // An app kept elsewhere is named as if it were in apps/, not by where it is.
    const away = join(repo, "..", `${basename(repo)}-away`, "hello");
    mkdirSync(join(away, "src"), { recursive: true });
    try {
      writeFileSync(join(away, "src", "main.ts"), 'import { label } from "moxonkit";\nimport "./view.ts";\n');
      writeFileSync(join(away, "src", "view.ts"), "");
      const t = gather(join(away, "src/main.ts"), join(repo, "sdk/src/index.ts"));
      assert.equal(t.entry, "apps/hello/src/main.ts");
      assert.deepEqual(Object.keys(t.files), ["apps/hello/src/main.ts", "apps/hello/src/view.ts", "sdk/src/index.ts", "sdk/src/ui.ts"]);
      writeFileSync(join(away, "src", "main.ts"), `import "../../../${basename(repo)}/sdk/src/ui.ts";\n`);
      assert.throws(() => gather(join(away, "src/main.ts"), join(repo, "sdk/src/index.ts")), /outside the app's folder/);
    } finally {
      rmSync(join(away, ".."), { recursive: true, force: true });
    }
    write("apps/x/src/main.ts", 'import pad from "left-pad";\n');
    assert.throws(() => gather(join(repo, "apps/x/src/main.ts"), join(repo, "sdk/src/index.ts")), /only relative paths and moxonkit/);
    write("apps/x/src/main.ts", 'import { label } from "@idealos/sdk";\n');
    assert.throws(() => gather(join(repo, "apps/x/src/main.ts"), join(repo, "sdk/src/index.ts")), /called moxonkit since SDK 0\.2/);
    write("apps/x/src/main.ts", 'import { v } from "./view";\n');
    assert.throws(() => gather(join(repo, "apps/x/src/main.ts"), join(repo, "sdk/src/index.ts")), /can't import a file like this/);
  } finally {
    rmSync(repo, { recursive: true, force: true });
  }
});

test("imports are found in every form, and not in strings, comments, templates or regular expressions", () => {
  const js = [
    'import a from "./a.ts";',
    "import { b, c as d } from './b.ts';",
    'import * as e from "./e.ts";',
    'import "./side.ts";',
    'import {\n  f,\n  g,\n} from "./multi.ts";',
    'export { h } from "./h.ts";',
    'export * from "./all.ts";',
    'export * as ns from "./ns.ts";',
    'const lazy = import("./lazy.ts");',
    'export const x = 1;',
    'export { x as y };',
    'const s = "import z from \'./no1.ts\'";',
    "// import z from './no2.ts';",
    "/* export * from './no3.ts'; */",
    "const t = `import z from \"./no4.ts\" ${a + `${'x'}`} import \"./no5.ts\"`;",
    'const r = /"import \\/[\'"]/g, q = a / 2 / 3;',
    "const m = import.meta.url;",
    'obj.import("./no6.ts");',
  ].join("\n");
  assert.deepEqual(importsOf(js), ["./a.ts", "./b.ts", "./e.ts", "./side.ts", "./multi.ts", "./h.ts", "./all.ts", "./ns.ts", "./lazy.ts"]);
});

test("an app's assets are its files by name, with their SHA-256s", () => {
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

test("an app's keymap is chords and actions, a key alone only for the app's own", () => {
  const keys = { "Mod+Shift+A": "mail.archive", "Alt+Left": "back", A: "mail.archive", "Shift+A": "mail.archive", Space: "mail.next" };
  assert.deepEqual(keymap(JSON.stringify(keys)), keys);
  for (const bad of [[], { A: "undo" }, { "Shift+A": "back" }, { "Cmd+A": "mail.archive" }, { "Mod+A": "Archive" }, { "Mod+A": null }, { "Mod+": "mail.archive" }]) {
    assert.throws(() => keymap(JSON.stringify(bad)), /keymap\.json/, JSON.stringify(bad));
  }
});

test("schemes pass through, and may be only https, http and mailto", () => {
  const m = manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", schemes: ["https", "http", "mailto"] } }));
  assert.deepEqual(m.schemes, ["https", "http", "mailto"]);
  for (const bad of ["https", ["file"], ["javascript"], [1]]) {
    assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", schemes: bad } })), /URL schemes/);
  }
  // settings: is Settings' alone.
  const settings = manifest(JSON.stringify({ moxon: { id: "org.moxon-os.settings", name: "Settings", schemes: ["settings"] } }));
  assert.deepEqual(settings.schemes, ["settings"]);
  assert.throws(() => manifest(JSON.stringify({ moxon: { id: "a.b", name: "X", schemes: ["settings"] } })), /URL schemes/);
});
