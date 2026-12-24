// The web host: IdealOS apps in a web browser, with stand-in services and test
// data, for working on an app's UI without a device or the hosted desktop.
//
//   node tools/web-host/serve.ts [--port 8710]      (make web)
//   open http://localhost:8710/?app=clock
//
//   node tools/web-host/serve.ts --app clock --data testdata.json --open
//                                   (make browser-test app=clock data=testdata.json)
//
// `--data FILE` is test data of your own, in a setup file's form (see seed.ts):
// every app offers it as "data", first, and it's read again on each page load,
// so an edit to it shows on reloading. `--open` opens the browser at `--app`.
//
// An app runs as it does in app-host, from its TypeScript: this server strips
// the types from each file as the browser asks for it (as app-host does as QuickJS
// imports it), and an import map points `@idealos/sdk` at sdk/src/index.ts. The
// page (page/main.ts) gives the SDK the `__idealos` bus it expects; behind it,
// page/compositor.ts draws the app's scene ops as HTML elements, styled by the
// system's sheet and the app's own, and page/services.ts answers for the
// database (in memory, seeded from the app's screenshot.json) and the other
// services with stand-ins.
//
// It listens on localhost only and serves only the folders apps load from.

import { spawn } from "node:child_process";
import { createServer, type ServerResponse } from "node:http";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { dirname, extname, join, normalize, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

import { assets, manifest } from "../build-app.ts";
import { type Blob, NOW, seed } from "./seed.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

/** The folders the browser may load files from, from the repository's root. */
const SERVED = ["sdk/src/", "apps/", "tools/web-host/page/", "crates/osfonts/fonts/", "crates/compositor/src/"];

const TYPES: Record<string, string> = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".gif": "image/gif",
  ".webp": "image/webp",
  ".svg": "image/svg+xml",
  ".ttf": "font/ttf",
  ".mp3": "audio/mpeg",
  ".pdf": "application/pdf",
};

/** The apps there are: folders of apps/ with a package.json. */
export function appNames(): string[] {
  const dir = join(REPO, "apps");
  return readdirSync(dir)
    .filter((n) => existsSync(join(dir, n, "package.json")))
    .sort();
}

/** Test data given with `--data`: a setup file anywhere, offered to every app. */
let dataFile: string | null = null;

/** What the page needs to run app `name`: its manifest, entry module, assets
 * and the setups it has (`screenshot.json` is "default", `screenshot-x.json` "x"). */
export function appInfo(name: string) {
  const dir = join(REPO, "apps", name);
  const m = manifest(readFileSync(join(dir, "package.json"), "utf8"));
  const files = readdirSync(dir);
  const setups = files
    .map((f) => (f === "screenshot.json" ? "default" : /^screenshot-([a-z0-9-]+)\.json$/.exec(f)?.[1]))
    .filter((s): s is string => s !== undefined)
    .sort((a, b) => (a === "default" ? -1 : b === "default" ? 1 : a.localeCompare(b)));
  const keymapFile = join(dir, "keymap.json");
  return {
    name,
    manifest: m,
    main: `/apps/${name}/src/main.ts`,
    assets: Object.fromEntries(assets(join(dir, "assets")).map((a) => [a.name, a.hash])),
    setups: dataFile ? ["data", ...setups] : setups,
    keymap: existsSync(keymapFile) ? JSON.parse(readFileSync(keymapFile, "utf8")) : {},
  };
}

/** Blobs the page may show, by hash: apps' assets, and setups' blobs as they're seeded. */
const blobs = new Map<string, Blob>();

function addAssets(name: string) {
  for (const a of assets(join(REPO, "apps", name, "assets"))) blobs.set(a.hash, { bytes: readFileSync(a.path), name: a.name });
}

/** App `name`'s setup `setup`, seeded: its documents (blobs kept here). */
function seeded(name: string, setup: string) {
  if (setup === "data" && dataFile) {
    const s = seed(JSON.parse(readFileSync(dataFile, "utf8")), dirname(dataFile));
    for (const [h, b] of s.blobs) blobs.set(h, b);
    return { docs: s.docs, now: NOW };
  }
  const dir = join(REPO, "apps", name);
  const file = join(dir, setup === "default" ? "screenshot.json" : `screenshot-${setup}.json`);
  if (!/^[a-z0-9-]+$/.test(setup) || !existsSync(file)) return { docs: [], now: null };
  const s = seed(JSON.parse(readFileSync(file, "utf8")), dir);
  for (const [h, b] of s.blobs) blobs.set(h, b);
  return { docs: s.docs, now: NOW };
}

/** The file a path names, if it's inside one of the served folders. */
export function servedFile(path: string): string | null {
  let rel: string;
  try {
    rel = normalize(decodeURIComponent(path)).replace(/^[/\\]+/, "");
  } catch {
    return null;
  }
  if (rel.includes("\0") || rel.split(/[/\\]/).includes("..")) return null;
  const posix = rel.split(sep).join("/");
  if (!SERVED.some((p) => posix.startsWith(p))) return null;
  const file = join(REPO, rel);
  if (!file.startsWith(REPO + sep)) return null;
  return existsSync(file) && statSync(file).isFile() ? file : null;
}

/** A module's source as the browser runs it: TypeScript without its types, and
 * a style sheet or shader (imported for its text) as a module of that text. */
