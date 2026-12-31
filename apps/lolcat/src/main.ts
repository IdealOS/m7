// Lolcat Maker: a cat, or any picture, with captions over it. It's meem makr
// (https://github.com/pixelandcircuit/lolcat-maker) as a Moxon app.
//
// The cats are on the left, with the way in to Photos; any picture can be pasted too. In
// the middle is the lolcat as it will be: a canvas whose page is as large as the finished
// picture, so saving it is exporting that canvas (meme.ts says what goes where on it). An
// empty canvas over that one is what's dragged, scrolled and pinched to crop the picture.

import style from "./style.css";
import {
  button, canvas, db, each, effect, grid, group, hstack, image, label, layers, memo, openWindow, pressable, setClipboard, signal, slider, textArea, vstack,
  type AppAction, type CanvasView, type PasteEvent, type UiNode,
} from "moxonkit";
import { CATS, type Cat } from "./cats.ts";
import { libraryPicker } from "./library.ts";
import { lolspeak } from "./lolspeak.ts";
import { captionsOf, LEAST, lookedAt, MOST, MOST_ZOOM, nudged, pageOf, placed, SQUEEZE, titleOf, viewOf, withPicture, type Line, type Meme, type Picture } from "./meme.ts";
import { openStore } from "./store.ts";

const WIDTH = 1080;
const HEIGHT = 700;
/** The cats' column and the controls', and the room round the picture. */
const SIDE = 204;
const PANEL = 268;
const EDGE = 20;
/** The line of words under the picture. */
const HINT = 30;
const TILE = { w: 84, h: 63 };
/** Round a cat, for the line that marks the picked one. */
const RIM = 3;
/** How far an arrow key moves the picture, as a part of it. */
const NUDGE = 0.02;

const [problem, setProblem] = signal("");
const [told, setTold] = signal("");
const [busy, setBusy] = signal(false);
const store = await openStore(setProblem);
const { meme, change } = store;

/** The canvas that's exported. */
let sheet: UiNode | undefined;

const say = (text: string) => {
  setProblem("");
  setTold(text);
};
const fail = (e: Error) => setProblem(e.message);

const use = (p: Picture) => {
  say("");
  change((m) => withPicture(m, p));
};
const paste = (e: PasteEvent) => {
  if (e.image) use({ blob: e.image.blob, w: e.image.width, h: e.image.height, turn: 0 });
  else if (e.files?.length) say("Copy the picture itself, from Photos say, and paste that.");
};

/** Make the JPEG, and have `then` do something with it. */
const make = async (then: (blob: string, size: { w: number; h: number }) => Promise<string>) => {
  const p = meme().picture;
  if (!p || !sheet || busy()) return;
  setBusy(true);
  try {
    const { blob, left_out } = await main.exportCanvas(sheet, { format: "jpeg" });
    if (left_out.length > 0) throw new Error("The picture couldn’t be read.");
    say(await then(blob, pageOf(p)));
  } catch (e) {
    fail(e as Error);
  } finally {
    setBusy(false);
  }
};
const save = () =>
  make(async (blob, { w, h }) => {
    await db.put("Image", { blob: { $blob: blob }, type: "image/jpeg", width: w, height: h, taken: Date.now(), caption: titleOf(meme()) });
    return "Saved. It’s in Photos now.";
  });
const copy = () =>
  make(async (blob, { w, h }) => {
    await store.keep(blob);
    await setClipboard({ text: "", image: { blob, mime: "image/jpeg", width: w, height: h } });
    return "Copied. Paste it into Mail, Chat or Writer.";
  });

const actions = (): AppAction[] => [
  { id: "lolcat.save", label: "Save to Photos", enabled: meme().picture !== null, run: () => void save() },
  { id: "lolcat.copy", label: "Copy Lolcat", enabled: meme().picture !== null, run: () => void copy() },
];

const [size, setSize] = signal({ width: WIDTH, height: HEIGHT });

