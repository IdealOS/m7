// Every rule of a style sheet, and the edits that set or remove one of its
// declarations. Positions are characters (code points), as db.splice and a text
// area's marks count them. It's a scanner, not a parser: it knows comments,
// strings and braces, and leaves what's wrong with a name or a value for the
// compositor to say.

import { parseColor, words } from "./values.ts";

/** Which theme a declaration is for: both (outside any theme block), or one. */
export type Scope = "both" | "light" | "dark";

/** An edit to a sheet's text: at `at`, delete `del` characters and insert `insert`. */
export interface Splice {
  at: number;
  del: number;
  insert: string;
}

/** The states a selector can ask for. `:pressed` is read as `active`, its other name. */
export const STATES = ["hover", "active", "focus", "disabled", "checked", "selected", "odd"] as const;
export type State = (typeof STATES)[number];

/** A selector: `:root`, or a kind, a class or both, with at most one state. */
export interface Selector {
  root: boolean;
  kind: string | null;
  class: string | null;
  state: State | null;
}

/** A `name: value` declaration. */
export interface Decl {
  name: string;
  value: string;
  /** The whole declaration, from its name to just past its `;` (or its end). */
  start: number;
  end: number;
  /** The value alone, trimmed. */
  valueStart: number;
  valueEnd: number;
}

/** One of a rule's selectors as written; `selector` is null if it isn't one. */
export interface WrittenSelector {
  selector: Selector | null;
  text: string;
  start: number;
  end: number;
}

export interface Rule {
  selectors: WrittenSelector[];
  scope: Scope;
  decls: Decl[];
  /** Its `{`. */
  open: number;
  /** Its `}`, or the text's end if it never closes. */
  close: number;
  closed: boolean;
  /** Whether it's in a block the compositor skips: another rule, or an at-rule
   * that isn't a theme. */
  nested: boolean;
}

/** An `@dark` or `@light` block (or its `@media`): where its braces are. */
interface ThemeBlock {
  scope: Scope;
  open: number;
  close: number;
}

interface Scanned {
  chars: string[];
  rules: Rule[];
  /** The theme blocks that close. */
  themes: ThemeBlock[];
}

/** `text` as a selector, or null if the dialect has none like it. (A kind no
 * widget has is taken: the compositor says when there's no such kind.) */
export function parseSelector(text: string): Selector | null {
  if (text === ":root") return { root: true, kind: null, class: null, state: null };
  const m = /^([A-Za-z][\w-]*)?(?:\.([\w-]+))?(?::([\w-]+))?$/.exec(text);
  if (!m || (!m[1] && !m[2])) return null;
  const name = m[3] === "pressed" ? "active" : m[3];
  const state = STATES.find((s) => s === name) ?? null;
  if (name && !state) return null;
  return { root: false, kind: m[1] ?? null, class: m[2] ?? null, state };
}

/** A selector as written in a sheet. */
export function printSelector(s: Selector): string {
  if (s.root) return ":root";
  return (s.kind ?? "") + (s.class ? `.${s.class}` : "") + (s.state ? `:${s.state}` : "");
}

/** Whether two selectors are one and the same. */
export function same(a: Selector | null, b: Selector): boolean {
  return a !== null && a.root === b.root && a.kind === b.kind && a.class === b.class && a.state === b.state;
}

/** The theme a block's prelude (what comes before its `{`) picks, if any. */
function themeOf(prelude: string): Scope | null {
  const p = prelude.replace(/\s+/g, " ").trim().toLowerCase();
  if (p === "@dark" || /^@media \(? ?prefers-color-scheme: ?dark ?\)?$/.test(p)) return "dark";
  if (p === "@light" || /^@media \(? ?prefers-color-scheme: ?light ?\)?$/.test(p)) return "light";
  return null;
}

/** Whether `:root` is one of a rule's selectors. */
export function isRoot(rule: Rule): boolean {
  return rule.selectors.some((s) => s.selector?.root);
}

/** Whether the compositor applies a rule: each of its selectors is one, and
 * `:root` doesn't share it with others. */
export function applies(rule: Rule): boolean {
  if (rule.nested || rule.selectors.some((s) => !s.selector)) return false;
  return !isRoot(rule) || rule.selectors.every((s) => s.selector?.root);
}

