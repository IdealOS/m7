// The main pane: what the sidebar chose (or the search found), with a quick
// entry at the top that files a new to-do where it was typed. Rows are
// to-dos (check one off with its box), a project in an area, or a day in
// Upcoming. Rows drag to new places in a list kept in its own order, and onto
// the sidebar to move there; their menu does the same from the keyboard.

import {
  button,
  checkbox,
  each,
  hstack,
  icon,
  label,
  listStatus,
  memo,
  menu,
  rect,
  scroll,
  signal,
  textArea,
  textControl,
  textField,
  virtualList,
  vstack,
  setClipboard,
  type AppAction,
  type MenuItem,
  type UiNode,
} from "moxonkit";
import { noteTitle } from "../../notes/src/notes.ts";
import type { Store } from "./store.ts";
import { eventTimeText, type DayEvent } from "./events.ts";
import {
  checklistText,
  dayText,
  deadlineText,
  inToday,
  LISTS,
  longDay,
  progress,
  progressText,
  reorderable,
  rowMove,
  pastedTodos,
  rowsFor,
  search,
  todosText,
  type Area,
  type Project,
  type Row,
  type Todo,
  type View,
} from "./todo.ts";

const ROW = 46;
/** A note of a project, and how many show before they scroll. */
const NOTE_ROW = 34;
const MOST_NOTES = 5;
/** The actions done to the chosen rows, and their names in the rows' menu. */
const COMPLETE = "todo.complete";
const REOPEN = "todo.reopen";
const MOVE_UP = "todo.move-up";
const MOVE_DOWN = "todo.move-down";
const DELETE = "delete";
const WHEN: Record<string, View> = {
  "todo.today": { kind: "today" },
  "todo.tomorrow": { kind: "upcoming" },
  "todo.someday": { kind: "someday" },
  "todo.inbox": { kind: "inbox" },
};
const NAMES: Record<string, string> = {
  [COMPLETE]: "Complete",
  [REOPEN]: "Reopen",
  "todo.today": "Today",
  "todo.tomorrow": "Tomorrow",
  "todo.someday": "Someday",
  "todo.inbox": "Move to Inbox",
  [MOVE_UP]: "Move Up",
  [MOVE_DOWN]: "Move Down",
  [DELETE]: "Delete",
};

export interface ListProps {
  /** Give the open to-do's title the focus (Enter on a row). */
  editTitle: () => void;
}

export interface ListPane {
  node: UiNode;
  /** What can be done to the chosen rows. */
  actions(): AppAction[];
}

