// The charts on a sheet: each of a block of its cells, over the cells, and kept by an id.

import { type Area, areaName, areaOf, letters, nameOf, type Place, placeOf } from "./address.ts";
import { type ChartData, type Kind, KINDS, type Laid, laidOut, MOST_SERIES, nothing, type Series } from "./chart.ts";
import { type Rows, rowsIn, within } from "./layout.ts";
import { areaNamed, type Chart, lookOf, type Look, type Sheet, shown } from "./sheet.ts";
import { dateText, grouped, type Scalar } from "./values.ts";

/** What a chart's of, with the cells each part of it is in. */
export interface Charted extends ChartData {
  /** The cells that name what's along it, such as `A4:A10`. */
  readonly names: string | null;
  /** The cell each series' name is in, and the block its values are. */
  readonly cells: readonly { readonly name: string | null; readonly values: string }[];
}

/** The block someone typed, such as `a3:e10`, or null if it isn't one. */
export function areaTyped(text: string): Area | null {
  const ends = text.toUpperCase().replace(/[\s$]/g, "").split(":").map(placeOf);
  return ends.length < 3 && ends.every((p) => p !== null) ? areaOf(ends[0]!, ends.at(-1)!) : null;
}

/** The most points one can have along it. */
export const MOST_POINTS = 2000;

/** An axis' number: as the cells are written, but no longer than it has to be. */
function tickOf(look: Look | undefined): ChartData["tick"] {
  return (v, step) => {
    const { format, symbol = "$" } = look ?? {};
    if (format === "date") return dateText(v);
    if (format === "percent") return `${grouped(v * 100, Math.max(0, Math.min(6, -Math.floor(Math.log10(step * 100) + 1e-9))))}%`;
    const big = Math.max(Math.abs(v), step);
    if (big >= 1e15) return v.toExponential(0);
    const [by, letter] = big >= 1e12 ? [1e12, "T"] : big >= 1e9 ? [1e9, "B"] : big >= 1e6 ? [1e6, "M"] : big >= 10_000 ? [1000, "K"] : [1, ""];
    const places = Math.max(0, Math.min(10, -Math.floor(Math.log10(step / by) + 1e-9)));
    const text = `${v === 0 ? "0" : grouped(Math.abs(v) / by, places)}${v === 0 ? "" : letter}`;
    return `${v < 0 ? "-" : ""}${format === "money" ? symbol : ""}${text}`;
  };
}

/** What the cells in `a` are a chart of. The first column names the rows if it isn't
 * numbers, and the first row the columns. What there's less of, rows or columns, are its
 * series. Rows that are hidden aren't in it. Null if there are no numbers. */
