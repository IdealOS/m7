// What's printed of a sheet: the cells selected, or all that's in it, as they're shown.
// The system splits it into pages (see `PrintTable`), with what's frozen on each.

import type { printing } from "moxonkit";
import { type Area, placeOf, sizeOf } from "./address.ts";
import { blocksOf, sameArea } from "./blocks.ts";
import type { Ink, Mark } from "./chart.ts";
import { layChart } from "./charts.ts";
import { ALL, boxOf, colAt, type Drawn, drawn, edgesOf, ROW, type Rows, rowsIn, rowsOf, SIZE, tallOf } from "./layout.ts";
import { areaNamed, type Chart, extent, frozenOf, lineOf, lookOf, type Sheet, SIDES } from "./sheet.ts";
import type { Scalar } from "./values.ts";

/** How wide a page is inside its margins, upright and on its side, whichever of the usual
 * papers it is: A4's width, and Letter's height. */
const PAGE = { upright: 650, sideways: 912 };
/** How much smaller it's made to fit, unless it's asked for, and to stay upright. */
const SMALLEST = 0.5;
const SMALLER = 0.8;
/** The space beside a cell's text, as it's drawn. */
const PAD = 5;
const DANGER = "#b3261e";
/** A chart's colours on paper: those it has on a light screen. */
export const PAPER = {
  series: ["#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17", "#6a4ce2", "#ec4647"],
  grid: "#e7e7e7",
  axis: "#b4b4b4",
  surface: "#ffffff",
  text: "#000000",
  muted: "#5c5c5c",
} as const;

export interface How {
  /** Smaller, so that all the columns are on each page. */
  readonly fit: boolean;
  readonly sideways: boolean;
}

/** What to print: the lines of it, by their numbers on the sheet, and how many of the first
 * are those frozen, for each page. */
export interface Printed {
  readonly rows: readonly number[];
  readonly cols: readonly number[];
  readonly headRows: number;
  readonly headCols: number;
  /** The charts that are all on it, by their ids. */
  readonly charts: readonly string[];
}

const range = (from: number, to: number) => Array.from({ length: Math.max(0, to - from + 1) }, (_, i) => from + i);

/** Where a chart is on the sheet. */
const boxOfChart = (edges: readonly number[], c: Chart, rows: Rows) => {
  const at = boxOf(edges, areaNamed(c.at), rows);
  return { x: at.x + c.x, y: at.y + c.y, w: c.w, h: c.h };
};

/** All there is to see of `s`: what's in its cells, behind them, and where text goes on past
 * the last of them, and its charts. */
export function seen(s: Sheet, value: (name: string) => Scalar, inSight: Rows = ALL): Area | null {
  const filled = [...[...s.looks].filter(([, l]) => l.fill || SIDES.some((side) => l[side])).map(([name]) => placeOf(name)!), ...blocksOf(s.merged).all.map((b) => ({ row: b.bottom, col: b.right }))];
  const edges = edgesOf(s.widths, null);
  for (const c of s.charts.values()) {
    const b = boxOfChart(edges, c, inSight);
    filled.push({ row: inSight.at(inSight.down(b.y + b.h - 1)), col: colAt(edges, b.x + b.w - 1) });
  }
  if (!s.cells.size && !filled.length) return null;
  const used = extent(s);
  const all = filled.reduce((a, p) => ({ ...a, bottom: Math.max(a.bottom, p.row), right: Math.max(a.right, p.col) }), used);
  const end = drawn(s, value, edges, all).reduce((x, d) => (d.text === null ? x : Math.max(x, d.x + d.w + PAD)), edges[all.right + 1]!);
  return { ...all, right: Math.max(all.right, colAt(edges, end - 1)) };
}

/** What's printed with `a` selected: what there is in that, or the whole sheet if it's one
 * cell, with what's frozen before it, and without the rows out of sight. Null if there's
 * nothing. */
export function toPrint(s: Sheet, value: (name: string) => Scalar, a: Area, inSight: Rows): Printed | null {
  const all = seen(s, value, inSight);
  if (!all) return null;
  const block = blocksOf(s.merged).at(a.top, a.left);
  const area = sizeOf(a) > 1 && !(block && sameArea(a, block)) ? { ...a, bottom: Math.min(a.bottom, all.bottom), right: Math.min(a.right, all.right) } : all;
  if (area.top > area.bottom || area.left > area.right) return null;
  const heads = (axis: "row" | "col", first: number) => range(0, Math.min(frozenOf(s, axis), first) - 1);
  const before = heads("row", area.top).filter((r) => rowsIn(inSight, { ...area, top: r, bottom: r }).length > 0);
  const rows = [...before, ...rowsIn(inSight, area)];
  const cols = [...heads("col", area.left), ...range(area.left, area.right)];
  if (!rows.length) return null;
  const edges = edgesOf(s.widths, null);
  const whole = boxOf(edges, area, inSight);
  const charts = [...s.charts].filter(([, c]) => {
    const b = boxOfChart(edges, c, inSight);
    return b.x >= whole.x && b.y >= whole.y && b.x + b.w <= whole.x + whole.w && b.y + b.h <= whole.y + whole.h;
  });
  return { rows, cols, charts: charts.map(([id]) => id).sort(), headRows: rows.filter((r) => r < frozenOf(s, "row")).length, headCols: cols.filter((c) => c < frozenOf(s, "col")).length };
}

const widthsOf = (s: Sheet, p: Printed) => {
  const edges = edgesOf(s.widths, null);
  return p.cols.map((c) => edges[c + 1]! - edges[c]!);
};

/** How it's best printed, to begin with: made to fit unless it'd be too small to read, and
 * on its side if that's what it takes. */
