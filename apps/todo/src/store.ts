// What the window's parts share: the live documents, where the user is, and
// every change, each one a database write. The lists follow the live queries,
// so a change shows once the database has it, from here or anywhere else.

import { batch, countText, db, memo, onCleanup, opens, signal, type Doc } from "moxonkit";
import { newNote, NOTE, notesIn } from "../../notes/src/notes.ts";
import {
  addDays,
  AREA,
  areaOf,
  blankTodo,
  completedPatch,
  dayOf,
  movedTo,
  newTodo,
  orderAfter,
  orderBefore,
  PROJECT,
  projectOf,
  TODO,
  todoOf,
  type Area,
  type Day,
  type Patch,
  type Place,
  type Project,
  type Todo,
  type View,
} from "./todo.ts";
import { CALENDAR, calendarsOf, EVENT, eventsByDay, eventsOf, type DayEvent } from "./events.ts";

/** Where notes open: the Editor opens them too. */
const NOTES_APP = "org.moxon-os.notes";

/** Something that can be undone for a while: what it was, and the change sets that undo it. */
interface Undoable {
  text: string;
  changeSets: number[];
}

export interface Store {
  todos: () => Todo[];
  projects: () => Project[];
  areas: () => Area[];
  /** The calendar's events on each day from tomorrow on, for Upcoming. */
  events: () => Map<Day, DayEvent[]>;
  /** The device's time zone, that events' times are shown in. */
  timeZone: string;
  ready: () => boolean;
  /** Whether a query's first result is still on its way (see `Live.loading`). */
  loading: () => boolean;
  today: () => Day;
  view: () => View;
  go(v: View): void;
  search: () => string;
  setSearch(text: string): void;
  /** The selected rows of the main list, by document id. */
  selected: () => string[];
  select(ids: string[]): void;
  /** The last write that failed, for the user. */
  problem: () => string;
  undoable: () => Undoable | null;
  undo(): void;
  /** A to-do, project or area just made, whose title field should take the focus. */
  fresh: () => string | null;
  /** The fresh one's title has had the focus. */
  focused(): void;

  update(id: string, patch: Patch): void;
  /** Several documents' changes, together. */
  updateAll(changes: [string, Patch][]): void;
  complete(t: Todo, done: boolean): void;
  move(ids: string[], place: Place): void;
  addTodo(text: string): boolean;
  /** Make a to-do without a title yet, and open it to type one. It goes in
   * the list shown, or the Inbox from the Logbook. */
  newTodo(): void;
  /** A to-do for each of `texts`, in that order after the rest (a paste). */
  addTodos(texts: string[]): void;
  removeTodos(ids: string[]): void;
  newProject(area: string | null): void;
  newArea(): void;
  completeProject(p: Project, done: boolean): void;
  removeProject(p: Project): void;
  removeArea(a: Area): void;
  /** Project `id`'s notes, the most recently changed first. */
  notes(id: string): Doc[];
  /** Show a note in the Notes app. */
  openNote(id: string): void;
  /** Make a note in project `id`, and show it there. */
  newNote(id: string): void;
}