export function listPane(s: Store, props: ListProps): ListPane {
  const searching = () => s.search().trim() !== "";
  const projectTitle = (id: string | null) => (id === null ? "" : (s.projects().find((p) => p.id === id)?.title ?? ""));
  const rows = memo((): Row[] =>
    searching()
      ? search(s.todos(), s.search(), projectTitle).map((todo) => ({ kind: "todo", todo }))
      : rowsFor(s.view(), s.todos(), s.projects(), s.today(), s.events()),
  );
  const idOf = (r: Row | undefined) => (r?.kind === "todo" ? r.todo.id : r?.kind === "project" ? r.project.id : undefined);
  const selectedRows = () => {
    const ids = new Set(s.selected());
    return rows().flatMap((r, i) => (ids.has(idOf(r) ?? "") ? [i] : []));
  };
  const canDrag = () => !searching() && reorderable(s.view());

  const items = (): MenuItem[] =>
    [COMPLETE, REOPEN, ...Object.keys(WHEN), ...(canDrag() ? [MOVE_UP, MOVE_DOWN] : []), DELETE].map((action) => ({ action }));
  const act = (item: string) => {
    const chosen = selectedRows();
    const todos = chosen.flatMap((i) => {
      const r = rows()[i];
      return r?.kind === "todo" ? [r.todo] : [];
    });
    const projects = chosen.flatMap((i) => {
      const r = rows()[i];
      return r?.kind === "project" ? [r.project] : [];
    });
    const ids = todos.map((t) => t.id);
    if (item === COMPLETE || item === REOPEN) {
      todos.forEach((t) => s.complete(t, item === COMPLETE));
      projects.forEach((p) => s.completeProject(p, item === COMPLETE));
    } else if (WHEN[item]) s.move(ids, WHEN[item]);
    else if (item === DELETE) {
      if (ids.length > 0) s.removeTodos(ids);
      else if (projects.length === 1) s.removeProject(projects[0]);
    } else if ((item === MOVE_UP || item === MOVE_DOWN) && chosen.length === 1) {
      const i = chosen[0];
      s.updateAll(rowMove(rows(), i, item === MOVE_UP ? i - 1 : i + 1));
    }
  };

  const actions = () => {
    const any = selectedRows().length > 0;
    return Object.entries(NAMES).map(([id, label]): AppAction => {
      const moves = id === MOVE_UP || id === MOVE_DOWN;
      return { id, label, enabled: any && (!moves || (canDrag() && selectedRows().length === 1)), run: () => act(id) };
    });
  };

  // Command-C copies the selected to-dos as lines of text, Command-X does
  // that and deletes them (Undo brings them back), and Command-V makes a
  // to-do of each line pasted, here.
  const chosenTodos = () =>
    selectedRows().flatMap((i) => {
      const r = rows()[i];
      return r?.kind === "todo" ? [r.todo] : [];
    });
  const copy = () => {
    const todos = chosenTodos();
    if (todos.length > 0) void setClipboard(todosText(todos));
    return todos;
  };
  const cut = () => {
    const todos = copy();
    if (todos.length > 0) s.removeTodos(todos.map((t) => t.id));
  };
  const paste = (text: string) => {
    if (searching() || s.view().kind === "logbook") return;
    s.addTodos(pastedTodos(text));
  };

  const [entry, setEntry] = signal("");
  const quick = textField({
    placeholder: "New to-do (Enter adds it; #word tags it)",
    value: entry,
    onChange: setEntry,
    onSubmit: (text) => {
      if (s.addTodo(text)) setEntry("");
    },
    hidden: () => searching() || s.view().kind === "logbook",
  });

  const emptiness = () => {
    if (!s.ready() || rows().length > 0) return "";
    if (searching()) return "No to-dos match.";
    switch (s.view().kind) {
      case "inbox":
        return "Nothing to sort. New to-dos land here.";
      case "today":
        return "Nothing for today.";
      case "upcoming":
        return "Nothing planned. Give a to-do a day, or add an event in Calendar, to see it here.";
      case "logbook":
        return "Completed to-dos show here.";
      default:
        return "No to-dos here yet.";
    }
  };

  const node = vstack(
    { grow: 1, gap: 8, padding: [14, 16, 8, 16] },
    each(
      () => [searching() ? "search" : viewKey(s.view())],
      (k) => k,
      () => (searching() ? searchHeader(s, rows) : header(s, s.view())),
    ),
    label({ text: s.problem, color: "$danger", hidden: () => s.problem() === "" }),
    hstack(
      { gap: 8, align: "center", hidden: () => s.undoable() === null },
      label({ text: () => s.undoable()?.text ?? "", grow: 1, truncate: true }),
      button({ label: "Undo", onClick: s.undo }),
    ),
    quick,
    listStatus({ loading: s.loading, empty: emptiness }),
    virtualList(
      {
        count: () => rows().length,
        rowHeight: ROW,
        grow: 1,
        selectable: "multiple",
        selected: selectedRows,
        onSelectionChange: (chosen) => s.select(chosen.flatMap((i) => idOf(rows()[i]) ?? [])),
        onActivate: (i) => {
          const r = rows()[i];
          if (r?.kind === "project") s.go({ kind: "project", id: r.project.id });
          else if (r?.kind === "todo") props.editTitle();
        },
        onReorder: (from, to) => s.updateAll(rowMove(rows(), from, to)),
        reorderable: canDrag,
        dragOut: true,
        contextMenu: items,
        onCopy: copy,
        onCut: cut,
        onPaste: (e) => paste(e.text),
      },
      (i) => rowView(s, () => rows()[i]),
    ),
    each(
      () => {
        const v = s.view();
        return v.kind === "project" && !searching() ? [v.id] : [];
      },
      (id) => id,
      (id) => projectNotes(s, id()),
    ),
  );
  return { node, actions };
}

/** A project's notes, below its to-dos. They open in Notes. */
function projectNotes(s: Store, id: string): UiNode {
  const notes = memo(() => s.notes(id));
  return vstack(
    { gap: 4, padding: [6, 0, 8, 0] },
    hstack(
      { gap: 8, align: "center", padding: [0, 4] },
      label({ text: "Notes", size: 15, weight: "bold", grow: 1 }),
      button({ icon: "plus", label: "New note", onClick: () => s.newNote(id) }),
    ),
    label({ text: "No notes yet.", color: "$muted", size: 12, hidden: () => notes().length > 0 }),
    scroll(
      { h: () => Math.min(notes().length, MOST_NOTES) * NOTE_ROW, hidden: () => notes().length === 0 },
      each(
        notes,
        (d) => d.id,
        (d) =>
          hstack(
            { h: NOTE_ROW, align: "center" },
            button({ icon: "sticky-note", label: () => noteTitle(d()), class: "note", onClick: () => s.openNote(d().id) }),
          ),
      ),
    ),
  );
}

const viewKey = (v: View) => (v.kind === "project" || v.kind === "area" ? `${v.kind}:${v.id}` : v.kind);

// --- Headers ------------------------------------------------------------------------

