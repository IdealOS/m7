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
  effect,
  group,
  hstack,
  icon,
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
  virtualList,
  vstack,
} from "@idealos/sdk";
import {
  CATEGORIES,
  formatValue,
  isHex,
  normalHex,
  notes,
  parseMeta,
  shaderParams,
  splitUnit,
  usesProgress,
  usesTime,
  type ParamDef,
  type ParamValue,
} from "./effects.ts";
import { SOURCES } from "./library.ts";

/** The window's size to start with. */
const WINDOW = { width: 1320, height: 760 };

/**
 * The preview at scale 1, and the room round the window picture in it. The
 * pictures are drawn at twice this, so the preview grows with the window.
 */
const PREVIEW = { w: 640, h: 440, pad: 60 };

/** The panes beside the preview, and what's above and below it. */
const SIDEBAR_W = 210;
const INSPECTOR_W = 340;
const STAGE_PAD = 16;
const BAR_H = 44;

/** How tall the effect list's rows are. */
const ROW = 28;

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

/** The preview's scale that fits the room the stage has in a window this size. */
function previewScale(size: { width: number; height: number }): number {
  const w = size.width - SIDEBAR_W - INSPECTOR_W - 2 * STAGE_PAD;
  const h = size.height - 2 * STAGE_PAD - 2 * BAR_H;
  return Math.max(0.5, Math.min(w / PREVIEW.w, h / PREVIEW.h));
}

const [winSize, setWinSize] = signal(WINDOW);

