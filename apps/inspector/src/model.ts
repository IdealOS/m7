// What the Inspector shows, worked out from the compositor's answers: a window's
// tree as items for its tree table, a node's props to edit, and the text typed into a field
// as the value to send. No UI and no bus here, so it's tested on its own.

import {
  INSPECT_EDITABLE,
  type InspectBackgroundResult,
  type InspectMemory,
  type InspectNode,
  type InspectWindow,
  type NodeKind,
  type UiSaveItem,
  type UiSaveResult,
} from "../../../sdk/src/protocol.ts";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";

/** A node as the tree table shows it: what it says about it, and its children. */
export interface Item {
  id: number;
  text: string;
  /** Its drawn size, `120 × 26`, or "" when it isn't drawn. */
  size: string;
  /** The inspector has changed some of its props. */
  edited: boolean;
  /** It isn't drawn (it's hidden, or inside something hidden). */
  hidden: boolean;
  children: Item[];
}

/** Props that name what a node shows, quoted in its row. */
const SHOWN = ["text", "label", "title", "placeholder", "name"];
/** Longest text quoted in a row. */
const MAX_TEXT = 40;

/** A window's tree as items, with debug names only where they change from the parent's. */
export function items(root: InspectNode): Item {
  const walk = (n: InspectNode, parentName: string | undefined): Item => ({
    id: n.id,
    text: describe(n, parentName),
    size: n.rect ? `${Math.round(n.rect.w)} × ${Math.round(n.rect.h)}` : "",
    edited: Object.keys(n.overridden ?? {}).length > 0,
    hidden: n.rect == null,
    children: (n.children ?? []).map((c) => walk(c, debugName(n) ?? parentName)),
  });
  return walk(root, undefined);
}

/** The ids of the nodes `id` is inside of, outermost first, or undefined if it isn't in `root`'s tree. */
export function ancestors(root: InspectNode, id: number): number[] | undefined {
  if (root.id === id) return [];
  for (const c of root.children ?? []) {
    const above = ancestors(c, id);
    if (above) return [root.id, ...above];
  }
  return undefined;
}

/** The node with app id `id` in `root`'s tree, if it's there. */
export function find(root: InspectNode, id: number): InspectNode | undefined {
  if (root.id === id) return root;
  for (const c of root.children ?? []) {
    const found = find(c, id);
    if (found) return found;
  }
  return undefined;
}

/** The name the SDK gave the node: the app function that made it. */
function debugName(n: InspectNode): string | undefined {
  const d = n.props.debug;
  return typeof d === "string" && d !== "" ? d : undefined;
}

/**
 * `threadRow: label #4 "Groceries"`, the way `osctl inspect tree` says it: the
 * debug name only where it changes from the parent's.
 */
export function describe(n: InspectNode, parentName?: string): string {
  const name = debugName(n);
  let s = name !== undefined && name !== parentName ? `${name}: ` : "";
  s += n.system ? `${n.type} sys ${n.id}` : `${n.type} #${n.id}`;
  const shown = SHOWN.map((k) => n.props[k]).find((v): v is string => typeof v === "string");
  if (shown !== undefined) {
    const short = [...shown].slice(0, MAX_TEXT).join("");
    s += ` "${short}${[...shown].length > MAX_TEXT ? "…" : ""}"`;
  }
  return s;
}

/** `Counter · org.moxon-os.counter #3`: a window, for the window menu (its number keeps two alike apart). */
export function windowName(w: InspectWindow): string {
  return `${w.title} · ${w.owner ?? "system"} #${w.window}`;
}

/** Props worth offering on each kind of node, beyond those it already has. */
const OFFERED: Partial<Record<NodeKind, string[]>> = {
  label: ["text", "size", "color", "weight", "align"],
  text: ["text", "size", "color"],
  button: ["label", "icon", "size", "color", "text_color"],
  checkbox: ["label"],
  toggle: ["label"],
  select: ["icon"],
  menu: ["label", "icon"],
  icon: ["name", "size", "color"],
  rect: ["color", "radius", "border_color", "border_width"],
  vstack: ["padding", "gap", "align", "justify", "wrap"],
  hstack: ["padding", "gap", "align", "justify", "wrap"],
  toolbar: ["padding", "gap", "wrap"],
  grid: ["padding", "gap"],
  scroll: ["padding", "gap"],
  dialog: ["padding", "gap"],
};
/** Offered on every node. */
const ALWAYS = ["hidden", "class", "w", "h", "grow"];