function searchHeader(s: Store, rows: () => Row[]): UiNode {
  return hstack(
    { gap: 10, align: "center", h: 40 },
    icon({ name: "search", size: 22, color: "$muted" }),
    label({ text: "Search", size: 24, weight: "bold", grow: 1 }),
    label({ text: () => `${rows().length} found`, color: "$muted" }),
  );
}

function header(s: Store, v: View): UiNode {
  if (v.kind === "project") return projectHeader(s, v.id);
  if (v.kind === "area") return areaHeader(s, v.id);
  const list = LISTS.find((l) => l.kind === v.kind)!;
  return hstack(
    { gap: 10, align: "center", h: 40 },
    icon({ name: list.icon, size: 22, color: `$${list.kind}` }),
    label({ text: list.name, size: 24, weight: "bold", grow: 1 }),
    label({ text: () => (v.kind === "today" ? longDay(s.today()) : ""), color: "$muted" }),
  );
}

/** The focus goes to the title of a project or area just made, so it can be named. */
function titleField(s: Store, id: string, placeholder: string): UiNode {
  const control = textControl();
  if (s.fresh() === id) setTimeout(() => control.focus(), 0);
  return textField({ bind: { doc: id, path: "title" }, placeholder, size: 22, class: "title", grow: 1, control });
}

function projectHeader(s: Store, id: string): UiNode {
  const p = () => s.projects().find((x) => x.id === id);
  const done = memo(() => progress(id, s.todos()));
  const share = () => (done().total === 0 ? 0 : Math.round((done().done / done().total) * 100));
  const areaName = () => s.areas().find((a) => a.id === p()?.area)?.title ?? "";
  const options = () => [
    p()?.completed ? "Reopen project" : "Complete project",
    ...s.areas().filter((a) => a.id !== p()?.area).map((a) => `Move to ${a.title || "New area"}`),
    ...(p()?.area ? ["Take out of its area"] : []),
    "Delete project",
  ];
  const choose = (o: string) => {
    const project = p();
    if (!project) return;
    if (o === "Complete project" || o === "Reopen project") return s.completeProject(project, o === "Complete project");
    if (o === "Delete project") return s.removeProject(project);
    if (o === "Take out of its area") return s.update(id, { area: null });
    const area = s.areas().find((a) => o === `Move to ${a.title || "New area"}`);
    if (area) s.update(id, { area: { $link: area.id } });
  };
  return vstack(
    { gap: 6 },
    hstack(
      { gap: 8, align: "center" },
      icon({ name: () => (p()?.completed ? "circle-check" : "circle-dashed"), size: 22, color: "$accent" }),
      titleField(s, id, "New project"),
      menu({ icon: "ellipsis", options, onChoose: choose }),
    ),
    hstack(
      { gap: 10, align: "center", padding: [0, 4] },
      hstack(
        { w: 180, h: 6, gap: 0 },
        rect({ w: () => `${share()}%`, h: 6, radius: 3, color: "$accent" }),
        rect({ grow: 1, h: 6, radius: 3, color: "$track" }),
      ),
      label({ text: () => progressText(done()) || "No to-dos yet", size: 12, color: "$muted" }),
      label({ text: () => (areaName() ? `in ${areaName()}` : ""), size: 12, color: "$muted" }),
    ),
    textArea({ bind: { doc: id, path: "notes" }, placeholder: "Notes", h: 54 }),
  );
}

function areaHeader(s: Store, id: string): UiNode {
  const a = () => s.areas().find((x) => x.id === id);
  return hstack(
    { gap: 8, align: "center" },
    icon({ name: "box", size: 22, color: "$muted" }),
    titleField(s, id, "New area"),
    button({ icon: "plus", label: "New project", onClick: () => s.newProject(id) }),
    menu({
      icon: "ellipsis",
      options: ["Delete area"],
      onChoose: () => {
        const area = a();
        if (area) s.removeArea(area);
      },
    }),
  );
}

// --- Rows -------------------------------------------------------------------------------

function rowView(s: Store, row: () => Row | undefined): UiNode {
  const todo = () => {
    const r = row();
    return r?.kind === "todo" ? r.todo : undefined;
  };
  const project = () => {
    const r = row();
    return r?.kind === "project" ? r.project : undefined;
  };
  const heading = () => {
    const r = row();
    return r?.kind === "heading" ? r.text : "";
  };
  const event = () => {
    const r = row();
    return r?.kind === "event" ? r : undefined;
  };
  return vstack(
    { grow: 1, hidden: () => row() === undefined },
    // A day in Upcoming.
    hstack(
      { gap: 8, align: "end", padding: [0, 4, 6, 4], h: ROW, hidden: () => row()?.kind !== "heading" },
      label({ text: heading, size: 15, weight: "bold" }),
    ),
    projectRow(s, project),
    eventRow(s, event),
    todoRow(s, todo),
  );
}

