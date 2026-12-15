// Reading and changing a style sheet's text for the Style Editor: the `:root`
// variables a sheet sets (and in which theme), the edit that sets or removes
// one, and where the compositor's mistakes are in the text. Positions are
// characters (code points), as db.splice and a text area's marks count them.
// It's a scanner, not a parser: it knows comments, strings and braces, which
// is enough to find `:root` blocks and their declarations.

/** Which theme a declaration is for: both (outside any theme block), or one. */
export type Scope = "both" | "light" | "dark";

/** A `--name: value` declaration in a `:root` block. */
export interface VarDecl {
  name: string;
  value: string;
  scope: Scope;
  /** The whole declaration, from its name to just past its `;` (or its end). */
  start: number;
  end: number;
  /** The value alone, trimmed. */
  valueStart: number;
  valueEnd: number;
}

/** A `:root` block: where its `{` and `}` are, and its theme. */
interface RootBlock {
  scope: Scope;
  open: number;
  close: number;
}

interface Scanned {
  chars: string[];
  vars: VarDecl[];
  roots: RootBlock[];
}

/** The theme a block's prelude (what comes before its `{`) picks, if any. */
function themeOf(prelude: string): Scope | null {
  const p = prelude.replace(/\s+/g, " ").trim().toLowerCase();
  if (p === "@dark" || /^@media \(? ?prefers-color-scheme: ?dark ?\)?$/.test(p)) return "dark";
  if (p === "@light" || /^@media \(? ?prefers-color-scheme: ?light ?\)?$/.test(p)) return "light";
  return null;
}

/** Whether a rule's selector list has `:root` as one of its selectors. */
function isRoot(prelude: string): boolean {
  return prelude.split(",").some((s) => s.trim() === ":root");
}

function scan(css: string): Scanned {
  const chars = Array.from(css);
  const vars: VarDecl[] = [];
  const roots: RootBlock[] = [];
  // Open blocks: the theme they're in, and whether each is a :root rule.
  const stack: { scope: Scope; root: boolean; open: number }[] = [];
  let prelude = "";
  // The declaration being read in a :root block: where it started.
  let declStart = -1;
  let i = 0;
  const scope = (): Scope => stack.at(-1)?.scope ?? "both";
  const inRoot = () => stack.at(-1)?.root === true;
  const finishDecl = (end: number, after: number) => {
    if (declStart < 0) return;
    const text = chars.slice(declStart, end).join("");
    const colon = text.indexOf(":");
    const name = colon < 0 ? "" : text.slice(0, colon).trim();
    if (name.startsWith("--")) {
      // The value, trimmed, as positions.
      let vs = declStart + Array.from(text.slice(0, colon + 1)).length;
      let ve = end;
      while (vs < ve && /\s/.test(chars[vs]!)) vs++;
      while (ve > vs && /\s/.test(chars[ve - 1]!)) ve--;
      let start = declStart;
      while (/\s/.test(chars[start]!)) start++;
      vars.push({ name, value: chars.slice(vs, ve).join(""), scope: scope(), start, end: after, valueStart: vs, valueEnd: ve });
    }
    declStart = -1;
  };
  while (i < chars.length) {
    const c = chars[i]!;
    if (c === "/" && chars[i + 1] === "*") {
      let j = i + 2;
      while (j < chars.length && !(chars[j] === "*" && chars[j + 1] === "/")) j++;
      i = Math.min(chars.length, j + 2);
      continue;
    }
    if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < chars.length && chars[j] !== c && chars[j] !== "\n") j += chars[j] === "\\" ? 2 : 1;
      if (inRoot() && declStart < 0) declStart = i;
      else if (!inRoot()) prelude += chars.slice(i, j + 1).join("");
      i = j + 1;
      continue;
    }
    if (c === "{") {
      finishDecl(i, i);
      const theme = stack.length === 0 ? themeOf(prelude) : null;
      const root = !theme && isRoot(prelude);
      stack.push({ scope: theme ?? scope(), root, open: i });
      prelude = "";
      i++;
      continue;
    }
    if (c === "}") {
      finishDecl(i, i);
      const block = stack.pop();
      if (block?.root) roots.push({ scope: block.scope, open: block.open, close: i });
      prelude = "";
      i++;
      continue;
    }
    if (inRoot()) {
      if (c === ";") finishDecl(i, i + 1);
      else if (declStart < 0 && !/\s/.test(c)) declStart = i;
    } else if (c === ";") {
      prelude = "";
    } else {
      prelude += c;
    }
    i++;
  }
  roots.sort((a, b) => a.open - b.open);
  return { chars, vars, roots };
}

