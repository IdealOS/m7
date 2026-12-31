// The tabs along the bottom, one for each sheet. A secondary click on one offers what can
// be done to it, and pressing the one that's shown twice has it be renamed, in its place.

import { button, eachInRow, hstack, memo, onCleanup, signal, textControl, textField, type UiNode, untrack } from "moxonkit";
import { added, type Book, deleted, idsOf, renamed, shuffled, wrongName } from "./book.ts";
import type { Grid } from "./grid.ts";
import type { Store } from "./store.ts";

/** Two presses on a tab this close together rename it, in ms. */
const TWICE = 400;
/** What stands for the button after the tabs. No sheet has it as its id. */
const ADD = "+";
const [RENAME, LEFT, RIGHT, DELETE] = ["Rename…", "Move Left", "Move Right", "Delete Sheet"] as const;

export interface Tabs {
  node: UiNode;
  add: () => void;
  /** Have the sheet that's shown be renamed, moved or deleted, or show another. */
  rename: () => void;
  move: (by: number) => void;
  remove: () => void;
  step: (by: number) => void;
}

export function tabs(s: Store, g: Grid, onProblem: (text: string) => void): Tabs {
  const ids = memo(() => idsOf(s.book()), (a, b) => a.join() === b.join());
  const [naming, setNaming] = signal<string | null>(null);
  const fields = new Map<string, ReturnType<typeof textControl>>();
  let draft = "";
  let pressed = { at: 0, id: "" };

  const nameOf = (id: string) => s.book().tabs.get(id)?.name ?? "";
  const rename = (id: string) => {
    g.turn(id);
    draft = untrack(() => nameOf(id));
    setNaming(id);
    fields.get(id)?.focus();
    fields.get(id)?.select(0, draft.length);
  };
  /** Take what was typed as the name, unless it can't be: then the field stays. */
  const named = (id: string) => {
    if (untrack(naming) !== id) return;
    const name = draft.trim();
    const wrong = wrongName(untrack(s.book), id, name);
    onProblem(wrong ?? "");
    if (wrong) return;
    setNaming(null);
    if (name !== untrack(() => nameOf(id))) g.change((b) => renamed(b, id, name));
    else g.focus();
  };
  const cancel = () => {
    setNaming(null);
    onProblem("");
    g.focus();
  };
  const move = (id: string, by: number) => g.change((b) => shuffled(b, id, by));
  const remove = (id: string) => {
    const all = untrack(ids);
    if (all.length === 1) return onProblem("A spreadsheet has one sheet at least.");
    const at = all.indexOf(id);
    const next = untrack(s.tab) === id ? (all[at + 1] ?? all[at - 1]) : undefined;
    g.change((b) => deleted(b, id), next);
  };
  const add = () => {
    const id = `s${Math.random().toString(36).slice(2, 12)}`;
    g.change((b: Book) => added(b, id), id);
  };

  const tab = (id: string) => {
    const field = textControl();
    fields.set(id, field);
    onCleanup(() => fields.delete(id));
    const press = () => {
      const twice = Date.now() - pressed.at < TWICE && pressed.id === id;
      pressed = { at: Date.now(), id };
      if (twice) return rename(id);
      if (untrack(s.tab) !== id) setNaming(null);
      g.turn(id);
    };
    const does: Readonly<Record<string, () => void>> = { [RENAME]: () => rename(id), [LEFT]: () => move(id, -1), [RIGHT]: () => move(id, 1), [DELETE]: () => remove(id) };
    return hstack(
      {},
      button({ label: () => nameOf(id), class: () => (s.tab() === id ? "tab shown" : "tab"), hidden: () => naming() === id, onClick: press, contextMenu: [RENAME, LEFT, RIGHT, DELETE], onContextMenu: (what) => does[what]?.() }),
      textField({ w: 140, hidden: () => naming() !== id, value: () => (naming() === id ? untrack(() => nameOf(id)) : ""), control: field, onChange: (v) => (draft = v), onSubmit: () => named(id), onKey: (e) => e.key === "Escape" && cancel() }),
    );
  };
  const now = () => untrack(s.tab);
  return {
    node: eachInRow(() => [...ids(), ADD], (id) => id, (id) => (untrack(id) === ADD ? button({ icon: "plus", class: "flat", onClick: add }) : tab(untrack(id))), { gap: 2, padding: [4, 10], align: "center", class: "bar over", wrap: true }),
    add,
    rename: () => rename(now()),
    move: (by) => move(now(), by),
    remove: () => remove(now()),
    step: (by) => {
      const all = untrack(ids);
      const next = all[all.indexOf(now()) + by];
      if (next !== undefined) g.turn(next);
    },
  };
}
