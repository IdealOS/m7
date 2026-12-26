// Widgets that change something: the music playing and its volume, how long
// the display stays awake, and the light or dark theme. The music ones follow
// audiod's status stream, which sends a part only when something changes.

import {
  button,
  hstack,
  icon,
  image,
  label,
  memo,
  onCleanup,
  request,
  select,
  signal,
  slider,
  stored,
  stream,
  vstack,
  type AudioStatus,
  type IconName,
  type WidgetKind,
} from "@idealos/sdk";
import { nowPlaying, SLEEP_CHOICES, sleepMinutes, sleepText, volumeIcon, DEFAULT_SLEEP_MINUTES } from "./model.ts";

/** audiod's status, following it. Make it in a build function. */
function audioStatus(): () => AudioStatus | null {
  const [status, setStatus] = signal<AudioStatus | null>(null);
  const stop = stream<AudioStatus>("audio", "watch", null, setStatus, () => setStatus(null));
  onCleanup(stop);
  return status;
}

const audio = (method: string, params?: unknown) => void request("audio", method, params ?? null).catch(() => {});

// --- Now playing ---------------------------------------------------------------

export const nowPlayingWidget: WidgetKind = {
  name: "Now Playing",
  width: 300,
  height: 96,
  build() {
    const status = audioStatus();
    const track = memo(() => nowPlaying(status()));
    return hstack(
      { padding: 12, gap: 12, align: "center", grow: 1 },
      vstack(
        { w: 72, h: 72, class: "artwork", align: "center", justify: "center" },
        image({ blob: () => track()?.artwork ?? "", w: 72, h: 72, hidden: () => !track()?.artwork }),
        icon({ name: "music", size: 28, color: "$muted", hidden: () => !!track()?.artwork }),
      ),
      vstack(
        { gap: 2, grow: 1 },
        label({ text: () => track()?.title ?? "Nothing playing", weight: "bold", truncate: true }),
        label({ text: () => track()?.artist ?? "", color: "$muted", size: 12, truncate: true }),
        hstack(
          { gap: 4, hidden: () => !track() },
          button({ icon: "skip-back", class: "flat", onClick: () => audio("previous") }),
          button({ icon: () => (track()?.playing ? "pause" : "play"), class: "flat", onClick: () => audio("toggle") }),
          button({ icon: "skip-forward", class: "flat", onClick: () => audio("next") }),
        ),
      ),
    );
  },
};

// --- Volume --------------------------------------------------------------------

export const volume: WidgetKind = {
  name: "Volume",
  width: 240,
  height: 56,
  build() {
    const status = audioStatus();
    // What the hand set last, so the slider doesn't jump back while audiod catches up.
    const [held, setHeld] = signal<number | null>(null);
    const level = () => held() ?? status()?.volume ?? 0;
    let settle = -1;
    onCleanup(() => clearTimeout(settle));
    const set = (percent: number) => {
      setHeld(percent / 100);
      audio("volume", { volume: percent / 100 });
      clearTimeout(settle);
      settle = setTimeout(() => setHeld(null), 1000);
    };
    return hstack(
      { padding: [8, 14], gap: 10, align: "center", grow: 1 },
      button({
        icon: () => volumeIcon(level()) as IconName,
        class: "flat",
        onClick: () => set(level() > 0 ? 0 : 50),
      }),
      // A slider never gets narrower than its width, 160 unless given, which would
      // push the number off the widget's edge: a small one, grown to fit.
      slider({ value: () => Math.round(level() * 100), min: 0, max: 100, w: 60, grow: 1, onChange: set }),
      label({ text: () => `${Math.round(level() * 100)}`, color: "$muted", size: 12, w: 26, align: "right" }),
    );
  },
};

// --- Caffeine ------------------------------------------------------------------

const SLEEP_KEY = "display.sleep_after_minutes";

export const caffeine: WidgetKind = {
  name: "Caffeine",
  width: 220,
  height: 96,
  build(w) {
    const sleep = stored(SLEEP_KEY, sleepMinutes);
    const awake = () => sleep.value() === 0;
    // Staying awake remembers the time it replaced, to go back to.
    const before = () => {
      const b = w.settings().before;
      return typeof b === "number" && b > 0 ? b : DEFAULT_SLEEP_MINUTES;
    };
    const flip = () => {
      if (awake()) return sleep.save(before());
      w.saveSettings({ before: sleep.value() });
      sleep.save(0);
    };
    return vstack(
      { padding: [10, 14], gap: 8, grow: 1, align: "stretch" },
      hstack(
        { gap: 10, align: "center" },
        button({ icon: "coffee", class: () => (awake() ? "caffeine-on" : ""), onClick: flip }),
        vstack(
          { gap: 0, grow: 1 },
          label({ text: () => (awake() ? "Staying awake" : "Display sleeps"), weight: "bold" }),
          label({ text: () => (awake() ? "until you turn it off" : `after ${sleepText(sleep.value())}`), color: "$muted", size: 12 }),
        ),
      ),
      select({
        options: SLEEP_CHOICES.map(([, text]) => text),
        value: () => sleepText(sleep.value()),
        onChange: (text) => {
          const m = SLEEP_CHOICES.find(([, t]) => t === text)?.[0];
          if (m !== undefined) sleep.save(m);
        },
      }),
    );
  },
};

// --- Light and dark ------------------------------------------------------------

const THEME_KEY = "appearance.theme";

export const theme: WidgetKind = {
  name: "Light & Dark",
  width: 200,
  height: 64,
  build() {
    const t = stored(THEME_KEY, (v) => (v === "dark" ? "dark" : "light"));
    const dark = () => t.value() === "dark";
    return hstack(
      { padding: [8, 12], gap: 8, align: "center", grow: 1 },
      button({ icon: "sun", label: "Light", class: () => (dark() ? "" : "theme-chosen"), grow: 1, onClick: () => t.save("light") }),
      button({ icon: "moon", label: "Dark", class: () => (dark() ? "theme-chosen" : ""), grow: 1, onClick: () => t.save("dark") }),
    );
  },
};
