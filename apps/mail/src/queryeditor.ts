// The query editor: a search as rows, one for each clause, so its terms needn't
// be known by heart. It shows what they make as text, to learn them from, and
// can keep the search under a name, for the sidebar.

import { batch, button, dialog, each, hstack, label, scroll, select, signal, textField, vstack, type UiNode } from "moxonkit";
import type { Mailbox } from "./mail.ts";
import { CHOICES, clauseProblem, FIELDS, parseQuery, queryText, saveProblem, type Clause, type Field, type SavedQuery } from "./query.ts";

/** What the editor opens with: a search, and the name it's saved as, if it is. */
export interface Editing {
  query: string;
  name: string | null;
}

export interface EditorProps {
  editing: () => Editing | null;
  close: () => void;
  saved: () => readonly SavedQuery[];
  labels: () => readonly Mailbox[];
  /** Search for this now. */
  search: (query: string) => void;
  /** Keep `q`, in place of the one that was named `was`. */
  save: (q: SavedQuery, was: string | null) => void;
  remove: (name: string) => void;
}

const JOINS = ["and", "or"];
const IS = "is";
const IS_NOT = "is not";
const JOIN_W = 64;

export function queryEditor(props: EditorProps): UiNode {
  return dialog(
    { hidden: () => props.editing() === null, onCancel: props.close, gap: 12, padding: 18, w: 660 },
    // Built afresh each time it opens.
    each(
      () => {
        const e = props.editing();
        return e ? [JSON.stringify(e)] : [];
      },
      (k) => k,
      (k) => editor(props, JSON.parse(k()) as Editing),
    ),
  );
}

function editor(props: EditorProps, start: Editing): UiNode {
  const blank = (field: Field = "from"): Clause => ({ field, value: "", not: false, or: false });
  const parsed = parseQuery(start.query);
  const [clauses, setClauses] = signal<Clause[]>(parsed.length > 0 ? parsed : [blank()]);
  const [name, setName] = signal(start.name ?? "");
  const [problem, setProblem] = signal("");
  const change = (next: Clause[]) =>
    batch(() => {
      setProblem("");
      setClauses(next.map((c, i) => (i === 0 ? { ...c, or: false } : c)));
    });
  const set = (i: number, to: Partial<Clause>) => change(clauses().map((c, j) => (j === i ? { ...c, ...to } : c)));
  const choices = (field: Field): readonly string[] | undefined => (field === "label" ? props.labels().map((l) => l.name) : CHOICES[field]);

  const row = (i: number) => {
    const c = () => clauses()[i] ?? blank();
    const options = () => choices(c().field) ?? [];
    /** The choice the value means, whatever its case. */
    const chosen = () => options().find((o) => o.toLowerCase() === c().value.toLowerCase()) ?? c().value;
    return hstack(
      { gap: 6, align: "center" },
      label({ text: "Find", color: "$muted", w: JOIN_W, min_w: JOIN_W, hidden: () => i !== 0 }),
      select({ options: JOINS, w: JOIN_W, min_w: JOIN_W, hidden: () => i === 0, value: () => (c().or ? "or" : "and"), onChange: (v) => set(i, { or: v === "or" }) }),
      select({
        options: FIELDS.map((f) => f.name),
        w: 150,
        value: () => FIELDS.find((f) => f.field === c().field)?.name ?? "",
        onChange: (v) => {
          const field = FIELDS.find((f) => f.name === v)!.field;
          // A value from a list means nothing in another field.
          const keeps = choices(field) === undefined && choices(c().field) === undefined;
          set(i, { field, value: keeps ? c().value : (choices(field)?.[0] ?? "") });
        },
      }),
      select({ options: [IS, IS_NOT], w: 80, value: () => (c().not ? IS_NOT : IS), onChange: (v) => set(i, { not: v === IS_NOT }) }),
      select({ options: () => [...options()], w: 230, hidden: () => choices(c().field) === undefined, value: chosen, onChange: (value) => set(i, { value }) }),
      textField({
        w: 230,
        placeholder: () => FIELDS.find((f) => f.field === c().field)?.hint ?? "",
        hidden: () => choices(c().field) !== undefined,
        value: () => c().value,
        onChange: (value) => set(i, { value }),
      }),
      button({ icon: "x", class: "flat", hidden: () => clauses().length === 1, onClick: () => change(clauses().filter((_, j) => j !== i)) }),
    );
  };

  /** The rows filled in: one left empty at the end is no mistake. */
  const filled = () => clauses().filter((c) => c.value.trim() !== "");
  const search = () => {
    const wrong = filled().map(clauseProblem).find((p) => p !== "");
    if (wrong) return void setProblem(wrong);
    props.close();
    props.search(queryText(filled()));
  };
  const save = () => {
    const wrong = filled().length === 0 ? "Say what to find first." : saveProblem(name(), filled(), props.saved(), start.name);
    if (wrong) return void setProblem(wrong);
    props.close();
    props.save({ name: name().trim(), query: queryText(filled()) }, start.name);
  };
  return vstack(
    { gap: 12 },
    label({ text: start.name === null ? "Search mail" : "Edit saved search", size: 18, weight: "bold" }),
    scroll({ max_h: 300, gap: 6 }, each(() => clauses().map((_, i) => i), String, (i) => row(i()), { gap: 6 })),
    hstack({}, button({ icon: "plus", label: "Add a row", onClick: () => change([...clauses(), blank()]) })),
    label({ text: () => (filled().length > 0 ? `As typed in the search field:  ${queryText(filled())}` : ""), size: 12, color: "$muted", hidden: () => filled().length === 0 }),
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Name" }),
      textField({ placeholder: "To keep it in the sidebar", value: name, onChange: (n) => batch(() => (setProblem(""), setName(n))), onSubmit: save, w: 260 }),
    ),
    label({ text: problem, class: "err", hidden: () => problem() === "" }),
    hstack(
      { gap: 8 },
      button({
        label: "Delete",
        hidden: () => start.name === null,
        onClick: () => {
          props.close();
          props.remove(start.name!);
        },
      }),
      label({ text: "", grow: 1 }),
      button({ label: "Cancel", onClick: props.close }),
      button({ label: "Search", hidden: () => start.name !== null, onClick: search }),
      button({ label: "Save", class: "primary", onClick: save }),
    ),
  );
}
