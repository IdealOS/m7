// Build an app for app-host: `node tools/build-app.ts apps/counter [...]`.
//
// Nothing is bundled or compiled. app-host runs an app straight from its
// TypeScript, each file a module of its own that it strips the types from as
// QuickJS imports it (crates/app-host/src/modules.rs). Building only gathers the
// files: dist/sources.json holds src/main.ts and every file it imports, in turn,
// as written (the app's own, the SDK's, a shader from the compositor), each named
// by its path from the repository (`apps/x/src/main.ts`, `sdk/src/ui.ts`), with an import map saying `moxonkit` is
// `sdk/src/index.ts`. dist/manifest.json is the `moxon` section of the app's
// package.json plus its version. That pair is what `osctl app install` and
// `app-host --install` take.
//
// Imports resolve as app-host resolves them: a relative specifier names a file
// exactly, extension and all (`./view.ts`), and the only bare one is
// `moxonkit`.
//
// An app written in Rust has a Cargo.toml and no src/main.ts: it's compiled to
// WebAssembly with cargo (against sdk/wit/app.wit), and dist/app.wasm takes the
// place of sources.json. rustup fetches the target the first time.
//
// Files in the app's assets/ folder (the images it ships with) are copied to
// dist/assets/, which installing stores as blobs, and each one's SHA-256 goes in
// sources.json, so the SDK's `asset("back.png")` gives the hash an `image` node
// shows.
//
// Files in its help/ folder (help pages, `index.html` first, and the pictures
// they show) are assets too, named `help-` and their name: the SDK's
// `openHelp()` shows them.
//
// Its keymap.json, if it has one, gives its actions their first keys. It goes in
// the manifest, for the compositor: the app's own code never sees it.

import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { homedir } from "node:os";
import { basename, delimiter, dirname, isAbsolute, join, posix, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

/** Settings: the only app that may show `settings:` links. */
const SETTINGS_ID = "org.moxon-os.settings";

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
  /** The keys its actions have to begin with, from the app's keymap.json: chords such as "Mod+Shift+A", and actions' ids. */
  keymap?: Record<string, string>;
  /** The desktop widgets the app offers, in the Apps menu's Widgets submenu: each `id` is a `Widget` document's `kind`. */
  widgets?: { id: string; name: string }[];
}

/** The manifest from a package.json's text, checked. */
export function manifest(packageJson: string): Manifest {
  const pkg = JSON.parse(packageJson) as { version?: string; moxon?: Partial<Manifest>; idealos?: unknown };
  if (!pkg.moxon && pkg.idealos) throw new Error('package.json\'s "idealos" section is called "moxon" since SDK 0.2: rename it');
  const app = pkg.moxon;
  if (!app || typeof app.id !== "string" || typeof app.name !== "string") {
    throw new Error('package.json needs "moxon": {"id": "org.example.app", "name": "App"}');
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
    const allowed = (s: unknown) => s === "https" || s === "http" || s === "mailto" || (s === "settings" && app.id === SETTINGS_ID);
    if (!Array.isArray(app.schemes) || !app.schemes.every(allowed)) {
      throw new Error('"schemes" is a list of the URL schemes "https", "http" and "mailto" ("settings" is for Settings)');
    }
    m.schemes = app.schemes;
  }
  if (app.category !== undefined) {
    if (typeof app.category !== "string" || app.category.trim() === "" || app.category.length > 32) {
      throw new Error('"category" is the name of an Apps submenu, such as "Games"');
    }
    m.category = app.category;
  }
  if (app.widgets !== undefined) {
    const ok = (w: unknown) => {
      const { id, name } = (w ?? {}) as { id?: unknown; name?: unknown };
      return typeof id === "string" && /^[a-z0-9]+(-[a-z0-9]+)*$/.test(id) && typeof name === "string" && name.trim() !== "" && name.length <= 48;
    };
    if (!Array.isArray(app.widgets) || !app.widgets.every(ok) || new Set(app.widgets.map((w) => w.id)).size !== app.widgets.length) {
      throw new Error('"widgets" is a list of desktop widgets such as {"id": "clock", "name": "Clock"}, each id different');
    }
    m.widgets = app.widgets.map(({ id, name }) => ({ id, name }));
  }
  return m;
}

/** The keys in an app's keymap.json, its text. app-host checks them fully (that
 * the chords and actions exist, none is the system's, and a key alone asks for
 * one of the app's own actions) when it's installed. */
