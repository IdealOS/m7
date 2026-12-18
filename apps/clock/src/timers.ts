// The Timers tab: start one from a preset or a typed length, and each running,
// paused or finished timer with what's left.

import { button, each, hstack, label, progress, scroll, signal, textField, vstack, type UiNode } from "@idealos/sdk";
import { parseDuration, type Timer, timeLeft, timerText } from "./clock.ts";
import type { Store } from "./store.ts";

const PRESETS = [1, 3, 5, 10, 15, 30];

export function timersView(s: Store): UiNode {
  const [length, setLength] = signal("");
  const [shownLength, setShownLength] = signal("");
  const [name, setName] = signal("");
  const [shownName, setShownName] = signal("");
  const typed = () => parseDuration(length());
  const start = () => {
    const ms = typed();
    if (ms === null) {
      s.setStatus("Type a length such as 5 (minutes), 1:30 or 45s.");
      return;
    }
    void s.addTimer(ms, name().trim());
    setLength("");
    setShownLength("");
    setName("");
    setShownName("");
  };
  const row = (item: () => { id: string; data: Timer }) => {
    const t = () => item().data;
    const left = () => timeLeft(t(), s.now());
    const running = () => t().endsAt !== null;
    const state = () => (running() ? "" : t().left < t().duration ? "Paused" : "Ready");
    return vstack(
      { padding: [10, 16], gap: 6, class: "row" },
      hstack(
        { gap: 12, align: "center" },
        vstack(
          { grow: 1, gap: 2 },
          label({ text: () => timerText(left()), class: "time" }),
          label({ text: () => [t().label || `${timerText(t().duration)} timer`, state()].filter(Boolean).join(" · "), class: "note" }),
        ),
        button({
          icon: () => (running() ? "pause" : "play"),
          class: () => (running() ? "" : "primary"),
          onClick: () => void (running() ? s.pauseTimer(item().id, t()) : s.startTimer(item().id, t())),
        }),
        button({ icon: "rotate-ccw", onClick: () => void s.resetTimer(item().id, t()) }),
        button({ icon: "trash-2", onClick: () => void s.removeTimer(item().id) }),
      ),
      progress({ value: () => 1 - left() / t().duration }),
    );
  };
  return vstack(
    { grow: 1 },
    vstack(
      { padding: 16, gap: 10, class: "row" },
      hstack({ gap: 6, wrap: true }, ...PRESETS.map((m) => button({ label: `${m} min`, onClick: () => void s.addTimer(m * 60_000, "") }))),
      hstack(
        { gap: 8, align: "center" },
        textField({ value: shownLength, placeholder: "5, 1:30, 45s", onChange: setLength, onSubmit: start, w: 120 }),
        textField({ value: shownName, placeholder: "Label", onChange: setName, onSubmit: start, grow: 1 }),
        button({ label: "Start", class: "primary", onClick: start }),
      ),
    ),
    vstack(
      { padding: 24, hidden: () => s.timers().length > 0 },
      label({ text: "No timers. Pick a length above to start one.", class: "empty" }),
    ),
    scroll(
      { grow: 1, hidden: () => s.timers().length === 0 },
      each(s.timers, (t) => t.id, row),
    ),
  );
}
