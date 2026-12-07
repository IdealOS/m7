// Type Lab: see how the compositor draws large text. Text from 48 physical
// pixels up is drawn straight from its glyphs' outlines (curves) on the GPU
// rather than from a glyph atlas, so it stays sharp at any size without being
// rasterized again (see crates/compositor/src/curves.rs). The overlay switch
// tints atlas text blue and curve text orange, to check which drew what.
//
// Panels:
// - Size sweep: a line of text at any size from 12 to 400 px, or sweeping
//   across the threshold, over a ladder of sizes either side of it. Weight and
//   position shouldn't jump where the drawing changes.
// - Stress: the window filled with large text, moving, to see what it costs.
// - Zoom, Rotation and Slide card come with transforms (#96) and the canvas
//   node (#97).

import style from "./style.css";
import { button, db, each, group, hstack, label, openWindow, scroll, select, signal, slider, textField, toggle, vstack, type UiNode } from "@idealos/sdk";
import { FAMILIES, ladder, proseLines, px, sweepSize, THRESHOLD } from "./type.ts";

/** The setting the compositor tints text by (`display.curve_text_overlay`). */
const OVERLAY_KEY = "display.curve_text_overlay";

type Panel = "sweep" | "stress";

const PANELS: { id: Panel; name: string }[] = [
  { id: "sweep", name: "Size sweep" },
  { id: "stress", name: "Stress" },
];

const LATER = [
  { name: "Zoom", needs: "Needs the zoomable canvas (#97)." },
  { name: "Rotation", needs: "Needs transforms on groups (#96)." },
  { name: "Slide card", needs: "Needs transforms on groups (#96)." },
];

/** The stage's size: big enough for 400 px text. */
const STAGE = { w: 900, h: 560 };

await openWindow({ title: "Type Lab", width: 1180, height: 780, style }, () => {
  const [panel, setPanel] = signal<Panel>("sweep");

  // The overlay is a setting, so the compositor (which follows it) and Type
  // Lab agree; Settings doesn't show it.
  const settings = db.live({ type: "Setting", where: { key: OVERLAY_KEY } });
  const overlayDoc = () => settings()[0];
  const overlay = () => overlayDoc()?.data.value === true;
  const [overlayError, setOverlayError] = signal("");
  const setOverlay = async (on: boolean) => {
    try {
      const doc = overlayDoc();
      if (doc) await db.update(doc.id, { value: on });
      else await db.put("Setting", { key: OVERLAY_KEY, value: on });
      setOverlayError("");
    } catch (e) {
      setOverlayError(`Couldn't switch the overlay: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  const sidebar = scroll(
    { w: 200, class: "sidebar" },
    vstack(
      { padding: 10, gap: 2 },
      label({ text: "Now", class: "category" }),
      ...PANELS.map((p) =>
        button({ label: p.name, w: "fill", class: () => (panel() === p.id ? "current" : "panel"), onClick: () => setPanel(p.id) }),
      ),
      label({ text: "Coming", class: "category" }),
      ...LATER.flatMap((l) => [label({ text: l.name, class: "later" }), label({ text: l.needs, class: "note" })]),
    ),
  );

  const toolbar = hstack(
    { gap: 12, align: "center", wrap: true },
    toggle({ label: "Renderer overlay", checked: overlay, onChange: (on) => void setOverlay(on) }),
    label({
      text: () => (overlay() ? "Atlas text is blue, curve text orange." : `Text from ${THRESHOLD} physical px up is drawn from its curves.`),
      class: "muted",
    }),
    label({ text: overlayError, color: "$danger", hidden: () => overlayError() === "" }),
  );

  return hstack(
    { grow: 1, h: "fill", align: "stretch" },
    sidebar,
    vstack(
      { grow: 1, padding: 16, gap: 12 },
      toolbar,
      group({ hidden: () => panel() !== "sweep" }, sizeSweep()),
      group({ hidden: () => panel() !== "stress" }, stress()),
    ),
  );
});

/** One line of text at a size you pick or that sweeps across the threshold, over a ladder of sizes round it. */
function sizeSweep(): UiNode {
  const [sample, setSample] = signal("Hamburgefonstiv 0123");
  const [family, setFamily] = signal("Inter");
  const [bold, setBold] = signal(false);
  const [size, setSize] = signal(48);
  const [sweeping, setSweeping] = signal(false);

  let timer: number | undefined;
  const sweep = (on: boolean) => {
    setSweeping(on);
    if (timer !== undefined) clearInterval(timer);
    timer = undefined;
    if (on) {
      const start = Date.now();
      timer = setInterval(() => setSize(Math.round(sweepSize(Date.now() - start) * 4) / 4), 33);
    }
  };

  const cls = () => FAMILIES[family()];
  const weight = () => (bold() ? "bold" : "normal") as "bold" | "normal";
  return vstack(
    { gap: 10 },
    hstack(
      { gap: 8, align: "center", wrap: true },
      textField({ w: 240, value: sample, onChange: setSample }),
      select({ options: Object.keys(FAMILIES), value: family, onChange: setFamily }),
      toggle({ label: "Bold", checked: bold, onChange: setBold }),
      toggle({ label: "Sweep", checked: sweeping, onChange: sweep }),
    ),
    hstack(
      { gap: 8, align: "center" },
      label({ text: "Size", class: "muted" }),
      slider({ w: 360, min: 12, max: 400, step: 0.25, value: size, onChange: (v) => (sweep(false), setSize(v)) }),
      label({ text: () => px(size()), w: 70 }),
    ),
    group(
      { w: STAGE.w, h: STAGE.h, clip: true, class: "stage" },
      vstack({ x: 16, y: 8, w: STAGE.w - 32 }, label({ text: sample, size, weight, class: cls, truncate: true })),
      vstack(
        { x: 16, y: () => Math.min(STAGE.h - 7 * 64 - 20, Math.max(size() * 1.3 + 16, 92)), gap: 0 },
        label({ text: `Either side of ${THRESHOLD} px at 1x (24 px at 2x)`, class: "note" }),
        each(
          () => ladder(1),
          (s) => String(s),
          (s) => hstack({ gap: 12, align: "end" }, label({ text: () => px(s()), w: 60, class: "note" }), label({ text: sample, size: s(), weight, class: cls })),
          { gap: 0 },
        ),
      ),
    ),
  );
}

/** The stage filled with lines of large text, drifting so every frame is drawn again. */
function stress(): UiNode {
  const [lines, setLines] = signal(8);
  const [size, setSize] = signal(72);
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
      slider({ w: 200, min: 24, max: 300, step: 1, value: size, onChange: setSize }),
      label({ text: () => px(size()), w: 60 }),
      toggle({ label: "Move", checked: moving, onChange: move }),
    ),
    label({ text: "Frame times: the compositor's frame-time readout, or `make slug-bench` for the same scenes without the desktop.", class: "note" }),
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
