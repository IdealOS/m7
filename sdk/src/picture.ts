// Pictures as `Image` documents have them, for the apps that take one from Photos.

export interface Picture {
  blob: string;
  /** Its size, the right way up. */
  w: number;
  h: number;
  /** Quarter turns clockwise it's drawn turned by, as Photos has it. */
  turn: number;
}

/** The hash in a document's `{$blob}`, if that's what `v` is. */
export const blobOf = (v: unknown): string | undefined => {
  const hash = typeof v === "object" && v !== null ? (v as { $blob?: unknown }).$blob : undefined;
  return typeof hash === "string" ? hash : undefined;
};
export const positive = (v: unknown): number | undefined => (typeof v === "number" && v > 0 ? v : undefined);

/** The picture in an `Image` document, as Photos shows it, if there is one. */
export function pictureOf(data: Record<string, unknown>): Picture | null {
  // A WebP or GIF has a copy that can be drawn, already upright.
  const display = blobOf(data.display);
  const blob = display ?? blobOf(data.blob);
  const [w, h] = [positive(data.width), positive(data.height)];
  if (!blob || !w || !h) return null;
  const turn = typeof data.turn === "number" ? ((data.turn % 4) + 4) % 4 : 0;
  // Its size is as its pixels are stored: on their side, for some cameras' photos.
  const sideways = (Number(data.orientation ?? 1) >= 5) !== (turn % 2 === 1);
  return sideways ? { blob, w: h, h: w, turn } : { blob, w, h, turn };
}
