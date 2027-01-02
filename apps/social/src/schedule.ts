// Choosing when a post goes out: a dialog with a day, a time and what happens
// if the device is off then.

import { button, datePicker, dialog, hstack, label, signal, timePicker, type UiNode } from "moxonkit";
import { clockText, parseIsoTime } from "../../../sdk/src/time.ts";
import { dayText } from "../../../sdk/src/date.ts";
import { firstWhen, msOf, SCHEDULE_RULE, type When, whenOf, whenProblem } from "./social.ts";

export interface ScheduleDialog {
  /** Ask for a time, from `at` if it's still to come: `onPick` gets it in ms. */
  open: (at: number, onPick: (at: number) => void) => void;
  /** Put these last in the view. */
  nodes: UiNode[];
}

export function scheduleDialog(): ScheduleDialog {
  const days = datePicker({ title: "Day" });
  const times = timePicker({ title: "Time" });
  const [when, setWhen] = signal<When | null>(null);
  const [problem, setProblem] = signal("");
  let picked: (at: number) => void = () => {};

  const change = (part: Partial<When>) => {
    const w = when();
    if (w) setWhen({ ...w, ...part });
    setProblem("");
  };
  const done = () => {
    const w = when();
    if (!w) return;
    const why = whenProblem(w, Date.now());
    if (why) return setProblem(why);
    setWhen(null);
    picked(msOf(w));
  };
  const day = () => {
    const at = when() ? msOf(when()!) : NaN;
    return Number.isNaN(at) ? "Choose a day" : dayText(at);
  };
  const time = () => {
    const t = parseIsoTime(when()?.time ?? "");
    return t ? clockText(t) : "Time";
  };

  const node = dialog(
    { hidden: () => when() === null, onCancel: () => setWhen(null), gap: 12, padding: 20, w: 420 },
    label({ text: "Schedule post", size: 18, weight: "bold" }),
    hstack(
      { gap: 8 },
      button({ icon: "calendar", label: day, grow: 1, onClick: () => days.open(when()?.date ?? "", (date) => date && change({ date })) }),
      button({ icon: "clock", label: time, w: 130, onClick: () => times.open(when()?.time ?? "", (t) => t && change({ time: t })) }),
    ),
    label({ text: SCHEDULE_RULE, size: 12, color: "$muted" }),
    label({ text: problem, class: "err", hidden: () => problem() === "" }),
    hstack({ gap: 8 }, button({ label: "Schedule", class: "primary", onClick: done }), button({ label: "Cancel", onClick: () => setWhen(null) })),
  );
  return {
    open: (at, onPick) => {
      picked = onPick;
      setProblem("");
      setWhen(at > Date.now() ? whenOf(at) : firstWhen(Date.now()));
    },
    nodes: [node, days.node, times.node],
  };
}
