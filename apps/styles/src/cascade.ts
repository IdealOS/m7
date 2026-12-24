// What a style sheet comes to for one selector: the declaration of each
// property that's in force, and where it's from, by the compositor's rules
// (`Scope::compute` in style.rs).

import { applies, type Decl, printSelector, propName, resets, type Rule, rules, type Scope, type Selector } from "./rules.ts";
import { resolve, variableValues, type VarValues } from "./sheet.ts";

/** A sheet a value can be from: the built-in one, the one an app came with, or
 * the one being edited. */
export type From = "builtin" | "app" | "sheet";

/** The built-in sheet and the one being edited over it. */
export interface Sheets {
  /** The built-in sheet. For an app's, with any edits to the system's after it. */
  builtin: string;
  /** The sheet the app came with, for an app's. The edited one is as if written
   * at its end. */
  app?: string;
  sheet: string;
  /**
   * What the edited sheet is. An app's beats the built-in one however specific
   * the rule is. Edits to the system's are as if written at its end: a more
   * specific built-in rule (`button:hover`) still beats them (`button`).
   */
  target: "system" | "app";
}

export interface Computed {
  /** The declaration in force, as written, and its rule. */
  decl: Decl;
  rule: Rule;
  /** Which sheet it's in. */
  from: From;
  /** That, or `normal-state` for a selector with a state where the rule is for
   * the widget in any state. */
  origin: From | "normal-state";
  /** Its value with each `var()` followed, where it's set. */
  value: string;
}

export interface Cascade {
  /** Each property in force for `selector` in `theme`, by name. A shorthand is
   * under its own name, and a longhand is listed besides it only if it comes
   * later, so each is as written; apply them in order for the whole style. What
   * a widget inherits from `:root` (its colour and font) isn't listed. Nor is a
   * value checked: one with a mistake in it, which the compositor leaves out,
   * is there to be put right. `classes` are what the widget has besides the
   * selector's (a `.segment-first` is a `.segment` too). */
  computed(selector: Selector, theme: "light" | "dark", classes?: readonly string[]): Map<string, Computed>;
  /** A variable's value in `theme`, as written. */
  variable(name: string, theme: "light" | "dark"): string | undefined;
  /** That, with which sheet it's in and for which theme it's set there. */
  variableSource(name: string, theme: "light" | "dark"): VariableSource | undefined;
}

export interface VariableSource {
  value: string;
  from: From;
  scope: Scope;
}

/** 1 for a kind, 10 for a class and 10 for a state, as the compositor counts. */
export function specificity(s: Selector): number {
  return (s.kind ? 1 : 0) + (s.class ? 10 : 0) + (s.state ? 10 : 0);
}

/** Whether a rule's selector applies to everything `s` selects. */
function covers(rule: Selector, s: Selector, classes: readonly string[]): boolean {
  if (rule.root || s.root) return rule.root && s.root;
  return (
    (rule.kind === null || rule.kind === s.kind) &&
    (rule.class === null || rule.class === s.class || classes.includes(rule.class)) &&
    (rule.state === null || rule.state === s.state)
  );
}

/** `value` with every `var()` in it followed through `lookup`, where it's set. */
export function resolveAll(value: string, lookup: (name: string) => string | undefined): string {
  let out = "";
  let i = 0;
  while (i < value.length) {
    const at = value.indexOf("var(", i);
    if (at < 0) break;
    let end = at + 4;
    for (let open = 1; end < value.length && open > 0; end++) {
      if (value[end] === "(") open++;
      else if (value[end] === ")") open--;
    }
    const ref = value.slice(at, end);
    const v = resolve(ref, lookup);
    // What it comes to may hold more of them (a calc(), say), but not itself,
    // so a loop ends.
    const name = /--[\w-]+/.exec(ref)?.[0];
    const rest = (n: string) => (n === name ? undefined : lookup(n));
    out += value.slice(i, at) + (v === ref ? v : resolveAll(v, rest));
    i = end;
  }
  return out + value.slice(i);
}

