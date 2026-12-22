// Type Lab: see how the compositor draws large text. Text from 256 physical
// pixels up is drawn straight from its glyphs' outlines (curves) on the GPU
// rather than from a glyph atlas, so it stays sharp at any size without being
// rasterized again (see crates/compositor/src/curves.rs). The overlay switch
// tints atlas text blue and curve text orange, to check which drew what; the
// menu beside it draws all text one way or the other, to compare (both are
// settings the compositor follows). The toolbar shows the compositor's frame
// times over the last second.
//
// Panels:
// - Size sweep: a line of text at any size from 12 to 600 px, or sweeping
//   across the threshold; or a ladder of sizes either side of it at the
//   display's scale. Weight and position shouldn't jump where the drawing
//   changes.
// - Stress: the window filled with large text, moving, to see what it costs
//   drawn each way.
// - Rotation: a title in a turned group, at any angle or spinning.
// - Slide card: a slide-like card turned, scaled and slanted, text and all.
// - Zoom: a page of type on a canvas, from fine print to a headline, to pan
//   and zoom with the trackpad or Ctrl+scroll; or the same page as a slide,
//   fitted to the stage.
// - Rich text: one label in runs of their own font, size, weight and colour,
//   wrapping together, one run's size crossing the threshold.
// - Paths: vector shapes drawn by the same curve renderer, on a canvas to
//   zoom into, by either fill rule, in gradients or plain colours, one of
//   them turning.
// - Strokes: every cap and join, dashes and hairlines, on a canvas: zoomed,
//   strokes scale with it and hairlines stay a pixel wide.
// - Outlined text: a title with a stroke round each glyph, filled or not.
// - Outlines and shadows: an old movie poster's stacked outlines and hard
//   shadow, soft shadows, a neon glow and a shape with outlines, on a canvas.
// - Group effects: groups faded as one, cut to a path, masked and blended.
// - SVG and PDF: a slide with an imported SVG file on it, exported as each.
// - Editing: objects to select, drag, copy, scale, turn and reshape, by pointer or
//   keyboard, snapping to each other, guides and a grid, with undo. Space held
//   turns the pointer into a hand that pans.

import style from "./style.css";
import { button, byteText, canvas, db, each, group, importSvg, layers, hstack, label, openWindow, path, rect, request, scroll, select, signal, slider, svg, textField, toggle, untrack, vstack, type AppAction, type CanvasView, type Outline, type TextRun, type UiNode } from "@idealos/sdk";
import { duplicated, edited, item, redo, start, undo, type Item } from "./drawing.ts";
import { POSTCARD } from "./postcard.ts";
import { commands, gear, heart, ring, rose, star } from "./shapes.ts";
import { curveFrom, DRAWN_BY, drawnBy, FAMILIES, ladder, proseLines, px, readout, sweepSize, THRESHOLD, type Frames } from "./type.ts";

/** The setting the compositor tints text by (`display.curve_text_overlay`). */
const OVERLAY_KEY = "display.curve_text_overlay";
/** The setting for the size text is drawn from its curves at (`display.curve_text_from`). */
const CURVE_FROM_KEY = "display.curve_text_from";

/**
 * The display, as the compositor's `screen` method gives it, asked again every
 * second: its scale (physical px per logical px) and the last second's frames.
 */
const [display, setDisplay] = signal<{ scale: number; frames?: Frames }>({ scale: 1 });
const askScreen = () =>
  request<{ scale?: number; frames?: Frames }>("compositor", "screen", null).then(
    (s) => setDisplay({ scale: s.scale ?? 1, frames: s.frames }),
    () => {},
  );
void askScreen();
setInterval(askScreen, 1000);

type Panel = "sweep" | "stress" | "rotation" | "card" | "zoom" | "rich" | "paths" | "strokes" | "outlined" | "effects" | "groups" | "editing" | "files";

const PANELS: { id: Panel; name: string }[] = [
  { id: "sweep", name: "Size sweep" },
  { id: "stress", name: "Stress" },
  { id: "rotation", name: "Rotation" },
  { id: "card", name: "Slide card" },
  { id: "zoom", name: "Zoom" },
  { id: "rich", name: "Rich text" },
  { id: "paths", name: "Paths" },
  { id: "strokes", name: "Strokes" },
  { id: "outlined", name: "Outlined text" },
  { id: "effects", name: "Outlines and shadows" },
  { id: "groups", name: "Group effects" },
  { id: "editing", name: "Editing" },
  { id: "files", name: "SVG and PDF" },
];

const LATER: { name: string; needs: string }[] = [];

/** The stage's size: big enough for 400 px text. */
const STAGE = { w: 900, h: 560 };

/** The page the Zoom panel shows, in document units: a 16:9 slide. */
const PAGE = { w: 1600, h: 900 };

/** A group's blend modes, in the order the Group effects panel shows them. */
const BLENDS = ["normal", "multiply", "screen", "overlay", "darken", "lighten"] as const;

/** What the Editing panel starts with. */
const LEAF = "M10 190 C10 80 90 10 190 10 C190 120 120 190 10 190 Z";
const WAVE = "M0 60 C40 0 80 0 120 60 C160 120 200 120 240 60";
const CARD = "M16 0 H244 A16 16 0 0 1 260 16 V134 A16 16 0 0 1 244 150 H16 A16 16 0 0 1 0 134 V16 A16 16 0 0 1 16 0 Z";
const DRAWING: readonly Item[] = [
  item("card", 80, 70, 260, 150),
  item("title", 420, 80, 330, 60),
  item("leaf", 120, 300, 200, 200, { d: LEAF }),
  item("wave", 450, 220, 240, 120, { d: WAVE }),
  item("note", 520, 390, 150, 110, { rotate: 20 }),
];
const [drawing, setDrawing] = signal(start(DRAWING));

/** The poster title's bands, innermost first, as many as asked for. */
const POSTER_BANDS = ["#dc2626", "#fff7ed", "#1e3a8a", "#fff7ed", "#dc2626"];

/** The Editing panel's canvas has the hand tool, while its key is held. */
const [panning, setPanning] = signal(false);

/** The panel shown. */
const [panel, setPanel] = signal<Panel>("sweep");

const actions = (): AppAction[] => [
  { id: "type-lab.pan", label: "Pan the Canvas", enabled: panel() === "editing", hold: setPanning },
  { id: "undo", enabled: drawing().past.length > 0, run: () => setDrawing(undo(drawing())) },
  { id: "redo", enabled: drawing().future.length > 0, run: () => setDrawing(redo(drawing())) },
];

