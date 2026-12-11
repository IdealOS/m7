import { BookCheck, CalendarDays, Cloud, FolderClosed, Inbox, Layers, Plus, Sun } from "lucide-react";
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
  view: View;
  onView(v: View): void;
  todos: Todo[];
  projects: Project[];
  areas: Area[];
  today: Day;
  onNewProject(): void;
}

/** The built-in lists, then the open projects, by area. */
export function Sidebar({ view, onView, todos, projects, areas, today, onNewProject }: Props) {
  const n = counts(todos, today);
  const count = (k: ListKind) => (k === "inbox" ? n.inbox : k === "today" ? n.today : 0);
  const open = byOrder(projects.filter((p) => p.completed === null));
  const groups: { area: Area | null; projects: Project[] }[] = [
    { area: null, projects: open.filter((p) => p.area === null) },
    ...byOrder(areas).map((area) => ({ area, projects: open.filter((p) => p.area === area.id) })),
  ];
  const item = (v: View, label: string, Icon: LucideIcon, badge = 0) => (
    <li key={label + JSON.stringify(v)}>
      <Button className="nav-item" aria-current={sameView(v, view) ? "page" : undefined} onPress={() => onView(v)}>
        <Icon size={16} aria-hidden />
        <span className="nav-label">{label}</span>
        {badge > 0 && <span className="badge">{badge}</span>}
      </Button>
    </li>
  );
  return (
    <nav className="sidebar" aria-label="Lists">
      <ul>{LISTS.map((l) => item({ kind: l.kind }, l.name, ICONS[l.kind], count(l.kind)))}</ul>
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