/** A rule that applies to what's asked about, and how it weighs against others. */
interface Match {
  rule: Rule;
  from: From;
  layer: number;
  order: number;
  stateful: boolean;
  weight: number;
}

/** The built-in sheet read last, and which of its rules apply to what's been
 * asked about: it's long, and stays as the other is typed in. */
let read: { css: string; rules: Rule[]; names: Map<string, VarValues>; matches: Map<string, Match[]> } | null = null;

/** Those of `rules` that apply to `selector` in `theme`. `order` is the first one's. */
function matching(
  rules: readonly Rule[], selector: Selector, theme: "light" | "dark", classes: readonly string[],
  as: Pick<Match, "from" | "layer" | "order">,
): Match[] {
  return rules.flatMap((rule, i) => {
    if ((rule.scope !== "both" && rule.scope !== theme) || !applies(rule)) return [];
    const by = rule.selectors.map((w) => w.selector!).filter((s) => covers(s, selector, classes));
    if (by.length === 0) return [];
    const stateful = by.some((s) => s.state !== null);
    return [{ rule, from: as.from, layer: as.layer, order: as.order + i, stateful, weight: Math.max(...by.map(specificity)) }];
  });
}

export function cascade({ builtin, app = "", sheet, target }: Sheets): Cascade {
  if (read?.css !== builtin) read = { css: builtin, rules: rules(builtin), names: variableValues(builtin), matches: new Map() };
  const { rules: under, names: base, matches } = read;
  const shipped = rules(app);
  const over = rules(sheet);
  const values: Record<From, Map<string, VarValues>> = { builtin: base, app: variableValues(app), sheet: variableValues(sheet) };

  const variableSource = (name: string, theme: "light" | "dark"): VariableSource | undefined => {
    const at = (from: From, scope: Scope) => {
      const value = values[from].get(name)?.[scope];
      return value === undefined ? undefined : { value, from, scope };
    };
    // Within one sheet, either part's value for the theme alone beats either's for both.
    return target === "app"
      ? (at("sheet", theme) ?? at("app", theme) ?? at("sheet", "both") ?? at("app", "both") ?? at("builtin", theme) ?? at("builtin", "both"))
      : (at("sheet", theme) ?? at("builtin", theme) ?? at("sheet", "both") ?? at("builtin", "both"));
  };
  const variable = (name: string, theme: "light" | "dark") => variableSource(name, theme)?.value;

  const computed = (selector: Selector, theme: "light" | "dark", classes: readonly string[] = []) => {
    const key = [theme, printSelector(selector), ...classes].join(" ");
    let known = matches.get(key);
    if (!known) matches.set(key, (known = matching(under, selector, theme, classes, { from: "builtin", layer: 0, order: 0 })));
    const layer = target === "app" ? 1 : 0;
    const matched = [
      ...known,
      ...matching(shipped, selector, theme, classes, { from: "app", layer, order: under.length }),
      ...matching(over, selector, theme, classes, { from: "sheet", layer, order: under.length + shipped.length }),
    ];
    matched.sort((a, b) => a.layer - b.layer || a.weight - b.weight || a.order - b.order);
    const out = new Map<string, Computed>();
    for (const { rule, from, stateful } of matched) {
      for (const decl of rule.decls) {
        if (decl.name.startsWith("--")) continue;
        for (const name of resets(decl)) out.delete(name);
        const name = propName(decl.name);
        // Deleted first, so the order is the order they apply in.
        out.delete(name);
        out.set(name, {
          decl,
          rule,
          from,
          origin: selector.state !== null && !stateful ? "normal-state" : from,
          value: decl.value,
        });
      }
    }
    // (Of those left: most are replaced by a later one.)
    for (const c of out.values()) c.value = resolveAll(c.value, (n) => variable(n, theme));
    return out;
  };
  return { computed, variable, variableSource };
}