/** The SVG and PDF panel's picture, read as an app reads a file it's given. */
const postcard = await importSvg(POSTCARD);

const main = await openWindow({ title: "Type Lab", width: 1180, height: 780, style, actions }, () => {
  // The overlay and the way text is drawn are settings, so the compositor
  // (which follows them) and Type Lab agree; Settings doesn't show them.
  const settings = db.live({ type: "Setting", where: { key: { $in: [OVERLAY_KEY, CURVE_FROM_KEY] } } });
  const settingDoc = (key: string) => settings().find((d) => d.data.key === key);
  const overlay = () => settingDoc(OVERLAY_KEY)?.data.value === true;
  const by = () => drawnBy(settingDoc(CURVE_FROM_KEY)?.data.value);
  const [settingError, setSettingError] = signal("");
  const setSetting = async (key: string, value: unknown) => {
    try {
      const doc = settingDoc(key);
      if (doc) await db.update(doc.id, { value });
      else await db.put("Setting", { key, value });
      setSettingError("");
    } catch (e) {
      setSettingError(`Couldn't change the setting: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  const setOverlay = (on: boolean) => setSetting(OVERLAY_KEY, on);
  const byName = () => Object.keys(DRAWN_BY).find((k) => DRAWN_BY[k] === by()) ?? Object.keys(DRAWN_BY)[0];

  const sidebar = scroll(
    { w: 200, class: "sidebar" },
    vstack(
      { padding: 10, gap: 2 },
      label({ text: "Now", class: "category" }),
      ...PANELS.map((p) =>
        button({ label: p.name, w: "fill", class: () => (panel() === p.id ? "current" : "panel"), onClick: () => setPanel(p.id) }),
      ),
      label({ text: "Coming", class: "category", hidden: LATER.length === 0 }),
      ...LATER.flatMap((l) => [label({ text: l.name, class: "later" }), label({ text: l.needs, class: "note" })]),
    ),
  );

  // Two rows that keep their place whatever the menu says: the controls and
  // what they mean, then the frame times.
  const toolbar = vstack(
    { gap: 6 },
    hstack(
      { gap: 12, align: "center" },
      select({ options: Object.keys(DRAWN_BY), value: byName, onChange: (name) => void setSetting(CURVE_FROM_KEY, curveFrom(DRAWN_BY[name])) }),
      toggle({ label: "Renderer overlay", checked: overlay, onChange: (on) => void setOverlay(on) }),
      label({
        text: () =>
          overlay()
            ? "Atlas text is blue, curve text orange."
            : by() === "auto"
              ? `Text from ${THRESHOLD} physical px up is drawn from its curves.`
              : by() === "curves"
                ? "All text is drawn from its curves."
                : "All text is drawn from the atlas (up to 2000 px).",
        class: "muted",
        w: 440,
        truncate: true,
      }),
    ),
    hstack(
      { gap: 12, align: "center" },
      label({ text: () => readout(display().frames), class: "readout" }),
      label({ text: settingError, color: "$danger", hidden: () => settingError() === "" }),
    ),
  );

  return hstack(
    { grow: 1, h: "fill", align: "stretch" },
    sidebar,
    vstack(
      { grow: 1, padding: 16, gap: 12 },
      toolbar,
      group({ hidden: () => panel() !== "sweep" }, sizeSweep()),
      group({ hidden: () => panel() !== "stress" }, stress()),
      group({ hidden: () => panel() !== "rotation" }, rotation()),
      group({ hidden: () => panel() !== "card" }, slideCard()),
      group({ hidden: () => panel() !== "zoom" }, zoom()),
      group({ hidden: () => panel() !== "rich" }, richText()),
      group({ hidden: () => panel() !== "paths" }, paths()),
      group({ hidden: () => panel() !== "strokes" }, strokes()),
      group({ hidden: () => panel() !== "outlined" }, outlined()),
      group({ hidden: () => panel() !== "effects" }, effects()),
      group({ hidden: () => panel() !== "groups" }, groups()),
      group({ hidden: () => panel() !== "editing" }, editing()),
      group({ hidden: () => panel() !== "files" }, files()),
    ),
  );
});

/** One line of text at a size you pick or that sweeps across the threshold, or a ladder of sizes round it. */
function sizeSweep(): UiNode {
  const [sample, setSample] = signal("Hamburgefonstiv 0123");
  const [family, setFamily] = signal("Inter");
  const [bold, setBold] = signal(false);
  const [size, setSize] = signal(THRESHOLD);
  const [sweeping, setSweeping] = signal(false);
  const [rungs, setRungs] = signal(false);

  let timer: number | undefined;
  const sweep = (on: boolean) => {
    setSweeping(on);
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
    if (on) {
      setRungs(false);
      const start = Date.now();
      timer = setInterval(() => setSize(Math.round(sweepSize(Date.now() - start) * 4) / 4), 33);
    }
  };

  const cls = () => FAMILIES[family()];
  const weight = () => (bold() ? "bold" : "normal") as "bold" | "normal";
  // At the threshold one line fills the stage, so the ladder is shown instead
  // of it: one letter at each size, side by side.
  const line = () => vstack({ x: 16, y: 8, w: STAGE.w - 32 }, label({ text: sample, size, weight, class: cls, truncate: true }));
  const letter = () => [...sample()][0] ?? "a";
  // Round the threshold in logical px at this display's scale: 256 at 1x, 128
  // at 2x.
  const rungsView = (scale: number) =>
    vstack(
      { x: 16, y: 16, gap: 8 },
      label({
        text: `Either side of ${THRESHOLD / scale} px at this display's ${scale}x (${THRESHOLD} physical px): from there up, drawn from curves`,
        class: "note",
      }),
      hstack(
        { gap: 0, align: "end" },
        ...ladder(scale).map((s) => vstack({ w: 168 }, label({ text: px(s), class: "note" }), label({ text: letter, size: s, weight, class: cls }))),
      ),
    );
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      textField({ w: 240, value: sample, onChange: setSample }),
      select({ options: Object.keys(FAMILIES), value: family, onChange: setFamily }),
      toggle({ label: "Bold", checked: bold, onChange: setBold }),
      toggle({ label: "Sweep", checked: sweeping, onChange: sweep }),
      toggle({ label: "Ladder", checked: rungs, onChange: (on) => (on && sweep(false), setRungs(on)) }),
    ),
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Size", class: "muted" }),
      slider({ w: 360, min: 12, max: 600, step: 0.25, value: size, onChange: (v) => (sweep(false), setRungs(false), setSize(v)) }),
      label({ text: () => px(size()), w: 70 }),
    ),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      layers(
        () => [rungs() ? display().scale : 0],
        (r) => String(r),
        (r) => (r() ? rungsView(r()) : line()),
      ),
    ),
  );
}

