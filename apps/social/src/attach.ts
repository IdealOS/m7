// The pictures part of the composer: a row for each with a box to describe it
// in, and making the files that are posted. Each is drawn again on a canvas and
// exported, which turns it upright, makes it small enough for Bluesky, and
// leaves behind what a photo's file says about where and when it was taken.

import { type AppWindow, button, canvas, each, eachInRow, group, hstack, image, scroll, signal, textArea, type UiNode, untrack, vstack } from "moxonkit";
import type { Picture } from "../../../sdk/src/picture.ts";
import { type Attached, MOST_ALT, MOST_BYTES, MOST_PICTURES, type Sent, triesFor, type Try, withPicture } from "./pictures.ts";

const TILE = 64;
const ROW = TILE + 8;

export interface Pictures {
  list: () => readonly Attached[];
  add: (picture: Picture, sharp: boolean) => void;
  clear: () => void;
  /** Make the files to post. */
  make: () => Promise<Sent[]>;
  /** The rows, and the canvas files are made from. */
  nodes: UiNode[];
}

export function pictures(o: { window: () => AppWindow; say: (problem: string) => void }): Pictures {
  const [list, setList] = signal<readonly Attached[]>([]);
  const [making, setMaking] = signal<{ picture: Picture; as: Try } | null>(null);
  let sheet: UiNode | undefined;
  let made = 0;

  const add = (picture: Picture, sharp: boolean) => {
    const next = withPicture(untrack(list), { key: String(made++), picture, sharp, alt: "" });
    o.say(next.full ? `A post takes at most ${MOST_PICTURES} pictures.` : "");
    setList(next.list);
  };

  const file = async (a: Attached): Promise<Sent> => {
    for (const as of triesFor(a)) {
      setMaking({ picture: a.picture, as });
      const { blob, bytes, left_out } = await o.window().exportCanvas(sheet!, { format: as.format });
      if (left_out.length > 0) throw new Error("A picture couldn’t be read.");
      if (bytes <= MOST_BYTES) return { blob, w: as.w, h: as.h, alt: a.alt.trim() };
    }
    throw new Error("A picture is too big for Bluesky.");
  };
  const make = async () => {
    const out: Sent[] = [];
    try {
      for (const a of untrack(list)) out.push(await file(a));
    } finally {
      setMaking(null);
    }
    return out;
  };

  const row = (a: () => Attached) =>
    hstack(
      { gap: 10, align: "center", h: ROW },
      image({ blob: () => a().picture.blob, turn: () => a().picture.turn, w: TILE, min_w: TILE, h: TILE, fit: "cover", radius: 6 }),
      textArea({
        grow: 1,
        w: 0,
        min_w: 0,
        h: TILE,
        placeholder: "Describe it for people who can’t see it",
        value: () => a().alt,
        onChange: (alt) => setList((now) => now.map((x) => (x.key === a().key ? { ...x, alt: [...alt].slice(0, MOST_ALT).join("") } : x))),
      }),
      button({ icon: "x", label: "Remove", class: "flat", onClick: () => setList((now) => now.filter((x) => x.key !== a().key)) }),
    );
  const page = (picture: Picture, { w, h }: Try): UiNode =>
    (sheet = canvas({ x: 0, y: 0, w: 10, h: 10, page: [w, h] }, image({ x: 0, y: 0, w, h, blob: picture.blob, turn: picture.turn })));

  return {
    list,
    add,
    clear: () => setList([]),
    make,
    nodes: [
      // Two show whole, and the rest scroll, so there's room left to write.
      scroll({ h: () => Math.min(list().length, 2.5) * ROW, hidden: () => list().length === 0 }, each(() => [...list()], (a) => a.key, row)),
      group(
        { x: 0, y: 0, w: 0, h: 0, clip: true, hidden: () => making() === null },
        each(
          () => {
            const m = making();
            return m ? [m] : [];
          },
          (m) => `${m.picture.blob} ${m.picture.turn} ${m.as.format} ${m.as.w}`,
          (m) => page(untrack(m).picture, untrack(m).as),
        ),
      ),
    ],
  };
}

/** The pictures of something posted, in a row. */
export const postedRow = (sent: () => readonly Sent[]): UiNode =>
  vstack(
    { hidden: () => sent().length === 0 },
    eachInRow(() => [...sent()], (p) => p.blob, (p) => image({ blob: () => p().blob, w: TILE, h: TILE, fit: "cover", radius: 6 }), { gap: 6 }),
  );