/**
 * The props the Inspector lets you edit on `n`: those it has that may be
 * changed, and the ones that suit its kind, in INSPECT_EDITABLE's order. A
 * compositor's own node (a window's frame) has none.
 */
export function editable(n: InspectNode): string[] {
  if (n.system) return [];
  const want = new Set([...ALWAYS, ...(OFFERED[n.type] ?? [])]);
  for (const k of Object.keys(n.props)) want.add(k);
  for (const k of Object.keys(n.overridden ?? {})) want.add(k);
  // Only an icon node's `name` is an icon; elsewhere it isn't the inspector's.
  if (n.type !== "icon") want.delete("name");
  return INSPECT_EDITABLE.filter((k) => want.has(k));
}

/** Props typed as JSON (numbers, true/false, `[4, 8]`); the rest are text. */
const JSON_PROPS = new Set([
  "hidden",
  "truncate",
  "wrap",
  "border_width",
  "radius",
  "size",
  "gap",
  "grow",
  "min_w",
  "min_h",
  "max_w",
  "max_h",
  "padding",
  "w",
  "h",
]);

/**
 * How a prop is edited: a field for text (and for `w`, `h` and `padding`, which
 * may be `fill`, `50%` or `[4, 8]`), a checkbox for true or false, a number
 * with buttons to step it, or a menu of the values the compositor knows.
 */
export type Editor =
  | { kind: "text" }
  | { kind: "check" }
  | { kind: "number"; step: number }
  | { kind: "choice"; options: readonly string[] };

/** The menu's choice that takes a prop away, so the node goes back to its default. */
export const NO_CHOICE = "(default)";

const CHECKS = new Set(["hidden", "truncate", "wrap"]);
const NUMBERS = new Set(["size", "gap", "grow", "border_width", "radius", "min_w", "min_h", "max_w", "max_h"]);
/** A stack's `align` (across it) and `justify` (along it), as the compositor's layout reads them. */
const STACK_ALIGN = ["start", "center", "end", "stretch"];
const JUSTIFY = ["start", "center", "end", "between", "around"];
/** Text's `align`. */
const TEXT_ALIGN = ["left", "center", "right"];
const WEIGHTS = ["normal", "bold"];

/** How prop `key` of a `type` node is edited. */
export function editorFor(type: NodeKind, key: string): Editor {
  if (CHECKS.has(key)) return { kind: "check" };
  if (NUMBERS.has(key)) return { kind: "number", step: 1 };
  const text = type === "label" || type === "text";
  if (key === "align") return { kind: "choice", options: [NO_CHOICE, ...(text ? TEXT_ALIGN : STACK_ALIGN)] };
  if (key === "justify") return { kind: "choice", options: [NO_CHOICE, ...JUSTIFY] };
  if (key === "weight") return { kind: "choice", options: [NO_CHOICE, ...WEIGHTS] };
  return { kind: "text" };
}

/**
 * The number a stepper makes from `value` going `by` (a step up or down): not
 * below 0 (no prop it edits can be negative), and from 0 when it isn't a number.
 * A gap in rem stays in rem, `by` still being pixels.
 */
export function stepped(value: unknown, by: number): number | string {
  const length = typeof value === "string" ? /^(\d*\.?\d+)(px|rem)$/.exec(value.trim()) : null;
  if (length?.[2] === "rem") return `${Math.max(0, Number(length[1]) + by / 16)}rem`;
  if (length) return stepped(Number(length[1]), by);
  const n = typeof value === "number" && Number.isFinite(value) ? value : 0;
  return Math.max(0, Math.round((n + by) * 100) / 100);
}

/** The menu's choice for `value`: the value, or NO_CHOICE when it's unset or not one of `options`. */
export function choiceOf(value: unknown, options: readonly string[]): string {
  return typeof value === "string" && options.includes(value) ? value : NO_CHOICE;
}

/** A prop's value as it's shown in its field: text as it is, the rest as JSON, nothing as "". */
export function formatValue(v: unknown): string {
  if (v === undefined || v === null) return "";
  return typeof v === "string" ? v : JSON.stringify(v);
}

/**
 * What typing `text` into prop `key`'s field means: "" removes the prop (null),
 * numbers and the like are read as JSON (`w` and `h` may also be `fill` or
 * `50%`, and `gap` and `padding` `0.5rem`), and text props take the text as it is, so a label can say "42".
 */