/** The stage filled with lines of large text, drifting so every frame is drawn again. */
function stress(): UiNode {
  const [lines, setLines] = signal(8);
  const [size, setSize] = signal(300);
  const [moving, setMoving] = signal(false);
  const [offset, setOffset] = signal(0);

  let timer: number | undefined;
  const move = (on: boolean) => {
    setMoving(on);
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
    if (on) {
      const start = Date.now();
      timer = setInterval(() => setOffset(Math.sin((Date.now() - start) / 900) * 40), 16);
    }
  };

  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      label({ text: "Lines", class: "muted" }),
      slider({ w: 160, min: 1, max: 24, step: 1, value: lines, onChange: setLines }),
      label({ text: () => String(lines()), w: 30 }),
      label({ text: "Size", class: "muted" }),
      slider({ w: 200, min: 24, max: 400, step: 1, value: size, onChange: setSize }),
      label({ text: () => px(size()), w: 60 }),
      toggle({ label: "Move", checked: moving, onChange: move }),
    ),
    label({
      text: "Switch Move on, then compare the frame times in the toolbar with text drawn all from curves and all from the atlas. `make slug-bench` runs the same scenes without the desktop.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      each(
        () => proseLines(lines()).map((text, i) => ({ text, i })),
        (l) => String(l.i),
        (l) =>
          vstack(
            // Wide, so each line stays one line; the stage cuts it off.
            { x: () => 16 + offset() * (l().i % 2 ? -1 : 1), y: () => 8 + l().i * size() * 1.2, w: 4000 },
            label({ text: () => l().text, size, weight: "bold", class: "inter" }),
          ),
      ),
    ),
  );
}

/** Calls `step` about 30 times a second while `on`, and stops when switched off. */
function ticker(step: (ms: number) => void): (on: boolean) => void {
  let timer: number | undefined;
  return (on) => {
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
    if (on) {
      let last = Date.now();
      timer = setInterval(() => {
        const now = Date.now();
        step(now - last);
        last = now;
      }, 33);
    }
  };
}

/** A title in a turned group: any angle, or spinning. */
function rotation(): UiNode {
  const [angle, setAngle] = signal(-12);
  const [size, setSize] = signal(120);
  const [spinning, setSpinning] = signal(false);
  const spin = ticker((ms) => setAngle((a) => (a + ms * 0.045) % 360));
  const box = { w: 720, h: 200 };
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      label({ text: "Angle", class: "muted" }),
      slider({ w: 260, min: -180, max: 180, step: 0.5, value: () => ((angle() + 540) % 360) - 180, onChange: (v) => (spin(false), setSpinning(false), setAngle(v)) }),
      label({ text: () => `${Math.round(angle())}°`, w: 50 }),
      label({ text: "Size", class: "muted" }),
      slider({ w: 160, min: 12, max: 200, step: 1, value: size, onChange: setSize }),
      label({ text: () => px(size()), w: 60 }),
      toggle({ label: "Spin", checked: spinning, onChange: (on) => (setSpinning(on), spin(on)) }),
    ),
    label({ text: "Turned text is always drawn from its curves, however small: the glyph atlas can only draw it upright.", class: "note" }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      group(
        { x: (STAGE.w - box.w) / 2, y: (STAGE.h - box.h) / 2, w: box.w, h: box.h, rotate: angle },
        vstack({ w: box.w, h: box.h, align: "center", justify: "center" }, label({ text: "Curves", size, weight: "bold", class: "inter" })),
      ),
    ),
  );
}

/** A slide-like card, turned, scaled and slanted, with its text in several sizes and colours. */
function slideCard(): UiNode {
  const [angle, setAngle] = signal(-8);
  const [scale, setScale] = signal(1);
  const [skew, setSkew] = signal(0);
  const card = { w: 560, h: 315 };
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      label({ text: "Angle", class: "muted" }),
      slider({ w: 180, min: -180, max: 180, step: 0.5, value: angle, onChange: setAngle }),
      label({ text: () => `${Math.round(angle())}°`, w: 44 }),
      label({ text: "Scale", class: "muted" }),
      slider({ w: 160, min: 0.25, max: 2.5, step: 0.01, value: scale, onChange: setScale }),
      label({ text: () => `${Math.round(scale() * 100)}%`, w: 50 }),
      label({ text: "Skew", class: "muted" }),
      slider({ w: 140, min: -30, max: 30, step: 0.5, value: skew, onChange: setSkew }),
      label({ text: () => `${Math.round(skew())}°`, w: 40 }),
      button({ label: "Reset", icon: "rotate-ccw", onClick: () => (setAngle(0), setScale(1), setSkew(0)) }),
    ),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      group(
        {
          x: (STAGE.w - card.w) / 2,
          y: (STAGE.h - card.h) / 2,
          w: card.w,
          h: card.h,
          rotate: angle,
          scale,
          skew_x: skew,
          transition: { rotate: 150, scale: 150, skew_x: 150 },
        },
        rect({ x: 0, y: 0, w: card.w, h: card.h, radius: 14, color: "#1e293b" }),
        rect({ x: 0, y: card.h - 10, w: card.w, h: 10, color: "#f97316" }),
        vstack(
          { x: 36, y: 30, w: card.w - 72, gap: 6 },
          label({ text: "Quarterly review", size: 40, weight: "bold", color: "#ffffff", class: "inter" }),
          label({
            class: "inter",
            size: 16,
            color: "#cbd5e1",
            runs: [
              { text: "Large text, ", size: 20, color: "#fdba74", font: "Space Grotesk" },
              { text: "drawn from its curves", size: 20, weight: "bold", color: "#fdba74", font: "Space Grotesk" },
              { text: "\nSharp at " },
              { text: "any angle", italic: true, color: "#ffffff" },
              { text: " and scale, with " },
              { text: "no glyph atlas", font: "Space Mono", color: "#93c5fd" },
              { text: " to fill." },
            ],
          }),
          label({ text: "+38%", size: 72, weight: "bold", color: "#4ade80", class: "grotesk" }),
        ),
      ),
    ),
  );
}