const win = await openWindow({ title: "Shader Lab", ...WINDOW, style }, () => {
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

  // A list for each category, under its name: the selection is the effect
  // running, in whichever list has it.
  const categoryList = (category: string) => {
    const effects = LIBRARY.filter((e) => e.meta.category === category);
    return [
      label({ text: category.toUpperCase(), class: "category" }),
      virtualList(
        {
          count: effects.length,
          rowHeight: ROW,
          h: effects.length * ROW,
          selectable: "single",
          selected: () => {
            const i = effects.findIndex((e) => e.id === selected());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const e = effects[rows[0]];
            if (e) setSelected(e.id);
          },
        },
        (i) => hstack({ padding: [0, 8], align: "center", h: ROW }, label({ text: effects[i].meta.name, truncate: true, grow: 1 })),
      ),
    ];
  };

  const effectList = scroll(
    { w: SIDEBAR_W, class: "sidebar" },
    vstack({ padding: [6, 8, 12, 8], gap: 2 }, ...CATEGORIES.filter((c) => LIBRARY.some((e) => e.meta.category === c)).flatMap(categoryList)),
  );

  // The preview, as big as the room beside the panes lets it be.
  const scale = memo(() => previewScale(winSize()));
  const pw = () => Math.round(PREVIEW.w * scale());
  const ph = () => Math.round(PREVIEW.h * scale());
  const pad = () => Math.round(PREVIEW.pad * scale());

  const preview = group(
    { w: pw, h: ph, clip: true, class: "preview" },
    image({ blob: () => asset(WALLPAPERS[wallpaper()]), x: 0, y: 0, w: pw, h: ph }),
    image({
      blob: () => asset(WINDOWS[windowPic()]),
      x: pad,
      y: pad,
      w: () => pw() - 2 * pad(),
      h: () => ph() - 2 * pad(),
      hidden: () => !original(),
    }),
    shader({
      x: 0,
      y: 0,
      w: pw,
      h: ph,
      effect: selected,
      blob: () => asset(WINDOWS[windowPic()]),
      backdrop: () => asset(WALLPAPERS[wallpaper()]),
      params: () => shaderParams(meta().params, mine()),
      progress,
      padding: pad,
      animate: () => usesTime(running()) && !paused(),
      hidden: original,
    }),
  );

  const stage = vstack(
    { grow: 1, padding: STAGE_PAD, gap: 0, class: "stage" },
    hstack(
      { gap: 8, align: "center", h: BAR_H, w: pw },
      label({ text: "Window", class: "muted" }),
      select({ options: Object.keys(WINDOWS), value: windowPic, onChange: setWindowPic }),
      label({ text: "Wallpaper", class: "muted" }),
      select({ options: Object.keys(WALLPAPERS), value: wallpaper, onChange: setWallpaper }),
      label({ text: "", grow: 1 }),
      toggle({ label: "Pause", checked: paused, onChange: setPaused, hidden: () => !usesTime(running()) }),
      toggle({ label: "Original", checked: original, onChange: setOriginal }),
    ),
    preview,
    // Only a transition plays open and closed.
    hstack(
      { gap: 8, align: "center", h: BAR_H, w: pw, hidden: () => !usesProgress(running()) },
      button({ label: "Open", icon: "play", onClick: () => play(1) }),
      button({ label: "Close", icon: "rewind", onClick: () => play(0) }),
      slider({ grow: 1, min: 0, max: 1, step: 0.01, value: progress, onChange: setProgress }),
      label({ text: () => `${Math.round(progress() * 100)}%`, w: 44, align: "right" }),
    ),
  );

  // A param's name with its unit, if it has one, in grey.
  const paramName = (def: ParamDef) => {
    const { name, unit } = splitUnit(def.label);
    return label({ runs: unit ? [{ text: name }, { text: `  ${unit}`, color: "$muted" }] : [{ text: name }], grow: 1, truncate: true });
  };

  const paramRow = (p: () => ParamDef) => {
    const def = p();
    const value = () => mine()[def.key] ?? def.def;
    if (def.type === "bool") {
      return toggle({ label: def.label, checked: () => Boolean(value()), onChange: (on) => setValue(def.key, on) });
    }
    if (def.type === "color") {
      return hstack(
        { gap: 8, align: "center" },
        paramName(def),
        rect({ w: 24, h: 24, radius: 5, color: () => normalHex(String(value())), class: "swatch" }),
        textField({
          w: 92,
          value: () => String(value()),
          onChange: (text) => isHex(text.trim()) && setValue(def.key, normalHex(text.trim())),
        }),
      );
    }
    return vstack(
      { gap: 2 },
      hstack({ gap: 8, align: "center" }, paramName(def), label({ text: () => formatValue(Number(value()), def.step), align: "right", class: "value" })),
      slider({
        w: "fill",
        min: def.min,
        max: def.max,
        step: def.step,
        value: () => Number(value()),
        onChange: (v) => setValue(def.key, v),
      }),
    );
  };

  // What the effect is and costs, then its parameters.
  const inspector = scroll(
    { w: INSPECTOR_W, class: "inspector" },
    vstack(
      { padding: 16, gap: 10 },
      label({ text: () => meta().name, size: 18, weight: "bold" }),
      label({ text: () => meta().description || "No description.", class: "muted" }),
      each(
        () => notes(running()),
        (n) => n.text,
        (n) =>
          hstack(
            { gap: 6, padding: [4, 8], align: "start", class: n().kind === "cost" ? "note cost" : "note" },
            icon({ name: n().kind === "cost" ? "triangle-alert" : "info", size: 14 }),
            label({ text: () => n().text, grow: 1, class: "note-text" }),
          ),
        { gap: 6 },
      ),
      rect({ h: 1, w: "fill", class: "divider" }),
      hstack(
        { gap: 8, align: "center" },
        label({ text: "Parameters", weight: "bold", grow: 1 }),
        button({ label: "Reset", icon: "rotate-ccw", onClick: reset, hidden: () => meta().params.length === 0 }),
      ),
      each(
        () => meta().params,
        (p) => `${selected()}:${p.key}:${p.type}`,
        paramRow,
        { gap: 12 },
      ),
      label({ text: () => (meta().params.length ? "" : "This effect has no parameters."), class: "muted", hidden: () => meta().params.length > 0 }),
    ),
  );

  return hstack({ grow: 1, h: "fill", align: "stretch" }, effectList, stage, inspector);
});

effect(() => setWinSize(win.size()));
