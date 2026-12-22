// The open to-do, in full: its title and notes (typed straight into the
// document), a checklist, when to start it and its deadline (typed as "fri"
// or "4 dec", or picked from a menu), its tags, and where it's filed.

import {
  button,
  checkbox,
  each,
  hstack,
  label,
  memo,
  menu,
  onCleanup,
  scroll,
  select,
  signal,
  textArea,
  textField,
  untrack,
  vstack,
  type TextControl,
  type UiNode,
} from "@idealos/sdk";
import type { Store } from "./store.ts";
import {
  checklistTyped,
  checklistWith,
  dayOf,
  dayText,
  deadlineText,
  parseDay,
  progress,
  progressText,
  scheduled,
  tagsFrom,
  unfiled,
  type ChecklistItem,
  type Place,
  type Todo,
} from "./todo.ts";

/** How long typing in a field waits before it's saved. */
const SAVE_AFTER = 400;
const FIELD = 76;

export function detailPane(s: Store, title: TextControl): UiNode {
  const one = () => (s.selected().length === 1 ? s.selected()[0] : null);
  const todo = () => s.todos().find((t) => t.id === one());
  const project = () => s.projects().find((p) => p.id === one());
  return vstack(
    { grow: 1 },
    vstack(
      { padding: 20, gap: 6, hidden: () => todo() !== undefined || project() !== undefined },
      label({ text: () => (s.selected().length > 1 ? `${s.selected().length} to-dos selected.` : "No to-do open."), color: "$muted" }),
      label({
        text: "Choose one to see its notes, checklist and dates. Drag to-dos onto a list or project to move them.",
        size: 12,
        color: "$muted",
      }),
    ),
    // Built afresh for each to-do, so its fields start from what it has.
    each(
      () => (todo() ? [todo()!.id] : []),
      (id) => id,
      (id) => editor(s, id(), () => s.todos().find((t) => t.id === id()), title),
      { grow: 1 },
    ),
    each(
      () => (project() ? [project()!.id] : []),
      (id) => id,
      (id) => {
        const p = () => s.projects().find((x) => x.id === id());
        return vstack(
          { padding: 20, gap: 10 },
          label({ text: () => p()?.title || "New project", size: 20, weight: "bold" }),
          label({ text: () => progressText(progress(id(), s.todos())) || "No to-dos yet", color: "$muted" }),
          button({ icon: "arrow-right", label: "Open project", onClick: () => s.go({ kind: "project", id: id() }) }),
        );
      },
    ),
  );
}

function editor(s: Store, id: string, t: () => Todo | undefined, title: TextControl): UiNode {
  const done = () => t()?.completed != null;
  // One just made (New Task) is ready to have its title typed.
  if (s.fresh() === id)
    setTimeout(() => {
      title.focus();
      s.focused();
    }, 0);
  return scroll(
    { grow: 1, gap: 12, padding: [14, 18, 18, 18] },
    hstack(
      { gap: 10, align: "center" },
      checkbox({ checked: done, onChange: (c) => t() && s.complete(t()!, c) }),
      textField({ bind: { doc: id, path: "title" }, placeholder: "New to-do", size: 18, class: "title", grow: 1, control: title }),
    ),
    textArea({ bind: { doc: id, path: "notes" }, placeholder: "Notes", h: 110 }),
    checklistEditor(s, id, t),
    dayField(s, t, "when"),
    dayField(s, t, "deadline"),
    tagsField(s, id, t),
    placeField(s, t),
    hstack(
      { gap: 8, align: "center" },
      label({ text: () => statusText(t(), s.today()), size: 12, color: "$muted", grow: 1 }),
      button({ icon: "trash-2", label: "Delete", onClick: () => s.removeTodos([id]) }),
    ),
  );
}

/** "Completed Yesterday", "Completed Fri 27 Nov", or "" while open. */
const statusText = (t: Todo | undefined, today: string) => (t?.completed ? `Completed ${dayText(dayOf(t.completed), today)}` : "");

/** A row of the form: a name, then the control. */
const field = (name: string, ...controls: UiNode[]) =>
  hstack({ gap: 8, align: "center" }, label({ text: name, w: FIELD, color: "$muted" }), ...controls);

const newItemId = () => Math.random().toString(36).slice(2, 10);