/** A page of type on a canvas, from 2 px fine print to a 160 px headline. */
function zoom(): UiNode {
  const home: CanvasView = { x: -40, y: -40, zoom: STAGE.w / (PAGE.w + 80) };
  const [view, setView] = signal<CanvasView>(home);
  const [slide, setSlide] = signal(false);
  const [many, setMany] = signal(false);
  const zoomTo = (z: number) => {
    // About the stage's middle.
    const v = view();
    const cx = v.x + STAGE.w / 2 / v.zoom;
    const cy = v.y + STAGE.h / 2 / v.zoom;
    setView({ x: cx - STAGE.w / 2 / z, y: cy - STAGE.h / 2 / z, zoom: z });
  };
  const fine = "Fine print: every glyph here is a quadratic outline the GPU fills where it lands, so zooming in draws the same text sharper, with nothing rasterized again. ".repeat(3);
  const sizes = [6, 8, 10, 12, 16, 24];
  // A grid of squares reaching far past the page, to see culling keep it smooth.
  const squares = () =>
    many()
      ? Array.from({ length: 2000 }, (_, i) => ({ i, x: (i % 50) * 120 - 2000, y: Math.floor(i / 50) * 120 - 1500 }))
      : [];
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      button({ label: "100%", onClick: () => zoomTo(1) }),
      button({ label: "800%", onClick: () => zoomTo(8) }),
      label({ text: () => (slide() ? "Fitted" : `${Math.round(view().zoom * 100)}%`), w: 60 }),
      toggle({ label: "Slide", checked: slide, onChange: setSlide }),
      toggle({ label: "2,000 squares", checked: many, onChange: setMany }),
    ),
    label({
      text: () =>
        slide()
          ? "As a slide: the page scaled to fit the stage, which doesn't pan or zoom."
          : "Scroll to pan; pinch or Ctrl+scroll to zoom about the pointer. Zoomed, all text is drawn from its curves.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        {
          x: 0,
          y: 0,
          w: STAGE.w,
          h: STAGE.h,
          view,
          zoom_min: 0.05,
          zoom_max: 64,
          page: () => (slide() ? ([PAGE.w, PAGE.h] as const) : null),
          onView: setView,
        },
        each(
          squares,
          (q) => String(q.i),
          (q) => rect({ x: q().x, y: q().y, w: 80, h: 80, radius: 12, color: q().i % 7 ? "#334155" : "#f97316" }),
        ),
        rect({ x: 0, y: 0, w: PAGE.w, h: PAGE.h, radius: 8, color: "#f8fafc" }),
        rect({ x: 0, y: PAGE.h - 16, w: PAGE.w, h: 16, color: "#f97316" }),
        vstack(
          { x: 80, y: 60, w: PAGE.w - 160, gap: 18 },
          label({ text: "Zoom in", size: 160, weight: "bold", color: "#0f172a", class: "inter" }),
          label({ text: "The same text at every scale, from its outlines", size: 40, color: "#475569", class: "grotesk" }),
          ...sizes.map((s) =>
            hstack(
              { gap: 16, align: "end" },
              label({ text: `${s} pt`, size: 14, w: 60, color: "#94a3b8", class: "inter" }),
              label({ text: "Sphinx of black quartz, judge my vow. 0123456789", size: s, color: "#0f172a", class: "inter" }),
            ),
          ),
          label({ text: fine, size: 2, color: "#334155", w: 560, class: "inter" }),
        ),
      ),
    ),
  );
}

/** One label in runs of their own font, size, weight, slant and colour. */
function richText(): UiNode {
  const [big, setBig] = signal(200);
  const [width, setWidth] = signal(640);
  const [turn, setTurn] = signal(false);
  const runs = (): TextRun[] => [
    { text: "Type Lab draws " },
    { text: "rich text", size: big(), weight: "bold", color: "#f97316", font: "Space Grotesk" },
    { text: " in one label: " },
    { text: "italic", italic: true },
    { text: ", " },
    { text: "bold", weight: "bold" },
    { text: ", " },
    { text: "light", weight: 300 },
    { text: " and " },
    { text: "monospace", font: "Space Mono", color: "$accent" },
    { text: " runs wrap together, and each row is as tall as its largest run. " },
    { text: "Small print stays small.", size: 12, color: "$muted" },
  ];
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      label({ text: "Big run", class: "muted" }),
      slider({ w: 220, min: 12, max: 320, step: 1, value: big, onChange: setBig }),
      label({ text: () => px(big()), w: 60 }),
      label({ text: "Width", class: "muted" }),
      slider({ w: 180, min: 240, max: STAGE.w - 40, step: 1, value: width, onChange: setWidth }),
      toggle({ label: "Turn", checked: turn, onChange: setTurn }),
    ),
    label({
      text: `A label is drawn all one way: from curves once its largest run reaches ${THRESHOLD} physical px, or when turned.`,
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      group(
        { x: 20, y: 20, w: STAGE.w - 40, h: STAGE.h - 40, rotate: () => (turn() ? -6 : 0), transition: { rotate: 200 } },
        vstack({ w: width }, label({ runs, size: 22, class: "inter" })),
      ),
    ),
  );
}

/** Vector shapes on a canvas: a star and a ring that each fill rule fills
 * differently, a gear and a heart, and a rose of many curves that turns, each
 * filled with a gradient of its own kind, or a plain colour. */
