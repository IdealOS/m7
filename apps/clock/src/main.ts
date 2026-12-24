// Clock: alarms, timers and a stopwatch.
//
// Alarms and timers go off with the app closed: each sets a wakeup with
// schedd (the SDK's `wakeups`), which starts the app when it's due, and the
// app rings it as it opens. The stopwatch is kept as when it started, so it
// counts on while the app is closed too. See clock.ts for the model and
// store.ts for how it's kept and rung.

import style from "./style.css";
import { button, buttonGroup, dialog, hstack, icon, label, openWindow, signal, toolbar, vstack } from "@idealos/sdk";
import { alarmEditor, alarmsView } from "./alarms.ts";
import { createStore } from "./store.ts";
import { stopwatchView } from "./stopwatch.ts";
import { timersView } from "./timers.ts";

type Tab = "Alarms" | "Timers" | "Stopwatch";
const TABS: Tab[] = ["Alarms", "Timers", "Stopwatch"];

await openWindow({ title: "Clock", width: 460, height: 600, style }, () => {
  const s = createStore();
  const [tab, setTab] = signal<Tab>("Alarms");
  const editor = alarmEditor(s);
  const first = () => s.ringing()[0];
  return vstack(
    { grow: 1 },
    toolbar(
      { padding: 8, gap: 8, justify: "between" },
      buttonGroup({}, ...TABS.map((t) => ({ label: t, onClick: () => setTab(t), class: () => (tab() === t ? "primary" : "") }))),
      button({ icon: "plus", hidden: () => tab() !== "Alarms", onClick: () => editor.open() }),
    ),
    vstack({ grow: 1, hidden: () => tab() !== "Alarms" }, alarmsView(s, editor.open)),
    vstack({ grow: 1, hidden: () => tab() !== "Timers" }, timersView(s)),
    vstack({ grow: 1, hidden: () => tab() !== "Stopwatch" }, stopwatchView(s)),
    hstack(
      { padding: [6, 12], gap: 8, align: "center", hidden: () => s.status() === "" },
      label({ text: s.status, class: "status", grow: 1 }),
      button({ icon: "x", onClick: () => s.setStatus("") }),
    ),
    ...editor.nodes,
    dialog(
      { hidden: () => first() === undefined, padding: 24, gap: 12, align: "center", w: 320 },
      icon({ name: () => (first()?.kind === "timer" ? "timer" : "alarm-clock"), size: 40 }),
      label({ text: () => first()?.title ?? "", class: "ring-title" }),
      label({ text: () => first()?.detail ?? "", class: () => (first()?.kind === "timer" ? "ring-note" : "ring-time") }),
      hstack(
        { gap: 10 },
        button({
          label: "Snooze",
          hidden: () => first()?.kind !== "alarm",
          onClick: () => {
            const r = first();
            if (r) s.snooze(r.id);
          },
        }),
        button({
          label: "Stop",
          class: "primary",
          onClick: () => {
            const r = first();
            if (r) s.stop(r.id);
          },
        }),
      ),
    ),
  );
});
