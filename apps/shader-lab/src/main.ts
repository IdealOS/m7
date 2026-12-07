// Shader Lab: try window shader effects on the compositor itself. Pick one of
// the compositor's built-in effects (Shader Lab's library,
// github.com/joshmarinacci/shader-lab, the web playground they come from) and
// tune its parameters: the compositor runs it on the GPU over a window picture
// on a wallpaper (a `shader` node). Apps only name an effect; editing the
// WGSL itself is for the web lab.
//
// The preview is a picture of a window (with room round it for shadows and
// glows) over a wallpaper, which the glass effects read as what's beneath.
// Effects that follow the pointer (the magnifier, the click ripple) follow it
// over the preview.

import style from "./style.css";
import {
  asset,
  button,
  each,
  group,
  hstack,
  image,
  label,
  memo,
  openWindow,
  rect,
  scroll,
  select,
  shader,
  signal,
  slider,
  textField,
  toggle,
  vstack,
} from "@idealos/sdk";
import { CATEGORIES, formatValue, isHex, normalHex, notes, parseMeta, shaderParams, usesTime, type ParamDef, type ParamValue } from "./effects.ts";
import { SOURCES } from "./library.ts";

/** The preview, and the room round the window picture in it. */
const PREVIEW = { w: 640, h: 440, pad: 60 };

const WINDOWS: Record<string, string> = { Music: "window-music.png", Notes: "window-notes.png" };
const WALLPAPERS: Record<string, string> = {
  Aurora: "wallpaper-aurora.png",
  Sunset: "wallpaper-sunset.png",
  Checker: "wallpaper-checker.png",
};

/** The effects by category, in Shader Lab's order, each by name. */
const LIBRARY = Object.entries(SOURCES)
  .map(([id, source]) => ({ id, meta: parseMeta(source) }))
  .sort((a, b) => CATEGORIES.indexOf(a.meta.category) - CATEGORIES.indexOf(b.meta.category) || a.meta.name.localeCompare(b.meta.name));

const FIRST = LIBRARY.find((e) => e.id === "frosted")?.id ?? LIBRARY[0].id;