export function keymap(json: string): Record<string, string> {
  const keys = JSON.parse(json) as unknown;
  if (typeof keys !== "object" || keys === null || Array.isArray(keys)) {
    throw new Error('keymap.json is an object such as {"Mod+Shift+A": "mail.archive"}');
  }
  for (const [chord, action] of Object.entries(keys)) {
    if (!/^((Mod|Sys|Alt|Shift)\+)*[^+]+$/.test(chord)) {
      throw new Error(`keymap.json: "${chord}" isn't a chord, such as "Mod+Shift+A" or "Space"`);
    }
    if (typeof action !== "string" || !/^([a-z0-9]+(-[a-z0-9]+)*\.)?[a-z0-9]+(-[a-z0-9]+)*$/.test(action)) {
      throw new Error(`keymap.json: ${chord}: ${JSON.stringify(action)} isn't an action, such as "mail.archive"`);
    }
    if (!/(Mod|Sys|Alt)\+/.test(chord) && !action.includes(".")) {
      throw new Error(`keymap.json: "${chord}" without Mod, Sys or Alt can only ask for one of the app's own actions, such as "videos.play-pause"`);
    }
  }
  return keys as Record<string, string>;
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

/** The bare specifier apps import the SDK by, and app-host's import map's only one. */
export const SDK = "moxonkit";
/** Its name before SDK 0.2. */
const OLD_SDK = "@idealos/sdk";

/** What `dist/sources.json` holds (crates/app-host/src/modules.rs reads it). */
export interface Sources {
  entry: string;
  imports: Record<string, string>;
  assets: Record<string, string>;
  /** The version of the bus protocols of the SDK packed with the app
   * (`PROTOCOL_VERSION` in its sdk/src/protocol.ts), which app-host tells the
   * broker. Left out for an SDK from before there was one. */
  protocol?: number;
  files: Record<string, string>;
}

/** `PROTOCOL_VERSION` in the text of an SDK's protocol.ts, if it has one. */
export function protocolVersion(protocolTs: string): number | undefined {
  const found = /^export const PROTOCOL_VERSION = (\d+);$/m.exec(protocolTs);
  return found ? Number(found[1]) : undefined;
}

/** The kinds of file an app may import: what app-host can make a module of. */
const IMPORTABLE = /\.(ts|mts|js|mjs|css|wgsl|json)$/;

/**
 * Gather the app whose entry module is `entry` (an absolute path): it and every
 * file it imports, in turn, named by their path from the folder that holds sdk/
 * (the repository). An app kept somewhere else, as ones made with the packed SDK
 * are, has its own files named as if it were in apps/, so where it's kept on this
 * computer isn't in what's installed. `sdk` is the SDK's entry module, which
 * `moxonkit` names.
 */
export function gather(entry: string, sdk: string, assetHashes: Record<string, string> = {}): Sources {
  const root = resolve(dirname(sdk), "..", "..");
  const app = resolve(dirname(entry), "..");
  const name = (file: string): string => {
    const from = within(root, file) ?? (within(root, app) === undefined ? within(app, file) : undefined);
    if (from === undefined) throw new Error(`${file} is outside the app's folder and ${root}`);
    return within(root, file) === undefined ? `apps/${basename(app)}/${from}` : from;
  };
  const found = new Map<string, string>();
  const todo = [resolve(entry)];
  while (todo.length > 0) {
    const file = todo.pop()!;
    if (found.has(file)) continue;
    if (!IMPORTABLE.test(file)) throw new Error(`${file}: app-host can't import a file like this`);
    if (!existsSync(file) || !statSync(file).isFile()) throw new Error(`there's no file ${file}`);
    const text = readFileSync(file, "utf8");
    found.set(file, text);
    if (!/\.(ts|mts|js|mjs)$/.test(file)) continue;
    const js = /\.m?ts$/.test(file) ? stripTypes(text) : text;
    for (const specifier of importsOf(js)) {
      if (specifier.startsWith("./") || specifier.startsWith("../")) {
        const to = resolve(dirname(file), specifier);
        // app-host follows the specifier from the importing file's name.
        if (posix.join(posix.dirname(name(file)), specifier) !== name(to)) {
          throw new Error(`${file}: imports ${JSON.stringify(specifier)}, outside the app's folder: import the SDK as ${SDK}`);
        }
        todo.push(to);
      }
      else if (specifier === SDK) todo.push(resolve(sdk));
      else if (specifier === OLD_SDK) throw new Error(`${file}: imports ${OLD_SDK}, which is called ${SDK} since SDK 0.2`);
      else throw new Error(`${file}: imports ${JSON.stringify(specifier)}: only relative paths and ${SDK} can be imported`);
    }
  }
  const files: Record<string, string> = {};
  for (const file of [...found.keys()].sort()) files[name(file)] = found.get(file)!;
  const imports: Record<string, string> = found.has(resolve(sdk)) ? { [SDK]: name(resolve(sdk)) } : {};
  // The SDK's protocol.ts is mostly types, which an app may never import: read it
  // from beside the SDK's entry and not from what was gathered.
  const types = resolve(dirname(sdk), "protocol.ts");
  const protocol = found.has(resolve(sdk)) && existsSync(types) ? protocolVersion(readFileSync(types, "utf8")) : undefined;
  return { entry: name(resolve(entry)), imports, assets: assetHashes, ...(protocol === undefined ? {} : { protocol }), files };
}

/** `file`'s path from `folder`, `/`-separated, if it's inside it. */
function within(folder: string, file: string): string | undefined {
  const path = relative(folder, file).split(sep).join("/");
  return path === "" || path === ".." || path.startsWith("../") || isAbsolute(path) ? undefined : path;
}

/** TypeScript `text` as JavaScript, for finding its imports (so `import type`
 * ones aren't taken). Node's stripper, without its warning that it's experimental. */
function stripTypes(text: string): string {
  const warn = process.emitWarning;
  process.emitWarning = () => {};
  try {
    return stripTypeScriptTypes(text, { mode: "strip" });
  } finally {
    process.emitWarning = warn;
  }
}

/** Words after which a `/` starts a regular expression rather than dividing. */
const BEFORE_REGEX = new Set(["return", "typeof", "instanceof", "in", "of", "new", "delete", "void", "throw", "case", "do", "else", "yield", "await"]);

/**
 * The specifiers JavaScript `js` imports: `import ... from "x"`, `import "x"`,
 * `import("x")` and `export ... from "x"`. Comments, strings, template literals
 * and regular expressions are skipped, so an import written in one isn't taken.
 */
export function importsOf(js: string): string[] {
  type Token = { kind: "word" | "string" | "punct"; text: string };
  const tokens: Token[] = [];
  // For each template literal we're in an expression of: the brace depth it began at.
  const templates: number[] = [];
  let depth = 0;
  let i = 0;
  const n = js.length;
  const last = () => tokens[tokens.length - 1];
  // Read a template literal's text from i (just after "`" or "}") to its end or
  // its next "${".
  const templateText = () => {
    while (i < n) {
      const c = js[i];
      if (c === "\\") i += 2;
      else if (c === "`") {
        i++;
        tokens.push({ kind: "string", text: "`" });
        return;
      } else if (c === "$" && js[i + 1] === "{") {
        i += 2;
        templates.push(depth);
        depth++;
        tokens.push({ kind: "punct", text: "${" });
        return;
      } else i++;
    }
  };
  while (i < n) {
    const c = js[i];
    if (c === "/" && js[i + 1] === "/") {
      while (i < n && js[i] !== "\n") i++;
    } else if (c === "/" && js[i + 1] === "*") {
      const end = js.indexOf("*/", i + 2);
      i = end < 0 ? n : end + 2;
    } else if (c === "'" || c === '"') {
      let text = "";
      i++;
      while (i < n && js[i] !== c && js[i] !== "\n") {
        if (js[i] === "\\") {
          text += js[i + 1] ?? "";
          i += 2;
        } else text += js[i++];
      }
      i++;
      tokens.push({ kind: "string", text });
    } else if (c === "`") {
      i++;
      templateText();
    } else if (c === "/") {
      const t = last();
      const regex = !t || (t.kind === "punct" && t.text !== ")" && t.text !== "]") || (t.kind === "word" && BEFORE_REGEX.has(t.text));
      if (regex) {
        i++;
        let inClass = false;
        while (i < n && js[i] !== "\n") {
          const r = js[i];
          if (r === "\\") i++;
          else if (r === "[") inClass = true;
          else if (r === "]") inClass = false;
          else if (r === "/" && !inClass) break;
          i++;
        }
        i++;
        while (i < n && /[a-z]/i.test(js[i])) i++;
        tokens.push({ kind: "string", text: "/regex/" });
      } else {
        i++;
        tokens.push({ kind: "punct", text: "/" });
      }
    } else if (/[A-Za-z_$\u0080-\uffff]/.test(c)) {
      const start = i;
      while (i < n && /[A-Za-z0-9_$\u0080-\uffff]/.test(js[i])) i++;
      tokens.push({ kind: "word", text: js.slice(start, i) });
    } else if (/[0-9]/.test(c)) {
      while (i < n && /[0-9A-Za-z_.]/.test(js[i])) i++;
      tokens.push({ kind: "word", text: "0" });
    } else if (/\s/.test(c)) {
      i++;
    } else {
      i++;
      if (c === "{") depth++;
      else if (c === "}") {
        depth--;
        if (templates.length > 0 && templates[templates.length - 1] === depth) {
          templates.pop();
          templateText();
          continue;
        }
      }
      tokens.push({ kind: "punct", text: c });
    }
  }

  const out: string[] = [];
  const is = (t: Token | undefined, kind: Token["kind"], text?: string) => t !== undefined && t.kind === kind && (text === undefined || t.text === text);
  for (let k = 0; k < tokens.length; k++) {
    const t = tokens[k];
    if (t.kind !== "word" || (t.text !== "import" && t.text !== "export")) continue;
    if (is(tokens[k - 1], "punct", ".")) continue; // a property named import
    const next = tokens[k + 1];
    if (t.text === "import") {
      if (is(next, "string")) {
        out.push(next.text);
        continue;
      }
      if (is(next, "punct", "(")) {
        if (is(tokens[k + 2], "string") && is(tokens[k + 3], "punct", ")")) out.push(tokens[k + 2].text);
        continue;
      }
      if (is(next, "punct", ".")) continue; // import.meta
    } else if (!is(next, "punct", "*") && !is(next, "punct", "{")) {
      continue; // export const, export function, ...
    }
    // `... from "x"`, before the statement ends.
    let braces = 0;
    for (let j = k + 1; j < tokens.length; j++) {
      const u = tokens[j];
      if (is(u, "punct", "{")) braces++;
      else if (is(u, "punct", "}")) braces--;
      else if (braces === 0 && is(u, "punct", ";")) break;
      else if (braces === 0 && is(u, "word", "from") && is(tokens[j + 1], "string")) {
        out.push(tokens[j + 1].text);
        break;
      } else if (braces === 0 && j > k + 1 && u.kind === "word" && (u.text === "import" || u.text === "export")) break;
    }
  }
  return out;
}

/** The files that can hold an app's code in dist/, as app-host looks for them. */
const CODE_FILES = ["sources.json", "app.wasm"];

/** The file of the app in `dir` that holds its built code (dist/sources.json, or
 * dist/app.wasm for WebAssembly), or undefined if it isn't built. */
export function codeFile(dir: string): string | undefined {
  return CODE_FILES.map((f) => join(dir, "dist", f)).find((f) => existsSync(f));
}

/** Whether the app in `dir` is Rust, built to WebAssembly. */
export function isRust(dir: string): boolean {
  return existsSync(join(dir, "Cargo.toml")) && !existsSync(join(dir, "src", "main.ts"));
}

/** The library a Cargo.toml's crate builds: its name, with `_` for `-`. */
export function crateName(cargoToml: string): string {
  const name = /^\[package\][^[]*?^name\s*=\s*"([^"]+)"/ms.exec(cargoToml)?.[1];
  if (!name) throw new Error("Cargo.toml has no package name");
  return name.replaceAll("-", "_");
}

