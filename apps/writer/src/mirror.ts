// The document as the text area has it: every look spelled out, in px, with a list's
// bullets and numbers. `drawn` makes it from the paragraphs, and `changeTo` says what to
// tell the text area so what it has is that.
//
// Each look carries the paragraph's own (`own`), which comes back with what's typed.

import type { RichParagraph, RichSheet, TextLook } from "moxonkit";
import { type Page, room as roomOn, sheet } from "./paper.ts";
import { type Flowing, intern, type ListKind, type Para, type Paras, type Run, type Shift, shiftOf, startOf, textOf, together } from "./model.ts";
import { full, type Look, LINK_INK, POINT, type StyleId, STYLES } from "./styles.ts";

export interface Drawn extends Flowing<TextLook> {
  readonly shape: Omit<RichParagraph, "runs" | "end" | "break" | "section" | "picture" | "cell">;
  readonly section?: RichSheet;
}

/** How far in each level is, in px. */
const STEP = 32;
const BULLETS = ["•", "◦", "▪"];

const looks = new Map<StyleId, WeakMap<Look, TextLook>>();
/** All of how text with `look` in a paragraph of `style` is drawn. */
export function drawnLook(style: StyleId, look: Look): TextLook {
  let of = looks.get(style);
  if (!of) looks.set(style, (of = new WeakMap()));
  let made = of.get(look);
  if (!made) {
    const { size, bold, ...rest } = full(style, look);
    const link = look.link === undefined ? {} : { underline: true, color: look.color ?? LINK_INK };
    made = intern<TextLook>({ ...rest, ...link, size: Math.round(size * POINT * 100) / 100, weight: bold ? "bold" : "normal", own: look });
    of.set(look, made);
  }
  return made;
}
/** A look the text area told, as the one it was. */
export const heardLook = (v: TextLook): TextLook => intern(v);
export const ownOf = (v: TextLook): Look => intern((v.own ?? {}) as Look);

function letters(n: number): string {
  let s = "";
  for (; n > 0; n = Math.floor((n - 1) / 26)) s = String.fromCharCode(97 + ((n - 1) % 26)) + s;
  return s;
}
function roman(n: number): string {
  const all: [number, string][] = [[1000, "m"], [900, "cm"], [500, "d"], [400, "cd"], [100, "c"], [90, "xc"], [50, "l"], [40, "xl"], [10, "x"], [9, "ix"], [5, "v"], [4, "iv"], [1, "i"]];
  let s = "";
  for (const [v, r] of all) for (; n >= v; n -= v) s += r;
  return s;
}
/** Each paragraph's bullet or number, or "". A list goes on through what's deeper in it, and
 * past what isn't in it if it says so. */
export function markers(paras: Paras): string[] {
  const open: { kind: ListKind; n: number }[] = [];
  return paras.map((p, i) => {
    if (!p.list) return "";
    // Each cell of a table has its own.
    const was = paras[i - 1];
    if (!p.goesOn && !(was?.list && together(p, was))) open.length = 0;
    const level = p.level ?? 0;
    open.length = Math.min(open.length, level + 1);
    const n = open[level]?.kind === p.list ? open[level]!.n + 1 : 1;
    open[level] = { kind: p.list, n };
    if (p.list === "bullet") return BULLETS[level % 3]!;
    return `${[String, letters, roman][level % 3]!(n)}.`;
  });
}

const made = new WeakMap<Para, { key: string; drawn: Drawn }>();
/** `paras` as the text area shows them, pictures no larger than there's room for on the
 * paper they're on: `first`, or their section's. Those in `named` have something on the
 * page that goes with them, and say who they are. */
export function drawn(paras: Paras, first: Page | { w: number; h: number }, named: ReadonlySet<string> = new Set()): readonly Drawn[] {
  const facing = "paper" in first && first.facing === true;
  let room = "paper" in first ? roomOn(first) : first;
  const marks = markers(paras);
  return paras.map((p, i) => {
    if (p.section) room = roomOn(p.section);
    const marker = marks[i]!;
    const next = paras[i + 1];
    const tight = p.list !== undefined && next?.list !== undefined && together(p, next);
    const has = named.has(p.id);
    const key = `${marker} ${tight} ${has} ${p.section ? facing : ""} ${p.picture ? `${room.w} ${room.h}` : ""}`;
    const kept = made.get(p);
    if (kept?.key === key) return kept.drawn;
    const s = STYLES[p.style];
    const indent = (s.indent ?? 0) * POINT + (p.list ? STEP : 0) + (p.level ?? 0) * STEP;
    const { picture } = p;
    const k = picture ? Math.min(1, (room.w - indent) / picture.w, room.h / picture.h) : 1;
    const d: Drawn = {
      runs: p.runs.map((r): Run<TextLook> => ({ text: r.text, look: drawnLook(p.style, r.look) })),
      end: drawnLook(p.style, p.end),
      shape: {
        align: p.align ?? "left", indent, before: s.before * POINT, after: (tight ? 2 : s.after) * POINT,
        line: p.line ?? s.line, marker, keep: s.keep ?? false, ...(has ? { name: p.id } : {}),
      },
      ...(p.cell ? { cell: p.cell } : {}),
      ...(p.break ? { break: true } : {}),
      ...(p.section ? { section: { ...sheet(p.section), facing } } : {}),
      ...(picture ? { picture: { blob: picture.blob, w: picture.w * k, h: picture.h * k } } : {}),
    };
    made.set(p, { key, drawn: d });
    return d;
  });
}

function alike(a: Drawn, b: Drawn): boolean {
  if (a === b) return true;
  if (a.runs.length !== b.runs.length || !a.break !== !b.break) return false;
  if (a.runs.some((r, i) => r.text !== b.runs[i]!.text || (r.look !== b.runs[i]!.look && !a.picture))) return false;
  if (!together(a, b)) return false;
  if (a.runs.length === 0 && a.end !== b.end) return false;
  if (JSON.stringify(a.section) !== JSON.stringify(b.section)) return false;
  return (a.shape === b.shape || JSON.stringify(a.shape) === JSON.stringify(b.shape)) && JSON.stringify(a.picture) === JSON.stringify(b.picture);
}

export const told = (d: Drawn): RichParagraph => ({
  ...d.shape,
  ...(d.cell ? { cell: d.cell } : {}),
  ...(d.break ? { break: true } : {}),
  ...(d.section ? { section: d.section } : {}),
  ...(d.picture ? { picture: d.picture } : { runs: d.runs.map((r) => ({ ...r.look, text: r.text })), end: d.end }),
});

/** The paragraphs to change for `has` to be `want`, and what that does to its text.
 * Null if it is. */
export function changeTo(has: readonly Drawn[], want: readonly Drawn[]): { change: { at: number; remove: number; insert: RichParagraph[] }; shift: Shift | null } | null {
  const most = Math.min(has.length, want.length);
  let at = 0;
  while (at < most && alike(has[at]!, want[at]!)) at++;
  let end = 0;
  while (end < most - at && alike(has[has.length - 1 - end]!, want[want.length - 1 - end]!)) end++;
  if (at === has.length && at === want.length) return null;
  const [gone, come] = [has.slice(at, has.length - end), want.slice(at, want.length - end)];
  return { change: { at, remove: gone.length, insert: come.map(told) }, shift: shiftOf(startOf(has, at), gone.map(textOf), come.map(textOf)) };
}
