// What the Source tab shows, apart from drawing it: why a node has no source to
// show, which node's source to ask devd for, and where its line is in the text.

import type { InspectNode, SourceReadResult } from "@idealos/sdk";

/** The node whose source to show: the window, the node, and where it was made. */
export interface SourceKey {
  window: number;
  node: number;
  /** The node's `debug_src`: nodes made by one call share it, and its source. */
  src: string;
}

/** Which node's source to ask for, or undefined when there's none to ask. */
export function sourceKey(window: number | undefined, n: InspectNode | undefined): SourceKey | undefined {
  const src = n?.props.debug_src;
  if (window === undefined || !n || n.system || typeof src !== "string" || src === "") return undefined;
  return { window, node: n.id, src };
}

/** Why the chosen node's source can't be shown, or "" when it can be asked for. */
export function noSourceReason(canRead: boolean, n: InspectNode | undefined): string {
  if (!canRead) return "Source is shown on a Mac's desktop (tools/run-hosted), where devd can read the repository; this computer has no devd.";
  if (!n) return "Choose a node in the Layout tab, or Pick one on screen.";
  if (n.system) return "The compositor drew this node itself; it has no source.";
  if (typeof n.props.debug_src !== "string" || n.props.debug_src === "")
    return "The app wasn't built with an SDK that says where nodes are made.";
  return "";
}

/** `src/main.ts:42`, and a note when the file changed since the app was built. */
export function sourceTitle(s: SourceReadResult): string {
  return `${s.app}/${s.file}:${s.line}${s.stale ? "  (changed since the app was built, so the line may be off)" : ""}`;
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