export function scan(css: string): Scanned {
  const chars = Array.from(css);
  const rules: Rule[] = [];
  const themes: ThemeBlock[] = [];
  const stack: { scope: Scope; open: number; theme: boolean; rule: Rule | null }[] = [];
  // Where the characters since the last `;`, `{` or `}` are, less comments: a
  // block's prelude, or a declaration.
  let run: number[] = [];
  // The `:` after the name, in a declaration.
  let colon = -1;
  const text = (at: number[]) => at.map((p) => chars[p]!).join("");
  const isSpace = (p: number) => /\s/.test(chars[p]!);
  const restart = () => {
    run = [];
    colon = -1;
  };

  const finishDecl = (end: number, after: number) => {
    const rule = stack.at(-1)?.rule;
    if (!rule || colon < 0) return;
    const name = text(run.filter((p) => p < colon)).trim();
    if (!name.startsWith("--") && !/^-?[A-Za-z][\w-]*$/.test(name)) return;
    let vs = colon + 1;
    let ve = end;
    while (vs < ve && isSpace(vs)) vs++;
    while (ve > vs && isSpace(ve - 1)) ve--;
    const start = run.find((p) => !isSpace(p))!;
    rule.decls.push({ name, value: chars.slice(vs, ve).join(""), start, end: after, valueStart: vs, valueEnd: ve });
  };

  /** The selectors the prelude lists. */
  const selectors = (): WrittenSelector[] => {
    const parts: number[][] = [[]];
    for (const p of run) {
      if (chars[p] === ",") parts.push([]);
      else parts.at(-1)!.push(p);
    }
    return parts.map((part) => {
      const t = text(part).trim();
      const start = part.find((p) => !isSpace(p)) ?? part[0] ?? run[0] ?? 0;
      const end = (part.findLast((p) => !isSpace(p)) ?? start - 1) + 1;
      return { selector: parseSelector(t), text: t, start, end };
    });
  };

  let i = 0;
  while (i < chars.length) {
    const c = chars[i]!;
    const top = stack.at(-1);
    if (c === "/" && chars[i + 1] === "*") {
      let j = i + 2;
      while (j < chars.length && !(chars[j] === "*" && chars[j + 1] === "/")) j++;
      i = Math.min(chars.length, j + 2);
      continue;
    }
    if (c === '"' || c === "'") {
      // A string ends at its quote, or (never closed) its line.
      let j = i + 1;
      while (j < chars.length && chars[j] !== c && chars[j] !== "\n") j += chars[j] === "\\" ? 2 : 1;
      for (const past = Math.min(j + 1, chars.length); i < past; i++) run.push(i);
      continue;
    }
    if (c === "{") {
      finishDecl(i, i);
      const scope = top?.scope ?? "both";
      // A block in a :root (one left open, as it's typed) is nobody's: its
      // variables aren't ones the sheet sets.
      if (top?.rule && isRoot(top.rule)) run = [];
      const prelude = text(run).trim();
      const theme = top ? null : themeOf(prelude);
      let rule: Rule | null = null;
      if (!theme && !prelude.startsWith("@")) {
        const nested = top !== undefined && !top.theme;
        rule = { selectors: selectors(), scope, decls: [], open: i, close: chars.length, closed: false, nested };
        rules.push(rule);
      }
      stack.push({ scope: theme ?? scope, open: i, theme: theme !== null, rule });
      restart();
    } else if (c === "}") {
      finishDecl(i, i);
      stack.pop();
      if (top?.rule) Object.assign(top.rule, { close: i, closed: true });
      if (top?.theme) themes.push({ scope: top.scope, open: top.open, close: i });
      restart();
    } else if (c === ";") {
      finishDecl(i, i + 1);
      restart();
    } else {
      if (c === ":" && colon < 0 && top?.rule) colon = i;
      run.push(i);
    }
    i++;
  }
  return { chars, rules, themes };
}

/** Every rule of `css`, in order, those the compositor leaves out too (see
 * `applies`). A declaration still being typed at the text's end isn't listed. */
export function rules(css: string): Rule[] {
  return scan(css).rules;
}

const SIDES = ["top", "right", "bottom", "left"];
const CORNERS = ["top-left", "top-right", "bottom-right", "bottom-left"];

