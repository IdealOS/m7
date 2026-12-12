// Bundle an app for app-host: `node tools/build-app.ts apps/counter [...]`.
//
// esbuild (run through npx, pinned, so nothing is installed in the repo) bundles
// src/main.ts and @idealos/sdk into one ES module, dist/app.js; dist/manifest.json
// is the `idealos` section of the app's package.json plus its version. That pair is
// what `osctl app install` and `app-host --install` take.
//
// Files in the app's assets/ folder (the images it ships with) are copied to
// dist/assets/, which installing stores as blobs, and each one's SHA-256 is built
// into the bundle, so the SDK's `asset("back.png")` gives the hash an `image` node
// shows.
//
// Files in its help/ folder (help pages, `index.html` first, and the pictures
// they show) are assets too, named `help-` and their name: the SDK's
// `openHelp()` shows them.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/** Settings: the only app that may show `settings:` links. */
const SETTINGS_ID = "org.idealos.settings";

export const ESBUILD = "esbuild@0.28.2";
const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

export interface Manifest {
  id: string;
  name: string;
  version?: string;
  autostart?: boolean;
  /** Permission rules, granted when the app is installed (see protocol::perm). */
  permissions?: object[];
  /** Document types the app shows: session's `open` opens one of these in it. */
  opens?: string[];
  /** URL schemes the app shows ("https", "http"; "settings" for Settings): session's `open_url` opens an address with one in it. */
  schemes?: string[];
  /** The Apps menu's submenu the app is listed in, such as "Games": at the top level without one. */
  category?: string;
}

/** The manifest from a package.json's text, checked. */
export function manifest(packageJson: string): Manifest {
  const pkg = JSON.parse(packageJson) as { version?: string; idealos?: Partial<Manifest> };
  const app = pkg.idealos;
  if (!app || typeof app.id !== "string" || typeof app.name !== "string") {
    throw new Error('package.json needs "idealos": {"id": "org.example.app", "name": "App"}');
  }
  const segments = app.id.split(".");
  if (segments.length < 2 || !segments.every((s) => /^[A-Za-z0-9-]+$/.test(s))) {
    throw new Error(`"${app.id}" is not a reverse-DNS app id`);
  }
  const m: Manifest = { id: app.id, name: app.name, version: app.version ?? pkg.version, autostart: app.autostart ?? false };
  if (app.permissions !== undefined) {
    if (!Array.isArray(app.permissions) || !app.permissions.every((p) => typeof p === "object" && p !== null && !Array.isArray(p))) {
      throw new Error('"permissions" is a list of rules such as {"type": "Note", "access": ["read"]}');
    }
    m.permissions = app.permissions;
  }
  if (app.opens !== undefined) {
    if (!Array.isArray(app.opens) || !app.opens.every((t) => typeof t === "string" && t.length <= 128 && /^[A-Za-z][A-Za-z0-9_.]*$/.test(t))) {
      throw new Error('"opens" is a list of document types such as "Document"');
    }
    m.opens = app.opens;
  }
  if (app.schemes !== undefined) {
    // `settings:` (help pages' links to Settings sections) is Settings' alone.
    const allowed = (s: unknown) => s === "https" || s === "http" || (s === "settings" && app.id === SETTINGS_ID);
    if (!Array.isArray(app.schemes) || !app.schemes.every(allowed)) {
      throw new Error('"schemes" is a list of the URL schemes "https" and "http" ("settings" is for Settings)');
    }
    m.schemes = app.schemes;
  }
  if (app.category !== undefined) {
    if (typeof app.category !== "string" || app.category.trim() === "" || app.category.length > 32) {
      throw new Error('"category" is the name of an Apps submenu, such as "Games"');
    }
    m.category = app.category;
  }
  return m;
}

/** Names an asset may have, as app-host's installer takes them. */
const ASSET_NAME = /^[A-Za-z0-9_-][A-Za-z0-9._-]{0,127}$/;

/** The app's asset files in `dir` (its assets/ folder), by name in name order,
 * with each one's SHA-256: none without the folder. Hidden files are left out;
 * other odd names, and folders, are refused rather than silently left behind. */
export function assets(dir: string): { name: string; path: string; hash: string }[] {
  if (!existsSync(dir)) return [];
  return readdirSync(dir)
    .filter((name) => !name.startsWith("."))
    .sort()
    .map((name) => {
      const path = join(dir, name);
      if (!ASSET_NAME.test(name)) throw new Error(`${path}: asset names are letters, digits, ".", "-" and "_"`);
      if (!statSync(path).isFile()) throw new Error(`${path}: assets are files, not folders`);
      return { name, path, hash: createHash("sha256").update(readFileSync(path)).digest("hex") };
    });
}

/** The app's help files in `dir` (its help/ folder), as assets named `help-`
 * and their own name. */
export function helpAssets(dir: string): { name: string; path: string; hash: string }[] {
  return assets(dir).map((f) => ({ ...f, name: `help-${f.name}` }));
}

/** esbuild's arguments for the app in `dir`, whose assets have these hashes. */
export function esbuildArgs(dir: string, sdk: string, hashes: Record<string, string> = {}): string[] {
  return [
    join(dir, "src", "main.ts"),
    "--bundle",
    "--format=esm",
    // QuickJS (in app-host) supports ES2023.
    "--target=es2022",
    `--alias:@idealos/sdk=${sdk}`,
    // `import style from "./style.css"` gives the sheet's text, for openWindow.
    "--loader:.css=text",
    // `import code from "./effect.wgsl"` likewise gives a shader's text.
    "--loader:.wgsl=text",
    // What `asset(name)` in the SDK looks up.
    `--define:__IDEALOS_ASSETS__=${JSON.stringify(hashes)}`,
    `--outfile=${join(dir, "dist", "app.js")}`,
    // dist/app.js.map, for tools/ui-save.ts to find an inspector edit's source.
    // External, with no link from app.js and no copy of the sources: only what's
    // installed (app.js) reaches the device.
    "--sourcemap=external",
    "--sources-content=false",
    "--log-level=warning",
  ];
}

export function build(dir: string): Manifest {
  const m = manifest(readFileSync(join(dir, "package.json"), "utf8"));
  mkdirSync(join(dir, "dist"), { recursive: true });
  const files = [...assets(join(dir, "assets")), ...helpAssets(join(dir, "help"))];
  const names = new Set<string>();
  for (const f of files) {
    if (names.has(f.name)) throw new Error(`${f.path}: there's already an asset named ${f.name}`);
    names.add(f.name);
  }
  // Copied afresh, so a removed asset isn't installed from an old build.
  rmSync(join(dir, "dist", "assets"), { recursive: true, force: true });
  if (files.length > 0) mkdirSync(join(dir, "dist", "assets"));
  for (const f of files) copyFileSync(f.path, join(dir, "dist", "assets", f.name));
  const hashes = Object.fromEntries(files.map((f) => [f.name, f.hash]));
  execFileSync("npx", ["--yes", ESBUILD, ...esbuildArgs(dir, join(REPO, "sdk", "src", "index.ts"), hashes)], {
    stdio: "inherit",
  });
  writeFileSync(join(dir, "dist", "manifest.json"), JSON.stringify(m, null, 2) + "\n");
  return m;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const dirs = process.argv.slice(2);
  if (dirs.length === 0) {
    console.error("usage: node tools/build-app.ts APP_DIR...");
    process.exit(2);
  }
  for (const dir of dirs) {
    const m = build(resolve(dir));
    console.log(`built ${m.id} -> ${relative(process.cwd(), join(resolve(dir), "dist"))}/app.js`);
  }
}
