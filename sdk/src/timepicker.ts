// The time picker: a dialog for choosing a time of day. The hour, minute (in
// steps) and, where the app's language uses them, AM or PM are menus; a time
// between the steps can be typed instead ("9:37", "4pm"). One per window is
// enough: make it, put its `node` last in the view (a dialog is drawn over
// what comes before it), and `open` it with the time and what to do with the
// one chosen.
//
//   const picker = timePicker({ title: "Starts", step: 15 });
//   button({ icon: "clock", label: "Choose", onClick: () => picker.open(value(), setValue) });
//   ...
//   vstack({}, ..., picker.node);
//
// Times are ISO 8601 text (time.ts): `09:30`, or "" for none. Done (or Enter
// in the typed time) chooses it and closes; Clear (with `clearable`) chooses
// ""; Cancel and Escape leave it as it was.

import { signal } from "./signals.ts";
import {
  addMinutes,
  clockText,
  formatIsoTime,
  hourChoices,
  hourLabel,
  minuteSteps,
  parseIsoTime,
  parseTypedTime,
  uses12Hour,
  type ClockTime,
} from "./time.ts";
import { button, dialog, hstack, label, select, textField, vstack, type UiNode } from "./ui.ts";

export interface TimePickerOptions {
  /** The dialog's title (default "Choose a time"). */
  title?: string;
  /** The minutes the menu offers, in this step (default 5): 15 offers 00, 15, 30, 45. */
  step?: number;
  /** Offer Clear, which chooses no time (""). */
  clearable?: boolean;
  /** Use AM and PM (default: as the app's language does). */
  twelveHour?: boolean;
  /** What now is, for a picker opened with no time (default: the clock, to the next step). */
  now?: () => ClockTime;
}

export interface TimePicker {
  /** The dialog: put it last in the view. */
  node: UiNode;
  /** Show it at `time` (or now, for "" or a time it can't read), calling
   * `onPick` with the time chosen. */
  open(time: string, onPick: (time: string) => void): void;
  /** Close it, choosing nothing. */
  close(): void;
}

const AM = "AM";
const PM = "PM";

export function timePicker(options: TimePickerOptions = {}): TimePicker {
  const twelve = options.twelveHour ?? uses12Hour();
  const steps = minuteSteps(options.step ?? 5);
  const now =
    options.now ??
    (() => {
      // The next step from now: 9:07 is 9:15 with a step of 15.
      const d = new Date();
      const step = steps[1] ?? 60;
      return addMinutes({ hour: d.getHours(), minute: 0 }, Math.ceil(d.getMinutes() / step) * step);
    });
  const [open, setOpen] = signal(false);
  const [time, setTime] = signal<ClockTime>({ hour: 9, minute: 0 });
  const [typed, setTyped] = signal("");
  const [problem, setProblem] = signal("");
  let onPick: (time: string) => void = () => {};

  const show = (t: ClockTime) => {
    setTime(t);
    setTyped(clockText(t));
    setProblem("");
  };
  const change = (f: (t: ClockTime) => ClockTime) => show(f(time()));
  const pick = (value: string) => {
    setOpen(false);
    onPick(value);
  };
  const done = () => {
    // What's typed wins, so a time between the steps can be had.
    const t = parseTypedTime(typed());
    if (!t) return setProblem("Type a time such as 9:30 or 4pm.");
    pick(formatIsoTime(t));
  };

  const hours = hourChoices(twelve);
  const hourLabels = hours.map((h) => hourLabel(h, twelve));
  const minuteLabels = steps.map((m) => String(m).padStart(2, "0"));
  /** The minute menu shows a typed minute between steps too. */
  const minuteOptions = () => {
    const m = String(time().minute).padStart(2, "0");
    return minuteLabels.includes(m) ? minuteLabels : [...minuteLabels, m].sort();
  };
  const isPm = () => time().hour >= 12;

  const node = dialog(
    { hidden: () => !open(), onCancel: () => setOpen(false), gap: 12, padding: 16, w: 340 },
    label({ text: options.title ?? "Choose a time", size: 16, weight: "bold" }),
    hstack(
      { gap: 6, align: "center" },
      select({
        options: hourLabels,
        value: () => hourLabel(time().hour, twelve),
        onChange: (v) => {
          const i = hourLabels.indexOf(v);
          if (i < 0) return;
          const h = hours[i]!;
          change((t) => ({ ...t, hour: twelve ? (h % 12) + (t.hour >= 12 ? 12 : 0) : h }));
        },
        grow: 1,
        w: 0,
        min_w: 0,
      }),
      label({ text: ":", weight: "bold" }),
      select({
        options: minuteOptions,
        value: () => String(time().minute).padStart(2, "0"),
        onChange: (v) => change((t) => ({ ...t, minute: Number(v) })),
        grow: 1,
        w: 0,
        min_w: 0,
      }),
      select({
        options: [AM, PM],
        value: () => (isPm() ? PM : AM),
        onChange: (v) => change((t) => ({ ...t, hour: (t.hour % 12) + (v === PM ? 12 : 0) })),
        hidden: !twelve,
        grow: 1,
        w: 0,
        min_w: 0,
      }),
    ),
    vstack(
      { gap: 4 },
      label({ text: "Or type it", size: 12, color: "$muted" }),
      textField({
        value: typed,
        placeholder: twelve ? "9:30 AM" : "09:30",
        onChange: (s) => {
          setTyped(s);
          setProblem("");
          const t = parseTypedTime(s);
          if (t) setTime(t);
        },
        onSubmit: done,
      }),
      label({ text: problem, size: 12, color: "$danger", hidden: () => problem() === "" }),
    ),
    hstack(
      { gap: 8, align: "center" },
      button({ label: "Now", onClick: () => show(now()) }),
      vstack({ grow: 1 }),
      button({ label: "Clear", hidden: !options.clearable, onClick: () => pick("") }),
      button({ label: "Cancel", onClick: () => setOpen(false) }),
      button({ label: "Done", class: "primary", onClick: done }),
    ),
  );

  return {
    node,
    open(value, f) {
      onPick = f;
      show(parseIsoTime(value) ?? now());
      setOpen(true);
    },
    close: () => setOpen(false),
  };
}
