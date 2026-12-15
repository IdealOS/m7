// The element panel: a section that opens for each kind of element, and in it,
// for each of its parts, the properties set with their values to change, and a
// menu of the others it reads. What it shows is worked out from the sheets'
// text (rows.ts); each change is an edit to that text.

import {
  button, details, each, effect, hstack, label, memo, menu, rect, scroll, select, signal, textField, toggle, untrack, vstack, type UiNode,
} from "@idealos/sdk";
import { CLASSES, classPart, type Part, partKey, type Section, sections } from "./catalog.ts";
import { controlFor } from "./controls.ts";
import type { Editing } from "./editing.ts";
import type { Pickers } from "./pickers.ts";
import { valueRow } from "./row.ts";
import { addable, explainProperty, filtered, mistakeIn, partRows, type Row, sectionIsSet, statesSet } from "./rows.ts";
import { fits, parseSelector, printSelector, removeDeclaration, type Scope, type Selector, setDeclaration, splitOff } from "./rules.ts";
import type { Variables } from "./variables.ts";

const SCOPES: readonly [string, Scope][] = [
  ["Both themes", "both"],
  ["Light only", "light"],
  ["Dark only", "dark"],
];

export interface Panel {
  node: UiNode;
  /** The sections that are open, for the preview to show. */
  open(): string[];
}

