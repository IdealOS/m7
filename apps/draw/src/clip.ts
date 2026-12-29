// Copying shapes and pasting them. Other programs get SVG; here the shapes themselves
// are kept, as SVG doesn't say all of what they are.

import { importSvg, setClipboard, untrack, type PasteEvent } from "@idealos/sdk";
import { parsePath, pathBox } from "../../../sdk/src/svg.ts";
import { look } from "./drawing.ts";
import { copied, fitText, grouped, moved, newId, type Shape, TEXT_SIZE } from "./shapes.ts";
import { fromSvg, isSvg, toSvg } from "./svg.ts";

/** How far each paste is from the last. */
const STEP = 20;

/** What was copied last here: pasting it brings the shapes, not what SVG has of them. */
let clip: { text: string; shapes: readonly Shape[] } | null = null;

export interface ClipOptions {
  selected: () => readonly Shape[];
  /** Add these where they are. */
  add: (shapes: readonly Shape[]) => void;
  /** Add these in the middle of what's shown. */
  place: (shapes: readonly Shape[]) => void;
  tell: (text: string) => void;
  fail: (e: Error) => void;
}

export function clipboard(o: ClipOptions): { copy: () => void; paste: (e: PasteEvent) => Promise<void> } {
  const copy = () => {
    const shapes = untrack(o.selected);
    if (shapes.length === 0) return;
    const { text, missed } = toSvg(shapes);
    clip = { text, shapes };
    void setClipboard(text).catch(o.fail);
    o.tell(missed.length > 0 ? `Copied. In other programs it's without ${missed.join(" and ")}.` : "Copied, as SVG for other programs.");
  };
  const paste = async (e: PasteEvent) => {
    if (e.image) {
      const { blob, width, height } = e.image;
      const k = Math.min(1, 640 / Math.max(1, width, height));
      return o.place([{ id: newId(), kind: "image", x: 0, y: 0, w: Math.max(1, width * k), h: Math.max(1, height * k), blob: { $blob: blob } }]);
    }
    if (clip && e.text === clip.text) {
      // Each paste is a step on from the last.
      const shapes = clip.shapes.map((x) => moved(copied(x), STEP, STEP));
      clip = { text: clip.text, shapes };
      return o.add(shapes.map(copied));
    }
    if (isSvg(e.text)) {
      const drawing = await importSvg(e.text);
      const shapes = fromSvg(drawing, (d) => pathBox(parsePath(d))).map(fitText);
      if (shapes.length === 0) return o.tell("There's nothing to show in that SVG.");
      const whole = shapes.length > 1 ? grouped(shapes) : shapes[0];
      o.place(whole ? [whole] : []);
      const left = drawing.unsupported.map((u) => u.what);
      return o.tell(left.length > 0 ? `Pasted without ${left.slice(0, 3).join(", ")}.` : "Pasted. Ungroup it to edit its shapes.");
    }
    if (e.text.trim()) {
      o.place([fitText({ id: newId(), kind: "text", x: 0, y: 0, w: 1, h: 1, text: e.text.trim().slice(0, 5000), textSize: TEXT_SIZE, textColor: untrack(look).textColor, align: "left", auto: true })]);
    }
  };
  return { copy, paste };
}