/** What each shorthand sets besides itself, whatever its value. */
const LONGHANDS = new Map<string, readonly string[]>(Object.entries({
  background: ["background-color", "background-image", "background-clip"],
  border: [
    "border-width",
    "border-style",
    "border-color",
    ...SIDES.flatMap((s) => [`border-${s}`, `border-${s}-width`]),
  ],
  "border-width": SIDES.map((s) => `border-${s}-width`),
  "border-radius": CORNERS.map((c) => `border-${c}-radius`),
  "border-image": ["border-image-source", "border-image-slice"],
  outline: ["outline-width"],
  padding: SIDES.map((s) => `padding-${s}`),
  transition: ["transition-property", "transition-duration", "transition-timing-function", "transition-delay"],
  ...Object.fromEntries(SIDES.map((s) => [`border-${s}`, [`border-${s}-width`]])),
}));

/** A property's name, the same for both spellings of one. */
export function propName(name: string): string {
  return name === "-webkit-background-clip" ? "background-clip" : name;
}

/** The other properties a declaration sets, whatever they were before it. */
export function resets(d: Pick<Decl, "name" | "value">): readonly string[] {
  const all = LONGHANDS.get(d.name) ?? [];
  // These set a colour only if they name one.
  const side = /^border-(top|right|bottom|left)$/.test(d.name);
  const color = d.name === "outline" ? "outline-color" : side ? "border-color" : null;
  return color && words(d.value).some((w) => parseColor(w)) ? [...all, color] : all;
}

/** Whether `value` can be written as a declaration's and stay one: a `;`, a
 * brace or an unclosed string or comment would change what's round it. */
export function fits(value: string): boolean {
  const v = value.trim();
  const [rule, ...more] = rules(`a{b:${v};c:d}e{}`);
  return v !== "" && more.length === 1 && rule!.decls.length === 2 && rule!.decls[0]!.value === v;
}

/** The edit that adds `decl` (`name: value;`) to the end of a block, as its
 * other declarations are written. */