export function dataOf(s: Sheet, value: (name: string) => Scalar, area: Area, rows: Rows): Charted | null {
  const a = within(s, area);
  let across = Array.from({ length: a.right - a.left + 1 }, (_, i) => a.left + i);
  let down = rowsIn(rows, a);
  const at = (row: number, col: number) => value(nameOf(row, col));
  const isDate = (row: number, col: number) => lookOf(s, nameOf(row, col))?.format === "date";
  const number = (row: number, col: number) => typeof at(row, col) === "number" && !isDate(row, col);
  const blank = (row: number, col: number) => at(row, col) === null || at(row, col) === "";
  const words = (row: number, col: number) => shown(at(row, col), lookOf(s, nameOf(row, col)));
  if (!down.length) return null;
  /** With nothing in the corner, numbers along the edges are names, such as years. */
  const corner = across.length > 1 && down.length > 1 && blank(down[0]!, across[0]!);
  const [first, head] = [across[0]!, down[0]!];
  const named = across.length > 1 && (corner || !down.slice(down.length > 1 ? 1 : 0).some((r) => number(r, first)));
  if (named) across = across.slice(1);
  const headed = down.length > 1 && (corner || (across.some((c) => !blank(head, c)) && !across.some((c) => number(head, c))));
  if (headed) down = down.slice(1);
  across = across.filter((c) => down.some((r) => number(r, c)));
  down = down.filter((r) => across.some((c) => number(r, c)) || (named && !blank(r, first)));
  if (!across.length || !down.length) return null;
  // Shares of a whole would be flat along the foot of a chart of anything else.
  const share = (row: number, col: number) => lookOf(s, nameOf(row, col))?.format === "percent";
  const shares = (cells: readonly Place[]) => cells.find((p) => number(p.row, p.col)) !== undefined && cells.every((p) => !number(p.row, p.col) || share(p.row, p.col));
  const sorted = (all: readonly Place[][]) => {
    const rest = all.filter((cells) => !shares(cells));
    return rest.length ? { kept: rest, out: all.filter(shares) } : { kept: all, out: [] };
  };
  const nameOfColumn = (c: number) => (headed && !blank(head, c) ? words(head, c) : `Column ${letters(c)}`);
  const nameOfRow = (r: number) => (named && !blank(r, first) ? words(r, first) : null);
  const make = (name: string, cells: readonly Place[]): Series => {
    const like = cells.find((p) => number(p.row, p.col));
    const look = like && lookOf(s, nameOf(like.row, like.col));
    return { name, values: cells.map((p) => (number(p.row, p.col) ? (at(p.row, p.col) as number) : null)), say: (v) => shown(v, look) };
  };
  const upright = across.length <= down.length;
  if (upright) down = down.slice(0, MOST_POINTS);
  const { kept, out } = sorted(upright ? across.map((col) => down.map((row) => ({ row, col }))) : down.filter((r) => across.some((c) => number(r, c))).map((row) => across.map((col) => ({ row, col }))));
  const name = ([p]: readonly Place[]) => (upright ? nameOfColumn(p!.col) : (nameOfRow(p!.row) ?? `Row ${p!.row + 1}`));
  const along = (row: number, col: number) => (upright ? areaName({ top: down[0]!, bottom: down.at(-1)!, left: col, right: col }) : areaName({ top: row, bottom: row, left: across[0]!, right: across.at(-1)! }));
  const nameIn = ([p]: readonly Place[]) => {
    const [row, col] = upright ? [head, p!.col] : [p!.row, first];
    return (upright ? headed : named) && !blank(row, col) ? nameOf(row, col) : null;
  };
  const like = kept[0]!.find((p) => number(p.row, p.col));
  return {
    labels: upright ? down.map((r, i) => nameOfRow(r) ?? String(i + 1)) : across.map(nameOfColumn),
    series: kept.slice(0, MOST_SERIES).map((cells) => make(name(cells), cells)),
    tick: tickOf(like && lookOf(s, nameOf(like.row, like.col))),
    ...(out.length ? { out: out.map(name) } : {}),
    names: (upright ? named : headed) ? along(head, first) : null,
    cells: kept.slice(0, MOST_SERIES).map((cells) => ({ name: nameIn(cells), values: along(cells[0]!.row, cells[0]!.col) })),
  };
}

/** What a chart's called: its own title, or that of what it's of if it's one thing. */
export const titleOf = (c: Chart, data: ChartData | null): string => c.title ?? (data && (c.kind === "pie" || data.series.length === 1) ? data.series[0]!.name : "");

/** `c` as it's drawn, at `w` by `h`. */
export function layChart(s: Sheet, value: (name: string) => Scalar, c: Chart, rows: Rows, w = c.w, h = c.h): Laid {
  const data = dataOf(s, value, areaNamed(c.of), rows);
  return data ? laidOut(c.kind, data, titleOf(c, data), w, h) : nothing(w, h, `There are no numbers in ${c.of}.`);
}

/** What kind is likely of most use for `data`: dates and long runs are lines. */
export function kindFor(s: Sheet, area: Area, data: ChartData): Kind {
  const first = nameOf(Math.min(area.top + 1, area.bottom), area.left);
  return data.labels.length > 24 || lookOf(s, first)?.format === "date" ? "line" : KINDS[0];
}
