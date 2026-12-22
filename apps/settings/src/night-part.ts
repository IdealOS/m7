// Settings > Display: Night Shift's schedule and how warm it is.

import { effect, hstack, label, onCleanup, select, signal, slider, type UiNode, untrack, vstack } from "@idealos/sdk";
import {
  COOLEST,
  type Night,
  NIGHT_KEY,
  nightOf,
  scheduleFrom,
  scheduleLabel,
  SCHEDULES,
  timeFrom,
  timeLabel,
  timeOptions,
  WARMEST,
} from "./night.ts";

/** The slider saves once it has rested this long: each save fades the whole screen. */
const SAVE_AFTER_MS = 200;

/** `value` is the setting's, followed live; `save` writes it, and `error` shows why it couldn't. */
export function nightShift(
  value: () => unknown,
  save: (key: string, value: unknown) => Promise<void>,
  error: UiNode,
): UiNode {
  const [night, setNight] = signal<Night>(nightOf(undefined));
  let pending: ReturnType<typeof setTimeout> | null = null;
  effect(() => {
    const saved = nightOf(value());
    untrack(() => {
      if (pending === null) setNight(saved);
    });
  });
  onCleanup(() => {
    if (pending !== null) clearTimeout(pending);
  });
  const change = (part: Partial<Night>, after = 0) => {
    setNight({ ...untrack(night), ...part });
    if (pending !== null) clearTimeout(pending);
    pending = setTimeout(() => {
      pending = null;
      void save(NIGHT_KEY, untrack(night));
    }, after);
  };
  const off = () => night().schedule === "off";
  const time = (which: "from" | "to") =>
    select({
      options: () => timeOptions(night()[which]),
      value: () => timeLabel(night()[which]),
      onChange: (l) => {
        const t = timeFrom(l);
        if (t !== undefined) change({ [which]: t });
      },
    });
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0] },
      label({ text: "Night Shift", w: 90 }),
      select({
        options: SCHEDULES.map(([, l]) => l),
        value: () => scheduleLabel(night().schedule),
        onChange: (l) => {
          const schedule = scheduleFrom(l);
          if (schedule) change({ schedule });
        },
      }),
    ),
    hstack(
      { gap: 10, align: "center", hidden: () => night().schedule !== "times" },
      label({ text: "From", w: 90 }),
      time("from"),
      label({ text: "to" }),
      time("to"),
    ),
    hstack(
      { gap: 10, align: "center", hidden: off },
      label({ text: "Warmth", w: 90 }),
      label({ text: "Less", color: "$muted", size: 13 }),
      slider({
        min: 0,
        max: COOLEST - WARMEST,
        step: 100,
        w: 220,
        value: () => COOLEST - night().kelvin,
        onChange: (v) => change({ kelvin: COOLEST - v }, SAVE_AFTER_MS),
      }),
      label({ text: "More", color: "$muted", size: 13 }),
      label({ text: () => `${Math.round(night().kelvin)} K`, color: "$muted", size: 13 }),
    ),
    error,
    label({
      text: "Makes the screen's colours warmer in the evening. Sunset is worked out for the place in Location, or for the time zone's city without one.",
      color: "$muted",
      size: 13,
    }),
  );
}
