// The element panel: a section that opens for each kind of element, and in it,
// for each of its parts, the properties set with their values to change, and a
// menu of the others it reads. What it shows is worked out from the sheets'
// text (rows.ts); each change is an edit to that text.

import {
  button, details, each, effect, hstack, label, memo, menu, progress, rect, scroll, select, signal, textControl, textField, toggle, untrack, vstack, type TextControl, type UiNode,
} from "@idealos/sdk";
import { CLASSES, classPart, type Part, partKey, type Section, sections, statePart } from "./catalog.ts";
import { controlFor } from "./controls.ts";
import type { Editing } from "./editing.ts";
import { inPieces } from "./pieces.ts";
import type { Pickers } from "./pickers.ts";
import { valueRow } from "./row.ts";
import { addable, explainProperty, filtered, mistakeIn, partRows, type Row, sectionIsSet, statesSet } from "./rows.ts";
import { fits, locate, parseSelector, printSelector, removeDeclaration, rules, type Scope, type Selector, setDeclaration, splitOff, type State } from "./rules.ts";
import type { Variables } from "./variables.ts";

const SCOPES: readonly [string, Scope][] = [
  ["Both themes", "both"],
  ["Light only", "light"],
  ["Dark only", "dark"],
];

export interface Panel {
  node: UiNode;
  /** The filter, to focus from code. */
  filter: TextControl;
  /** The sections that are open, for the preview to show. */
  open(): string[];
  /** The part being styled, and the others of its section, that have states to
   * show; null with none open. */
  styled(): { part: Part; parts: Part[] } | null;
  /** Make `part`, one of those, the one being styled. */
  pick(part: Part): void;
  /** Open section `id`, at its part with this key if given. */
  show(id: string, key?: string): void;
}

const STATE_NAMES: Record<State, string> = {
  hover: "Hover", active: "Active", focus: "Focus", disabled: "Disabled", checked: "Checked", selected: "Selected", odd: "Odd",
};

/** A state of `part` as the panel calls it. A window's own parts are in focus
 * while it's the active one. */
export function stateName(part: Part, state: State): string {
  const frame = part.selector.class !== null && FRAME.has(part.selector.class);
  return state === "focus" && frame ? "Focus (window in front)" : STATE_NAMES[state];
}
const FRAME = new Set(["window", "titlebar", "candy-titlebar", "window-title"]);

/** How long typing in the filter stops before it's looked for, in ms. */
const TYPING = 150;
/** The variables made at a time. */
const VARIABLES = 6;

const sameJson = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

