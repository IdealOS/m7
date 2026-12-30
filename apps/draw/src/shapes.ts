// What a drawing is: shapes, in the order they're drawn. This is the Drawing document's
// data, read with care (another app or device may have written it), and the smallest
// patch from one state to the next. The shapes themselves are the SDK's.

import { patched, readShape, type Shape } from "../../../sdk/src/shapes.ts";

export * from "../../../sdk/src/shapes.ts";

/** The type of document a drawing is. */
export const DRAWING = "Drawing";
/** The most a Drawing's data may be, in characters: db takes documents to 1 MiB, and
 * its text isn't all ASCII. */
export const MAX_DATA = 900_000;

type Fields = Record<string, unknown>;

/** A Drawing's shapes, bottom one first. One that no order lists (another device made
 * it while this one reordered them) is on top. */
export function readDrawing(data: Fields): Shape[] {
  const all = (typeof data.shapes === "object" && data.shapes !== null ? data.shapes : {}) as Fields;
  const listed = Array.isArray(data.order) ? data.order.filter((id): id is string => typeof id === "string") : [];
  const ids = [...new Set([...listed, ...Object.keys(all).sort()])];
  return ids.map((id) => (Object.hasOwn(all, id) ? readShape(id, all[id]) : null)).filter((s) => s !== null);
}

/** The merge patch that makes a Drawing with shapes `was` have `now`: only what differs,
 * so edits of two shapes on two devices both stay. Null if nothing does. */
export function patchFor(was: readonly Shape[], now: readonly Shape[]): Fields | null {
  const { things: shapes, order } = patched(was, now);
  return shapes || order ? { ...(shapes ? { shapes } : {}), ...(order ? { order } : {}) } : null;
}

/** What a drawing is called where it has no title. */
export function titleOf(data: Fields): string {
  return typeof data.title === "string" && data.title.trim() ? data.title.trim() : "Untitled";
}
