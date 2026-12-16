// The day, kept current while the window stays open.

import { useSyncExternalStore } from "react";
import { dayOf } from "../../../apps/todo/src/todo.ts";
import type { Day } from "../../../apps/todo/src/todo.ts";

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