function paths(): UiNode {
  const home: CanvasView = { x: -20, y: -20, zoom: STAGE.w / (PAGE.w + 40) };
  const [view, setView] = signal<CanvasView>(home);
  const [evenOdd, setEvenOdd] = signal(false);
  const [gradients, setGradients] = signal(true);
  const inks = (gradient: string, plain: string) => () => (gradients() ? gradient : plain);
  const [petals, setPetals] = signal(5);
  const [angle, setAngle] = signal(0);
  const [spinning, setSpinning] = signal(false);
  let timer: number | undefined;
  const spin = (on: boolean) => {
    setSpinning(on);
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
    if (on) timer = setInterval(() => setAngle((a) => (a + 1) % 360), 33);
  };
  const zoomTo = (z: number, at: { x: number; y: number }) =>
    setView({ x: at.x - STAGE.w / 2 / z, y: at.y - STAGE.h / 2 / z, zoom: z });
  const rule = () => (evenOdd() ? "evenodd" : "nonzero") as "evenodd" | "nonzero";
  const roseData = () => rose(200, 200, 190, petals() / 4, 1440);
  // The rose crosses itself everywhere: even-odd always, to show its lace.
  const caption = (x: number, text: string | (() => string)) =>
    label({ x, y: 720, w: 340, h: 80, text, size: 28, color: "#475569", class: "inter" });
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      button({ label: "Star tip ×40", onClick: () => zoomTo(40, { x: 200, y: 150 }) }),
      button({ label: "Rose ×12", onClick: () => zoomTo(12, { x: 1200, y: 400 }) }),
      toggle({ label: "Even-odd", checked: evenOdd, onChange: setEvenOdd }),
      toggle({ label: "Gradients", checked: gradients, onChange: setGradients }),
      label({ text: "Petals", class: "muted" }),
      slider({ w: 140, min: 4, max: 40, step: 1, value: petals, onChange: setPetals }),
      toggle({ label: "Spin", checked: spinning, onChange: spin }),
    ),
    label({
      text: () =>
        `Every shape is SVG path data the GPU fills from its curves, so it stays sharp zoomed in or turned. The rose is ${commands(roseData())} curves, sent again as it changes.`,
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        { x: 0, y: 0, w: STAGE.w, h: STAGE.h, view, zoom_min: 0.1, zoom_max: 200, onView: setView },
        rect({ x: 0, y: 0, w: PAGE.w, h: PAGE.h, radius: 8, color: "#f8fafc" }),
        path({ x: 40, y: 40, w: 320, h: 320, d: star(200, 200, 190), view_box: [0, 0, 400, 400], fill: inks("linear-gradient(#facc15, #ea580c)", "#f97316"), fill_rule: rule }),
        path({ x: 420, y: 40, w: 320, h: 320, d: ring(200, 200, 190, 110), view_box: [0, 0, 400, 400], fill: inks("radial-gradient(circle closest-side, #a5f3fc 58%, #0369a1)", "#0ea5e9"), fill_rule: rule }),
        path({ x: 40, y: 400, w: 320, h: 300, d: gear(200, 200, 190, 14, 60), view_box: [0, 0, 400, 400], fill: inks("repeating-linear-gradient(45deg, #334155 0 20px, #64748b 20px 40px)", "#334155"), fill_rule: rule }),
        path({ x: 420, y: 400, w: 320, h: 300, d: heart(200, 200, 360), view_box: [0, 0, 400, 400], fill: inks("radial-gradient(circle at 32% 25%, #fecdd3, #e11d48 45%, #881337)", "#e11d48"), stroke: inks("linear-gradient(#9f1239, #4c0519)", "#881337"), stroke_width: 8 }),
        group(
          { x: 820, y: 40, w: 760, h: 720, rotate: angle },
          path({ x: 0, y: 0, w: 760, h: 720, d: roseData, view_box: [0, 0, 400, 400], fill: inks("linear-gradient(135deg, #7c3aed, #db2777 50%, #f59e0b)", "#7c3aed"), fill_rule: "evenodd" }),
        ),
        caption(40, () => (evenOdd() ? "Even-odd: the middle is open" : "Nonzero: the middle winds twice")),
        caption(420, "A hole wound the same way"),
        label({ x: 860, y: 720, w: 700, h: 80, text: "One path crossing itself, even-odd. Pinch or Ctrl+scroll to zoom.", size: 28, color: "#475569", class: "inter" }),
      ),
    ),
  );
}

/** Groups drawn as one thing: faded, clipped to a path, masked and blended. */
function groups(): UiNode {
  const home: CanvasView = { x: -20, y: -20, zoom: STAGE.w / (PAGE.w + 40) };
  const [view, setView] = signal<CanvasView>(home);
  const [opacity, setOpacity] = signal(0.5);
  const [angle, setAngle] = signal(0);
  const [effects, setEffects] = signal(true);
  const caption = (x: number, y: number, text: string) =>
    label({ x, y, w: 460, h: 40, text, size: 26, color: "#475569", class: "inter" });
  // Three overlapping circles, faded as one.
  const circles = () =>
    [["#ef4444", 0, 0], ["#22c55e", 110, 0], ["#3b82f6", 55, 95]].map(([fill, x, y]) =>
      path({ x: x as number, y: y as number, w: 200, h: 200, d: "M200 100 A100 100 0 1 1 0 100 A100 100 0 1 1 200 100 Z", view_box: [0, 0, 200, 200], fill: fill as string }),
    );
  const stripes = "repeating-linear-gradient(45deg, #f97316 0 24px, #1e3a8a 24px 48px)";
  const box = "M0 0 H460 V300 H0 Z";
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      toggle({ label: "Effects", checked: effects, onChange: setEffects }),
      label({ text: "Opacity", class: "muted" }),
      slider({ w: 160, min: 0, max: 1, step: 0.01, value: opacity, onChange: setOpacity }),
      label({ text: () => `${Math.round(opacity() * 100)}%`, w: 50 }),
      label({ text: "Angle", class: "muted" }),
      slider({ w: 160, min: -180, max: 180, step: 1, value: angle, onChange: setAngle }),
    ),
    label({
      text: "Each group is drawn into a texture, then faded, cut or mixed as one thing. The texture is kept until something in it changes.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        { x: 0, y: 0, w: STAGE.w, h: STAGE.h, view, zoom_min: 0.1, zoom_max: 200, onView: setView },
        rect({ x: 0, y: 0, w: PAGE.w, h: PAGE.h, radius: 8, color: "#f8fafc" }),
        rect({ x: 40, y: 130, w: 460, h: 60, color: "#94a3b8" }),
        group({ x: 110, y: 30, w: 310, h: 300, rotate: angle, opacity: () => (effects() ? opacity() : 1) }, ...circles()),
        caption(40, 350, "Faded as one thing"),
        group(
          { x: 580, y: 30, w: 300, h: 300, rotate: angle, clip_path: () => (effects() ? star(150, 160, 150) : null) },
          path({ x: 0, y: 0, w: 460, h: 300, d: box, view_box: [0, 0, 460, 300], fill: stripes }),
          label({ x: 60, y: 130, w: 240, h: 70, text: "Clipped", size: 48, weight: "bold", color: "#ffffff", class: "inter" }),
        ),
        caption(580, 350, "Clipped to a path"),
        group(
          { x: 1080, y: 30, w: 460, h: 300, mask: () => (effects() ? "luminance" : "none") },
          path({ x: 0, y: 0, w: 460, h: 300, d: box, view_box: [0, 0, 460, 300], fill: "radial-gradient(circle closest-side, #ffffff 40%, #000000)" }),
          path({ x: 0, y: 0, w: 460, h: 300, d: box, view_box: [0, 0, 460, 300], fill: stripes }),
        ),
        caption(1080, 350, "Masked by how light a gradient is"),
        ...BLENDS.flatMap((mode, i) => {
          const x = 40 + i * 256;
          return [
            path({ x, y: 440, w: 230, h: 300, d: "M0 0 H230 V300 H0 Z", view_box: [0, 0, 230, 300], fill: "linear-gradient(#fde047, #be123c)" }),
            group(
              { x: x + 15, y: 490, w: 200, h: 200, blend: () => (effects() ? mode : "normal") },
              path({ x: 0, y: 0, w: 200, h: 200, d: "M200 100 A100 100 0 1 1 0 100 A100 100 0 1 1 200 100 Z", view_box: [0, 0, 200, 200], fill: "linear-gradient(90deg, #0ea5e9, #a7f3d0)" }),
            ),
            label({ x, y: 760, w: 230, h: 40, text: mode, size: 26, color: "#475569", class: "inter" }),
          ];
        }),
      ),
    ),
  );
}

