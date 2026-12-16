// When a completed to-do is logged: at the end of the day it was completed, not
// before. Until then it stays, ticked, in the lists it was in. The day comes from
// the to-do itself, so changing views or opening the app again makes no difference.

import { useSyncExternalStore } from "react";
import { dayOf } from "../../../apps/todo/src/todo.ts";
import type { Day, Todo } from "../../../apps/todo/src/todo.ts";

/** Whether `t` was completed today, so it isn't in the Logbook yet. */
export const doneToday = (t: Todo, today: Day) => t.completed !== null && dayOf(t.completed) >= today;

/** How often the window checks whether the day has changed. */
const DAY_CHECK_MS = 30_000;

/** Calls `f` often enough to notice midnight, and at once when the window is used
 * again (timers stop while the Mac sleeps). */
function watchClock(f: () => void): () => void {
  const timer = setInterval(f, DAY_CHECK_MS);
  window.addEventListener("focus", f);
  return () => {
    clearInterval(timer);
    window.removeEventListener("focus", f);
  };
}

/** Today, changing at midnight while the window stays open. */
export const useToday = (now: () => number): Day => useSyncExternalStore(watchClock, () => dayOf(now()));