export function asModule(file: string, text: string): string {
  const ext = extname(file);
  if (ext === ".ts") return stripTypeScriptTypes(text, { mode: "strip" });
  return `export default ${JSON.stringify(text)};\n`;
}

function send(res: ServerResponse, status: number, type: string, body: string | Buffer) {
  res.writeHead(status, { "content-type": type, "cache-control": "no-store" });
  res.end(body);
}

function json(res: ServerResponse, value: unknown) {
  send(res, 200, TYPES[".json"]!, JSON.stringify(value));
}

/** The types' JSON schemas (schemas/*.json), by type: db's `schemas`. */
function schemas(): Record<string, unknown> {
  const dir = join(REPO, "schemas");
  const out: Record<string, unknown> = {};
  for (const f of readdirSync(dir).filter((f) => f.endsWith(".json")).sort()) {
    out[f.slice(0, -".json".length)] = JSON.parse(readFileSync(join(dir, f), "utf8"));
  }
  return out;
}

export function serve(port: number) {
  const server = createServer((req, res) => {
    const url = new URL(req.url ?? "/", "http://localhost");
    const path = url.pathname;
    try {
      if (path === "/" || path === "/index.html") {
        return send(res, 200, TYPES[".html"]!, readFileSync(join(REPO, "tools/web-host/page/index.html")));
      }
      if (path === "/__apps.json") return json(res, appNames());
      let m = /^\/__app\/([a-z0-9-]+)\.json$/.exec(path);
      if (m && appNames().includes(m[1]!)) {
        addAssets(m[1]!);
        return json(res, appInfo(m[1]!));
      }
      m = /^\/__setup\/([a-z0-9-]+)\/([a-z0-9-]+)\.json$/.exec(path);
      if (m && appNames().includes(m[1]!)) return json(res, seeded(m[1]!, m[2]!));
      m = /^\/__blob\/([0-9a-f]{64})$/.exec(path);
      if (m) {
        const b = blobs.get(m[1]!);
        if (!b) return send(res, 404, "text/plain", "no such blob");
        return send(res, 200, TYPES[extname(b.name ?? "").toLowerCase()] ?? "application/octet-stream", b.bytes);
      }
      if (path === "/__schemas.json") return json(res, schemas());
      if (path === "/__keymap.json") {
        return send(res, 200, TYPES[".json"]!, readFileSync(join(REPO, "crates/protocol/src/keymap.json")));
      }
      const file = servedFile(path);
      if (!file) return send(res, 404, "text/plain", "not found");
      const ext = extname(file);
      // Modules the page imports: TypeScript, and text imported as a module
      // (an app's style.css). `?raw` asks for a sheet as itself.
      if (ext === ".ts" || ((ext === ".css" || ext === ".wgsl") && !url.searchParams.has("raw"))) {
        return send(res, 200, TYPES[".js"]!, asModule(file, readFileSync(file, "utf8")));
      }
      return send(res, 200, TYPES[ext] ?? "application/octet-stream", readFileSync(file));
    } catch (e) {
      console.error(`web-host: ${path}:`, e);
      return send(res, 500, "text/plain", String(e));
    }
  });
  server.listen(port, "127.0.0.1", () => {
    console.log(`web-host: http://localhost:${port}/ (apps: ${appNames().join(", ")})`);
  });
  return server;
}

/** The command line's options: `--port N`, `--app NAME`, `--data FILE`, `--open`. */
export function parseArgs(args: string[], cwd = process.cwd()): { port: number; app?: string; data?: string; open: boolean } {
  const o: { port: number; app?: string; data?: string; open: boolean } = { port: 8710, open: false };
  for (let i = 0; i < args.length; i++) {
    const a = args[i]!;
    const value = () => {
      const v = args[++i];
      if (v === undefined || v === "") throw new Error(`${a} needs a value`);
      return v;
    };
    if (a === "--port") o.port = Number(value());
    else if (a === "--app") o.app = value();
    else if (a === "--data") o.data = resolve(cwd, value());
    else if (a === "--open") o.open = true;
    else throw new Error(`unknown option ${a}`);
  }
  if (!Number.isInteger(o.port) || o.port <= 0) throw new Error("--port is a port number");
  if (o.app !== undefined && !appNames().includes(o.app)) throw new Error(`no app named ${o.app} (apps: ${appNames().join(", ")})`);
  if (o.data !== undefined) {
    if (!existsSync(o.data)) throw new Error(`no file ${o.data}`);
    // Checked now, so a mistake shows here rather than as an empty app.
    seed(JSON.parse(readFileSync(o.data, "utf8")), dirname(o.data));
  }
  if (o.open && o.app === undefined) throw new Error("--open needs --app");
  return o;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  let o: ReturnType<typeof parseArgs>;
  try {
    o = parseArgs(process.argv.slice(2));
  } catch (e) {
    console.error(`web-host: ${(e as Error).message}\nusage: node tools/web-host/serve.ts [--port N] [--app NAME] [--data FILE] [--open]`);
    process.exit(2);
  }
  dataFile = o.data ?? null;
  const server = serve(o.port);
  if (o.app) {
    const url = `http://localhost:${o.port}/?app=${o.app}${o.data ? "&setup=data" : ""}`;
    server.on("listening", () => {
      console.log(`web-host: ${url}${o.data ? ` with ${o.data}` : ""}`);
      if (o.open) spawn(process.platform === "darwin" ? "open" : "xdg-open", [url], { stdio: "ignore", detached: true }).on("error", () => {}).unref();
    });
  }
}