/** A slide with an imported SVG file on it, to export as SVG and as PDF. */
function files(): UiNode {
  const [told, setTold] = signal("The picture on the slide is an SVG file, read by the app into paths and labels.");
  const count = (list: readonly { what: string; count: number }[]) => list.map((u) => (u.count > 1 ? `${u.what} (${u.count})` : u.what)).join(", ");
  const slide = canvas(
    { x: 0, y: 0, w: STAGE.w, h: (STAGE.w * 9) / 16, page: [960, 540] },
    rect({ x: 0, y: 0, w: 960, h: 540, color: "#f8fafc" }),
    path({ x: 0, y: 0, d: "M0 0H300V540H0Z", fill: "linear-gradient(160deg, #4338ca, #be185d)" }),
    path({ x: 36, y: 400, d: "M0 60C40 -20 90 110 140 30S210 20 228 60", stroke: "linear-gradient(90deg, #fde68a, #f9a8d4)", stroke_width: 9, stroke_cap: "round" }),
    label({ x: 36, y: 60, w: 240, h: 130, text: "One scene, three ways", size: 38, weight: "bold", color: "#ffffff", class: "inter" }),
    label({ x: 36, y: 230, w: 230, h: 120, text: "On screen, in an SVG file and in a PDF, where this text can still be selected and searched.", size: 17, color: "#e0e7ff", class: "inter" }),
    svg(postcard, { x: 350, y: 60, w: 560 }),
    group(
      { x: 640, y: 380, w: 280, h: 130, opacity: 0.8 },
      path({ x: 0, y: 0, d: "M65 0A65 65 0 1 1 64.9 0Z", fill: "#0ea5e9" }),
      path({ x: 75, y: 0, d: "M65 0A65 65 0 1 1 64.9 0Z", fill: "#f43f5e" }),
      path({ x: 150, y: 0, d: "M65 0A65 65 0 1 1 64.9 0Z", fill: "#facc15" }),
    ),
  );
  const save = async (format: "svg" | "pdf") => {
    try {
      const made = await main.exportCanvas(slide, { format, title: "One scene, three ways" });
      const missing = made.left_out.length > 0 ? ` Not in it: ${count(made.left_out)}.` : " Everything on the slide is in it.";
      const size = byteText(made.bytes);
      if (format === "svg") return setTold(`An SVG of ${size}.${missing}`);
      await db.put("Document", { type: "application/pdf", title: "One scene, three ways", pages: 1, blob: { $blob: made.blob } });
      setTold(`A PDF of ${size}, to open in the Reader.${missing}`);
    } catch (e) {
      setTold(`Couldn't export it: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center" },
      button({ icon: "file-text", label: "Save as PDF", onClick: () => void save("pdf") }),
      button({ icon: "image", label: "Try as SVG", onClick: () => void save("svg") }),
      label({ text: told, class: "muted", w: 620, truncate: true }),
    ),
    label({ text: `The file also asks for what the scene can't show: ${count(postcard.unsupported)}.`, class: "note" }),
    group({ w: STAGE.w, h: (STAGE.w * 9) / 16, clip: true, class: "stage" }, slide),
  );
}

/** Objects to edit, with the canvas's own handles, and undo by whole edits. */
function editing(): UiNode {
  const home: CanvasView = { x: 0, y: 0, zoom: 1 };
  const [view, setView] = signal<CanvasView>(home);
  const [selection, setSelection] = signal<readonly string[]>(["note"]);
  const [points, setPoints] = signal<string | null>(null);
  const [grid, setGrid] = signal(false);
  const [guides, setGuides] = signal(true);
  const [last, setLast] = signal("Nothing changed yet.");
  const place = (i: () => Item) => ({
    object: untrack(i).name,
    x: () => i().x,
    y: () => i().y,
    w: () => i().w,
    h: () => i().h,
  });
  const turns = (i: () => Item) => ({
    ...place(i),
    scale_x: () => i().scale_x,
    scale_y: () => i().scale_y,
    rotate: () => i().rotate,
  });
  const shape = (i: () => Item): UiNode => {
    switch (untrack(i).looks) {
      case "card":
        return group(
          turns(i),
          path({ x: 0, y: 0, w: 260, h: 150, d: CARD, fill: "linear-gradient(120deg, #6366f1, #ec4899)" }),
          label({ x: 24, y: 50, w: 220, h: 50, text: "A group", size: 38, weight: "bold", color: "#ffffff", class: "inter" }),
        );
      case "title":
        return label({ ...place(i), text: "A label, resized", size: 36, color: "$text", class: "inter" });
      case "leaf":
        return group(turns(i), path({ x: 0, y: 0, w: 200, h: 200, d: () => i().d, fill: "#16a34a" }));
      case "wave":
        return path({ ...place(i), d: () => i().d, stroke: "#ea580c", stroke_width: 10, stroke_cap: "round" });
      default:
        return group(
          turns(i),
          rect({ x: 0, y: 0, w: 150, h: 110, color: "#fde047" }),
          label({ x: 14, y: 14, w: 122, h: 80, text: "Turn me", size: 26, color: "#713f12", class: "inter" }),
        );
    }
  };
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center" },
      button({ icon: "undo-2", label: "Undo", onClick: () => setDrawing(undo(drawing())) }),
      button({ icon: "redo-2", label: "Redo", onClick: () => setDrawing(redo(drawing())) }),
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      toggle({ label: "Grid", checked: grid, onChange: setGrid }),
      toggle({ label: "Guides", checked: guides, onChange: setGuides }),
      label({ text: last, class: "muted", w: 420, truncate: true }),
    ),
    label({
      text: () =>
        points()
          ? "Drag a point, or Tab to one and use the arrows. Escape when you're done."
          : "Click or Tab to select, drag or use the arrows to move, Alt and drag to copy, Alt and arrows to resize, [ and ] to turn. Hold Space and drag to pan. Double-click a shape for its points.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        {
          x: 0,
          y: 0,
          w: STAGE.w,
          h: STAGE.h,
          view,
          onView: setView,
          pan: panning,
          edit: () => ({ grid: grid() ? 20 : 0, guides: guides() ? { x: [450], y: [280] } : {} }),
          selected: selection,
          onObjects: setSelection,
          points,
          onPoints: setPoints,
          onEdit: (e) => {
            if (e.duplicate) {
              const { history, names } = duplicated(drawing(), e.changes);
              setDrawing(history);
              setSelection(names);
              return setLast(`copy: ${names.join(", ")}`);
            }
            setDrawing(edited(drawing(), e.changes));
            setLast(`${e.by}: ${e.changes.map((c) => c.object).join(", ")}`);
          },
        },
        path({
          x: 0,
          y: 0,
          w: STAGE.w,
          h: STAGE.h,
          d: hairGrid(STAGE.w, STAGE.h, 20),
          view_box: [0, 0, STAGE.w, STAGE.h],
          stroke: "#94a3b850",
          stroke_width: 0,
          hidden: () => !grid(),
        }),
        layers(() => [...drawing().now], (i) => i.name, shape, { x: 0, y: 0, w: STAGE.w, h: STAGE.h }),
      ),
    ),
  );
}

