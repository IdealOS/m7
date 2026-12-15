// Reading and changing a style sheet's text for the Style Editor: the `:root`
// variables a sheet sets (and in which theme), the edit that sets or removes
// one, and where the compositor's mistakes are in the text. Positions are
// characters (code points), as db.splice and a text area's marks count them.
// rules.ts finds the rules.

import { addDeclaration, appendRule, cutDeclaration, type Decl, isRoot, scan, type Scope, type Splice } from "./rules.ts";

export type { Scope, Splice } from "./rules.ts";

/** A `--name: value` declaration in a `:root` block. */
export interface VarDecl extends Decl {
  scope: Scope;
}

/** Every `--name: value` declared in a `:root` block of `css`, in order. */
export function variables(css: string): VarDecl[] {
  return scan(css)
    .rules.filter(isRoot)
    .flatMap((r) => r.decls.filter((d) => d.name.startsWith("--")).map((d) => ({ ...d, scope: r.scope })));
}

/** A variable's values: for both themes, and for each theme alone. */
export interface VarValues {
  both?: string;
  light?: string;
  dark?: string;
}

/** Each variable's values in `css` (the last declaration of each wins), in the
 * order the variables first appear. */
export function variableValues(css: string): Map<string, VarValues> {
  const out = new Map<string, VarValues>();
  for (const v of variables(css)) {
    const had = out.get(v.name) ?? {};
    had[v.scope] = v.value;
    out.set(v.name, had);
  }
  return out;
}

/** The value in effect in theme `theme`: one set for that theme alone, or for both. */
export function valueIn(values: VarValues | undefined, theme: "light" | "dark"): string | undefined {
  return values?.[theme] ?? values?.both;
}

/** Apply `s` to `text`, for tests and for working out what's next. */
export function applySplice(text: string, s: Splice): string {
  const chars = Array.from(text);
  return [...chars.slice(0, s.at), s.insert, ...chars.slice(s.at + s.del)].join("");
}

/**
 * The edit that sets variable `name` to `value` for `scope` in `css`: its last
 * declaration there changes; without one, it's added to the first `:root`
 * block for that scope; without that, a block is added at the end.
 */
export function setVariable(css: string, name: string, value: string, scope: Scope): Splice {
  const had = variables(css).findLast((v) => v.name === name && v.scope === scope);
  if (had) return { at: had.valueStart, del: had.valueEnd - had.valueStart, insert: value };
  const { chars, rules } = scan(css);
  const decl = `${name}: ${value};`;
  const block = rules.find((r) => isRoot(r) && r.closed && r.scope === scope);
  return block ? addDeclaration(chars, block, decl) : appendRule(chars, ":root", scope, decl);
}

/** The edit that takes the last declaration of `name` for `scope` out of `css`
 * (with the line it's on, if it's alone there), or null if there's none. */
export function removeVariable(css: string, name: string, scope: Scope): Splice | null {
  const had = variables(css).findLast((v) => v.name === name && v.scope === scope);
  return had ? cutDeclaration(Array.from(css), had) : null;
}

/** A mistake as the compositor reports it: line and column from 1, in characters. */
export interface Mistake {
  line: number;
  col: number;
  message: string;
}

/**
 * Where each mistake is in `css`, as a character range to mark: from its
 * column to the end of what it's in (the next `;`, `{` or `}`, or the line's
 * end), at least one character; a mistake at a line's end marks the line.
 */
export function mistakeRanges(css: string, mistakes: readonly Mistake[]): [number, number][] {
  const chars = Array.from(css);
  // Where each line starts.
  const starts = [0];
  chars.forEach((c, i) => {
    if (c === "\n") starts.push(i + 1);
  });
  return mistakes.map(({ line, col }) => {
    const ls = starts[Math.min(Math.max(line, 1), starts.length) - 1]!;
    let le = ls;
    while (le < chars.length && chars[le] !== "\n") le++;
    let from = Math.min(ls + Math.max(col, 1) - 1, le);
    let to = from;
    while (to < le && !";{}".includes(chars[to]!)) to++;
    while (to > from && /\s/.test(chars[to - 1]!)) to--;
    if (to === from) {
      // Nothing after it on the line: mark the line (or the character before).
      from = ls;
      while (from < le && /\s/.test(chars[from]!)) from++;
      to = le;
      if (to === from) return [Math.max(0, ls - 1), Math.min(chars.length, Math.max(ls, 1))];
    }
    return [from, to];
  });
}

/** Whether a value is a colour the swatches can show and the picker can change. */
export function isColor(value: string): boolean {
  return /^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(value.trim()) || /^(rgba?|hsla?)\(/i.test(value.trim());
}

/** `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` as `#rrggbb` and its alpha
 * (`""` when opaque); null for anything else. */
export function splitHex(value: string): { rgb: string; alpha: string } | null {
  const v = value.trim().toLowerCase();
  let m = /^#([0-9a-f])([0-9a-f])([0-9a-f])([0-9a-f])?$/.exec(v);
  if (m) {
    const d = (s: string | undefined) => (s === undefined ? "" : s + s);
    return { rgb: `#${d(m[1])}${d(m[2])}${d(m[3])}`, alpha: d(m[4]) };
  }
  m = /^#([0-9a-f]{6})([0-9a-f]{2})?$/.exec(v);
  return m ? { rgb: `#${m[1]}`, alpha: m[2] ?? "" } : null;
}

/** `value` with its `var(--name)` references followed through `lookup`, to
 * show a swatch for a variable that names another. Stops after a few hops. */
export function resolve(value: string, lookup: (name: string) => string | undefined): string {
  let v = value.trim();
  for (let hops = 0; hops < 8; hops++) {
    const m = /^var\(\s*(--[\w-]+)\s*(?:,\s*(.+))?\)$/.exec(v);
    if (!m) return v;
    const next = lookup(m[1]!) ?? m[2];
    if (next === undefined) return v;
    v = next.trim();
  }
  return v;
}