/** Compile the Rust app in `dir` to `out`. */
function compile(dir: string, out: string): void {
  const target = "wasm32-wasip2";
  // Where rustup puts cargo, which a job run by launchd may not have on its PATH.
  const env = { ...process.env, PATH: `${process.env.PATH}${delimiter}${join(homedir(), ".cargo", "bin")}` };
  let installed: string | undefined;
  try {
    installed = execFileSync("rustup", ["target", "list", "--installed"], { cwd: dir, env, encoding: "utf8" });
  } catch {
    // A Rust without rustup: it has the target, or cargo says it hasn't.
  }
  if (installed !== undefined && !installed.split("\n").includes(target)) {
    execFileSync("rustup", ["target", "add", target], { cwd: dir, env, stdio: "inherit" });
  }
  // Where this app's cargo puts things, wherever another's was told to.
  const into = join(dir, "target");
  execFileSync("cargo", ["build", "--quiet", "--release", "--locked", "--target", target, "--target-dir", into], { cwd: dir, env, stdio: "inherit" });
  copyFileSync(join(into, target, "release", `${crateName(readFileSync(join(dir, "Cargo.toml"), "utf8"))}.wasm`), out);
}

export function build(dir: string): Manifest {
  const m = manifest(readFileSync(join(dir, "package.json"), "utf8"));
  const keys = join(dir, "keymap.json");
  if (existsSync(keys)) m.keymap = keymap(readFileSync(keys, "utf8"));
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
  if (isRust(dir)) {
    compile(dir, join(dir, "dist", "app.wasm"));
    rmSync(join(dir, "dist", "sources.json"), { force: true });
  } else {
    const sources = gather(join(dir, "src", "main.ts"), join(REPO, "sdk", "src", "index.ts"), hashes);
    writeFileSync(join(dir, "dist", "sources.json"), JSON.stringify(sources) + "\n");
    rmSync(join(dir, "dist", "app.wasm"), { force: true });
  }
  // What esbuild used to write, which would otherwise be installed instead.
  for (const old of ["app.js", "app.js.map"]) rmSync(join(dir, "dist", old), { force: true });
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
    console.log(`built ${m.id} -> ${relative(process.cwd(), codeFile(resolve(dir))!)}`);
  }
}