const main = await openWindow(
  {
    title: "Lolcat Maker",
    width: WIDTH,
    height: HEIGHT,
    style,
    menu: [{ action: "lolcat.save" }, { action: "lolcat.copy" }],
    actions,
    onClose: () => {
      if (!store.unsaved()) return;
      void store.flush().finally(() => main.close());
      return false;
    },
  },
  () => {
    store.follow();
    const library = libraryPicker({ onPick: use, fail });

    const tile = ({ name, picture }: Cat) =>
      pressable(
        { label: name, ...TILE, padding: RIM, onClick: () => use(picture()), class: () => (meme().picture?.blob === picture().blob ? "cat picked" : "cat") },
        image({ blob: picture().blob, w: TILE.w - RIM * 2, h: TILE.h - RIM * 2, fit: "cover", radius: 5 }),
      );
    const cats = vstack(
      { w: SIDE, padding: 14, gap: 8, class: "side" },
      ...CATS.flatMap((set) => [label({ text: set.name, class: "heading" }), grid({ columns: 2, gap: 8 }, ...set.cats.map(tile))]),
      button({ icon: "image", label: "From Photos…", onClick: library.show }),
      label({ text: "Or paste any picture.", class: "hint" }),
    );

    // The picture is shown as large as there's room for.
    const box = memo(() => {
      const p = meme().picture;
      const [w, h] = [Math.max(1, size().width - SIDE - PANEL - EDGE * 2), Math.max(1, size().height - EDGE * 2 - HINT)];
      const page = p ? pageOf(p) : { w: 4, h: 3 };
      const k = Math.min(w / page.w, h / page.h);
      return { w: Math.max(1, Math.round(page.w * k)), h: Math.max(1, Math.round(page.h * k)) };
    });
    const stage = (picture: () => Picture) => {
      const page = memo(() => pageOf(picture()));
      const place = memo(() => placed(meme(), page().w, page().h));
      const captions = memo(() => captionsOf(meme(), page().w, page().h));
      // Squeezed about its middle, so its label can be as wide as it likes.
      const line = (l: () => Line) =>
        group(
          { x: 0, y: () => l().y, w: () => page().w, h: () => captions().size * 1.3, scale_x: SQUEEZE },
          label({
            text: () => l().text,
            x: () => -page().w,
            y: 0,
            w: () => page().w * 3,
            h: () => captions().size * 1.3,
            align: "center",
            size: () => captions().size,
            color: "#ffffff",
            class: "caption",
            outlines: () => [{ width: captions().outline, color: "#000000" }],
          }),
        );
      const seen = canvas(
        { x: 0, y: 0, w: () => box().w, h: () => box().h, page: () => [page().w, page().h] },
        image({ blob: () => picture().blob, turn: () => picture().turn, x: () => place().x, y: () => place().y, w: () => place().w, h: () => place().h }),
        // Letters of one line lie over the outline of the one before.
        layers(() => captions().lines, (l) => l.key, line, { x: 0, y: 0, w: () => page().w, h: () => page().h }),
      );
      sheet = seen;
      const glass = canvas({
        x: 0, y: 0, w: () => box().w, h: () => box().h,
        class: "glass",
        pan: true,
        bounds: () => [box().w, box().h],
        zoom_min: 1,
        zoom_max: MOST_ZOOM,
        view: () => viewOf(meme(), box().w, box().h),
        onView: (v: CanvasView) => change((m) => lookedAt(m, v, box().w, box().h)),
        focusable: true,
        onKey: (e) => {
          const by = ({ ArrowLeft: [-NUDGE, 0], ArrowRight: [NUDGE, 0], ArrowUp: [0, -NUDGE], ArrowDown: [0, NUDGE] } as Record<string, [number, number]>)[e.key];
          if (by) change((m) => nudged(m, ...by));
        },
      });
      return group({ w: () => box().w, h: () => box().h }, seen, glass);
    };
    const middle = vstack(
      { grow: 1, align: "center", justify: "center", gap: 10, class: "table" },
      each(() => (meme().picture ? [meme().picture!] : []), () => "picture", stage),
      vstack(
        { align: "center", gap: 6, hidden: () => meme().picture !== null },
        label({ text: "Pick a cat to begin", size: 22, weight: "bold" }),
        label({ text: "Or choose a photo, or paste a picture.", class: "muted" }),
      ),
      label({
        text: () => problem() || (busy() ? "Making it…" : told()) || (meme().zoom > 1 ? "Drag the picture to move it." : "Zoom in to crop the picture."),
        class: () => (problem() ? "err" : "hint"),
        hidden: () => meme().picture === null && !problem(),
      }),
    );

    const caption = (name: string, key: "top" | "bottom", placeholder: string) =>
      vstack(
        { gap: 5 },
        hstack(
          { align: "center" },
          label({ text: name, grow: 1 }),
          button({ label: "Lolify", class: "small", onClick: () => change((m) => ({ ...m, [key]: lolspeak(m[key]) })) }),
        ),
        textArea({ value: () => meme()[key], placeholder, h: 62, onChange: (text) => change((m) => ({ ...m, [key]: text })), onPaste: paste }),
      );
    const setting = (name: string, value: (m: Meme) => number, [min, max]: readonly [number, number], set: (m: Meme, v: number) => Meme) =>
      vstack({ gap: 4 }, label({ text: name }), slider({ value: () => value(meme()), min, max, step: 0.01, onChange: (v) => change((m) => set(m, v)) }));
    const panel = vstack(
      { w: PANEL, padding: 16, gap: 16, class: "panel" },
      caption("Top text", "top", "I can haz"),
      caption("Bottom text", "bottom", "cheezburger?"),
      setting("Zoom", (m) => m.zoom, [1, MOST_ZOOM], (m, zoom) => ({ ...m, zoom })),
      setting("Text size", (m) => m.size, [LEAST, MOST], (m, size) => ({ ...m, size })),
      setting("Outline", (m) => m.outline, [LEAST, MOST], (m, outline) => ({ ...m, outline })),
      hstack(
        { gap: 8, hidden: () => meme().picture === null },
        button({ icon: "image-down", label: "Save to Photos", class: "primary", grow: 1, onClick: () => void save() }),
        button({ icon: "copy", label: "Copy", onClick: () => void copy() }),
      ),
    );
    return vstack({ grow: 1, onPaste: paste, onCopy: () => void copy() }, hstack({ grow: 1, align: "stretch" }, cats, middle, panel), library.node);
  },
);
effect(() => setSize(main.size()));
