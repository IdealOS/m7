import { ChevronLeft, Search, Send, X } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { Button, Input, SearchField, TextField } from "react-aria-components";
import {
  PROJECT,
  TODO,
  byOrder,
  completedPatch,
  isOpen,
  newTodo,
  orderAfter,
  orderBefore,
  quickEntry,
  search,
  tagsFrom,
  viewTitle,
  words,
} from "../../../apps/todo/src/todo.ts";
import type { Project, Todo, View } from "../../../apps/todo/src/todo.ts";
import { FEED, SENT_FILE } from "./backend.ts";
import type { Backend } from "./backend.ts";
import { pressMenu, useCommand } from "./commands.ts";
import { Detail } from "./Detail.tsx";
import { deviceName, usePhone, useStillPage } from "./device.ts";
import { useControl } from "./control.ts";
import { Devices } from "./Devices.tsx";
import { Feeds } from "./Feeds.tsx";
import { useFeeds } from "./feedStore.ts";
import { errorText, useSyncStatus, useTodos, useTypes } from "./hooks.ts";
import { JoinDialog } from "./Join.tsx";
import { NOTE, notesIn } from "../../../apps/notes/src/notes.ts";
import { allTags } from "../../../apps/editor/src/tags.ts";
import { LeaveDialog } from "./Leave.tsx";
import { LIBRARY_TYPES } from "./library.ts";
import type { Section } from "./library.ts";
import { Library } from "./Library.tsx";
import { MessageSharing } from "./MessageSharing.tsx";
import { useMessageSharing } from "./messageSharing.ts";
import { Notes, OpenNote } from "./Notes.tsx";
import { useNotes } from "./noteStore.ts";
import { ProjectNotes } from "./ProjectNotes.tsx";
import { Query } from "./Query.tsx";
import { useQuery } from "./query.ts";
import type { Doc } from "./sdk-types.ts";
import { SendFiles } from "./SendFiles.tsx";
import { useSending } from "./sending.ts";
import { Sidebar } from "./Sidebar.tsx";
import { useCollapsed, useTextSize } from "./stored.ts";
import { useSwipeBack } from "./swipeBack.ts";
import type { Back } from "./swipeBack.ts";
import { SyncBar } from "./SyncBar.tsx";
import { TagFilter } from "./TagFilter.tsx";
import { TodoList } from "./TodoList.tsx";
import { useToday } from "./today.ts";
import { useWidgetTaps, useWidgets } from "./widget.ts";

interface Props {
  backend: Backend;
  /** The time, for tests. */
  now?: () => number;
}

/** What the window shows beside the sidebar. */
type Place =
  | { at: "todos" }
  | { at: "notes" }
  | { at: "feeds" }
  /** Part of the library, perhaps only an album or playlist, with a document showing. */
  | { at: "library"; section: Exclude<Section, "query">; within: string | null; doc: Doc | null }
  | { at: "query" }
  | { at: "devices" }
  | { at: "messages" }
  | { at: "send" };

/** Where in the library a document is shown. Only photos are a grid; the rest have a panel. */
const sectionOf = (d: Doc) => (d.type === "Image" ? "photos" : "everything");

/** The to-dos with `tag`, if there's one, and every word of `text`: the open ones first. */
function findTodos(todos: Todo[], projects: Project[], text: string, tag: string | null): Todo[] {
  const tagged = tag === null ? todos : todos.filter((t) => t.tags.includes(tag));
  if (text.trim() === "") return [...byOrder(tagged.filter(isOpen)), ...tagged.filter((t) => !isOpen(t))];
  return search(tagged, text, (id) => projects.find((p) => p.id === id)?.title ?? "");
}

