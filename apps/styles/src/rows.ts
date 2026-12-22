// The panel's rows, worked out from the sheets: for each property of a part (or
// variable), the value in use, where it's from, and what the sheet itself says.

import { type Cascade, type From, resolveAll, type VariableSource } from "./cascade.ts";
import { CLASSES, type Part, partKey, readsProperty, type Section } from "./catalog.ts";
import { type Decl, isRoot, locate, propName, type Rule, same, type Scope, type State } from "./rules.ts";
import type { VarValues } from "./sheet.ts";

export type Theme = "light" | "dark";

/** Where the value in use is from: the sheet's rule for this very part
 * (`here`), another of its rules, the sheet the app came with (`app`), the built-in
 * sheet, the part's Normal state (for a state's row), or nowhere. */
export type Origin = "here" | "elsewhere" | "app" | "builtin" | "normal-state" | "unset";

export interface Row {
  /** The property's name, or the variable's. */
  name: string;
  /** The value in use, as written; what the sheet says where nothing uses it. */
  value: string;
  /** That with its variables followed. */
  resolved: string;
  origin: Origin;
  /** The rule the value in use is from, for a property. */
  source: { rule: Rule; from: From } | null;
  /** What the sheet says for exactly this part, in the scope being edited. */
  own: { decl: Decl; rule: Rule } | null;
  /** The sheet says something, and something else wins. */
  beaten: boolean;
  /** The other selectors of the sheet's rule, changed along with it. */
  shared: string[];
}

export interface View {
  cascade: Cascade;
  /** The edited sheet's rules. */
  rules: readonly Rule[];
  scope: Scope;
  /** The theme to show values in. */
  theme: Theme;
}

/** The properties of `part` that are set: those it reads that any sheet sets,
 * and whatever else the sheet sets for it. `drafts` are listed too, unset. */
export function partRows(view: View, part: Part, drafts: readonly string[] = []): Row[] {
  const { cascade, rules, scope, theme } = view;
  const whole = { ...part.selector, kind: part.selector.kind ?? part.kind ?? null };
  const computed = cascade.computed(whole, theme, part.classes);
  const mine = rules.filter((r) => r.scope === scope && r.selectors.some((w) => same(w.selector, part.selector)));
  const set = mine.flatMap((r) => r.decls.map((d) => propName(d.name)).filter((n) => !n.startsWith("--")));
  const names = new Set([...[...computed.keys()].filter((n) => readsProperty(part, n)), ...set, ...drafts]);
  const place = (n: string) => {
    const i = part.reads.indexOf(n);
    return i < 0 ? part.reads.length : i;
  };
  return [...names]
    .sort((a, b) => place(a) - place(b))
    .map((name) => {
      const used = computed.get(name);
      const found = locate(mine, part.selector, scope, name);
      const own = found.decl ? { decl: found.decl, rule: found.rule! } : null;
      const wins = own !== null && used?.from === "sheet" && used.decl.start === own.decl.start;
      return {
        name,
        value: used?.decl.value ?? own?.decl.value ?? "",
        resolved: used?.value ?? (own ? resolveAll(own.decl.value, (n) => cascade.variable(n, theme)) : ""),
        origin: wins ? "here" : !used ? "unset" : used.origin === "sheet" ? "elsewhere" : used.origin,
        source: used ? { rule: used.rule, from: used.from } : null,
        own,
        beaten: own !== null && !wins,
        shared: own ? own.rule.selectors.filter((w) => !same(w.selector, part.selector)).map((w) => w.text) : [],
      };
    });
}

/** Whether two rows show the same. Where in the text theirs are doesn't count:
 * an edit moves all that's after it. */
export function alike(a: Row, b: Row): boolean {
  return (
    a.name === b.name && a.value === b.value && a.resolved === b.resolved && a.origin === b.origin && a.beaten === b.beaten &&
    a.own?.decl.value === b.own?.decl.value && a.shared.join() === b.shared.join()
  );
}

/** What of `part` can still be added: what it reads that has no row. */
export function addable(part: Part, rows: readonly Row[]): string[] {
  const had = new Set(rows.map((r) => r.name));
  return part.reads.filter((p) => !had.has(p));
}

/** Variable `name`'s row. */
export function variableRow(view: View, name: string, resolve: (value: string) => string): Row {
  const { cascade, rules, scope, theme } = view;
  const used = cascade.variableSource(name, theme);
  let own: Row["own"] = null;
  for (const rule of rules) {
    if (rule.scope !== scope || !isRoot(rule)) continue;
    for (const decl of rule.decls) if (decl.name === name) own = { decl, rule };
  }
  const wins = own !== null && used?.from === "sheet" && used.scope === scope;
  const value = used?.value ?? own?.decl.value ?? "";
  return {
    name,
    value,
    resolved: resolve(value),
    origin: wins ? "here" : !used ? "unset" : used.from === "sheet" ? "elsewhere" : used.from,
    source: null,
    own,
    beaten: own !== null && !wins,
    shared: [],
  };
}