await openWindow({ title: "Shader Lab", width: 1320, height: 760, style }, () => {
  const [selected, setSelected] = signal(FIRST);
  const [values, setValues] = signal<Readonly<Record<string, Readonly<Record<string, ParamValue>>>>>({});
  const [windowPic, setWindowPic] = signal("Music");
  const [wallpaper, setWallpaper] = signal("Aurora");
  const [original, setOriginal] = signal(false);
  const [paused, setPaused] = signal(false);
  const [progress, setProgress] = signal(1);

  const running = () => SOURCES[selected()];
  const meta = memo(() => parseMeta(running()));
  const mine = () => values()[selected()] ?? {};
  const setValue = (key: string, v: ParamValue) =>
    setValues((all) => ({ ...all, [selected()]: { ...(all[selected()] ?? {}), [key]: v } }));

  const reset = () => setValues((all) => ({ ...all, [selected()]: {} }));

  // Plays progress() to 1 (open) or 0 (close) over 600 ms, eased out as the
  // compositor's own window animations are.
  let playing: number | undefined;
  const play = (to: number) => {
    if (playing !== undefined) clearInterval(playing);
    const from = progress();
    const start = Date.now();
    const timer = setInterval(() => {
      const t = Math.min(1, (Date.now() - start) / 600);
      setProgress(from + (to - from) * (1 - (1 - t) ** 3));
      if (t >= 1) {
        clearInterval(timer);
        if (playing === timer) playing = undefined;
      }
    }, 16);
    playing = timer;
  };

  const effectList = scroll(
    { w: 230, class: "sidebar" },
    vstack(
      { padding: 10, gap: 2 },
      ...CATEGORIES.filter((c) => LIBRARY.some((e) => e.meta.category === c)).flatMap((category) => [
        label({ text: category, class: "category" }),
        ...LIBRARY.filter((e) => e.meta.category === category).map((e) =>
          button({
            label: e.meta.name,
            w: "fill",
            class: () => (selected() === e.id ? "current" : "effect"),
            onClick: () => setSelected(e.id),
          }),
        ),
      ]),
    ),
  );

  const preview = group(
    { w: PREVIEW.w, h: PREVIEW.h, clip: true, class: "preview" },
    image({ blob: () => asset(WALLPAPERS[wallpaper()]), x: 0, y: 0, w: PREVIEW.w, h: PREVIEW.h }),
    image({
      blob: () => asset(WINDOWS[windowPic()]),
      x: PREVIEW.pad,
      y: PREVIEW.pad,
      w: PREVIEW.w - 2 * PREVIEW.pad,
      h: PREVIEW.h - 2 * PREVIEW.pad,
      hidden: () => !original(),
    }),
    shader({
      x: 0,
      y: 0,
      w: PREVIEW.w,
      h: PREVIEW.h,
      effect: selected,
      blob: () => asset(WINDOWS[windowPic()]),
      backdrop: () => asset(WALLPAPERS[wallpaper()]),
      params: () => shaderParams(meta().params, mine()),
      progress,
      padding: PREVIEW.pad,
      animate: () => usesTime(running()) && !paused(),
      hidden: original,
    }),
  );

  const stage = vstack(
    { grow: 1, padding: 16, gap: 12 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      label({ text: "Window", class: "muted" }),
      select({ options: Object.keys(WINDOWS), value: windowPic, onChange: setWindowPic }),
      label({ text: "Wallpaper", class: "muted" }),
      select({ options: Object.keys(WALLPAPERS), value: wallpaper, onChange: setWallpaper }),
      toggle({ label: "Original", checked: original, onChange: setOriginal }),
      toggle({ label: "Pause", checked: paused, onChange: setPaused }),
    ),
    preview,
    hstack(
      { gap: 8, align: "center" },
      label({ text: "progress()", class: "muted" }),
      slider({ w: 220, min: 0, max: 1, step: 0.01, value: progress, onChange: setProgress }),
      label({ text: () => progress().toFixed(2), w: 40 }),
      button({ label: "Open", icon: "play", onClick: () => play(1) }),
      button({ label: "Close", icon: "rewind", onClick: () => play(0) }),
    ),
    label({ text: () => meta().name, size: 18, weight: "bold" }),
    label({ text: () => meta().description || "No description.", class: "muted" }),
    label({ text: () => (meta().tier ? `Shader Lab tier: ${meta().tier}` : ""), class: "muted" }),
    each(
      () => notes(running()),
      (n) => n,
      (n) => label({ text: () => `• ${n()}`, class: "note" }),
      { gap: 2 },
    ),
  );

  const paramRow = (p: () => ParamDef) => {
    const def = p();
    const value = () => mine()[def.key] ?? def.def;
    const name = label({ text: def.label, w: 120, truncate: true });
    if (def.type === "bool") {
      return toggle({ label: def.label, checked: () => Boolean(value()), onChange: (on) => setValue(def.key, on) });
    }
    if (def.type === "color") {
      return hstack(
        { gap: 8, align: "center" },
        name,
        rect({ w: 22, h: 22, radius: 4, color: () => normalHex(String(value())), class: "swatch" }),
        textField({
          w: 96,
          value: () => String(value()),
          onChange: (text) => isHex(text.trim()) && setValue(def.key, normalHex(text.trim())),
        }),
      );
    }
    return hstack(
      { gap: 8, align: "center" },
      name,
      slider({
        grow: 1,
        min: def.min,
        max: def.max,
        step: def.step,
        value: () => Number(value()),
        onChange: (v) => setValue(def.key, v),
      }),
      label({ text: () => formatValue(Number(value()), def.step), w: 48, align: "right" }),
    );
  };

  const inspector = vstack(
    { w: 380, padding: 16, gap: 10, class: "inspector" },
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Parameters", weight: "bold", grow: 1 }),
      button({ label: "Reset", icon: "rotate-ccw", onClick: reset }),
    ),
    each(
      () => meta().params,
      (p) => `${selected()}:${p.key}:${p.type}`,
      paramRow,
      { gap: 8 },
    ),
    label({ text: () => (meta().params.length ? "" : "This effect has no parameters."), class: "muted" }),
  );

  return hstack({ grow: 1, h: "fill", align: "stretch" }, effectList, stage, inspector);
});
