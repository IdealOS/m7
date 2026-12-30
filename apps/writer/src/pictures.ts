// The dialog that puts a picture in: the newest of the user's, as thumbnails.

import { button, db, dialog, eachInRow, hstack, image, label, pressable, scroll, signal, type Doc, type UiNode } from "@idealos/sdk";

export interface Chosen {
  blob: string;
  w: number;
  h: number;
}

const blobOf = (v: unknown): string | undefined => {
  const hash = typeof v === "object" && v !== null ? (v as { $blob?: unknown }).$blob : undefined;
  return typeof hash === "string" ? hash : undefined;
};
/** What to put in for an Image document. One turned on its side by its camera or in
 * Photos has the size it's shown at. */
export function chosen(data: Record<string, unknown>): Chosen | null {
  // A WebP or GIF goes in as its display copy, which can be drawn everywhere.
  const blob = blobOf(data.display) ?? blobOf(data.blob);
  const side = (v: unknown) => (typeof v === "number" && v > 0 ? v : 400);
  if (!blob) return null;
  const turned = !data.display && Number(data.orientation ?? 1) >= 5;
  const [w, h] = [side(data.width), side(data.height)];
  return turned ? { blob, w: h, h: w } : { blob, w, h };
}

const MOST = 60;

export function picturePicker(o: { onPick: (p: Chosen) => void; fail: (e: Error) => void }): { node: UiNode; show: () => void } {
  const [shown, setShown] = signal(false);
  const [images, setImages] = signal<Doc[] | null>(null);
  const show = () => {
    setShown(true);
    db.query({ type: "Image", orderBy: [["$created", "desc"]], limit: MOST }).then((found) => setImages(found.filter((d) => chosen(d.data))), (e: Error) => {
      setShown(false);
      o.fail(e);
    });
  };
  const node = dialog(
    { hidden: () => !shown(), onCancel: () => setShown(false), gap: 10, padding: 16, w: 560 },
    label({ text: "Insert Picture", size: 18, weight: "bold" }),
    scroll(
      { h: 340 },
      eachInRow(
        () => (shown() ? (images() ?? []) : []),
        (d) => d.id,
        (d) =>
          pressable(
            {
              label: String(d().data.caption ?? "") || "Picture", w: 122, h: 122,
              onClick: () => {
                setShown(false);
                o.onPick(chosen(d().data)!);
              },
            },
            image({ w: 118, h: 118, fit: "cover", blob: () => blobOf(d().data.thumb) ?? chosen(d().data)?.blob ?? "" }),
          ),
        { gap: 8, wrap: true },
      ),
      label({ text: () => (images() === null ? "" : "No pictures yet. Copy one anywhere and paste it in."), color: "$muted", hidden: () => (images() ?? []).length > 0 }),
    ),
    hstack({ justify: "end" }, button({ label: "Cancel", onClick: () => setShown(false) })),
  );
  return { node, show };
}
