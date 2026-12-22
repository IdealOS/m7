// What the Source tab shows, apart from drawing it: which files are the app's
// own, where the chosen node was made, and where that line is in the text.
//
// The source comes one of two ways. On a Mac's desktop devd reads the files in
// the repository, as they are now. Everywhere else the compositor reads those
// the app was installed with (`inspect_source`).

import type { InspectNode, InspectSourceResult, SourceFilesResult } from "@idealos/sdk";
import { chainOf, madeAt } from "../../../tools/source-calls.ts";

/** Where the chosen node was made, as the SDK and the tree say it. */
export interface NodePlace {
  node: number;
  /** The node's `debug_src`: `FILE:LINE:COL`, or `LINE:COL` in a bundle. */
  src: string;
  /** The kinds of the nodes made there, innermost first (see `chainOf`). */
  chain: string[];
}

/** What the tab is to show: a window's app, and in it, where a node was made. */
export interface SourceTarget {
  window: number | undefined;
  /** devd is there to read the repository. */
  dev: boolean;
  /** The chosen node, whether or not it has a place. */
  node: number | undefined;
  place: NodePlace | undefined;
}

/** An app's own source files, by path from the repository. */
export interface Listing {
  /** The app's folder: `apps/notes`. */
  app: string;
  files: string[];
}

/** A file being shown. */
export interface Shown {
  /** Its path from the repository: `apps/notes/src/main.ts`. */
  path: string;
  text: string;
  /** The line of the call that made the chosen node, 1-based, if it's shown for that. */
  line?: number;
  /** It changed since the app was built, so the line may have moved. */
  stale: boolean;
}

/** Where node `n` was made, or undefined when it doesn't say. */
export function placeOf(n: InspectNode | undefined): NodePlace | undefined {
  const src = n?.props.debug_src;
  if (!n || n.system || typeof src !== "string" || src === "") return undefined;
  return { node: n.id, src, chain: chainOf(n) };
}

/**
 * Whether `b` asks for something else than `a`. The nodes made at the node's
 * place come and go as the app runs, so that alone is no reason to jump back to
 * it from a file being read.
 */
export function sameTarget(a: SourceTarget | undefined, b: SourceTarget | undefined): boolean {
  return a?.window === b?.window && a?.dev === b?.dev && a?.node === b?.node && a?.place?.src === b?.place?.src;
}

/** What to do when no file is shown, given the chosen node. */
export function hint(n: InspectNode | undefined): string {
  const files = "Choose a file on the left";
  if (!n) return `${files}, or a node in the Layout tab (or Pick one on screen) to see where it was made.`;
  if (n.system) return `The compositor drew this node itself; it has no source. ${files}, or another node.`;
  if (!placeOf(n)) return `The app wasn't built with an SDK that says where nodes are made. ${files}.`;
  return `${files}.`;
}

/** `debug_src` as a file and a place in it, or undefined for a place in a bundle. */
export function parsePlace(src: string): { file: string; line: number; col: number } | undefined {
  const m = /^(.+\.m?[tj]s):(\d+)(?::(\d+))?$/.exec(src);
  return m ? { file: m[1], line: Number(m[2]), col: Number(m[3] ?? 1) } : undefined;
}

/** Path `file`, given from folder `dir`, from the repository: `../../sdk/src/ui.ts` in `apps/notes` is `sdk/src/ui.ts`. */
export function joinPath(dir: string, file: string): string {
  const out = dir.split("/");
  for (const part of file.split("/")) {
    if (part === "..") out.pop();
    else if (part !== "." && part !== "") out.push(part);
  }
  return out.join("/");
}

/** The files devd lists. */
export function repoListing(r: SourceFilesResult): Listing {
  return { app: r.app, files: r.files.map((f) => joinPath(r.app, f)) };
}

/** The app's own files of those it was installed with: the rest are the SDK's, or shared. */
export function installedListing(r: InspectSourceResult): Listing {
  // `apps/notes/src/main.ts` starts the app in `apps/notes`.
  const app = r.entry.split("/").slice(0, -2).join("/");
  return { app, files: r.files.filter((f) => f.startsWith(`${app}/`)) };
}

/** An installed file as shown for a node: at the same line devd would give for that text. */
export function installedAt(place: NodePlace, at: { file: string; line: number; col: number }, text: string): Shown {
  return { path: at.file, text, line: madeAt(text, at.line, at.col, place.chain).line, stale: false };
}

/** A file as the list names it: `src/main.ts`, from the app's folder. */
export function fileName(l: Listing, path: string): string {
  return path.startsWith(`${l.app}/`) ? path.slice(l.app.length + 1) : path;
}

/** `apps/notes/src/main.ts:42`, and a note when the file changed since the app was built. */
export function sourceTitle(s: Shown): string {
  return `${s.path}${s.line === undefined ? "" : `:${s.line}`}${s.stale ? "  (changed since the app was built, so the line may be off)" : ""}`;
}

/** The syntax to style `path` in, by its extension. */
export function syntaxOf(path: string): "typescript" | "javascript" | "css" | "json" | null {
  const ext = path.slice(path.lastIndexOf(".") + 1);
  if (ext === "ts" || ext === "mts") return "typescript";
  if (ext === "js" || ext === "mjs") return "javascript";
  return ext === "css" || ext === "json" ? ext : null;
}

/**
 * Where line `line` (1-based) is in `text`, as `[start, end]` in characters
 * (code points, as a text area's selection counts them): the line itself,
 * without its newline. Past the end, the end of the text.
 */
export function lineRange(text: string, line: number): [number, number] {
  const chars = Array.from(text);
  let start = 0;
  for (let l = 1; l < line && start < chars.length; start++) if (chars[start] === "\n") l++;
  let end = start;
  while (end < chars.length && chars[end] !== "\n") end++;
  return [start, end];
}