export function panel(e: Editing, vars: Variables, pickers: Pickers, builtinLength: number): Panel {
  const [filter, setFilter] = signal("");
  const [opened, setOpened] = signal<ReadonlySet<string>>(new Set());
  const [single, setSingle] = signal(false);
  // Classes named here that the sheet has no rule for yet, and properties
  // added to a part (by its key) with no value yet.
  const [added, setAdded] = signal<readonly Selector[]>([]);
  const [drafts, setDrafts] = signal<ReadonlyMap<string, readonly string[]>>(new Map());

  // Those are about one sheet.
  effect(() => {
    e.doc();
    untrack(() => {
      setAdded([]);
      setDrafts(new Map());
    });
  });

  const all = memo(() => sections(e.rules(), e.target(), added()));
  const section = (id: string) => all().find((s) => s.id === id);
  const shown = (id: string) => {
    const s = section(id);
    return s ? filtered(s, vars.names(), filter()) : null;
  };
  const filtering = () => filter().trim() !== "";
  // A filter opens what it finds.
  const isOpen = (id: string) => filtering() || opened().has(id);
  const mark = (id: string, open: boolean) =>
    setOpened((was) => {
      const now = new Set(was);
      if (open) now.add(id);
      else now.delete(id);
      return now;
    });

  const draft = (part: Part, name: string, on: boolean) =>
    setDrafts((was) => {
      const key = partKey(part.selector);
      const others = (was.get(key) ?? []).filter((n) => n !== name);
      return new Map(was).set(key, on ? [...others, name] : others);
    });

  // The sheet a rule is in. An app's is over the built-in one with the
  // system's edits after it, all one text here.
  const sheetOf = (s: NonNullable<Row["source"]>) =>
    s.from === "sheet" ? "this sheet" : s.rule.open < builtinLength ? "the built-in sheet" : "the system's edits";
  const ruleText = (row: Row): string | null => {
    if (!row.source) return null;
    const { rule, from } = row.source;
    const lines = Array.from(from === "sheet" ? e.css() : e.builtin())
      .slice(rule.selectors[0]!.start, rule.close + 1)
      .join("")
      .split("\n");
    return lines.length > 14 ? [...lines.slice(0, 13), "  …", "}"].join("\n") : lines.join("\n");
  };

  const propertyRow = (part: () => Part, row: () => Row) => {
    const key = () => `${partKey(part().selector)} ${row().name}`;
    return valueRow(row, {
      pickers,
      control: (r) => controlFor(r.name, r.value, (n) => e.cascade().variable(n, e.theme())),
      mistake: (r) => mistakeIn(r, e.mistakes(), e.marks()),
      set: async (value, dragging) => {
        const [p, name, scope] = [part(), row().name, e.scope()];
        if (!fits(value)) {
          e.fail(`${value} can't be a value`);
          return false;
        }
        await e.write(key(), (text) => setDeclaration(text, p.selector, scope, name, value), dragging);
        draft(p, name, false);
        return true;
      },
      reset: () => {
        const [p, name, scope] = [part(), row().name, e.scope()];
        draft(p, name, false);
        void e.write(key(), (text) => removeDeclaration(text, p.selector, scope, name));
      },
      explain: (r) => explainProperty(r, e.scope(), sheetOf),
      rule: ruleText,
      show: ({ own }) => own && e.show(own.decl.start, own.decl.end),
      splitOff: ({ name, own }) => {
        const [p, scope] = [part(), e.scope()];
        if (own) void e.write(key(), (text) => splitOff(text, p.selector, scope, name, own.decl.value));
      },
      draft: () => (drafts().get(partKey(part().selector)) ?? []).includes(row().name),
    });
  };

  const partView = (id: string, part: () => Part) => {
    const key = () => partKey(part().selector);
    const rows = memo(() => partRows(e.view(), part(), drafts().get(key())));
    // With a filter that only some of its properties match, just those.
    const matches = (name: string) =>
      shown(id)?.parts.get(key()) !== "matching" || name.includes(filter().trim().toLowerCase());
    const visible = () => rows().filter((r) => matches(r.name));
    const more = () => addable(part(), rows()).filter(matches);
    const states = () => statesSet(e.rules(), part());
    return vstack(
      { gap: 4, padding: [4, 0, 8, 0] },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => part().name, weight: "bold", size: 12, hidden: () => part().name === "" }),
        label({ text: () => printSelector(part().selector), class: "code prop", color: "$muted", grow: 1, truncate: true }),
        menu({
          label: "Add",
          icon: "plus",
          class: "flat",
          options: more,
          hidden: () => more().length === 0,
          onChoose: (name) => draft(part(), name, true),
        }),
      ),
      each(visible, (r) => r.name, (r) => propertyRow(part, r), { gap: 2 }),
      label({
        text: () => `The sheet also has rules for it when ${states().join(", ")}: see the code.`,
        size: 12,
        color: "$muted",
        hidden: () => states().length === 0,
      }),
    );
  };

  const [className, setClassName] = signal("");
  const newClass = () =>
    textField({
      value: className,
      onChange: setClassName,
      placeholder: "Add a class: .card, or label.title",
      class: "code",
      onSubmit: (text) => {
        const t = text.trim();
        const s = parseSelector(/^[\w-]+$/.test(t) ? `.${t}` : t);
        if (!s || s.root || s.state) return e.fail(`${t} isn't a class or a kind of widget`);
        setAdded((was) => [...was, classPart(s).selector]);
        setClassName("");
      },
    });

  const sectionBody = (id: string) =>
    vstack(
      { gap: 4 },
      ...(id === "theme"
        ? [
            vars.rows((n) => {
              const v = shown(id)?.variables;
              return v === "all" || (v === "matching" && n.toLowerCase().includes(filter().trim().toLowerCase()));
            }),
          ]
        : []),
      ...(id === CLASSES ? [newClass()] : []),
      each(
        () => section(id)?.parts.filter((p) => shown(id)?.parts.has(partKey(p.selector))) ?? [],
        (p) => partKey(p.selector),
        (p) => partView(id, p),
      ),
    );

  const sectionView = (s: () => Section) => {
    const id = s().id;
    return details(
      {
        summary: hstack(
          { gap: 8, align: "center", grow: 1, padding: [5, 0] },
          label({ text: () => s().title, weight: "bold" }),
          // The sheet sets something in it.
          rect({ w: 7, h: 7, radius: 3.5, color: "$accent", hidden: () => !sectionIsSet(e.rules(), s()) }),
        ),
        open: () => isOpen(id),
        name: () => (single() && !filtering() ? "sections" : undefined),
        onToggle: (open) => mark(id, open),
        padding: [0, 0, 8, 22],
        class: "border-bottom",
      },
      // Made when it opens: there are hundreds of rows in all.
      each(() => (isOpen(id) ? [id] : []), (k) => k, () => sectionBody(id)),
    );
  };

  const anyOpen = () => opened().size > 0;
  const node = vstack(
    { grow: 1, gap: 0 },
    vstack(
      { gap: 8, padding: 12, class: "border-bottom" },
      hstack(
        { gap: 8, align: "center" },
        textField({ placeholder: "Filter elements, properties and variables", value: filter, onChange: setFilter, grow: 1 }),
        select({
          options: SCOPES.map(([l]) => l),
          value: () => SCOPES.find(([, s]) => s === e.scope())![0],
          onChange: (l) => e.setScope(SCOPES.find(([x]) => x === l)?.[1] ?? "both"),
        }),
      ),
      hstack(
        { gap: 8, align: "center" },
        button({
          label: () => (anyOpen() ? "Close all" : "Open all"),
          onClick: () => {
            if (!anyOpen()) setSingle(false);
            setOpened(anyOpen() ? new Set() : new Set(all().map((s) => s.id)));
          },
        }),
        toggle({ label: "One at a time", checked: single, onChange: setSingle }),
      ),
    ),
    scroll(
      { grow: 1, padding: [0, 12] },
      each(() => all().filter((s) => shown(s.id) !== null), (s) => s.id, sectionView, { gap: 0 }),
      label({ text: "Nothing matches.", color: "$muted", hidden: () => all().some((s) => shown(s.id) !== null) }),
    ),
  );
  return { node, open: () => [...opened()] };
}
