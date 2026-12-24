// The Stopwatch tab: the time, Start and Stop, laps, and Reset. It keeps
// counting with the app closed, since it's kept as when it started.

import { button, each, hstack, label, scroll, vstack, type UiNode } from "@idealos/sdk";
import { elapsed, lap, lapRows, startStopwatch, STOPPED, stopStopwatch, stopwatchText } from "./clock.ts";
import type { Store } from "./store.ts";

export function stopwatchView(s: Store): UiNode {
  const w = s.stopwatch;
  const running = () => w().startedAt !== null;
  const rows = () => lapRows(w(), s.now());
  return vstack(
    { grow: 1 },
    vstack(
      { padding: [28, 16], gap: 18, align: "center", class: "row" },
      label({ text: () => stopwatchText(elapsed(w(), s.now())), class: "huge" }),
      hstack(
        { gap: 10 },
        button({
          label: () => (running() ? "Lap" : "Reset"),
          icon: () => (running() ? "flag" : "rotate-ccw"),
          onClick: () => s.saveStopwatch(running() ? lap(w(), Date.now()) : STOPPED),
        }),
        button({
          label: () => (running() ? "Stop" : "Start"),
          icon: () => (running() ? "pause" : "play"),
          class: "primary",
          onClick: () => s.saveStopwatch(running() ? stopStopwatch(w(), Date.now()) : startStopwatch(w(), Date.now())),
        }),
      ),
    ),
    scroll(
      { grow: 1 },
      each(
        rows,
        (r) => String(r.n),
        (r) =>
          hstack(
            { padding: [8, 24], justify: "between", class: "row" },
            label({ text: () => `Lap ${r().n}`, class: () => (r().current ? "lap-now" : "lap") }),
            label({ text: () => stopwatchText(r().length), class: () => (r().current ? "lap-now" : "lap") }),
          ),
      ),
    ),
  );
}