/** Every `--name: value` declared in a `:root` block of `css`, in order. */
export function variables(css: string): VarDecl[] {
  return scan(css).vars;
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

/** An edit to a sheet's text: at `at`, delete `del` characters and insert `insert`. */
export interface Splice {
  at: number;
  del: number;
  insert: string;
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
  const { chars, vars, roots } = scan(css);
  const had = vars.filter((v) => v.name === name && v.scope === scope).at(-1);
  if (had) return { at: had.valueStart, del: had.valueEnd - had.valueStart, insert: value };
  const decl = `${name}: ${value};`;
  const block = roots.find((r) => r.scope === scope);
  if (block) {
    const inside = chars.slice(block.open + 1, block.close).join("");
    // Close the last declaration if it was left open.
    const last = inside.trimEnd().at(-1);
    const semi = last !== undefined && last !== ";" ? ";" : "";
    if (inside.includes("\n")) {
      // One declaration a line, indented as the others are.
      const indent = /\n([ \t]+)\S/.exec(inside)?.[1] ?? "  ";
      let at = block.close;
      while (at > block.open + 1 && (chars[at - 1] === " " || chars[at - 1] === "\t")) at--;
      if (chars[at - 1] === "\n") {
        if (semi) {
          // The `;` goes after the last declaration, before the line break.
          let end = at - 1;
          while (end > block.open + 1 && /\s/.test(chars[end - 1]!)) end--;
          const between = chars.slice(end, at).join("");
          return { at: end, del: at - end, insert: `;${between}${indent}${decl}\n` };
        }
        return { at, del: 0, insert: `${indent}${decl}\n` };
      }
      return { at: block.close, del: 0, insert: `${semi}\n${indent}${decl}\n` };
    }
    // A one-line block: `:root { --a: 1; --b: 2; }`.
    let at = block.close;
    while (at > block.open + 1 && chars[at - 1] === " ") at--;
    return { at, del: block.close - at, insert: `${semi} ${decl} ` };
  }
  const lead = chars.length === 0 || chars.at(-1) === "\n" ? "" : "\n";
  const sep = chars.length === 0 ? "" : "\n";
  const insert =
    scope === "both"
      ? `${lead}${sep}:root {\n  ${decl}\n}\n`
      : `${lead}${sep}@${scope} {\n  :root {\n    ${decl}\n  }\n}\n`;
  return { at: chars.length, del: 0, insert };
}

/** The edit that takes every declaration of `name` for `scope` out of `css`
 * (with the line it's on, if it's alone there), or null if there's none. */
export function removeVariable(css: string, name: string, scope: Scope): Splice | null {
  const { chars, vars } = scan(css);
  const had = vars.filter((v) => v.name === name && v.scope === scope).at(-1);
  if (!had) return null;
  let start = had.start;
  let end = had.end;
  // Alone on its line: take the line.
  let ls = start;
  while (ls > 0 && (chars[ls - 1] === " " || chars[ls - 1] === "\t")) ls--;
  let le = end;
  while (le < chars.length && (chars[le] === " " || chars[le] === "\t")) le++;
  if ((ls === 0 || chars[ls - 1] === "\n") && chars[le] === "\n") {
    start = ls;
    end = le + 1;
  } else {
    // Else the spaces after it.
    while (end < chars.length && chars[end] === " ") end++;
  }
  return { at: start, del: end - start, insert: "" };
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
