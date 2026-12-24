import { ChevronLeft } from "lucide-react";
import { useState } from "react";
import { Button, Input, TextField } from "react-aria-components";
import { PROJECT, TODO, completedPatch, newTodo, orderAfter, viewTitle } from "../../../apps/todo/src/todo.ts";
import type { Todo, View } from "../../../apps/todo/src/todo.ts";
import type { Backend } from "./backend.ts";
import { Detail } from "./Detail.tsx";
import { usePhone, useStillPage } from "./device.ts";
import { useSyncStatus, useTodos } from "./hooks.ts";
import { JoinDialog } from "./Join.tsx";
import { Notes } from "./Notes.tsx";
import { useNotes } from "./noteStore.ts";
import { Sidebar } from "./Sidebar.tsx";
import { SyncBar } from "./SyncBar.tsx";
import { TodoList } from "./TodoList.tsx";
import { useToday } from "./today.ts";

interface Props {
  backend: Backend;
  /** The time, for tests. */
  now?: () => number;
}

export function App({ backend, now = Date.now }: Props) {
  const s = useTodos(backend);
  const notes = useNotes(backend);
  const [inNotes, setInNotes] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const sync = useSyncStatus(backend);
  const [view, setView] = useState<View>({ kind: "inbox" });
  const [selected, setSelected] = useState<string | null>(null);
  const [entry, setEntry] = useState("");
  const [joining, setJoining] = useState(false);
  // A phone shows one screen at a time: the lists, a list, or a to-do over its list.
  const phone = usePhone();
  useStillPage(phone);
  const [browsing, setBrowsing] = useState(false);
  // Notes need the Mac window's room for a list and a note.
  const hasNotes = notes.available && !phone;
  const showNotes = hasNotes && inNotes;
  const today = useToday(now);
  const title = viewTitle(view, s.projects, s.areas);
  const selectedTodo = s.todos.find((t) => t.id === selected) ?? null;
  const project = view.kind === "project" ? s.projects.find((p) => p.id === view.id) : undefined;

  const show = (v: View) => {
    setView(v);
    setSelected(null);
    setBrowsing(false);
    setInNotes(false);
  };
  const add = async () => {
    const data = newTodo(entry, view, today, orderAfter(s.todos));
    if (!data) return;
    const doc = await s.create(TODO, data);
    if (doc) {
      setEntry("");
      // On a phone it would cover the list, and the next to-do to add.
      if (!phone) setSelected(doc.id);
    }
  };
  const done = (t: Todo, isDone: boolean) => {
    void s.update(t.id, completedPatch(isDone, now()));
  };
  const newProject = async () => {
    const doc = await s.create(PROJECT, { title: "", notes: "", order: orderAfter(s.projects) });
    if (doc) show({ kind: "project", id: doc.id });
  };

  const syncBar = (
    <SyncBar sync={sync} now={now()} onJoin={() => setJoining(true)} onSync={() => void backend.syncNow()} />
  );

  return (
    <div className={phone ? "app phone" : "app"}>
      {(!phone || browsing) && (
        <Sidebar
          view={showNotes ? null : view}
          onView={show}
          onNotes={hasNotes ? () => setInNotes(true) : undefined}
          todos={s.todos}
          projects={s.projects}
          areas={s.areas}
          today={today}
          onNewProject={() => void newProject()}
        />
      )}
      {showNotes && (
        <Notes {...notes} selected={note} onSelect={setNote} now={now()}>
          {syncBar}
        </Notes>
      )}
      <main className="main" hidden={showNotes || (phone && browsing)} inert={phone && selectedTodo !== null}>
        {phone && (
          <Button className="back-button" onPress={() => setBrowsing(true)}>
            <ChevronLeft size={22} aria-hidden /> Lists
          </Button>
        )}
        <header className="main-header">
          {project ? (
            <TextField
              aria-label="Project name"
              key={project.id}
              defaultValue={project.title}
              onBlur={(e) => {
                const t = (e.target as HTMLInputElement).value.trim();
                if (t !== project.title) void s.update(project.id, { title: t });
              }}
            >
              <Input className="title-input" placeholder="New Project" />
            </TextField>
          ) : (
            <h1>{title}</h1>
          )}
        </header>
        {view.kind !== "logbook" && (
          <TextField aria-label="New to-do" className="quick-entry" value={entry} onChange={setEntry}>
            <Input
              placeholder={phone ? "New To-Do" : "New To-Do (Enter to add; #tags work)"}
              enterKeyHint="done"
              onKeyDown={(e) => e.key === "Enter" && void add()}
            />
          </TextField>
        )}
        {s.error && (
          <p className="error" role="alert">
            {s.error} <Button onPress={s.clearError}>Dismiss</Button>
          </p>
        )}
        {s.loaded && (
          <TodoList
            view={view}
            title={title}
            todos={s.todos}
            projects={s.projects}
            today={today}
            selected={selected}
            onSelect={setSelected}
            onOpenProject={(id) => show({ kind: "project", id })}
            onDone={done}
          />
        )}
        {syncBar}
      </main>
      {selectedTodo && !showNotes && (
        <Detail
          key={selectedTodo.id}
          todo={selectedTodo}
          projects={s.projects}
          today={today}
          backTo={phone ? title : undefined}
          onChange={(patch) => void s.update(selectedTodo.id, patch)}
          onDelete={() => {
            setSelected(null);
            void s.remove(selectedTodo.id);
          }}
          onClose={() => setSelected(null)}
        />
      )}
      <JoinDialog backend={backend} isOpen={joining} onClose={() => setJoining(false)} />
    </div>
  );
}
