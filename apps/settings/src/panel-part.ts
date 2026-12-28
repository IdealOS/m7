// Settings > Display: the screen's brightness and gamma, where its hardware has them.

import { button, effect, hstack, label, onCleanup, type ScreenInfo, signal, slider, type UiNode, untrack, vstack } from "@idealos/sdk";
import { BRIGHTNESS_KEY, brightnessOf, DIMMEST, GAMMA_KEY, gammaOf, GAMMAS } from "./display.ts";

/** A slider saves this often while it moves, so the screen follows it. */
const SAVE_EVERY_MS = 50;

/** `value` is a setting's, followed live; `save` writes one, and `error` shows why it couldn't. */
export function panelPart(
  screen: () => ScreenInfo | null,
  value: (key: string) => unknown,
  save: (key: string, value: unknown) => Promise<void>,
  error: (key: string) => UiNode,
): UiNode {
  const brightness = following(
    () => brightnessOf(value(BRIGHTNESS_KEY), screen()?.brightness),
    (v) => save(BRIGHTNESS_KEY, v),
  );
  const gamma = following(() => gammaOf(value(GAMMA_KEY)), (v) => save(GAMMA_KEY, v));
  const small = (text: string | (() => string)) => label({ text, color: "$muted", size: 13 });
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 10, align: "center", padding: [8, 0, 0, 0], hidden: () => screen()?.brightness == null },
      label({ text: "Brightness", w: 90 }),
      slider({ min: DIMMEST, max: 100, step: 1, w: 220, value: brightness.now, onChange: brightness.set }),
      small(() => `${brightness.now()}%`),
    ),
    error(BRIGHTNESS_KEY),
    vstack(
      { gap: 10, hidden: () => !screen()?.gamma },
      hstack(
        { gap: 10, align: "center" },
        label({ text: "Gamma", w: 90 }),
        small("Lighter"),
        slider({ ...GAMMAS, w: 220, value: gamma.now, onChange: (v) => gamma.set(Math.round(v * 100) / 100) }),
        small("Darker"),
        small(() => gamma.now().toFixed(2)),
        button({ label: "Reset", hidden: () => gamma.now() === 1, onClick: () => gamma.set(1) }),
      ),
      small("Darkens or lightens everything between black and white, which stay as they are."),
    ),
    error(GAMMA_KEY),
  );
}

/** A value that shows what's being chosen at once, and otherwise follows what's saved. */
function following(saved: () => number, save: (v: number) => Promise<void>) {
  const [now, setNow] = signal(untrack(saved));
  let pending: ReturnType<typeof setTimeout> | null = null;
  effect(() => {
    const v = saved();
    if (pending === null) setNow(v);
  });
  onCleanup(() => {
    if (pending !== null) clearTimeout(pending);
  });
  const set = (v: number) => {
    setNow(v);
    pending ??= setTimeout(() => {
      pending = null;
      void save(untrack(now));
    }, SAVE_EVERY_MS);
  };
  return { now, set };
}
