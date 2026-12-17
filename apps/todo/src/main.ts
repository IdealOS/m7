// Tasks: to-dos, sorted into lists, projects and areas.
//
// The sidebar has the lists (Inbox, Today, Upcoming, Anytime, Someday,
// Logbook) and the projects in their areas; the middle what was chosen, with
// a quick entry at its top; the right the open to-do, in full. Everything is a
// Todo, Project or Area document (see todo.ts for where a to-do shows), so
// the lists follow the database as it changes, from here or anywhere else.

import style from "./style.css";
import { isCommand, openWindow, split, textControl, vstack } from "@idealos/sdk";
import { detailPane } from "./detail.ts";
import { listPane } from "./list.ts";
import { sidebar } from "./sidebar.ts";
import { createStore } from "./store.ts";

const NEW_TASK = "New Task";
/** Set once the window is built: the app menu and Command-N share it. */
let newTask = () => {};

await openWindow({ title: "Tasks", width: 1120, height: 720, style, menu: [NEW_TASK], onMenu: (item) => item === NEW_TASK && newTask() }, () => {
  const s = createStore();
  newTask = s.newTodo;
  const title = textControl();
  return vstack(
    { grow: 1, onKey: (k) => isCommand(k, "n") && newTask() },
    split(
      { ratio: 0.22, grow: 1 },
      sidebar(s),
      split({ ratio: 0.58, grow: 1 }, listPane(s, { editTitle: () => title.focus() }), detailPane(s, title)),
    ),
  );
});