/** Every cap and join, dashes and hairlines, on a canvas to zoom. */
function strokes(): UiNode {
  const home: CanvasView = { x: -20, y: -20, zoom: STAGE.w / (PAGE.w + 40) };
  const [view, setView] = signal<CanvasView>(home);
  const [width, setWidth] = signal(28);
  const [dashed, setDashed] = signal(false);
  const caps = ["butt", "round", "square"] as const;
  const joins = ["miter", "round", "bevel"] as const;
  const zig = "M0 160 L70 20 L140 160 L210 20 L280 160";
  const cell = { w: 400, h: 230 };
  const shapes = joins.flatMap((join, row) =>
    caps.map((cap, col) => ({ cap, join, x: 60 + col * (cell.w + 80), y: 40 + row * (cell.h + 40) })),
  );
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      button({ label: "Corner ×16", onClick: () => setView({ x: 120, y: 40, zoom: 16 }) }),
      label({ text: "Width", class: "muted" }),
      slider({ w: 160, min: 1, max: 60, step: 1, value: width, onChange: setWidth }),
      label({ text: () => px(width()), w: 50 }),
      toggle({ label: "Dashes", checked: dashed, onChange: setDashed }),
    ),
    label({
      text: "Columns: butt, round and square caps. Rows: miter, round and bevel joins. Each stroke is expanded once, then zoomed as curves; the grid's hairlines stay one pixel wide.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        { x: 0, y: 0, w: STAGE.w, h: STAGE.h, view, zoom_min: 0.1, zoom_max: 200, onView: setView },
        rect({ x: 0, y: 0, w: PAGE.w, h: PAGE.h, radius: 8, color: "#f8fafc" }),
        // A hairline grid behind.
        path({
          x: 0,
          y: 0,
          w: PAGE.w,
          h: PAGE.h,
          d: hairGrid(PAGE.w, PAGE.h, 50),
          view_box: [0, 0, PAGE.w, PAGE.h],
          stroke: "#cbd5e1",
          stroke_width: 0,
        }),
        ...shapes.map((s) =>
          group(
            { x: s.x, y: s.y, w: cell.w, h: cell.h },
            path({
              x: 40,
              y: 20,
              w: 300,
              h: 180,
              d: zig,
              view_box: [0, 0, 280, 180],
              stroke: "#0f172a",
              stroke_width: width,
              stroke_cap: s.cap,
              stroke_join: s.join,
              stroke_dash: () => (dashed() ? [width() * 1.5, width()] : []),
            }),
            // The path itself, a hairline over the stroke.
            path({ x: 40, y: 20, w: 300, h: 180, d: zig, view_box: [0, 0, 280, 180], stroke: "#f97316", stroke_width: 0 }),
          ),
        ),
      ),
    ),
  );
}

/** Horizontal and vertical lines every `step` across `w` by `h`. */
function hairGrid(w: number, h: number, step: number): string {
  const parts: string[] = [];
  for (let x = 0; x <= w; x += step) parts.push(`M${x} 0 V${h}`);
  for (let y = 0; y <= h; y += step) parts.push(`M0 ${y} H${w}`);
  return parts.join(" ");
}