export function createStore(): Store {
  const todoDocs = db.live({ type: TODO, limit: 10_000 });
  const projectDocs = db.live({ type: PROJECT, limit: 1_000 });
  const areaDocs = db.live({ type: AREA, limit: 500 });
  // The calendar's events (synced by maild), read-only: those that haven't
  // ended by the time the window opened, and just the fields Upcoming shows.
  const opened = Date.now();
  const eventDocs = db.live({
    type: EVENT,
    where: { endMs: { $gte: opened - 86_400_000 } },
    fields: ["calendar", "title", "allDay", "start", "end", "startMs", "endMs", "status", "deleted"],
    limit: 5_000,
  });
  const calendarDocs = db.live({ type: CALENDAR, fields: ["calendarId", "color", "hidden"], limit: 500 });
  // The notes that are in a project, for its page.
  const noteDocs = db.live({
    type: NOTE,
    where: { project: { $exists: true }, remote: { $exists: false } },
    fields: ["title", "project", "archived"],
    orderBy: [["$updated", "desc"]],
    limit: 5_000,
  });
  onCleanup(() => {
    noteDocs.close();
    todoDocs.close();
    projectDocs.close();
    areaDocs.close();
    eventDocs.close();
    calendarDocs.close();
  });
  const todos = memo(() => todoDocs().map(todoOf));
  const projects = memo(() => projectDocs().map(projectOf));
  const areas = memo(() => areaDocs().map(areaOf));
  const timeZone = Temporal.Now.timeZoneId();

  // The day, kept current past midnight.
  const [today, setToday] = signal(dayOf(Date.now()));
  const clock = setInterval(() => setToday(dayOf(Date.now())), 60_000);
  onCleanup(() => clearInterval(clock));

  const events = memo(() => {
    const shown = eventsOf(eventDocs(), calendarsOf(calendarDocs()));
    return eventsByDay(shown, addDays(today(), 1), addDays(today(), 120), timeZone);
  });

  const [view, setView] = signal<View>({ kind: "today" });
  const [search, setSearch] = signal("");
  const [selected, select] = signal<string[]>([]);
  const [problem, setProblem] = signal("");
  const [undoable, setUndoable] = signal<Undoable | null>(null);
  const [fresh, setFresh] = signal<string | null>(null);
  let undoTimer = -1;
  onCleanup(() => clearTimeout(undoTimer));

  const fail = (e: Error) => setProblem(`Couldn't save that: ${e.message}`);
  const failNote = (e: Error) => setProblem(`Couldn't open the note: ${e.message}`);
  const showNote = (id: string) => opens.open(id, undefined, NOTES_APP);
  const update = (id: string, patch: Patch) => {
    setProblem("");
    db.update(id, patch).catch(fail);
  };
  const updateAll = (changes: [string, Patch][]) => changes.forEach(([id, patch]) => update(id, patch));
  const offerUndo = (text: string, changeSets: number[]) => {
    clearTimeout(undoTimer);
    setUndoable({ text, changeSets });
    undoTimer = setTimeout(() => setUndoable(null), 10_000);
  };
  /** Delete these documents, offering to undo it. */
  const removeAll = async (ids: string[], text: string) => {
    setProblem("");
    try {
      const changeSets: number[] = [];
      for (const id of ids) changeSets.push(await db.remove(id));
      offerUndo(text, changeSets);
    } catch (e) {
      fail(e as Error);
    }
  };

  return {
    todos,
    projects,
    areas,
    events,
    timeZone,
    ready: () => todoDocs.ready() && projectDocs.ready() && areaDocs.ready(),
    loading: () => todoDocs.loading() || projectDocs.loading() || areaDocs.loading(),
    today,
    view,
    go: (v) =>
      batch(() => {
        setView(v);
        setSearch("");
        select([]);
      }),
    search,
    setSearch: (text) =>
      batch(() => {
        setSearch(text);
        select([]);
      }),
    selected,
    select,
    problem,
    undoable,
    undo: () => {
      const u = undoable();
      if (!u) return;
      setUndoable(null);
      clearTimeout(undoTimer);
      u.changeSets.forEach((c) => db.undo(c).catch(fail));
    },
    fresh,
    focused: () => setFresh(null),

    update,
    updateAll,
    complete: (t, done) => update(t.id, completedPatch(done, Date.now())),
    move: (ids, place) => {
      const byId = new Map(todos().map((t) => [t.id, t]));
      for (const id of ids) {
        const t = byId.get(id);
        const patch = t && movedTo(t, place, today(), Date.now());
        if (patch) update(id, patch);
      }
    },
    addTodo: (text) => {
      const data = newTodo(text, view(), today(), orderBefore(todos()));
      if (!data) return false;
      setProblem("");
      db.put(TODO, data).catch(fail);
      return true;
    },
    newTodo: () => {
      setProblem("");
      batch(() => {
        setSearch("");
        if (view().kind === "logbook") setView({ kind: "inbox" });
      });
      db.put(TODO, blankTodo(view(), today(), orderBefore(todos())))
        .then((d) =>
          batch(() => {
            setFresh(d.id);
            select([d.id]);
          }),
        )
        .catch(fail);
    },
    addTodos: (texts) => {
      setProblem("");
      // Together on top, in the order they came.
      let order = orderBefore(todos(), texts.length);
      for (const text of texts) {
        const data = newTodo(text, view(), today(), order);
        if (!data) continue;
        db.put(TODO, data).catch(fail);
        order += 1;
      }
    },
    removeTodos: (ids) => {
      const names = todos().filter((t) => ids.includes(t.id));
      if (names.length === 0) return;
      select([]);
      void removeAll(
        names.map((t) => t.id),
        names.length === 1 ? `Deleted “${names[0].title || "New to-do"}”.` : `Deleted ${countText(names.length, "to-do", "to-dos")}.`,
      );
    },
    newProject: (area) => {
      setProblem("");
      db.put(PROJECT, { title: "", notes: "", order: orderAfter(projects()), ...(area ? { area: { $link: area } } : {}) })
        .then((d) =>
          batch(() => {
            setFresh(d.id);
            setView({ kind: "project", id: d.id });
            select([]);
          }),
        )
        .catch(fail);
    },
    newArea: () => {
      setProblem("");
      db.put(AREA, { title: "", order: orderAfter(areas()) })
        .then((d) =>
          batch(() => {
            setFresh(d.id);
            setView({ kind: "area", id: d.id });
            select([]);
          }),
        )
        .catch(fail);
    },
    completeProject: (p, done) => {
      const now = Date.now();
      update(p.id, completedPatch(done, now));
      // Completing a project completes what's left in it; reopening leaves them be.
      if (done) for (const t of todos()) if (t.project === p.id && t.completed === null) update(t.id, completedPatch(true, now));
    },
    removeProject: (p) => {
      // Its to-dos go with it, and come back with it. Its notes stay, in no project.
      const ids = [p.id, ...todos().filter((t) => t.project === p.id).map((t) => t.id)];
      if (view().kind === "project") setView({ kind: "today" });
      void removeAll(ids, `Deleted the project “${p.title || "New project"}”.`);
    },
    removeArea: (a) => {
      // Its projects and to-dos stay, outside any area, and go back if it's undone.
      if (view().kind === "area") setView({ kind: "today" });
      void removeAll([a.id], `Deleted the area “${a.title || "New area"}”.`);
    },
    notes: (id) => notesIn(noteDocs(), id),
    openNote: (id) => void showNote(id).catch(failNote),
    newNote: (id) => void db.put(NOTE, newNote(id)).then((d) => showNote(d.id)).catch(failNote),
  };
}
