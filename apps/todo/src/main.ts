// Tasks: to-dos, sorted into lists, projects and areas.
//
// The sidebar has the lists (Inbox, Today, Upcoming, Anytime, Someday,
// Logbook) and the projects in their areas; the middle what was chosen, with
// a quick entry at its top; the right the open to-do, in full. Everything is a
// Todo, Project or Area document (see todo.ts for where a to-do shows), so
// the lists follow the database as it changes, from here or anywhere else.

import style from "./style.css";
import { findAction, openWindow, split, textControl, vstack, type AppAction } from "@idealos/sdk";
import { detailPane } from "./detail.ts";
import { listPane } from "./list.ts";
import { sidebar } from "./sidebar.ts";
import { createStore } from "./store.ts";

/** What Tasks does, by name: set once the window is built. */
let actions: () => AppAction[] = () => [];

await openWindow({ title: "Tasks", width: 1120, height: 720, style, menu: [{ action: "new-document" }, { action: "find" }], actions: () => actions() }, () => {
  const s = createStore();
  const title = textControl();
  const search = textControl();
  const list = listPane(s, { editTitle: () => title.focus() });
  actions = () => [
    { id: "new-document", label: "New Task", run: s.newTodo },
    findAction(search, "Find Task"),
    { id: "undo", enabled: s.undoable() !== null, run: s.undo },
    ...list.actions(),
  ];
  return vstack(
    { grow: 1 },
    split(
      { ratio: 0.22, grow: 1 },
      sidebar(s, search),
      split({ ratio: 0.58, grow: 1 }, list.node, detailPane(s, title)),
    ),
  );
});