export function App({ backend, now = Date.now }: Props) {
  const s = useTodos(backend);
  const notes = useNotes(backend);
  const types = useTypes(backend);
  const feeds = useFeeds(backend);
  const query = useQuery(backend);
  const control = useControl(backend);
  const [problem, setProblem] = useState<string | null>(null);
  const [place, setPlace] = useState<Place>({ at: "todos" });
  const messages = useMessageSharing(backend, place.at === "messages");
  const [note, setNote] = useState<string | null>(null);
  const sync = useSyncStatus(backend);
  const [view, setView] = useState<View>({ kind: "inbox" });
  const [selected, setSelected] = useState<string | null>(null);
  // The note open beside its project, or over it on a phone, and whether it was just made.
  const [projectNote, setProjectNote] = useState<{ id: string; isNew: boolean } | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [entry, setEntry] = useState("");
  const [joining, setJoining] = useState(false);
  const [leaving, setLeaving] = useState(false);
  // A Mac also shares its input and messages with the vault's devices, which leaving doesn't end yet.
  const canLeave = sync?.joined === true && deviceName() !== "Mac";
  // A phone shows one screen at a time: the lists, a list, or a to-do over its list.
  const phone = usePhone();
  useStillPage(phone);
  useTextSize(!phone);
  const [collapsed, onCollapse] = useCollapsed("sidebar");
  useCommand(!phone, { key: "s", ctrl: true }, () => onCollapse(!collapsed));
  const [browsing, setBrowsing] = useState(false);
  // The lists, under the screen that a swipe is moving off them.
  const [peeking, setPeeking] = useState(false);
  const app = useRef<HTMLDivElement>(null);
  // A search is through every to-do, whichever list it's made from.
  const [wanted, setWanted] = useState("");
  const [pickedTag, setPickedTag] = useState<string | null>(null);
  const hasNotes = notes.available;
  const hasFeeds = types.includes(FEED);
  const hasLibrary = LIBRARY_TYPES.some((t) => types.includes(t));
  const hasDevices = !phone && control.status !== null;
  const hasMessages = !phone && messages.status !== null;
  const shown: Place =
    (place.at === "notes" && !hasNotes) ||
    (place.at === "feeds" && !hasFeeds) ||
    ((place.at === "library" || place.at === "query") && !hasLibrary) ||
    (place.at === "devices" && !hasDevices) ||
    (place.at === "messages" && !hasMessages)
      ? { at: "todos" }
      : place;
  const canSend = types.includes(SENT_FILE);
  const showSend = () => {
    setBrowsing(false);
    setPlace({ at: "send" });
  };
  const sending = useSending(backend, showSend);
  const inTodos = shown.at === "todos";
  const today = useToday(now);
  useWidgets(backend, s.loaded, s.todos, s.projects, today);
  const tags = [...new Set(s.todos.flatMap((t) => t.tags))].sort((a, b) => a.localeCompare(b));
  // Every to-do, once none has the tag any more.
  const tag = pickedTag !== null && tags.includes(pickedTag) ? pickedTag : null;
  const searching = wanted.trim() !== "" || tag !== null;
  const found = searching ? findTodos(s.todos, s.projects, wanted, tag) : undefined;
  // The tags searched for: picked, or typed whole.
  const typedTags = [...quickEntry(wanted).tags, ...tagsFrom(wanted).slice(0, words(wanted).length === 1 ? 1 : 0)];
  const searchedTags = [...new Set([...(tag === null ? [] : [tag]), ...typedTags.filter((t) => tags.includes(t))])];
  const title = searching ? "Search" : viewTitle(view, s.projects, s.areas);
  const selectedTodo = s.todos.find((t) => t.id === selected) ?? null;
  const project = view.kind === "project" && !searching ? s.projects.find((p) => p.id === view.id) : undefined;
  const projectNotes = project && hasNotes ? notesIn(notes.notes, project.id) : [];
  // Found in every note: it stays open when it's put in another project.
  const openNote = (inTodos && project && notes.notes.find((d) => d.id === projectNote?.id)) || null;

  const show = (v: View) => {
    setView(v);
    setWanted("");
    setPickedTag(null);
    setSelected(null);
    setProjectNote(null);
    setBrowsing(false);
    setPlace({ at: "todos" });
  };
  const selectTodo = (id: string | null) => {
    setProjectNote(null);
    setSelected(id);
  };
  const openProjectNote = (id: string, isNew = false) => {
    setSelected(null);
    setPreviewing(false);
    setProjectNote({ id, isNew });
  };
  const closeNote = () => {
    // Leaving a field saves it.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    setProjectNote(null);
  };
  const newProjectNote = async (id: string) => {
    const made = await notes.create(id);
    if (made !== null) openProjectNote(made, true);
  };
  useWidgetTaps(backend, (tap) => {
    // Leaving a field saves it.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    flushSync(() => show({ kind: tap.list }));
    setSelected(tap.todo ?? null);
  });
  const searchFor = (text: string) => {
    setWanted(text);
    selectTodo(null);
  };
  const pickTag = (t: string | null) => {
    setPickedTag(t);
    selectTodo(null);
  };
  const onLists = phone ? () => setBrowsing(true) : undefined;
  const showNotes = () => {
    // A phone starts from the list, not the note that was open over it.
    if (phone) setNote(null);
    setBrowsing(false);
    setProblem(null);
    setPlace({ at: "notes" });
  };
  const showFeeds = () => {
    if (phone) feeds.open(null);
    setBrowsing(false);
    setProblem(null);
    setPlace({ at: "feeds" });
  };
  const showSection = (section: Section) => {
    setProblem(null);
    setBrowsing(false);
    setPlace(section === "query" ? { at: "query" } : { at: "library", section, within: null, doc: null });
  };
  /** Show a document wherever its kind is shown. */
  const showDoc = async (id: string) => {
    setProblem(null);
    try {
      const doc = await backend.libraryDoc(id);
      if (!doc) setProblem("That document isn't here any more.");
      else if (doc.type === NOTE) {
        setNote(id);
        setPlace({ at: "notes" });
      } else if (LIBRARY_TYPES.includes(doc.type)) {
        setPlace({ at: "library", section: sectionOf(doc), within: null, doc });
      } else {
        show({ kind: "anytime" });
        setSelected(id);
      }
    } catch (e) {
      setProblem(errorText(e));
    }
  };
  const openLink = (url: string) => {
    setProblem(null);
    backend.openLink(url).catch((e: unknown) => setProblem(errorText(e)));
  };
  const add = async () => {
    // A search isn't a list, so what's added to one goes to the Inbox, with the tags it's for.
    const into: View = searching ? { kind: "inbox" } : view;
    const data = newTodo(entry, into, today, orderBefore(s.todos));
    if (!data) return;
    data.tags = tagsFrom([...searchedTags, ...quickEntry(entry).tags].join(","));
    const doc = await s.create(TODO, data);
    if (doc) {
      setEntry("");
      // On a phone it would cover the list, and the next to-do to add.
      if (!phone) selectTodo(doc.id);
    }
  };
  const quickEntryField = useRef<HTMLInputElement>(null);
  const canAdd = searching ? searchedTags.length > 0 : view.kind !== "logbook";
  /** Go to the field for a new to-do, in a list that has one. */
  const startNew = () => {
    // Leaving a field saves it.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    if (!inTodos || !canAdd) flushSync(() => show(view.kind === "logbook" ? { kind: "inbox" } : view));
    quickEntryField.current?.focus();
  };
  // Notes has its own use for it.
  useCommand(!phone && shown.at !== "notes" && !joining && !leaving, { key: "n" }, startNew);
  useEffect(() => backend.onMenu(pressMenu), [backend]);
  const done = (t: Todo, isDone: boolean) => {
    void s.update(t.id, completedPatch(isDone, now()));
  };
  const newProject = async () => {
    const doc = await s.create(PROJECT, { title: "", notes: "", order: orderAfter(s.projects) });
    if (doc) show({ kind: "project", id: doc.id });
  };

  const closeTodo = () => {
    // Leaving a field saves it.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    setSelected(null);
  };
  /** Closes what covers a phone's list, if something does. */
  const uncover =
    inTodos && selectedTodo
      ? closeTodo
      : openNote
        ? closeNote
        : shown.at === "notes" && notes.notes.some((n) => n.id === note)
          ? () => setNote(null)
          : shown.at === "feeds" && feeds.items.some((i) => i.id === feeds.article?.id)
            ? () => feeds.open(null)
            : shown.at === "library" && shown.doc
              ? () => setPlace({ ...shown, doc: null })
              : null;
  const back: Back | null =
    !phone || browsing
      ? null
      : uncover
        ? { screen: ".detail, .note", onBack: uncover }
        : {
            screen: ".main:not([hidden])",
            onPeek: setPeeking,
            onBack: () => {
              setPeeking(false);
              setBrowsing(true);
            },
          };
  useSwipeBack(app, back);

  const syncBar = (
    <SyncBar sync={sync} now={now()} onJoin={() => setJoining(true)} onSync={() => void backend.syncNow()} />
  );

  const list = (
    <TodoList
      view={view}
      title={title}
      todos={s.todos}
      projects={s.projects}
      today={today}
      found={found}
      selected={selected}
      onSelect={selectTodo}
      onOpenProject={(id) => show({ kind: "project", id })}
      onDone={done}
      onMove={(moves) => void s.updateAll(moves)}
    />
  );
  const follow = { onOpenLink: openLink, onOpenDoc: (id: string) => void showDoc(id), pictureUrl: backend.pictureUrl };

  return (
    <div className={phone ? "app phone" : "app"} ref={app}>
      {(!phone || browsing || peeking) && (
        <Sidebar
          view={inTodos ? view : null}
          onView={show}
          notes={shown.at === "notes"}
          onNotes={hasNotes ? showNotes : undefined}
          feeds={hasFeeds ? { open: showFeeds, current: shown.at === "feeds", unread: feeds.unread } : undefined}
          devices={shown.at === "devices"}
          onDevices={hasDevices ? () => setPlace({ at: "devices" }) : undefined}
          messages={shown.at === "messages"}
          onMessages={hasMessages ? () => setPlace({ at: "messages" }) : undefined}
          section={shown.at === "query" ? "query" : shown.at === "library" ? shown.section : null}
          onSection={hasLibrary ? showSection : undefined}
          sending={canSend ? { open: showSend, current: shown.at === "send", count: sending.waiting } : undefined}
          todos={s.todos}
          projects={s.projects}
          areas={s.areas}
          today={today}
          collapse={phone ? undefined : { collapsed, onCollapse }}
          onNewProject={() => void newProject()}
          onLeave={canLeave ? () => setLeaving(true) : undefined}
        />
      )}
      {shown.at === "notes" && !(phone && browsing) && (
        <Notes
          {...notes}
          projects={s.projects}
          selected={note}
          onSelect={setNote}
          now={now()}
          onLists={onLists}
          follow={follow}
          problem={problem}
          onProblemSeen={() => setProblem(null)}
        >
          {syncBar}
        </Notes>
      )}
      {shown.at === "feeds" && !(phone && browsing) && (
        <Feeds
          store={feeds}
          now={now()}
          onLists={onLists}
          onOpenLink={openLink}
          problem={problem}
          onProblemSeen={() => setProblem(null)}
        >
          {syncBar}
        </Feeds>
      )}
      {shown.at === "library" && !(phone && browsing) && (
        <Library
          key={`${shown.section} ${shown.within ?? ""}`}
          backend={backend}
          section={shown.section}
          within={shown.within}
          selected={shown.doc}
          onSelect={(doc) => setPlace({ ...shown, doc })}
          onOpenGathered={(d) =>
            setPlace({ at: "library", section: d.type === "Album" ? "photos" : "music", within: d.id, doc: null })
          }
          tries={sync?.last?.at ?? 0}
          onLists={onLists}
        >
          {syncBar}
        </Library>
      )}
      {shown.at === "query" && !(phone && browsing) && (
        <Query backend={backend} query={query} problem={problem} onOpen={(id) => void showDoc(id)} onLists={onLists}>
          {syncBar}
        </Query>
      )}
      {shown.at === "devices" && control.status && (
        <Devices control={control} status={control.status} onJoin={() => setJoining(true)}>
          {syncBar}
        </Devices>
      )}
      {shown.at === "messages" && messages.status && (
        <MessageSharing sharing={messages} status={messages.status} now={now()} onJoin={() => setJoining(true)}>
          {syncBar}
        </MessageSharing>
      )}
      {shown.at === "send" && !(phone && browsing) && (
        <SendFiles sending={sending} joined={sync?.joined ?? true} onLists={onLists}>
          {syncBar}
        </SendFiles>
      )}
      {canSend && sending.over && (
        <div className="drop-here">
          <p>
            <Send size={28} aria-hidden /> Drop to send to your Moxon device
          </p>
        </div>
      )}
      <main
        className="main"
        hidden={!inTodos || (phone && browsing)}
        inert={phone && (selectedTodo !== null || openNote !== null)}
      >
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
        {s.todos.length > 0 && (
          <div className="todo-search">
            <SearchField className="notes-search" aria-label="Search to-dos" value={wanted} onChange={searchFor}>
              <Search size={14} aria-hidden />
              <Input placeholder="Search to-dos" />
              <Button className="icon-button" aria-label="Clear search">
                <X size={14} aria-hidden />
              </Button>
            </SearchField>
            {tags.length > 0 && <TagFilter tags={tags} tag={tag} onPick={pickTag} />}
          </div>
        )}
        {canAdd && (
          <TextField aria-label="New to-do" className="quick-entry" value={entry} onChange={setEntry}>
            <Input
              ref={quickEntryField}
              placeholder={
                searchedTags.length > 0
                  ? `New To-Do with ${searchedTags.map((t) => `#${t}`).join(" ")}`
                  : phone
                    ? "New To-Do"
                    : "New To-Do (Enter to add; #tags work)"
              }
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
        {project && notes.error && (
          <p className="error" role="alert">
            {notes.error} <Button onPress={notes.clearError}>Dismiss</Button>
          </p>
        )}
        {project && problem && (
          <p className="error" role="alert">
            {problem} <Button onPress={() => setProblem(null)}>Dismiss</Button>
          </p>
        )}
        {s.loaded &&
          (project && hasNotes ? (
            <div className="project-page">
              {list}
              <ProjectNotes
                notes={projectNotes}
                selected={openNote?.id ?? null}
                onSelect={(id) => openProjectNote(id)}
                onNew={() => void newProjectNote(project.id)}
                now={now()}
              />
            </div>
          ) : (
            list
          ))}
        {syncBar}
      </main>
      {selectedTodo && inTodos && (
        <Detail
          key={selectedTodo.id}
          todo={selectedTodo}
          projects={s.projects}
          today={today}
          knownTags={tags}
          backTo={phone ? title : undefined}
          onChange={(patch, base) => s.update(selectedTodo.id, patch, base)}
          onDone={(isDone) => done(selectedTodo, isDone)}
          onDelete={() => {
            setSelected(null);
            void s.remove(selectedTodo.id);
          }}
          onClose={() => setSelected(null)}
        />
      )}
      {openNote && (
        <OpenNote
          key={openNote.id}
          store={notes}
          note={openNote}
          known={allTags(notes.notes)}
          projects={s.projects}
          isNew={projectNote?.isNew ?? false}
          // A project's name may not fit beside the buttons.
          back={phone ? { to: "Back", go: closeNote } : undefined}
          onClose={phone ? undefined : closeNote}
          previewing={previewing}
          onPreview={setPreviewing}
          follow={follow}
          onArchive={() => {
            closeNote();
            void notes.archive(openNote.id, true);
          }}
          onDelete={() => {
            closeNote();
            void notes.remove(openNote.id);
          }}
        />
      )}
      <JoinDialog backend={backend} isOpen={joining} onClose={() => setJoining(false)} />
      {leaving && <LeaveDialog backend={backend} onClose={() => setLeaving(false)} />}
    </div>
  );
}
