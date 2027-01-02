import { DndContext, MouseSensor, TouchSensor, closestCenter, useSensor, useSensors } from "@dnd-kit/core";
import type { DragEndEvent, DragStartEvent } from "@dnd-kit/core";
import { SortableContext, useSortable, verticalListSortingStrategy } from "@dnd-kit/sortable";
import { FolderClosed, Sun } from "lucide-react";
import { useState } from "react";
import type { KeyboardEvent, ReactNode } from "react";
import { GridList, GridListItem } from "react-aria-components";
import type { Selection } from "react-aria-components";
import { checklistText, dayText, deadlineText, reorderable, rowMove, rowsFor } from "../../../apps/todo/src/todo.ts";
import type { Day, Patch, Project, Row, Todo, View } from "../../../apps/todo/src/todo.ts";
import { DoneBox } from "./DoneBox.tsx";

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
  /** A row was moved: the changes that put it there. */
  onMove(changes: [string, Patch][]): void;
}

/** The rows this app shows: it has no calendar, so never an event's. */
type ShownRow = Exclude<Row, { kind: "event" }>;

const key = (r: ShownRow) =>
  r.kind === "todo" ? r.todo.id : r.kind === "project" ? `project:${r.project.id}` : `day:${r.key}`;

/** Whether `t` is scheduled for today: picked for it, or left from an earlier day. */
const isForToday = (t: Todo, today: Day) =>
  t.when !== null && (t.when === today || (t.when < today && t.completed === null));

const nameOf = (r: ShownRow) =>
  r.kind === "todo" ? r.todo.title || "New To-Do" : r.kind === "project" ? r.project.title || "New Project" : r.text;

/** How long a finger holds a row to pick it up, in milliseconds, and how far it may stray by then. */
const PICK_UP = { delay: 250, tolerance: 6 };

interface RowProps {
  id: string;
  name: string;
  /** Whether it can be dragged to another place. */
  isMovable: boolean;
  children: ReactNode;
}

/** A to-do's row or a project's, dragged by any part of it. */
function MovableRow({ id, name, isMovable, children }: RowProps) {
  const { setNodeRef, listeners, transform, transition, isDragging } = useSortable({ id, disabled: !isMovable });
  return (
    <GridListItem
      id={id}
      ref={setNodeRef}
      className={`todo-row${isMovable ? " movable" : ""}${isDragging ? " lifted" : ""}`}
      textValue={name}
      style={{ transform: transform ? `translateY(${transform.y}px)` : undefined, transition }}
      {...listeners}
    >
      {children}
    </GridListItem>
  );
}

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
  onMove,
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
  const [isDragging, setDragging] = useState(false);
  const isMovable = !found && reorderable(view);
  const at = (id: unknown) => rows.findIndex((r) => key(r) === id);
  const move = (from: number, to: number) => onMove(rowMove(rows, from, to));
  const sensors = useSensors(
    useSensor(MouseSensor, { activationConstraint: { distance: 5 } }),
    useSensor(TouchSensor, { activationConstraint: PICK_UP }),
  );
  const pickUp = ({ activatorEvent: e }: DragStartEvent) => {
    setDragging(true);
    // The finger isn't pressing the row after all, so letting go doesn't open it.
    if (e.type === "touchstart")
      e.target?.dispatchEvent(new PointerEvent("pointercancel", { bubbles: true, pointerType: "touch" }));
  };
  const drop = ({ active, over }: DragEndEvent) => {
    setDragging(false);
    if (over) move(at(active.id), at(over.id));
  };
  /** Option and an arrow move the row that has the focus. */
  const step = (e: KeyboardEvent) => {
    if (!isMovable || !e.altKey || (e.key !== "ArrowUp" && e.key !== "ArrowDown")) return;
    const from = at(e.target instanceof Element && e.target.closest("[data-key]")?.getAttribute("data-key"));
    if (from < 0) return;
    e.preventDefault();
    e.stopPropagation();
    move(from, e.key === "ArrowUp" ? from - 1 : from + 1);
  };
  const name = (id: unknown) => {
    const r = rows[at(id)];
    return r ? nameOf(r) : "";
  };
  const announcements = {
    onDragStart: ({ active }: Pick<DragStartEvent, "active">) => `Moving ${name(active.id)}.`,
    onDragOver: () => undefined,
    onDragEnd: ({ active }: Pick<DragEndEvent, "active">) => `Moved ${name(active.id)}.`,
    onDragCancel: ({ active }: Pick<DragEndEvent, "active">) => `${name(active.id)} is back where it was.`,
  };
  return (
    <DndContext
      sensors={sensors}
      collisionDetection={closestCenter}
      accessibility={{ announcements }}
      onDragStart={pickUp}
      onDragEnd={drop}
      onDragCancel={() => setDragging(false)}
    >
      <SortableContext items={rows.map(key)} strategy={verticalListSortingStrategy}>
        <div className="todo-keys" onKeyDownCapture={step}>
          <GridList
            className="todo-list"
            aria-label={title}
            items={rows.map((r) => ({ ...r, id: key(r) }))}
            // Escape puts a dragged row back instead.
            escapeKeyBehavior={isDragging ? "none" : "clearSelection"}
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
                  <MovableRow id={key(r)} name={nameOf(r)} isMovable={isMovable}>
                    <FolderClosed size={16} aria-hidden />
                    <span className="todo-title">{nameOf(r)}</span>
                  </MovableRow>
                );
              const t = r.todo;
              const meta = [
                (found || (view.kind !== "today" && view.kind !== "upcoming")) && t.when ? dayText(t.when, today) : "",
                t.deadline ? deadlineText(t.deadline, today) : "",
                checklistText(t.checklist),
                ...t.tags.map((g) => `#${g}`),
              ].filter((s) => s !== "");
              return (
                <MovableRow id={key(r)} name={nameOf(r)} isMovable={isMovable}>
                  <DoneBox
                    label={`Done: ${t.title}`}
                    isDone={t.completed !== null}
                    onChange={(done) => onDone(t, done)}
                  />
                  {isForToday(t, today) && <Sun className="todo-today" size={16} role="img" aria-label="Today" />}
                  <span className={t.completed !== null ? "todo-title done" : "todo-title"}>{nameOf(r)}</span>
                  {meta.length > 0 && <span className="todo-meta">{meta.join(" · ")}</span>}
                </MovableRow>
              );
            }}
          </GridList>
        </div>
      </SortableContext>
    </DndContext>
  );
}