export function panel(e: Editing, vars: Variables, pickers: Pickers, builtinLength: number): Panel {
  // What's typed, and what's looked for once the typing stops.
  const [typed, setTyped] = signal("");
  const [filter, setFilter] = signal("");
  const filterField = textControl();
  let typing: ReturnType<typeof setTimeout> | undefined;
  const type = (text: string) => {
    setTyped(text);
    if (typing !== undefined) clearTimeout(typing);
    const find = text.trim().toLowerCase();
    if (find === "") return setFilter("");
    typing = setTimeout(() => setFilter(find), TYPING);
  };
  const [opened, setOpened] = signal<ReadonlySet<string>>(new Set());
  const [single, setSingle] = signal(false);
  // Classes named here that the sheet has no rule for yet, and properties
  // added to a part (by its key) with no value yet.
  const [added, setAdded] = signal<readonly Selector[]>([]);
  const [drafts, setDrafts] = signal<ReadonlyMap<string, readonly string[]>>(new Map());

  // The states open, by their selectors, and the part being styled.
  const [states, setStates] = signal<ReadonlySet<string>>(new Set());
  const [picked, setPicked] = signal<{ id: string; key: string } | null>(null);

  // What was added is about one sheet.
  effect(() => {
    e.doc();
    untrack(() => {
      setAdded([]);
      setDrafts(new Map());
    });
  });

  const shipped = memo(() => rules(e.shipped()));
  // (Most edits leave the sections as they were.)
  const all = memo(() => sections([...shipped(), ...e.rules()], e.target(), added()), sameJson);
  const section = (id: string) => all().find((s) => s.id === id);
  const found = memo(() => new Map(all().map((s) => [s.id, filtered(s, vars.names(), filter())])));
  const shown = (id: string) => found().get(id) ?? null;
  const filtering = () => filter() !== "";
  // A filter opens what it finds.
  const isOpen = (id: string) => filtering() || opened().has(id);
  const turned = (was: ReadonlySet<string>, id: string, on: boolean) => {
    const now = new Set(was);
    if (on) now.add(id);
    else now.delete(id);
    return now;
  };
  const variableShown = (name: string) => {
    const v = shown("theme")?.variables;
    return v === "all" || (v === "matching" && name.toLowerCase().includes(filter()));
  };

  // The rows of what's open are made a piece at a time, from the top, so what's
  // in sight is there at once and the window answers while the rest are made.
  const variablePieces = memo(() => {
    const names = isOpen("theme") ? vars.names().filter(variableShown) : [];
    return new Map(names.map((n, i) => [n, `theme --${Math.floor(i / VARIABLES)}`]));
  });
  const partPiece = (id: string, part: Part) => `${id} ${partKey(part.selector)}`;
  const partsShown = (id: string) => section(id)?.parts.filter((p) => shown(id)?.parts.has(partKey(p.selector))) ?? [];
  const wanted = memo(() =>
    all()
      .filter((s) => isOpen(s.id))
      .flatMap((s) => [
        ...(s.id === "theme" ? new Set(variablePieces().values()) : []),
        ...partsShown(s.id).map((p) => partPiece(s.id, p)),
      ]),
  );
  const pieces = inPieces(wanted);

  const mark = (id: string, open: boolean) => setOpened((was) => turned(was, id, open));
  const pick = (id: string, part: Part) => setPicked({ id, key: partKey(part.selector) });
  // The part picked, or with its section closed, the first of the one opened last.
  const styled = memo((): { id: string; part: Part; parts: Part[] } | null => {
    const p = picked();
    const open = [...opened()];
    const id = p && isOpen(p.id) ? p.id : open.at(-1);
    const parts = (id && section(id)?.parts.filter((x) => x.states.length > 0)) || [];
    const part = parts.find((x) => partKey(x.selector) === p?.key) ?? parts[0];
    return id && part ? { id, part, parts } : null;
  });

  const draft = (part: Part, name: string, on: boolean) =>
    setDrafts((was) => {
      const key = printSelector(part.selector);
      const others = (was.get(key) ?? []).filter((n) => n !== name);
      return new Map(was).set(key, on ? [...others, name] : others);
    });

  // The sheet a rule is in. An app's is over the built-in one with the
  // system's edits after it, all one text here.
  const sheetOf = (s: NonNullable<Row["source"]>) =>
    s.from === "sheet" ? "this sheet" : s.from === "app" ? "the sheet the app came with" : s.rule.open < builtinLength ? "the built-in sheet" : "the system's edits";
  const ruleText = (row: Row): string | null => {
    if (!row.source) return null;
    const { rule, from } = row.source;
    const lines = Array.from(from === "sheet" ? e.css() : from === "app" ? e.shipped() : e.builtin())
      .slice(rule.selectors[0]!.start, rule.close + 1)
      .join("")
      .split("\n");
    return lines.length > 14 ? [...lines.slice(0, 13), "  …", "}"].join("\n") : lines.join("\n");
  };

  const propertyRow = (id: string, part: () => Part, row: () => Row) => {
    const key = () => `${printSelector(part().selector)} ${row().name}`;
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
        pick(id, p);
        await e.write(key(), (text) => setDeclaration(text, p.selector, scope, name, value), dragging);
        e.changed((all) => locate(all, p.selector, scope, name).decl);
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
      draft: () => (drafts().get(printSelector(part().selector)) ?? []).includes(row().name),
    });
  };

  /** A part's rows, or a state of one's, and what can be added to them. */
  const partRowsView = (id: string, part: () => Part) => {
    const key = () => partKey(part().selector);
    const rows = memo(() => partRows(e.view(), part(), drafts().get(printSelector(part().selector))));
    // One that was just added is the sheet's once it's in its text, and not
    // before, or its row would go and come back, forgetting what's open in it.
    effect(() => {
      const now = drafts().get(printSelector(part().selector)) ?? [];
      const done = rows().find((r) => r.own !== null && now.includes(r.name));
      if (done) untrack(() => draft(part(), done.name, false));
    });
    // With a filter that only some of its properties match, just those.
    const only = memo(() => (shown(id)?.parts.get(key()) === "matching" ? filter() : ""));
    const visible = () => rows().filter((r) => r.name.includes(only()));
    const more = memo(() => addable(part(), rows()).filter((name) => name.includes(only())), sameJson);
    return {
      rows: each(visible, (r) => r.name, (r) => propertyRow(id, part, r), { gap: 2 }),
      add: menu({
        label: "Add",
        icon: "plus",
        class: "flat",
        options: more,
        hidden: () => more().length === 0,
        onChoose: (name) => draft(part(), name, true),
      }),
    };
  };

  /** A state of a part: what's set there, over what the Normal state gives it. */
  const stateView = (id: string, normal: () => Part, state: State) => {
    const part = memo(() => statePart(normal(), state));
    const selector = () => printSelector(part().selector);
    return details(
      {
        summary: hstack(
          { gap: 8, align: "center", grow: 1, padding: [3, 0] },
          label({ text: () => stateName(normal(), state), size: 12 }),
          label({ text: () => `:${state}`, class: "code prop", color: "$muted" }),
          rect({ w: 6, h: 6, radius: 3, color: "$accent", hidden: () => !statesSet(e.rules(), normal()).includes(state) }),
        ),
        open: () => states().has(selector()),
        onToggle: (open) => {
          setStates((was) => turned(was, selector(), open));
          if (open) pick(id, normal());
        },
      },
      // Made when it opens, as a section is.
      each(
        () => (states().has(selector()) ? [state] : []),
        (k) => k,
        () => {
          const view = partRowsView(id, part);
          return vstack({ gap: 2, padding: [0, 0, 6, 0] }, hstack({ justify: "end" }, view.add), view.rows);
        },
      ),
    );
  };

  const partView = (id: string, now: () => Part) => {
    // (Another part made beside it isn't a change to this one.)
    const part = memo(now);
    const view = partRowsView(id, part);
    // (Ones it's never in: nothing here shows them.)
    const others = () => statesSet(e.rules(), part()).filter((s) => !part().states.includes(s));
    return vstack(
      { gap: 4, padding: [4, 0, 8, 0] },
      hstack(
        { gap: 8, align: "center" },
        label({ text: () => part().name, weight: "bold", size: 12, hidden: () => part().name === "" }),
        label({ text: () => printSelector(part().selector), class: "code prop", color: "$muted", grow: 1, truncate: true }),
        view.add,
      ),
      view.rows,
      each(() => [...part().states], (s) => s, (s) => stateView(id, part, s())),
      label({
        text: () => `The sheet also has rules for it when ${others().join(", ")}: see the code.`,
        size: 12,
        color: "$muted",
        hidden: () => others().length === 0,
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
            vars.rows((n) => pieces.made(variablePieces().get(n) ?? "")),
          ]
        : []),
      ...(id === CLASSES ? [newClass()] : []),
      each(
        () => partsShown(id).filter((p) => pieces.made(partPiece(id, p))),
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
        onToggle: (open) => {
          if (open) setPicked(null);
          mark(id, open);
        },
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
        textField({ search: true, control: filterField, placeholder: "Filter elements, properties and variables", value: typed, onChange: type, grow: 1 }),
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
        hstack(
          { gap: 8, align: "center", grow: 1, justify: "end", hidden: () => pieces.progress() === null },
          label({ text: "Opening…", size: 12, color: "$muted" }),
          progress({ value: () => pieces.progress() ?? 1, w: 90 }),
        ),
      ),
    ),
    scroll(
      { grow: 1, padding: [0, 12] },
      each(() => all().filter((s) => shown(s.id) !== null), (s) => s.id, sectionView, { gap: 0 }),
      label({ text: "Nothing matches.", color: "$muted", hidden: () => all().some((s) => shown(s.id) !== null) }),
    ),
  );
  return {
    node,
    filter: filterField,
    open: () => [...opened()],
    styled,
    pick: (part) => {
      const now = styled();
      if (now) pick(now.id, part);
    },
    show: (id, key) => {
      // (A slider says so at every step of a drag.)
      const was = untrack(picked);
      if (untrack(opened).has(id) && was?.id === id && was.key === (key ?? "")) return;
      if (single()) setOpened(new Set([id]));
      else mark(id, true);
      setPicked({ id, key: key ?? "" });
    },
  };
}
