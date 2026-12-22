// The Alarms tab: each alarm with its time, its days and when it next rings,
// a switch to turn it on and off, and the editor for a new or changed one.

import {
  button,
  buttonGroup,
  clockText,
  dialog,
  each,
  hstack,
  label,
  parseIsoTime,
  scroll,
  signal,
  textField,
  timePicker,
  toggle,
  vstack,
  type UiNode,
} from "@idealos/sdk";
import { type Alarm, dayName, daysText, nextRing, untilText } from "./clock.ts";
import type { Store } from "./store.ts";

/** An alarm's time as the app's language writes it: "7:30 AM". */
export function alarmTime(time: string): string {
  const t = parseIsoTime(time);
  return t ? clockText(t) : time;
}

/** The editor: a dialog, with `open` to show it for a new alarm (no id) or
 * one to change. */
export function alarmEditor(s: Store) {
  const [editing, setEditing] = signal<string | null | undefined>(undefined);
  const [time, setTime] = signal("07:00");
  const [name, setName] = signal("");
  const [shownName, setShownName] = signal("");
  const [days, setDays] = signal<number[]>([]);
  const picker = timePicker({ title: "Alarm time", step: 1 });
  const close = () => setEditing(undefined);
  const save = () => {
    const id = editing();
    const a: Alarm = { time: time(), label: name().trim(), days: days(), enabled: true, snoozedUntil: null };
    if (id) void s.updateAlarm(id, a);
    else void s.addAlarm(a);
    close();
  };
  const dayButton = (d: number) => ({
    label: dayName(d, "narrow"),
    class: () => (days().includes(d) ? "day primary" : "day"),
    onClick: () => setDays(days().includes(d) ? days().filter((x) => x !== d) : [...days(), d].sort()),
  });
  const node = dialog(
    { hidden: () => editing() === undefined, padding: 20, gap: 14, w: 360, onCancel: close },
    label({ text: () => (editing() ? "Change Alarm" : "New Alarm"), weight: "bold", size: 16 }),
    hstack(
      { gap: 12, align: "center", justify: "between" },
      label({ text: () => alarmTime(time()), class: "time" }),
      button({ label: "Change…", icon: "clock", onClick: () => picker.open(time(), setTime) }),
    ),
    textField({ value: shownName, placeholder: "Label", onChange: setName, onSubmit: save }),
    vstack(
      { gap: 6 },
      label({ text: () => `Repeat: ${daysText(days())}`, class: "note" }),
      buttonGroup({}, ...[0, 1, 2, 3, 4, 5, 6].map(dayButton)),
    ),
    hstack(
      { gap: 8, justify: "end" },
      button({ label: "Cancel", onClick: close }),
      button({ label: "Save", class: "primary", onClick: save }),
    ),
  );
  return {
    /** The dialog and its time picker: put them last in the window. */
    nodes: [node, picker.node],
    open: (alarm?: { id: string; data: Alarm }) => {
      setTime(alarm?.data.time ?? "07:00");
      setName(alarm?.data.label ?? "");
      setShownName(alarm?.data.label ?? "");
      setDays([...(alarm?.data.days ?? [])]);
      setEditing(alarm?.id ?? null);
    },
  };
}

export function alarmsView(s: Store, edit: (alarm?: { id: string; data: Alarm }) => void): UiNode {
  const row = (item: () => { id: string; data: Alarm }) => {
    const a = () => item().data;
    const next = () => nextRing(a(), s.now());
    const detail = () => {
      const parts = [a().label, daysText(a().days)].filter(Boolean);
      const n = next();
      if (n !== null) parts.push(a().snoozedUntil && n === a().snoozedUntil ? `snoozed, ${untilText(n, s.now())}` : untilText(n, s.now()));
      return parts.join(" · ");
    };
    return hstack(
      { padding: [10, 16], gap: 12, align: "center", class: "row" },
      vstack(
        { grow: 1, gap: 2, onClick: () => edit(item()) },
        label({ text: () => alarmTime(a().time), class: () => (a().enabled ? "time" : "time-off") }),
        label({ text: detail, class: "note" }),
      ),
      toggle({ checked: () => a().enabled, onChange: (on) => void s.updateAlarm(item().id, { enabled: on, snoozedUntil: null }) }),
      button({ icon: "pencil", onClick: () => edit(item()) }),
      button({ icon: "trash-2", onClick: () => void s.removeAlarm(item().id) }),
    );
  };
  return vstack(
    { grow: 1 },
    vstack(
      { padding: 24, hidden: () => s.alarms().length > 0 },
      label({ text: () => (s.loading() ? "Loading…" : "No alarms yet. Add one with the + button."), class: "empty" }),
    ),
    scroll(
      { grow: 1, hidden: () => s.alarms().length === 0 },
      each(s.alarms, (a) => a.id, row),
    ),
  );
}