function checklistEditor(s: Store, id: string, t: () => Todo | undefined): UiNode {
  const items = memo(() => t()?.checklist ?? []);
  const save = (list: ChecklistItem[]) => s.update(id, { checklist: list });
  const [adding, setAdding] = signal("");
  // Typed text is saved after a pause, or as another to-do is opened, with
  // the item being added then; the fields keep what's typed meanwhile.
  const typed = new Map<string, string>();
  let timer = -1;
  const saveTyped = (added: string) => {
    clearTimeout(timer);
    const list = checklistTyped(t()?.checklist ?? [], typed, added, newItemId());
    typed.clear();
    if (list && t()) save(list);
  };
  onCleanup(() => untrack(() => saveTyped(adding())));
  return vstack(
    { gap: 4 },
    label({ text: "Checklist", size: 12, color: "$muted", weight: "bold" }),
    each(
      items,
      (c) => c.id,
      (c) =>
        hstack(
          { gap: 8, align: "center" },
          checkbox({ checked: () => c().done, onChange: (done) => save(checklistWith(items(), c().id, { done })) }),
          textField({
            value: c().text,
            grow: 1,
            class: "item",
            onChange: (text) => {
              typed.set(c().id, text);
              clearTimeout(timer);
              timer = setTimeout(() => saveTyped(""), SAVE_AFTER);
            },
          }),
          button({ icon: "x", class: "flat", onClick: () => save(checklistWith(items(), c().id, null)) }),
        ),
      { gap: 2 },
    ),
    textField({
      placeholder: "Add an item",
      value: adding,
      onChange: setAdding,
      onSubmit: (text) => {
        if (text.trim() === "") return;
        save([...items(), { id: newItemId(), text: text.trim(), done: false }]);
        setAdding("");
      },
    }),
  );
}

const WHEN_OPTIONS = ["Today", "Tomorrow", "This weekend", "Next week", "Someday", "No date"];
const DEADLINE_OPTIONS = ["Today", "Tomorrow", "Next week", "No deadline"];

/** When to start, or the deadline: typed and set with Enter, or picked from the menu. */
function dayField(s: Store, t: () => Todo | undefined, which: "when" | "deadline"): UiNode {
  const [wrong, setWrong] = signal(false);
  const shown = () => {
    const x = t();
    if (!x) return "";
    if (which === "deadline") return x.deadline ? `${dayText(x.deadline, s.today())} (${deadlineText(x.deadline, s.today())})` : "";
    if (x.when) return dayText(x.when, s.today());
    return x.start === "someday" ? "Someday" : "";
  };
  // What's typed and not yet set, kept as another to-do is opened.
  let typed = "";
  const set = (text: string) => {
    typed = "";
    const x = t();
    if (!x) return;
    const day = parseDay(text, s.today(), which === "when");
    // What's shown, typed back unchanged, isn't a new day.
    if (text.trim() === shown()) return setWrong(false);
    if (day === undefined) return setWrong(true);
    setWrong(false);
    if (which === "when") s.update(x.id, scheduled(x, day));
    else s.update(x.id, { deadline: day === "someday" ? null : day });
  };
  onCleanup(() => untrack(() => typed.trim() !== "" && set(typed)));
  return vstack(
    { gap: 2 },
    field(
      which === "when" ? "When" : "Deadline",
      textField({ value: shown, placeholder: which === "when" ? "Anytime" : "None", grow: 1, onChange: (text) => (typed = text), onSubmit: set }),
      menu({
        icon: which === "when" ? "calendar" : "flag",
        options: which === "when" ? WHEN_OPTIONS : DEADLINE_OPTIONS,
        onChoose: (o) => set(o === "No date" || o === "No deadline" ? "" : o.toLowerCase()),
      }),
    ),
    hstack(
      { padding: [0, 0, 0, FIELD + 8], hidden: () => !wrong() },
      label({ text: "Try “today”, “fri”, “in 3 days”, “4 dec” or “2026-12-04”.", size: 12, color: "$danger" }),
    ),
  );
}

function tagsField(s: Store, id: string, t: () => Todo | undefined): UiNode {
  let timer = -1;
  return field(
    "Tags",
    textField({
      // What it had when opened; typing is saved after a pause.
      value: (t()?.tags ?? []).join(", "),
      placeholder: "home, errands",
      grow: 1,
      onChange: (text) => {
        clearTimeout(timer);
        timer = setTimeout(() => s.update(id, { tags: tagsFrom(text) }), SAVE_AFTER);
      },
    }),
  );
}

const UNFILED = "No project or area";

/** Which project or area it's filed in, if any. (When it's for is the When field's.) */
function placeField(s: Store, t: () => Todo | undefined): UiNode {
  const places = memo(() => {
    const out: { name: string; place: Place | null }[] = [{ name: UNFILED, place: null }];
    for (const p of s.projects().filter((x) => x.completed === null)) out.push({ name: p.title || "New project", place: { kind: "project", id: p.id } });
    for (const a of s.areas()) out.push({ name: `${a.title || "New area"} (area)`, place: { kind: "area", id: a.id } });
    return out;
  });
  const current = () => {
    const x = t();
    const id = x?.project ?? x?.area;
    return places().find((p) => p.place !== null && (p.place as { id: string }).id === id)?.name ?? UNFILED;
  };
  return field(
    "In",
    select({
      options: () => places().map((p) => p.name),
      value: current,
      grow: 1,
      onChange: (name) => {
        const p = places().find((x) => x.name === name);
        const x = t();
        if (!p || !x) return;
        if (p.place) s.move([x.id], p.place);
        else {
          const patch = unfiled(x);
          if (patch) s.update(x.id, patch);
        }
      },
    }),
  );
}
