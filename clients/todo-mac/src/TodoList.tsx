import { Check, FolderClosed } from "lucide-react";
import { Checkbox, GridList, GridListItem } from "react-aria-components";
import type { Selection } from "react-aria-components";
import { checklistText, dayText, deadlineText, rowsFor } from "../../../apps/todo/src/todo.ts";
import type { Day, Project, Row, Todo, View } from "../../../apps/todo/src/todo.ts";

interface Props {
  view: View;
  title: string;
  todos: Todo[];
  projects: Project[];
  today: Day;
  /** What a search found, to list instead of the view. */
  found?: Todo[];
  selected: string | null;
  onSelect(id: string | null): void;
  onOpenProject(id: string): void;
  onDone(t: Todo, done: boolean): void;
}

/** The rows this app shows: it has no calendar, so never an event's. */
type ShownRow = Exclude<Row, { kind: "event" }>;

const key = (r: ShownRow) =>
  r.kind === "todo" ? r.todo.id : r.kind === "project" ? `project:${r.project.id}` : `day:${r.key}`;

/** The view's rows: to-dos with a box to tick, a project to open, or a day's heading. */
export function TodoList({
  view,
  title,
  todos,
  projects,
  today,
  found,
  selected,
  onSelect,
  onOpenProject,
  onDone,
}: Props) {
  const rows = found
    ? found.map((todo): ShownRow => ({ kind: "todo", todo }))
    : rowsFor(view, todos, projects, today).filter((r): r is ShownRow => r.kind !== "event");
  const headings = rows.filter((r) => r.kind === "heading").map(key);
  const select = (s: Selection) => {
    const k = s === "all" ? null : ([...s][0] ?? null);
    if (typeof k === "string" && k.startsWith("project:")) onOpenProject(k.slice("project:".length));
    else onSelect(typeof k === "string" ? k : null);
  };
  return (
    <GridList
      className="todo-list"
      aria-label={title}
      items={rows.map((r) => ({ ...r, id: key(r) }))}
      selectionMode="single"
      selectionBehavior="replace"
      selectedKeys={selected ? [selected] : []}
      onSelectionChange={select}
      disabledKeys={headings}
      renderEmptyState={() => <p className="empty">{found ? "No to-dos found." : "Nothing here."}</p>}
    >
      {(r) => {
        if (r.kind === "heading")
          return (
            <GridListItem className="day-heading" textValue={r.text}>
              {r.text}
            </GridListItem>
          );
        if (r.kind === "project")
          return (
            <GridListItem className="todo-row" textValue={r.project.title}>
              <FolderClosed size={16} aria-hidden />
              <span className="todo-title">{r.project.title || "New Project"}</span>
            </GridListItem>
          );
        const t = r.todo;
        const meta = [
          (found || (view.kind !== "today" && view.kind !== "upcoming")) && t.when ? dayText(t.when, today) : "",
          t.deadline ? deadlineText(t.deadline, today) : "",
          checklistText(t.checklist),
          ...t.tags.map((g) => `#${g}`),
        ].filter((s) => s !== "");
        return (
          <GridListItem className="todo-row" textValue={t.title || "New To-Do"}>
            <Checkbox
              className="done-box"
              aria-label={`Done: ${t.title}`}
              isSelected={t.completed !== null}
              onChange={(done) => onDone(t, done)}
            >
              {({ isSelected }) => (
                <span className="box">{isSelected && <Check size={12} strokeWidth={3} aria-hidden />}</span>
              )}
            </Checkbox>
            <span className={t.completed !== null ? "todo-title done" : "todo-title"}>{t.title || "New To-Do"}</span>
            {meta.length > 0 && <span className="todo-meta">{meta.join(" · ")}</span>}
          </GridListItem>
        );
      }}
    </GridList>
  );
}
