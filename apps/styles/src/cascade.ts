// What a style sheet comes to for one selector: the declaration of each
// property that's in force, and where it's from, by the compositor's rules
// (`Scope::compute` in style.rs).

import { applies, type Decl, propName, resets, type Rule, rules, type Scope, type Selector } from "./rules.ts";
import { resolve, valueIn, variableValues } from "./sheet.ts";

/** The built-in sheet and the one being edited over it. */
export interface Sheets {
  /** The built-in sheet. For an app's, with any edits to the system's after it. */
  builtin: string;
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
  from: "builtin" | "sheet";
  /** That, or `normal-state` for a selector with a state where the rule is for
   * the widget in any state. */
  origin: "builtin" | "sheet" | "normal-state";
  /** Its value with each `var()` followed, where it's set. */
  value: string;
}

export interface Cascade {
  /** Each property in force for `selector` in `theme`, by name. A shorthand is
   * under its own name, and a longhand is listed besides it only if it comes
   * later, so each is as written; apply them in order for the whole style. What
   * a widget inherits from `:root` (its colour and font) isn't listed. Nor is a
   * value checked: one with a mistake in it, which the compositor leaves out,
   * is there to be put right. */
  computed(selector: Selector, theme: "light" | "dark"): Map<string, Computed>;
  /** A variable's value in `theme`, as written. */
  variable(name: string, theme: "light" | "dark"): string | undefined;
}

/** 1 for a kind, 10 for a class and 10 for a state, as the compositor counts. */
export function specificity(s: Selector): number {
  return (s.kind ? 1 : 0) + (s.class ? 10 : 0) + (s.state ? 10 : 0);
}

/** Whether a rule's selector applies to everything `s` selects. */
function covers(rule: Selector, s: Selector): boolean {
  if (rule.root || s.root) return rule.root && s.root;
  return (
    (rule.kind === null || rule.kind === s.kind) &&
    (rule.class === null || rule.class === s.class) &&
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

export function cascade({ builtin, sheet, target }: Sheets): Cascade {
  const own = target === "app" ? 1 : 0;
  const all = [
    ...rules(builtin).map((rule) => ({ rule, from: "builtin" as const, layer: 0 })),
    ...rules(sheet).map((rule) => ({ rule, from: "sheet" as const, layer: own })),
  ].filter(({ rule }) => applies(rule));
  const names = [variableValues(sheet), variableValues(builtin)] as const;

  const variable = (name: string, theme: "light" | "dark"): string | undefined => {
    const [mine, base] = [names[0].get(name), names[1].get(name)];
    if (target === "app") return valueIn(mine, theme) ?? valueIn(base, theme);
    // One sheet: either's value for the theme alone beats either's for both.
    return valueIn({ ...base, ...mine }, theme);
  };

  const computed = (selector: Selector, theme: "light" | "dark") => {
    const inTheme = (s: Scope) => s === "both" || s === theme;
    const matched = all.flatMap((r, order) => {
      if (!inTheme(r.rule.scope)) return [];
      const by = r.rule.selectors.map((w) => w.selector!).filter((s) => covers(s, selector));
      if (by.length === 0) return [];
      const stateful = by.some((s) => s.state !== null);
      return [{ ...r, order, stateful, weight: Math.max(...by.map(specificity)) }];
    });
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
          value: resolveAll(decl.value, (n) => variable(n, theme)),
        });
      }
    }
    return out;
  };
  return { computed, variable };
}
