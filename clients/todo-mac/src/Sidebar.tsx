import { BookCheck, CalendarDays, Cloud, FolderClosed, Inbox, Layers, NotebookPen, Plus, Sun } from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { Button } from "react-aria-components";
import { LISTS, byOrder, counts, sameView, viewTitle } from "../../../apps/todo/src/todo.ts";
import type { Area, Day, ListKind, Project, Todo, View } from "../../../apps/todo/src/todo.ts";

const ICONS: Record<ListKind, LucideIcon> = {
  inbox: Inbox,
  today: Sun,
  upcoming: CalendarDays,
  anytime: Layers,
  someday: Cloud,
  logbook: BookCheck,
};

interface Props {
  /** The to-do list showing, or null when it's the notes. */
  view: View | null;
  onView(v: View): void;
  /** Shows the notes, where there are any to show. */
  onNotes?: () => void;
  todos: Todo[];
  projects: Project[];
  areas: Area[];
  today: Day;
  onNewProject(): void;
}

/** The built-in lists and the notes, then the open projects, by area. */
export function Sidebar({ view, onView, onNotes, todos, projects, areas, today, onNewProject }: Props) {
  const n = counts(todos, today);
  const count = (k: ListKind) => (k === "inbox" ? n.inbox : k === "today" ? n.today : 0);
  const open = byOrder(projects.filter((p) => p.completed === null));
  const groups: { area: Area | null; projects: Project[] }[] = [
    { area: null, projects: open.filter((p) => p.area === null) },
    ...byOrder(areas).map((area) => ({ area, projects: open.filter((p) => p.area === area.id) })),
  ];
  const entry = (key: string, label: string, Icon: LucideIcon, current: boolean, open: () => void, badge = 0) => (
    <li key={key}>
      <Button className="nav-item" aria-current={current ? "page" : undefined} onPress={open}>
        <Icon size={16} aria-hidden />
        <span className="nav-label">{label}</span>
        {badge > 0 && <span className="badge">{badge}</span>}
      </Button>
    </li>
  );
  const item = (v: View, label: string, Icon: LucideIcon, badge = 0) =>
    entry(label + JSON.stringify(v), label, Icon, view !== null && sameView(v, view), () => onView(v), badge);
  return (
    <nav className="sidebar" aria-label="Lists">
      <ul>{LISTS.map((l) => item({ kind: l.kind }, l.name, ICONS[l.kind], count(l.kind)))}</ul>
      {onNotes && <ul>{entry("notes", "Notes", NotebookPen, view === null, onNotes)}</ul>}
      {groups.map(({ area, projects: ps }) =>
        area === null && ps.length === 0 ? null : (
          <section key={area?.id ?? "projects"} aria-label={area?.title ?? "Projects"}>
            {area ? (
              <Button className="nav-heading" onPress={() => onView({ kind: "area", id: area.id })}>
                {viewTitle({ kind: "area", id: area.id }, projects, areas)}
              </Button>
            ) : (
              <h2 className="nav-heading">Projects</h2>
            )}
            <ul>{ps.map((p) => item({ kind: "project", id: p.id }, p.title || "New Project", FolderClosed))}</ul>
          </section>
        ),
      )}
      <Button className="nav-add" onPress={onNewProject}>
        <Plus size={16} aria-hidden /> New Project
      </Button>
    </nav>
  );
}
