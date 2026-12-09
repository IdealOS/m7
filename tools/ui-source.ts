// Show where in an app's TypeScript source a node was made, for the Inspector's
// Source tab:
//
//   node tools/ui-source.ts apps/counter LINE:COL [--chain KIND,...] [--json]
//
// LINE:COL is a node's `debug_src`, the call that made it in the app's bundle;
// --chain is the kinds of the nodes made there, innermost first, ending with the
// node's own (`label,hstack`): QuickJS gives a stack the place of the last call
// in its arguments, so the kinds say which call around it is the node's (see
// findCall in tools/ui-save.ts);
// dist/app.js.map (as for tools/ui-save.ts) leads it back to the source file,
// line and column. With --json it prints `{ file, line, col, text, stale }`:
// the file from the app's folder (`src/main.ts`), the place, the whole file's
// text, and whether the file changed since the app was built (so the line may
// have moved). Without, the line and a few around it.
//
// Only files in the repository are read: a source map that points outside it
// is refused.

import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { findCall, lookup } from "./ui-save.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Where a node was made, and the text of the file it's in. */
export interface Source {
  /** The file, from the app's folder: `src/main.ts` (or `../../sdk/src/ui.ts`). */
  file: string;
  line: number;
  col: number;
  text: string;
  /** The file changed since the app was built: the place may be off. */
  stale: boolean;
}

/** The source of the call at bundle place `src` (`LINE:COL`) in the app in `appDir`. */
export function source(appDir: string, src: string, repo = REPO, chain?: string[]): Source {
  const [line, col] = src.split(":").map(Number);
  if (!Number.isFinite(line) || line < 1) throw new Error(`${JSON.stringify(src)} isn't a place in the bundle`);
  const mapPath = join(appDir, "dist", "app.js.map");
  if (!existsSync(mapPath)) throw new Error(`${relative(repo, mapPath)} is missing: build the app with tools/build-app.ts first`);
  const map = JSON.parse(readFileSync(mapPath, "utf8")) as { sources: string[]; mappings: string };
  const place = lookup(map, line, col || 1);
  if (!place) throw new Error(`the source map has nothing at ${src}; is the app running the build in dist/?`);
  const file = resolve(appDir, "dist", place.source);
  if (relative(repo, file).split("/")[0] === "..") throw new Error(`the source map points outside the repository, at ${place.source}`);
  if (!existsSync(file)) throw new Error(`${relative(appDir, file)} is gone since the app was built`);
  const text = readFileSync(file, "utf8");
  let { line: atLine, col: atCol } = place;
  if (chain && chain.length > 0) {
    const lines = text.split("\n");
    if (atLine <= lines.length) {
      const offset = lines.slice(0, atLine - 1).reduce((n, l) => n + l.length + 1, 0) + atCol - 1;
      try {
        const at = findCall(text, offset, chain);
        atLine = text.slice(0, at).split("\n").length;
        atCol = at - text.lastIndexOf("\n", at - 1);
      } catch {
        // A file the scanner can't read: the place the source map gave.
      }
    }
  }
  return {
    file: relative(appDir, file),
    line: atLine,
    col: atCol,
    text,
    stale: statSync(file).mtimeMs > statSync(mapPath).mtimeMs,
  };
}

/** Lines `around` either side of `s.line`, numbered, the line itself marked. */
export function excerpt(s: Source, around = 4): string {
  const lines = s.text.split("\n");
  const from = Math.max(1, s.line - around);
  const to = Math.min(lines.length, s.line + around);
  const width = String(to).length;
  const out: string[] = [];
  for (let n = from; n <= to; n++) out.push(`${n === s.line ? ">" : " "} ${String(n).padStart(width)}  ${lines[n - 1]}`);
  return out.join("\n");
}

function main(argv: string[]) {
  const [appDir, src, ...rest] = argv;
  let json = false;
  let chain: string[] | undefined;
  let bad = !appDir || !src;
  for (let i = 0; i < rest.length; i++) {
    if (rest[i] === "--json") json = true;
    else if (rest[i] === "--chain" && i + 1 < rest.length) chain = rest[++i].split(",").filter((k) => k !== "");
    else bad = true;
  }
  if (bad) {
    console.error("usage: node tools/ui-source.ts APP_DIR LINE:COL [--chain KIND,...] [--json]");
    process.exit(2);
  }
  let s: Source;
  try {
    s = source(appDir, src, REPO, chain);
  } catch (e) {
    // devd passes this on to the Inspector: one line, not a stack.
    console.error(`ui-source: ${e instanceof Error ? e.message : String(e)}`);
    process.exit(1);
  }
  if (json) {
    console.log(JSON.stringify(s));
    return;
  }
  console.log(`${s.file}:${s.line}:${s.col}${s.stale ? "  (changed since the app was built)" : ""}`);
  console.log(excerpt(s));
}

if (import.meta.url === `file://${process.argv[1]}`) main(process.argv.slice(2));
