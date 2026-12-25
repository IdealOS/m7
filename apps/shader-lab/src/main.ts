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
//
// The preview shows the effect, the window without it, or both split by a
// divider (the slider under the preview moves it); Space (the `shader-lab.flip`
// action, keymap.json) flips between the effect and the original.

import style from "./style.css";
import {
  type AppAction,
  asset,
  button,
  each,
  effect,
  findAction,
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
  textControl,
  textField,
  toggle,
  virtualList,
  vstack,
} from "@idealos/sdk";
import {
  CATEGORIES,
  formatValue,
  isEdited,
  isHeavy,
  isHex,
  matches,
  normalHex,
  notes,
  parseMeta,
  shaderParams,
  splitUnit,
  typedNumber,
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

/** The panes beside the preview, and the rows above and below it. */
const SIDEBAR_W = 210;
const INSPECTOR_W = 340;
const STAGE_PAD = 16;
const BAR_H = 44;
const BARS = 3;

/** How tall the effect list's rows are. */
const ROW = 28;

const WINDOWS: Record<string, string> = { Music: "window-music.png", Notes: "window-notes.png" };
const WALLPAPERS: Record<string, string> = {
  Aurora: "wallpaper-aurora.png",
  Sunset: "wallpaper-sunset.png",
  Checker: "wallpaper-checker.png",
};

/** What the preview shows: the effect, the window without it, or both side by side. */
type View = "Effect" | "Split" | "Original";
const VIEWS: View[] = ["Effect", "Split", "Original"];

/** The effects by category, in Shader Lab's order, each by name. */
const LIBRARY = Object.entries(SOURCES)
  .map(([id, source]) => ({ id, meta: parseMeta(source), heavy: isHeavy(source) }))
  .sort((a, b) => CATEGORIES.indexOf(a.meta.category) - CATEGORIES.indexOf(b.meta.category) || a.meta.name.localeCompare(b.meta.name));

const FIRST = LIBRARY.find((e) => e.id === "frosted")?.id ?? LIBRARY[0].id;

/** The preview's scale that fits the room the stage has in a window this size. */
function previewScale(size: { width: number; height: number }): number {
  const w = size.width - SIDEBAR_W - INSPECTOR_W - 2 * STAGE_PAD;
  const h = size.height - 2 * STAGE_PAD - BARS * BAR_H;
  return Math.max(0.5, Math.min(w / PREVIEW.w, h / PREVIEW.h));
}

const [winSize, setWinSize] = signal(WINDOW);

/** What Shader Lab does, by name: set once the window is built. */
let actions: () => AppAction[] = () => [];

const win = await openWindow({ title: "Shader Lab", ...WINDOW, style, menu: [{ action: "find" }, { action: "shader-lab.flip" }], actions: () => actions() }, () => {
  const [selected, setSelected] = signal(FIRST);
  const [values, setValues] = signal<Readonly<Record<string, Readonly<Record<string, ParamValue>>>>>({});
  const [windowPic, setWindowPic] = signal("Music");
  const [wallpaper, setWallpaper] = signal("Aurora");
  const [view, setView] = signal<View>("Effect");
  const [divider, setDivider] = signal(0.5);
  const [paused, setPaused] = signal(false);
  const [progress, setProgress] = signal(1);
  const [query, setQuery] = signal("");
  const filterField = textControl();

  const running = () => SOURCES[selected()];
  const meta = memo(() => parseMeta(running()));
  const mine = () => values()[selected()] ?? {};
  const setValue = (key: string, v: ParamValue) =>
    setValues((all) => ({ ...all, [selected()]: { ...(all[selected()] ?? {}), [key]: v } }));
  const resetOne = (key: string) =>
    setValues((all) => {
      const { [key]: _, ...rest } = all[selected()] ?? {};
      return { ...all, [selected()]: rest };
    });
  const reset = () => setValues((all) => ({ ...all, [selected()]: {} }));
  const edited = (id: string, params: ParamDef[]) => isEdited(params, values()[id] ?? {});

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

  // Space flips between the effect and the original, back to the view it came from.
  let before: View = "Effect";
  const flip = () => {
    if (view() === "Original") setView(before);
    else {
      before = view();
      setView("Original");
    }
  };
  actions = () => [
    findAction(filterField, "Find Effect"),
    { id: "shader-lab.flip", label: "Flip Effect and Original", run: flip },
  ];

  // A list for each category, under its name, of the effects the filter lets
  // through: the selection is the effect running, in whichever list has it.
  const categoryList = (category: string) => {
    const all = LIBRARY.filter((e) => e.meta.category === category);
    const shown = memo(() => all.filter((e) => matches(e.meta, query())));
    return [
      label({ text: category.toUpperCase(), class: "category", hidden: () => shown().length === 0 }),
      virtualList(
        {
          count: () => shown().length,
          rowHeight: ROW,
          h: () => shown().length * ROW,
          hidden: () => shown().length === 0,
          selectable: "single",
          selected: () => {
            const i = shown().findIndex((e) => e.id === selected());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const e = shown()[rows[0]];
            if (e) setSelected(e.id);
          },
        },
        (i) => {
          const e = () => shown()[i];
          return hstack(
            { padding: [0, 8], gap: 6, align: "center", h: ROW },
            label({ text: () => e()?.meta.name ?? "", truncate: true, grow: 1 }),
            icon({ name: "circle", size: 8, color: "$accent", hidden: () => !e() || !edited(e()!.id, e()!.meta.params) }),
            hstack({ padding: [1, 6], class: "badge", hidden: () => !e()?.heavy }, label({ text: "heavy", class: "badge-text" })),
          );
        },
      ),
    ];
  };

  const effectList = vstack(
    { w: SIDEBAR_W, class: "sidebar" },
    hstack({ padding: [10, 8, 4, 8] }, textField({ search: true, w: "fill", placeholder: "Filter effects", control: filterField, value: query, onChange: setQuery })),
    scroll(
      { grow: 1 },
      vstack(
        { padding: [2, 8, 12, 8], gap: 2 },
        ...CATEGORIES.filter((c) => LIBRARY.some((e) => e.meta.category === c)).flatMap(categoryList),
        label({
          text: () => `No effect matches "${query().trim()}".`,
          class: "muted",
          hidden: () => LIBRARY.some((e) => matches(e.meta, query())),
        }),
      ),
    ),
  );

  // The preview, as big as the room beside the panes lets it be.
  const scale = memo(() => previewScale(winSize()));
  const pw = () => Math.round(PREVIEW.w * scale());
  const ph = () => Math.round(PREVIEW.h * scale());
  const pad = () => Math.round(PREVIEW.pad * scale());
  const splitX = () => Math.round(pw() * divider());

  // The window without the effect, over its wallpaper.
  const plain = (w: () => number) =>
    group(
      { x: 0, y: 0, w, h: ph, clip: true },
      image({ blob: () => asset(WALLPAPERS[wallpaper()]), x: 0, y: 0, w: pw, h: ph }),
      image({ blob: () => asset(WINDOWS[windowPic()]), x: pad, y: pad, w: () => pw() - 2 * pad(), h: () => ph() - 2 * pad() }),
    );

  // A label over the picture, outlined so it reads on any wallpaper.
  const tag = (text: () => string, x: () => number) =>
    label({ x, y: 8, w: 240, h: 20, text, size: 12, weight: "bold", color: "#ffffff", outlines: [{ width: 3, color: "#0f172acc" }] });

  const preview = group(
    { w: pw, h: ph, clip: true, class: "preview" },
    image({ blob: () => asset(WALLPAPERS[wallpaper()]), x: 0, y: 0, w: pw, h: ph }),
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
      animate: () => usesTime(running()) && !paused() && view() !== "Original",
      hidden: () => view() === "Original",
    }),
    group({ x: 0, y: 0, w: pw, h: ph, hidden: () => view() !== "Original" }, plain(pw)),
    // Split: the original left of the divider, the effect right of it.
    group(
      { x: 0, y: 0, w: pw, h: ph, hidden: () => view() !== "Split" },
      plain(splitX),
      // An image, not a rect, so it lies over the shader.
      image({ blob: () => asset("white.png"), x: () => splitX() - 1, y: 0, w: 2, h: ph }),
      tag(() => "Original", () => 10),
      tag(() => meta().name, () => splitX() + 10),
    ),
  );

  const viewSwitch = hstack(
    { gap: 0, class: "segments" },
    ...VIEWS.map((v) => button({ label: v, class: () => (view() === v ? "segment-on" : "segment"), onClick: () => setView(v) })),
  );

  const stage = vstack(
    { grow: 1, padding: STAGE_PAD, gap: 0, class: "stage", focusable: true },
    hstack(
      { gap: 8, align: "center", h: BAR_H, w: pw },
      label({ text: "Window", class: "muted" }),
      select({ options: Object.keys(WINDOWS), value: windowPic, onChange: setWindowPic }),
      label({ text: "Wallpaper", class: "muted" }),
      select({ options: Object.keys(WALLPAPERS), value: wallpaper, onChange: setWallpaper }),
      label({ text: "", grow: 1 }),
      toggle({ label: "Pause", checked: paused, onChange: setPaused, hidden: () => !usesTime(running()) }),
      viewSwitch,
    ),
    preview,
    // Under the preview, so its knob sits at the divider.
    slider({ w: pw, min: 0.02, max: 0.98, step: 0.01, value: divider, onChange: setDivider, hidden: () => view() !== "Split" }),
    // Only a transition plays open and closed.
    hstack(
      { gap: 8, align: "center", h: BAR_H, w: pw, hidden: () => !usesProgress(running()) },
      button({ label: "Open", icon: "play", onClick: () => play(1) }),
      button({ label: "Close", icon: "rewind", onClick: () => play(0) }),
      slider({ grow: 1, min: 0, max: 1, step: 0.01, value: progress, onChange: setProgress }),
      label({ text: () => `${Math.round(progress() * 100)}%`, w: 44, align: "right" }),
    ),
    label({ text: "Space flips between the effect and the original.", class: "hint", h: 24 }),
  );

  // A param's name with its unit, if it has one, in grey.
  const paramName = (def: ParamDef) => {
    const { name, unit } = splitUnit(def.label);
    return label({ runs: unit ? [{ text: name }, { text: `  ${unit}`, color: "$muted" }] : [{ text: name }], grow: 1, truncate: true });
  };

  // Puts one param back to its default, shown only once it's been changed.
  const resetButton = (def: ParamDef) =>
    button({ icon: "rotate-ccw", class: "mini", onClick: () => resetOne(def.key), hidden: () => !isEdited([def], mine()) });

  const paramRow = (p: () => ParamDef) => {
    const def = p();
    const value = () => mine()[def.key] ?? def.def;
    const changed = () => isEdited([def], mine());
    if (def.type === "bool") {
      return hstack(
        { gap: 8, align: "center" },
        toggle({ label: def.label, checked: () => Boolean(value()), onChange: (on) => setValue(def.key, on), grow: 1 }),
        resetButton(def),
      );
    }
    if (def.type === "color") {
      return hstack(
        { gap: 8, align: "center" },
        paramName(def),
        resetButton(def),
        rect({ w: 24, h: 24, radius: 5, color: () => normalHex(String(value())), class: "swatch" }),
        textField({
          w: 92,
          value: () => String(value()),
          class: () => (changed() ? "changed" : ""),
          onChange: (text) => isHex(text.trim()) && setValue(def.key, normalHex(text.trim())),
        }),
      );
    }
    // The number can be typed: Enter takes it, kept in the slider's range.
    const shown = () => formatValue(Number(value()), def.step);
    return vstack(
      { gap: 2 },
      hstack(
        { gap: 6, align: "center" },
        paramName(def),
        resetButton(def),
        textField({
          w: 72,
          value: shown,
          class: () => (changed() ? "number changed" : "number"),
          onSubmit: (text) => {
            const v = typedNumber(text, def);
            if (v !== null) setValue(def.key, v);
          },
        }),
      ),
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
        button({ label: "Reset all", icon: "rotate-ccw", onClick: reset, hidden: () => !edited(selected(), meta().params) }),
      ),
      each(
        () => meta().params,
        (p) => `${selected()}:${p.key}:${p.type}`,
        paramRow,
        { gap: 12 },
      ),
      label({ text: "This effect has no parameters.", class: "muted", hidden: () => meta().params.length > 0 }),
    ),
  );

  return hstack({ grow: 1, h: "fill", align: "stretch" }, effectList, stage, inspector);
});

effect(() => setWinSize(win.size()));
