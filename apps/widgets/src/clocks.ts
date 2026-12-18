// The digital and analog clocks. Each redraws once a minute, on the minute,
// unless its right-click menu turns seconds on (then once a second).

import { group, label, path, rect, vstack, type WidgetContext, type WidgetKind } from "@idealos/sdk";
import { digitalTime, handAngles, handPath, longDate, meridiem, tickPath } from "./model.ts";

const flag = (w: WidgetContext, key: string) => () => w.settings()[key] === true;
const toggle = (w: WidgetContext, key: string, on: string, off: string) => ({
  label: flag(w, key)() ? off : on,
  run: () => w.saveSettings({ [key]: !flag(w, key)() }),
});

/** The time each `ms`, a second or a minute as the widget's settings say. */
const clockTick = (w: WidgetContext) => {
  const seconds = flag(w, "seconds");
  const bySecond = w.tick(1000);
  const byMinute = w.tick(60_000);
  // Only the one read is followed, so a minute clock wakes once a minute.
  return () => (seconds() ? bySecond() : byMinute());
};

export const digitalClock: WidgetKind = {
  name: "Digital Clock",
  width: 220,
  height: 104,
  build(w) {
    const now = clockTick(w);
    const h24 = flag(w, "h24");
    const seconds = flag(w, "seconds");
    return vstack(
      { padding: [12, 16], gap: 2, align: "center", justify: "center", grow: 1 },
      label({
        text: () => `${digitalTime(now(), h24(), seconds())}${meridiem(now(), h24()) ? ` ${meridiem(now(), h24())}` : ""}`,
        size: () => (seconds() ? 32 : 40),
        weight: "bold",
        class: "clock-digits",
      }),
      label({ text: () => longDate(now()), color: "$muted", size: 13 }),
    );
  },
  menu: (w) => [toggle(w, "seconds", "Show Seconds", "Hide Seconds"), toggle(w, "h24", "Use 24-Hour Time", "Use 12-Hour Time")],
};

const FACE = 152;

export const analogClock: WidgetKind = {
  name: "Analog Clock",
  width: FACE + 24,
  height: FACE + 24,
  build(w) {
    const now = clockTick(w);
    const seconds = flag(w, "seconds");
    const c = FACE / 2;
    const angles = () => handAngles(now(), seconds());
    const hand = (d: () => string, width: number, color: string) =>
      path({ d, stroke: color, stroke_width: width, stroke_cap: "round", fill: "none", w: FACE, h: FACE });
    return vstack(
      { padding: 12, grow: 1 },
      group(
        { w: FACE, h: FACE },
        rect({ w: FACE, h: FACE, radius: c, class: "clock-face" }),
        path({ d: tickPath(FACE), stroke: "$muted", stroke_width: 2, stroke_cap: "round", fill: "none", w: FACE, h: FACE }),
        hand(() => handPath(c, angles().hour, c * 0.5, 8), 5, "$text"),
        hand(() => handPath(c, angles().minute, c * 0.78, 10), 3, "$text"),
        path({
          d: () => handPath(c, angles().second, c * 0.82, 14),
          stroke: "$accent",
          stroke_width: 1.5,
          stroke_cap: "round",
          fill: "none",
          w: FACE,
          h: FACE,
          hidden: () => !seconds(),
        }),
        rect({ x: c - 4, y: c - 4, w: 8, h: 8, radius: 4, color: "$accent" }),
      ),
    );
  },
  menu: (w) => [toggle(w, "seconds", "Show Second Hand", "Hide Second Hand")],
};
