// The dialog that takes a picture from Photos: the newest, as thumbnails.

import * as db from "./db.ts";
import type { Doc } from "./protocol.ts";
import { pictureOf, type Picture } from "./picture.ts";
import { signal } from "./signals.ts";
import { button, dialog, eachInRow, hstack, image, label, pressable, scroll, type UiNode } from "./ui.ts";

const MOST = 60;
const TILE = 118;

export function photoPicker(o: { onPick: (p: Picture, doc: Doc) => void; fail: (e: Error) => void }): { node: UiNode; show: () => void } {
  const [shown, setShown] = signal(false);
  const [photos, setPhotos] = signal<Doc[] | null>(null);
  const show = () => {
    setShown(true);
    db.query({ type: "Image", orderBy: [["$created", "desc"]], limit: MOST }).then(
      (found) => setPhotos(found.filter((d) => pictureOf(d.data))),
      (e: Error) => {
        setShown(false);
        o.fail(e);
      },
    );
  };
  const photo = (d: () => Doc) => {
    const picture = () => pictureOf(d().data);
    const thumb = () => (d().data.thumb as { $blob?: string } | undefined)?.$blob;
    return pressable(
      {
        label: () => String(d().data.caption || "Photo"),
        w: TILE,
        h: TILE,
        onClick: () => {
          const p = picture();
          setShown(false);
          if (p) o.onPick(p, d());
        },
      },
      image({ blob: () => thumb() ?? picture()?.blob ?? "", turn: () => picture()?.turn ?? 0, w: TILE, h: TILE, fit: "cover", radius: 6 }),
    );
  };
  const node = dialog(
    { hidden: () => !shown(), onCancel: () => setShown(false), gap: 10, padding: 16, w: 560 },
    label({ text: "Choose from Photos", size: 18, weight: "bold" }),
    scroll(
      { h: 340 },
      eachInRow(() => (shown() ? (photos() ?? []) : []), (d) => d.id, photo, { gap: 8, wrap: true }),
      label({ text: "There are no photos yet. Copy a picture anywhere and paste it here.", class: "muted", hidden: () => photos()?.length !== 0 }),
    ),
    hstack({ justify: "end" }, button({ label: "Cancel", onClick: () => setShown(false) })),
  );
  return { node, show };
}
