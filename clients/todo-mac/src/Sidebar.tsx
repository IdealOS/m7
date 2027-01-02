import {
  BookCheck,
  CalendarDays,
  Clapperboard,
  Cloud,
  DatabaseSearch,
  FileText,
  FolderClosed,
  Images,
  Inbox,
  Layers,
  LibraryBig,
  LogOut,
  MessagesSquare,
  MonitorSmartphone,
  Music,
  NotebookPen,
  Plus,
  Rss,
  Send,
  Sun,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { Button } from "react-aria-components";
import { LISTS, byOrder, counts, sameView, viewTitle } from "../../../apps/todo/src/todo.ts";
import type { Area, Day, ListKind, Project, Todo, View } from "../../../apps/todo/src/todo.ts";
import { PanelToggle } from "./PanelToggle.tsx";
import { SECTIONS } from "./library.ts";
import type { Section } from "./library.ts";

const ICONS: Record<ListKind, LucideIcon> = {
  inbox: Inbox,
  today: Sun,
  upcoming: CalendarDays,
  anytime: Layers,
  someday: Cloud,
  logbook: BookCheck,
};
const LIBRARY_ICONS: Record<Section, LucideIcon> = {
  everything: LibraryBig,
  photos: Images,
  documents: FileText,
  music: Music,
  videos: Clapperboard,
  query: DatabaseSearch,
};

interface Props {
  /** The to-do list showing, or null when it's something else. */
  view: View | null;
  onView(v: View): void;
  /** Whether the notes are showing. */
  notes: boolean;
  /** Shows the notes, where there are any to show. */
  onNotes?: () => void;
  /** Shows the news feeds, where there can be any; whether they're showing, and how many items are unread. */
  feeds?: { open(): void; current: boolean; unread: number };
  /** The part of the library showing, if it is. */
  section: Section | null;
  /** Shows part of the library, where there is one. */
  onSection?: (s: Section) => void;
  devices: boolean;
  /** Shows the devices, where the mouse and keyboard can be shared with one. */
  onDevices?: () => void;
  messages: boolean;
  /** Shows the conversations to share, where there are messages. */
  onMessages?: () => void;
  /** Shows the files being sent, where files can be; whether it's showing, and how many are on their way. */
  sending?: { open(): void; current: boolean; count: number };
  todos: Todo[];
  projects: Project[];
  areas: Area[];
  today: Day;
  /** Collapses the sidebar, or brings it back. A phone's has the whole screen. */
  collapse?: { collapsed: boolean; onCollapse(on: boolean): void };
  onNewProject(): void;
  /** Asks about leaving the vault, where the app can. */
  onLeave?: () => void;
}

/** The tasks' lists and open projects, by area, then the notes, the feeds, the library and the devices. */
export function Sidebar(props: Props) {
  const { view, onView, notes, onNotes, section, onSection, devices, onDevices, messages, onMessages, sending, feeds } =
    props;
  const { todos, projects, areas, today, collapse, onNewProject, onLeave } = props;
  const n = counts(todos, today);
  const count = (k: ListKind) => (k === "inbox" ? n.inbox : k === "today" ? n.today : 0);
  const open = byOrder(projects.filter((p) => p.completed === null));
  const unfiled = open.filter((p) => p.area === null);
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
  const projectItem = (p: Project) => item({ kind: "project", id: p.id }, p.title || "New Project", FolderClosed);
  return (
    <nav className={collapse?.collapsed ? "sidebar collapsed" : "sidebar"} aria-label="Lists">
      {collapse && <PanelToggle name="the sidebar" side="left" keys="Control+Meta+S" {...collapse} />}
      <section className="nav-tasks" aria-label="Tasks">
        <h2 className="nav-heading">Tasks</h2>
        <ul>{LISTS.map((l) => item({ kind: l.kind }, l.name, ICONS[l.kind], count(l.kind)))}</ul>
        {unfiled.length > 0 && <ul aria-label="Projects">{unfiled.map(projectItem)}</ul>}
        {byOrder(areas).map((area) => {
          const title = viewTitle({ kind: "area", id: area.id }, projects, areas);
          return (
            <section key={area.id} aria-label={title}>
              <Button
                className="nav-area"
                aria-current={view?.kind === "area" && view.id === area.id ? "page" : undefined}
                onPress={() => onView({ kind: "area", id: area.id })}
              >
                {title}
              </Button>
              <ul>{open.filter((p) => p.area === area.id).map(projectItem)}</ul>
            </section>
          );
        })}
        <Button className="nav-add" onPress={onNewProject}>
          <Plus size={16} aria-hidden /> New Project
        </Button>
      </section>
      {(onNotes || feeds) && (
        <ul>
          {onNotes && entry("notes", "Notes", NotebookPen, notes, onNotes)}
          {feeds && entry("feeds", "Feeds", Rss, feeds.current, () => feeds.open(), feeds.unread)}
        </ul>
      )}
      {onSection && (
        <section aria-label="Library">
          <h2 className="nav-heading">Library</h2>
          <ul>
            {SECTIONS.map(({ section: s, name }) =>
              entry(s, name, LIBRARY_ICONS[s], section === s, () => onSection(s)),
            )}
          </ul>
        </section>
      )}
      {sending && <ul>{entry("send", "Send Files", Send, sending.current, () => sending.open(), sending.count)}</ul>}
      {(onDevices || onMessages) && (
        <ul>
          {onDevices && entry("devices", "Devices", MonitorSmartphone, devices, onDevices)}
          {onMessages && entry("messages", "Messages", MessagesSquare, messages, onMessages)}
        </ul>
      )}
      {onLeave && (
        <Button className="nav-add nav-leave" onPress={onLeave}>
          <LogOut size={16} aria-hidden /> Leave Your Vault…
        </Button>
      )}
    </nav>
  );
}