export function addDeclaration(chars: readonly string[], block: { open: number; close: number }, decl: string): Splice {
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

/** The edit that takes a declaration out, with the line it's on if it's alone there. */
export function cutDeclaration(chars: readonly string[], d: Decl): Splice {
  let start = d.start;
  let end = d.end;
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

/** The edit that takes `d` out of `rule`, and the rule too if that leaves it
 * empty, with the blank line before it: what `appendRule` added. A theme block
 * left with nothing in it goes as well. */
export function cutFrom(s: Scanned, rule: Rule, d: Decl): Splice {
  const { chars, themes } = s;
  const blank = (from: number, to: number) => chars.slice(from, to).every((c) => /\s/.test(c));
  const first = rule.selectors[0]!.start;
  // (A comment in it is somebody's to keep.)
  const bare = blank(rule.open + 1, d.start) && blank(d.end, rule.close) && !chars.slice(first, rule.open).join("").includes("/*");
  if (!rule.closed || !bare) return cutDeclaration(chars, d);
  let [from, to] = [first, rule.close + 1];
  const theme = themes.find((t) => t.open < first && rule.close < t.close);
  if (theme && blank(theme.open + 1, from) && blank(to, theme.close)) {
    // Its prelude is all that's between it and what came before.
    let at = theme.open;
    while (at > 0 && !"};/".includes(chars[at - 1]!)) at--;
    while (/\s/.test(chars[at]!)) at++;
    [from, to] = [at, theme.close + 1];
  }
  // With its lines, if it has them to itself.
  let ls = from;
  while (chars[ls - 1] === " " || chars[ls - 1] === "\t") ls--;
  let le = to;
  while (chars[le] === " " || chars[le] === "\t") le++;
  if ((ls === 0 || chars[ls - 1] === "\n") && (le === chars.length || chars[le] === "\n")) {
    from = ls;
    to = Math.min(le + 1, chars.length);
    if (chars[from - 1] === "\n" && (from === 1 || chars[from - 2] === "\n")) from--;
  }
  return { at: from, del: to - from, insert: "" };
}

/** The edit that adds a rule holding `decl` at the end of a sheet, in a theme
 * block of its own for one theme. */
export function appendRule(chars: readonly string[], selector: string, scope: Scope, decl: string): Splice {
  const lead = chars.length === 0 || chars.at(-1) === "\n" ? "" : "\n";
  const sep = chars.length === 0 ? "" : "\n";
  const insert =
    scope === "both"
      ? `${lead}${sep}${selector} {\n  ${decl}\n}\n`
      : `${lead}${sep}@${scope} {\n  ${selector} {\n    ${decl}\n  }\n}\n`;
  return { at: chars.length, del: 0, insert };
}

/**
 * Where `prop` is set, or would be, for exactly `selector` in `scope`: the
 * declaration in force among that selector's rules, if there is one, and the
 * rule to write it in, if there is one. A declaration that a later shorthand
 * resets (`background-color`, then `background`) isn't in force, so the rule
 * is then one from the shorthand's on. A rule for the selector alone is
 * preferred to one it shares.
 */
export function locate(all: readonly Rule[], selector: Selector, scope: Scope, prop: string): { rule?: Rule; decl?: Decl } {
  const mine = all.filter(
    (r) => applies(r) && r.scope === scope && r.selectors.some((w) => same(w.selector, selector)),
  );
  const name = propName(prop);
  let found: { rule: Rule; decl: Decl } | undefined;
  let from = 0;
  mine.forEach((rule, i) => {
    for (const decl of rule.decls) {
      if (propName(decl.name) === name) found = { rule, decl };
      else if (resets(decl).includes(name)) {
        found = undefined;
        from = i;
      }
    }
  });
  if (found) return found;
  const open = mine.slice(from).filter((r) => r.closed);
  return { rule: open.findLast((r) => r.selectors.length === 1) ?? open.at(-1) };
}

/**
 * The edit that sets `prop` to `value` for `selector` in `scope`: the
 * declaration in force changes; without one, it's added to the selector's rule;
 * without that, a rule is added at the end (in the theme block that ends the
 * sheet, if it's that theme's). A rule with several selectors is edited in
 * place, for all of them: see `splitOff`.
 */
export function setDeclaration(css: string, selector: Selector, scope: Scope, prop: string, value: string): Splice {
  const s = scan(css);
  const { rule, decl } = locate(s.rules, selector, scope, prop);
  if (decl) return { at: decl.valueStart, del: decl.valueEnd - decl.valueStart, insert: value };
  const text = `${prop}: ${value};`;
  if (rule) return addDeclaration(s.chars, rule, text);
  const theme = s.themes.at(-1);
  if (theme?.scope === scope && s.rules.every((r) => r.open < theme.close)) {
    let at = theme.close;
    while (s.chars[at - 1] === " " || s.chars[at - 1] === "\t") at--;
    const lead = s.chars[at - 1] === "\n" ? "" : "\n";
    return { at, del: theme.close - at, insert: `${lead}  ${printSelector(selector)} {\n    ${text}\n  }\n` };
  }
  return appendRule(s.chars, printSelector(selector), scope, text);
}

/** The edit that takes the declaration of `prop` in force for `selector` in
 * `scope` out of `css`, or null if there's none. From a rule with several
 * selectors, it goes for all of them. A rule left empty goes too. */
export function removeDeclaration(css: string, selector: Selector, scope: Scope, prop: string): Splice | null {
  const s = scan(css);
  const { rule, decl } = locate(s.rules, selector, scope, prop);
  return rule && decl ? cutFrom(s, rule, decl) : null;
}

/** The edit that sets `prop` for `selector` alone where `setDeclaration`
 * would change a rule it shares: a rule of its own, right after that one, so it
 * wins. Null where there's no shared rule to split from. */
export function splitOff(css: string, selector: Selector, scope: Scope, prop: string, value: string): Splice | null {
  const s = scan(css);
  const { rule } = locate(s.rules, selector, scope, prop);
  if (!rule?.closed || rule.selectors.length < 2) return null;
  // Indented as the rule's first line is.
  const first = rule.selectors[0]!.start;
  let ls = first;
  while (s.chars[ls - 1] === " " || s.chars[ls - 1] === "\t") ls--;
  const indent = ls === 0 || s.chars[ls - 1] === "\n" ? s.chars.slice(ls, first).join("") : "";
  const insert = `\n${indent}${printSelector(selector)} {\n${indent}  ${prop}: ${value};\n${indent}}`;
  return { at: rule.close + 1, del: 0, insert };
}
