// Where cells are: `B7` is column 1, row 6, counting from 0. A `$` before either part
// of one in a formula keeps that part as the formula is copied.

/** The size of a sheet. */
export const COLUMNS = 256;
export const ROWS = 10_000;

export interface Place {
  readonly row: number;
  readonly col: number;
}
/** A block of cells, its last row and column in it. */
export interface Area {
  readonly top: number;
  readonly left: number;
  readonly bottom: number;
  readonly right: number;
}

/** Column `col`'s letters: A to Z, then AA. */
export function letters(col: number): string {
  let out = "";
  for (let n = col + 1; n > 0; n = Math.floor((n - 1) / 26)) out = String.fromCharCode(65 + ((n - 1) % 26)) + out;
  return out;
}
/** The column with these letters, in either case. */
export function columnOf(text: string): number {
  let n = 0;
  for (const c of text.toUpperCase()) n = n * 26 + c.charCodeAt(0) - 64;
  return n - 1;
}

export const nameOf = (row: number, col: number): string => letters(col) + (row + 1);

/** The place `name` (`B7`) says, or null if there's none in a sheet. */
export function placeOf(name: string): Place | null {
  const m = /^([A-Z]{1,3})([1-9]\d{0,6})$/.exec(name);
  if (!m) return null;
  const at = { row: Number(m[2]) - 1, col: columnOf(m[1]!) };
  return at.row < ROWS && at.col < COLUMNS ? at : null;
}

/** The block with `a` and `b` at opposite corners. */
export const areaOf = (a: Place, b: Place): Area => ({
  top: Math.min(a.row, b.row),
  left: Math.min(a.col, b.col),
  bottom: Math.max(a.row, b.row),
  right: Math.max(a.col, b.col),
});
export const holds = (a: Area, row: number, col: number): boolean => row >= a.top && row <= a.bottom && col >= a.left && col <= a.right;
export const sizeOf = (a: Area): number => (a.bottom - a.top + 1) * (a.right - a.left + 1);
/** `B2:C9`, or `B2` for a block of one. */
export const areaName = (a: Area): string => {
  const from = nameOf(a.top, a.left);
  return sizeOf(a) === 1 ? from : `${from}:${nameOf(a.bottom, a.right)}`;
};