export function parseValue(key: string, text: string): unknown {
  if (text === "") return null;
  if (!JSON_PROPS.has(key)) return text;
  try {
    return JSON.parse(text);
  } catch {
    return text;
  }
}

/** The windows to offer: all but the Inspector's own (`own`, once it's known). */
export function others(windows: InspectWindow[], own: number | undefined): InspectWindow[] {
  return windows.filter((w) => w.window !== own);
}

/**
 * The window to show: `current` while it's still open, else the frontmost of
 * `windows` (frontmost first, as inspect_windows gives them).
 */
export function pickWindow(windows: InspectWindow[], current: number | undefined): number | undefined {
  return windows.some((w) => w.window === current) ? current : windows[0]?.window;
}

/**
 * The icon names (Lucide's, kebab-case) that `query` finds, best first: the name
 * itself, then names starting with it, then names with a later word starting
 * with it (`up` finds `arrow-up`), then names with it anywhere; in `names`'
 * order within each. Spaces in the query stand for hyphens, so `arrow up`
 * finds `arrow-up`. An empty query finds them all.
 */
export function matchIcons(names: readonly string[], query: string): string[] {
  const q = query.trim().toLowerCase().replace(/\s+/g, "-");
  if (q === "") return [...names];
  const rank = (n: string) => (n === q ? 0 : n.startsWith(q) ? 1 : n.includes(`-${q}`) ? 2 : n.includes(q) ? 3 : 4);
  const ranked = names.map((n) => ({ n, r: rank(n) })).filter((x) => x.r < 4);
  // sort is stable, so names keep their order within a rank.
  return ranked.sort((a, b) => a.r - b.r).map((x) => x.n);
}

/** `0 B`, `512 B`, `1.5 KB`, `12 MB`: as the Monitor app shows bytes. */
export function bytes(n: number, locale?: string): string {
  return byteText(n, { locale, base: 1024, bytes: "B" });
}

/**
 * What a window takes in the compositor, in a line: `412 nodes · buffer 8.0 MB ·
 * images 1.2 MB`, bytes left out where there are none. "" from a compositor that
 * doesn't count (a window has a node at least).
 */
export function memoryLine(m: InspectMemory | undefined, locale?: string): string {
  if (!m || m.nodes === 0) return "";
  const parts = [countText(m.nodes, "node", "nodes", locale)];
  for (const [name, n] of [["buffer", m.buffer], ["images", m.images], ["surfaces", m.surfaces]] as const) {
    if (n > 0) parts.push(`${name} ${bytes(n, locale)}`);
  }
  return parts.join(" · ");
}

/**
 * The desktop background and what animating it costs, in a line:
 * `snow · 15 of 15 fps · 31.0 ms each · 46% of the time`, or why it's paused,
 * or `theme` for one that doesn't move. "" before the compositor has said.
 */
export function backgroundLine(b: InspectBackgroundResult | null): string {
  if (!b) return "";
  if (b.rate == null) return b.kind;
  if (b.paused) return `${b.kind} · paused: ${b.paused}`;
  const rate = Math.round(b.rate);
  if (b.frames === 0) return `${b.kind} · 0 of ${rate} fps`;
  return `${b.kind} · ${b.frames} of ${rate} fps · ${b.frame_ms.toFixed(1)} ms each · ${Math.round(b.share * 100)}% of the time`;
}

/** One line of a save's report: where, what, and why not if it wasn't saved. */
export function saveLine(item: UiSaveItem): string {
  const where = item.where ? `${item.where}  ` : "";
  return item.saved ? `${where}${item.what}` : `${where}${item.what}: ${item.error ?? "not saved"}`;
}

/** What a save (or, with `dry_run`, a preview) did, in a sentence. */
export function saveSummary(r: UiSaveResult): string {
  if (r.items.length === 0) return "Nothing to save: no props in this window were changed.";
  const saved = r.items.filter((i) => i.saved).length;
  const of = `${saved} of ${countText(r.items.length, "change", "changes")}`;
  if (r.dry_run) return `Would save ${of} to ${r.app}.`;
  if (saved === 0) return `Saved none of ${r.items.length} to ${r.app}.`;
  return `Saved ${of} to ${r.app}. Rebuild the app to run it from the source.`;
}