/** A calendar event on a day of Upcoming: its calendar's colour, its time and
 * title. Read-only; the Calendar app changes it. */
function eventRow(s: Store, r: () => { event: DayEvent; day: string } | undefined): UiNode {
  const time = () => {
    const x = r();
    return x ? eventTimeText(x.event, x.day, s.timeZone) : "";
  };
  return hstack(
    { gap: 10, align: "center", padding: [0, 10], h: ROW, hidden: () => r() === undefined },
    rect({ w: 4, h: 26, radius: 2, color: () => r()?.event.color ?? "$muted" }),
    label({ text: time, size: 12, color: "$muted", w: 132, truncate: true }),
    label({ text: () => r()?.event.title ?? "", truncate: true, grow: 1 }),
    icon({ name: "calendar", size: 14, color: "$muted" }),
  );
}

function projectRow(s: Store, p: () => Project | undefined): UiNode {
  const done = () => (p() ? progress(p()!.id, s.todos()) : { done: 0, total: 0 });
  return hstack(
    { gap: 10, align: "center", padding: [0, 10], h: ROW, hidden: () => p() === undefined },
    icon({ name: () => (p()?.completed ? "circle-check" : "circle-dashed"), color: "$accent" }),
    label({ text: () => p()?.title || "New project", weight: "bold", grow: 1, truncate: true }),
    label({ text: () => progressText(done()), size: 12, color: "$muted" }),
  );
}

function todoRow(s: Store, t: () => Todo | undefined): UiNode {
  const today = s.today;
  const view = s.view;
  const done = () => t()?.completed != null;
  /** Where it's filed, when that isn't the list it's shown in. */
  const place = () => {
    const x = t();
    if (!x) return "";
    const v = view();
    const searching = s.search().trim() !== "";
    if (x.project && (searching || v.kind !== "project")) return projectName(s.projects(), x.project);
    if (x.area && !x.project && (searching || v.kind !== "area")) return areaName(s.areas(), x.area);
    return "";
  };
  const whenText = () => {
    const x = t();
    if (!x || done()) return "";
    if (x.when && x.when > today() && view().kind !== "upcoming") return dayText(x.when, today());
    return "";
  };
  const deadline = () => {
    const x = t();
    return x?.deadline && !done() ? deadlineText(x.deadline, today()) : "";
  };
  const late = () => {
    const x = t();
    return !!x?.deadline && x.deadline <= today();
  };
  const tags = () => (t()?.tags ?? []).map((g) => `#${g}`).join(" ");
  const checklist = () => checklistText(t()?.checklist ?? []);
  const hasDetails = () => place() !== "" || whenText() !== "" || checklist() !== "" || !!t()?.notes || tags() !== "";
  return hstack(
    { gap: 10, align: "center", padding: [0, 10], h: ROW, hidden: () => t() === undefined },
    checkbox({ checked: done, onChange: (c) => t() && s.complete(t()!, c) }),
    // In Anytime and a search, a sun marks what's on for today.
    icon({
      name: "sun",
      size: 14,
      color: "$today",
      hidden: () => {
        const x = t();
        return !x || done() || view().kind === "today" || !inToday(x, today());
      },
    }),
    // The title, and under it, small, what else it has: where it's filed, its
    // day, checklist, notes and tags.
    vstack(
      { gap: 1, grow: 1, min_w: 120 },
      label({ text: () => t()?.title || "New to-do", truncate: true, color: () => (done() ? "$muted" : "$text") }),
      hstack(
        { gap: 8, align: "center", hidden: () => !hasDetails() },
        label({ text: place, size: 12, truncate: true, color: "$muted", hidden: () => place() === "" }),
        label({ text: whenText, size: 12, color: "$muted", hidden: () => whenText() === "" }),
        hstack(
          { gap: 3, align: "center", hidden: () => checklist() === "" },
          icon({ name: "list-checks", size: 12, color: "$muted" }),
          label({ text: checklist, size: 12, color: "$muted" }),
        ),
        icon({ name: "sticky-note", size: 12, color: "$muted", hidden: () => !t()?.notes }),
        label({ text: tags, size: 12, truncate: true, color: "$tag", hidden: () => tags() === "" }),
      ),
    ),
    hstack(
      { gap: 4, align: "center", hidden: () => deadline() === "" },
      icon({ name: "flag", size: 14, color: () => (late() ? "$late" : "$muted") }),
      label({ text: deadline, size: 12, color: () => (late() ? "$late" : "$muted") }),
    ),
  );
}

const projectName = (ps: Project[], id: string) => ps.find((p) => p.id === id)?.title || "New project";
const areaName = (as: Area[], id: string) => as.find((a) => a.id === id)?.title ?? "";