/** A title with a stroke round each glyph, on a canvas to zoom. */
function outlined(): UiNode {
  const home: CanvasView = { x: -20, y: -20, zoom: STAGE.w / (PAGE.w + 40) };
  const [view, setView] = signal<CanvasView>(home);
  const [width, setWidth] = signal(6);
  const [filled, setFilled] = signal(false);
  const [turn, setTurn] = signal(false);
  const [round, setRound] = signal(true);
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      button({ label: "×8", onClick: () => setView({ x: 120, y: 80, zoom: 8 }) }),
      label({ text: "Outline", class: "muted" }),
      slider({ w: 160, min: 1, max: 24, step: 0.5, value: width, onChange: setWidth }),
      label({ text: () => px(width()), w: 50 }),
      toggle({ label: "Filled", checked: filled, onChange: setFilled }),
      toggle({ label: "Round corners", checked: round, onChange: setRound }),
      toggle({ label: "Turn", checked: turn, onChange: setTurn }),
    ),
    label({
      text: "Each glyph's outline is stroked once for its size and kept: zooming and turning draw the same curves.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        { x: 0, y: 0, w: STAGE.w, h: STAGE.h, view, zoom_min: 0.1, zoom_max: 64, onView: setView },
        rect({ x: 0, y: 0, w: PAGE.w, h: PAGE.h, radius: 8, color: "#0f172a" }),
        group(
          { x: 80, y: 80, w: PAGE.w - 160, h: PAGE.h - 160, rotate: () => (turn() ? -8 : 0), transition: { rotate: 200 } },
          vstack(
            { w: PAGE.w - 160, gap: 30 },
            label({
              text: "Outlined",
              size: 280,
              weight: "bold",
              class: "grotesk",
              color: () => (filled() ? "#f97316" : "transparent"),
              stroke: "#f8fafc",
              stroke_width: width,
              stroke_join: () => (round() ? "round" : "miter"),
            }),
            label({
              text: "Strokes round every glyph, at any size",
              size: 64,
              class: "inter",
              color: () => (filled() ? "#0f172a" : "transparent"),
              stroke: "#38bdf8",
              stroke_width: () => Math.max(1, width() / 3),
              stroke_join: () => (round() ? "round" : "miter"),
            }),
            label({ text: "Small text too: 18 px, outlined 1 px.", size: 18, class: "inter", color: "#e2e8f0", stroke: "#f97316", stroke_width: 1 }),
          ),
        ),
      ),
    ),
  );
}

/** Stacked outlines and shadows behind text and a shape, on a canvas to zoom. */
function effects(): UiNode {
  const home: CanvasView = { x: -20, y: -20, zoom: STAGE.w / (PAGE.w + 40) };
  const [view, setView] = signal<CanvasView>(home);
  const [bands, setBands] = signal(3);
  const [width, setWidth] = signal(7);
  const [offset, setOffset] = signal(12);
  const [blur, setBlur] = signal(14);
  const [turn, setTurn] = signal(false);
  const outlines = (): Outline[] => POSTER_BANDS.slice(0, bands()).map((color) => ({ width: width(), color }));
  const caption = (x: number, y: number, text: string) => label({ x, y, w: 700, h: 40, text, size: 26, color: "#57534e", class: "inter" });
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      button({ label: "Fit", icon: "maximize", onClick: () => setView(home) }),
      button({ label: "×6", onClick: () => setView({ x: 90, y: 60, zoom: 6 }) }),
      label({ text: "Bands", class: "muted" }),
      slider({ w: 90, min: 1, max: 5, step: 1, value: bands, onChange: setBands }),
      label({ text: () => String(bands()), w: 16 }),
      label({ text: "Width", class: "muted" }),
      slider({ w: 110, min: 1, max: 20, step: 1, value: width, onChange: setWidth }),
      label({ text: () => px(width()), w: 40 }),
      label({ text: "Offset", class: "muted" }),
      slider({ w: 110, min: 0, max: 30, step: 1, value: offset, onChange: setOffset }),
      label({ text: () => px(offset()), w: 40 }),
      label({ text: "Blur", class: "muted" }),
      slider({ w: 110, min: 0, max: 40, step: 1, value: blur, onChange: setBlur }),
      label({ text: () => px(blur()), w: 40 }),
      toggle({ label: "Turn", checked: turn, onChange: setTurn }),
    ),
    label({
      text: "Each outline is the glyphs grown, made once and kept, drawn under the fill. A shadow is a moved copy, blurred as it's drawn.",
      class: "note",
    }),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      canvas(
        { x: 0, y: 0, w: STAGE.w, h: STAGE.h, view, zoom_min: 0.1, zoom_max: 64, onView: setView },
        rect({ x: 0, y: 0, w: PAGE.w, h: PAGE.h, radius: 8, color: "#f5ead7" }),
        rect({ x: 1000, y: 430, w: 600, h: 470, color: "#0b1020" }),
        group(
          { x: 60, y: 30, w: 1500, h: 380, rotate: () => (turn() ? -6 : 0), transition: { rotate: 200 } },
          label({
            x: 0,
            y: 0,
            w: 1500,
            h: 320,
            text: "MIDNIGHT",
            size: 230,
            weight: "bold",
            class: "grotesk",
            color: "#facc15",
            outlines,
            shadow: () => ({ dx: offset(), dy: offset(), color: "#1e3a8a" }),
          }),
        ),
        caption(80, 360, "Stacked outlines and a hard shadow"),
        label({
          x: 80,
          y: 450,
          w: 620,
          h: 130,
          text: "Hard shadow",
          size: 96,
          weight: "bold",
          class: "inter",
          color: "#1c1917",
          shadow: () => ({ dx: offset() / 2, dy: offset() / 2, color: "#f97316" }),
        }),
        label({
          x: 80,
          y: 600,
          w: 620,
          h: 130,
          text: "Soft shadow",
          size: 96,
          weight: "bold",
          class: "inter",
          color: "#1c1917",
          shadow: () => ({ dx: offset() / 2, dy: offset() / 2 + 2, blur: blur(), color: "#0000005c" }),
        }),
        path({
          x: 740,
          y: 450,
          w: 240,
          h: 240,
          d: heart(200, 200, 360),
          view_box: [0, 0, 400, 400],
          fill: "#e11d48",
          outlines: [
            { width: 10, color: "#fff7ed" },
            { width: 8, color: "#1c1917" },
          ],
          shadow: () => ({ dx: offset(), dy: offset(), blur: blur(), color: "#00000066" }),
        }),
        caption(80, 760, "Soft shadows on text and a shape; a glow is a shadow with no offset"),
        label({
          x: 1060,
          y: 520,
          w: 520,
          h: 210,
          text: "Neon",
          size: 170,
          class: "grotesk",
          color: "#fdf2f8",
          outlines: [{ width: 3, color: "#f472b6" }],
          shadow: () => ({ blur: Math.max(blur(), 4), spread: 3, color: "#ec4899" }),
        }),
        label({
          x: 1060,
          y: 740,
          w: 520,
          h: 60,
          text: "Glow round 40 px text",
          size: 40,
          class: "inter",
          color: "#e0f2fe",
          shadow: () => ({ blur: Math.max(blur() / 2, 3), spread: 1, color: "#38bdf8" }),
        }),
      ),
    ),
  );
}