export function howFor(s: Sheet, p: Printed): How {
  const wide = widthsOf(s, p).reduce((sum, w) => sum + w, 0);
  return { fit: wide * SMALLEST <= PAGE.sideways, sideways: wide * SMALLER > PAGE.upright };
}

/** It as the system prints it. */
export function tableOf(s: Sheet, value: (name: string) => Scalar, p: Printed, how: How): printing.PrintTable {
  const edges = edgesOf(s.widths, null);
  const tall = tallOf(s, value, edges);
  const rows = rowsOf(p.rows, tall);
  const cells: printing.PrintCell[] = [];
  const blocks = blocksOf(s.merged);
  /** `first` and `last` are the columns at the ends of those side by side it's drawn with. */
  const sides = new Map<string, { row: number; column: number; borders: Record<string, printing.PrintLine> }>();
  const put = (d: Drawn, first: number, last: number) => {
    // There are no faint lines to hide on paper.
    if (d.key[0] === "m") return;
    // A letter for what it is, then its name.
    const [whole, over] = d.key.slice(1).split("@") as [string, string?];
    const [name, line] = whole.split(":") as [string, string?];
    const { row, col } = placeOf(name)!;
    // On paper, it's all in the colour it starts in.
    if (over && Number(over) !== col) return;
    const side = SIDES.find((x) => x[0]!.toUpperCase() === d.key[0]);
    if (side) {
      const { width, color } = lineOf(lookOf(s, name)![side]!);
      const cell = sides.get(name) ?? { row: rows.place(row), column: p.cols.indexOf(col), borders: {} };
      cell.borders[side] = { width, ...(color ? { color } : {}) };
      return sides.set(name, cell);
    }
    const at = { row: rows.place(row), column: p.cols.indexOf(col) };
    if (d.text === null) {
      const b = blocks.at(row, col) ?? { top: row, left: col, bottom: row, right: col };
      for (const r of rowsIn(rows, b)) for (let c = Math.max(first, b.left); c <= Math.min(last, b.right); c++) cells.push({ row: rows.place(r), column: p.cols.indexOf(c), fill: d.color });
      return;
    }
    // Merged cells that begin in those before are drawn with them.
    if (col < first) return;
    // The lines of a cell come one after another, but for empty ones.
    const prior = cells.at(-1);
    if (line && prior?.text && prior.row === at.row && prior.column === at.column) {
      prior.text += `${"\n".repeat(Number(line) + 1 - prior.text.split("\n").length)}${d.text}`;
      return;
    }
    const reach = edges[col]! + d.w + 2 * PAD - 1;
    let span = 1;
    while (col + span <= last && edges[col + span]! < reach) span++;
    const color = d.color === "$danger" ? DANGER : d.color.startsWith("#") ? d.color : undefined;
    return cells.push({
      ...at,
      text: "\n".repeat(Number(line ?? 0)) + d.text,
      ...(span > 1 ? { span } : {}),
      ...(d.align === "left" ? {} : { align: d.align }),
      ...(d.bold ? { bold: true } : {}),
      ...(d.italic ? { italic: true } : {}),
      ...(color ? { color } : {}),
    });
  };
  // Each run of columns that are side by side on the sheet.
  let from = 0;
  p.cols.forEach((c, i) => {
    if (p.cols[i + 1] === c + 1) return;
    drawn(s, value, edges, { top: 0, bottom: p.rows.length - 1, left: p.cols[from]!, right: c }, null, rows).forEach((d) => put(d, p.cols[from]!, c));
    from = i + 1;
  });
  const tallRows = p.rows.flatMap((r, row) => (tall.has(r) ? [{ row, height: tall.get(r)! }] : []));
  const columns = widthsOf(s, p);
  const drawings = p.charts.flatMap((id) => {
    const c = s.charts.get(id);
    // It can have been deleted elsewhere since.
    if (!c) return [];
    const at = placeOf(c.at)!;
    return [drawingOf(s, value, c, rows, columns.slice(0, p.cols.indexOf(at.col)).reduce((sum, w) => sum + w, 0) + c.x, rows.top(rows.place(at.row)) + c.y)];
  });
  return { ...(drawings.length ? { drawings } : {}), columns, rows: p.rows.length, ...(tallRows.length ? { tallRows } : {}), rowHeight: ROW, textSize: SIZE, headRows: p.headRows, headColumns: p.headCols, fitWidth: how.fit, sideways: how.sideways, cells: [...cells, ...sides.values()] };
}

/** A chart as it's printed, `x` and `y` from the table's top left. */
function drawingOf(s: Sheet, value: (name: string) => Scalar, c: Chart, rows: Rows, x: number, y: number): printing.PrintDrawing {
  const ink = (i: Ink): string => (typeof i === "number" ? PAPER.series[i]! : PAPER[i]);
  const { marks } = layChart(s, value, c, rows);
  const shapes = marks.filter((m): m is Extract<Mark, { kind: "shape" }> => m.kind === "shape");
  const words = marks.filter((m): m is Extract<Mark, { kind: "words" }> => m.kind === "words");
  return {
    x,
    y,
    w: c.w,
    h: c.h,
    shapes: [
      { d: `M0.5 0.5H${c.w - 0.5}V${c.h - 0.5}H0.5Z`, fill: PAPER.surface, stroke: { width: 1, color: PAPER.axis } },
      ...shapes.map((m) => ({ d: m.d, ...(m.fill === undefined ? {} : { fill: ink(m.fill) }), ...(m.stroke === undefined ? {} : { stroke: { width: m.width ?? 1, color: ink(m.stroke) } }) })),
    ],
    words: words.map((m) => ({ x: m.x, y: m.y, w: m.w, text: m.text, size: m.size, align: m.align, color: ink(m.ink), ...(m.bold ? { bold: true } : {}) })),
  };
}
