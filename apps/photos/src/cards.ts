// A camera's card plugged in: finding the new photos on it, without any UI.
//
// A card is a USB drive (importd's `drives`) with a `DCIM` folder at its top,
// as every camera writes. Its photos are in folders under that (`100CANON`,
// `101_FUJI`). A photo is new when importd hasn't imported a file of its name
// and size (`browse` marks those): a guess for the count Photos offers, since
// importing goes by each file's contents and skips what's already stored.

import type { Entry, ImportStatus, Source, UsbDrive } from "@idealos/sdk";

/** Lists a folder of a source, as importd's `browse` does. */
export type Browse = (source: Source, path: string) => Promise<Entry[]>;

/** How deep under `DCIM` photos are looked for: cameras use one level. */
const DEPTH = 3;
/** Most folders looked in on one card, so a card full of folders doesn't take forever. */
const MAX_FOLDERS = 200;

/** The source a drive is imported from. */
export const sourceOf = (drive: UsbDrive): Source => ({ drive: { serial: drive.serial } });

/** A card's new photos, by their paths on it: what Photos offers to import. */
export interface Card {
  drive: UsbDrive;
  paths: string[];
}

/**
 * The new photos on `drive`, if it's a camera's card: none (`paths` empty)
 * when everything on it is imported already, null when it has no `DCIM`.
 */
export async function scanCard(drive: UsbDrive, browse: Browse): Promise<Card | null> {
  const source = sourceOf(drive);
  const top = await browse(source, "");
  const dcim = top.find((e) => e.kind === "folder" && e.name.toUpperCase() === "DCIM");
  if (!dcim) return null;
  const paths: string[] = [];
  const folders: [string, number][] = [[dcim.name, 1]];
  for (let looked = 0; folders.length > 0 && looked < MAX_FOLDERS; looked++) {
    const [folder, depth] = folders.shift()!;
    for (const e of await browse(source, folder)) {
      const path = `${folder}/${e.name}`;
      if (e.kind === "folder" && depth < DEPTH) folders.push([path, depth + 1]);
      else if (e.kind === "image" && !e.imported) paths.push(path);
    }
  }
  return { drive, paths };
}

/** What a card is called: its label, else "your camera's card". */
export const cardName = (drive: UsbDrive) => drive.label?.trim() || "your camera’s card";

/** The offer: "Import 312 new photos from CANON". */
export function offerText(card: Card): string {
  const n = card.paths.length;
  return `Import ${n} new ${n === 1 ? "photo" : "photos"} from ${cardName(card.drive)}`;
}

/** Where an import from a card is, for the bar over the grid. */
export type CardState =
  /** No card, or nothing new on it, or the offer was turned down. */
  | { kind: "none" }
  | { kind: "offer"; card: Card }
  | { kind: "importing"; card: Card; done: number; total: number }
  /** Finished: `changeSet` takes it back. */
  | { kind: "imported"; card: Card; imported: number; failed: number; changeSet?: number }
  | { kind: "failed"; card: Card; message: string };

/** The bar's words for `s`. */
export function stateText(s: CardState): string {
  switch (s.kind) {
    case "none":
      return "";
    case "offer":
      return offerText(s.card);
    case "importing":
      return s.total > 0 ? `Importing ${s.done} of ${s.total} from ${cardName(s.card.drive)}…` : `Importing from ${cardName(s.card.drive)}…`;
    case "imported": {
      const n = `Imported ${s.imported} ${s.imported === 1 ? "photo" : "photos"} from ${cardName(s.card.drive)}`;
      return s.failed > 0 ? `${n}; ${s.failed} couldn’t be read` : n;
    }
    case "failed":
      return `Couldn’t import from ${cardName(s.card.drive)}: ${s.message}`;
  }
}

/** The state after importd tells `status` of the import from `card`. */
export function following(card: Card, status: ImportStatus): CardState {
  if (status.running) return { kind: "importing", card, done: status.done, total: status.total };
  return {
    kind: "imported",
    card,
    imported: status.imported,
    failed: status.failed,
    ...(typeof status.change_set === "number" ? { changeSet: status.change_set } : {}),
  };
}