/** The variables to list: each sheet's in turn, without repeats. */
export function variableNames(...sheets: ReadonlyMap<string, VarValues>[]): string[] {
  return [...new Set(sheets.flatMap((s) => [...s.keys()]))];
}

/** Whether the sheet sets anything of `part`, in any theme and state. */
export function isSet(rules: readonly Rule[], part: Part): boolean {
  const key = partKey(part.selector);
  // (A `:root` that only sets variables is the variables' business.)
  return rules.some(
    (r) =>
      r.selectors.some((w) => w.selector && partKey(w.selector) === key) && r.decls.some((d) => !d.name.startsWith("--")),
  );
}

/** Whether the sheet sets anything in `section`. */
export function sectionIsSet(rules: readonly Rule[], section: Section): boolean {
  if (section.variables && rules.some((r) => isRoot(r) && r.decls.some((d) => d.name.startsWith("--")))) return true;
  return section.parts.some((p) => isSet(rules, p));
}

/** The states the sheet has rules of `part` for, in any theme. */
export function statesSet(rules: readonly Rule[], part: Part): State[] {
  const key = partKey(part.selector);
  const found = rules.flatMap((r) =>
    r.selectors.flatMap((w) => (w.selector?.state && partKey(w.selector) === key ? [w.selector.state] : [])),
  );
  return [...new Set(found)];
}

/** What of a section a filter shows: every part of it (its title matches), or
 * for each part all its rows or only some. Null when it shows none. */
export interface Shown {
  parts: ReadonlyMap<string, "all" | "matching">;
  variables: "all" | "matching" | "none";
}

export function filtered(section: Section, variables: readonly string[], text: string): Shown | null {
  const f = text.trim().toLowerCase();
  const has = (s: string) => s.toLowerCase().includes(f);
  if (f === "" || has(section.title)) {
    return { parts: new Map(section.parts.map((p) => [partKey(p.selector), "all"])), variables: section.variables ? "all" : "none" };
  }
  const parts = new Map<string, "all" | "matching">();
  for (const p of section.parts) {
    if (has(p.name) || (p.selector.class && has(`.${p.selector.class}`)) || (p.selector.kind && has(p.selector.kind))) {
      parts.set(partKey(p.selector), "all");
    } else if (section.id !== CLASSES && p.reads.some(has)) parts.set(partKey(p.selector), "matching");
  }
  const vars = section.variables === true && variables.some(has);
  return parts.size > 0 || vars ? { parts, variables: vars ? "matching" : "none" } : null;
}

/** What the compositor says is wrong with the sheet's own value for a row, if
 * anything is: the mistake whose mark is in its declaration. */
export function mistakeIn(
  row: Row, mistakes: readonly { message: string }[], marks: readonly (readonly [number, number])[],
): string | null {
  const own = row.own?.decl;
  const i = own ? marks.findIndex(([from]) => from >= own.start && from < own.end) : -1;
  return mistakes[i]?.message ?? null;
}

const FOR: Record<Scope, string> = { both: "", light: " for the light theme", dark: " for the dark theme" };
const THEMES: Record<Scope, string> = { both: "both themes", light: "the light theme", dark: "the dark theme" };

/** What to do where a value for one theme beats the sheet's for both. */
const instead = (scope: Scope, winner: Scope) =>
  scope === "both" && winner !== "both" ? ` Choose ${winner === "dark" ? "Dark" : "Light"} only to change it there.` : "";

/** Where a property's value is from, in words; `sheet` names the sheet a rule is in. */
export function explainProperty(row: Row, scope: Scope, sheet: (source: NonNullable<Row["source"]>) => string): string {
  const s = row.source;
  const from = s && `${s.rule.selectors.map((w) => w.text).join(", ")} in ${sheet(s)}${FOR[s.rule.scope]}`;
  if (row.beaten) {
    const said = `The sheet says ${row.own!.decl.value}, but `;
    return from ? `${said}${from} wins.${instead(scope, s.rule.scope)}` : `${said}something after it replaces it.`;
  }
  if (row.origin === "unset") return "Not set. Type a value, then Return.";
  if (row.origin !== "here") return `From ${from}.${row.origin === "normal-state" ? " It's the Normal state's." : ""}`;
  const shared = row.shared.length > 0 ? ` The rule is for ${row.shared.join(", ")} too, so a change here changes them.` : "";
  return `Set here for ${THEMES[scope]}.${shared}`;
}

/** The same for a variable. `used` is where its value is from. */
export function explainVariable(row: Row, scope: Scope, used: VariableSource | undefined): string {
  const sheet = used?.from === "builtin" ? "the built-in sheet" : used?.from === "app" ? "the sheet the app came with" : "this sheet";
  if (row.beaten) {
    return used
      ? `The sheet says ${row.own!.decl.value} for ${THEMES[scope]}, but ${sheet}'s value${FOR[used.scope]} wins.${instead(scope, used.scope)}`
      : `The sheet says ${row.own!.decl.value}, for the other theme.`;
  }
  if (row.origin === "here") return `Set here for ${THEMES[scope]}.`;
  return used ? `From ${sheet}${used.scope === "both" ? "" : `,${FOR[used.scope]}`}.` : "Not set.";
}
