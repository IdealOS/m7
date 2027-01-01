// The grid: cells on a canvas that the compositor scrolls, with the column letters and
// row numbers on two more that scroll along with it. Rows and columns kept in view are on
// others, beside it and over it. Only what's in sight, and some way
// past it, is drawn. What's typed is a draft, in the cell and in the bar above, until
// Enter, Tab or going elsewhere puts it in.

import {
  batch, type ColorPicker, canvas, canvasControl, canvasEach, type Clipboard, effect, group, hstack, type KeyEvent, label, memo, type PasteEvent, rect, setClipboard, signal, textControl, textField, type TrackEvent, type UiNode, untrack, vstack,
} from "moxonkit";
import { type Area, areaName, areaOf, COLUMNS, letters, nameOf, type Place, ROWS, sizeOf } from "./address.ts";
import { blocksOf, meets, sameArea, whole } from "./blocks.ts";
import { type Book, type BookPuts, called, cutTo, movedIn } from "./book.ts";
import { around, boxOf, colAt, type Drawn, drawn, edgesOf, jump, keptOf, onSheet, paneOf, partsOn, ROW, rowAt, type Rows, rowsIn, SIZE, summed, tallOf, toSum, usageFor, wantsCell, within, without } from "./layout.ts";
import type { Laid } from "./chart.ts";
import { type Box, chartHold, chartNode } from "./chartview.ts";
import { areaTyped, dataOf, kindFor, layChart, MOST_POINTS, titleOf } from "./charts.ts";
import { type Axis, type Chart, LARGEST, areaNamed, brought, cleared, type Clip, clipOf, draftOf, filled, frozenOf, joined, KEPT, lined, type Lined, type Lines, type Look, lookOf, MAX_HEIGHT, MAX_PLACES, MAX_WIDTH, MIN_HEIGHT, MIN_WIDTH, over as putOver, pasteArea, pasted, pastedText, type Puts, restyled, restyledColumns, rowsOf, type Sheet, shown, SMALLEST, split, textOfRows, typed, usedIn, widthOf } from "./sheet.ts";
import type { Store } from "./store.ts";
import { columnName, type Condition, type Filter, filtered, followedBy, held as heldTogether, NONE, sorted, tableAt, tableFor } from "./table.ts";
import { type Format, isFault, plain, reason } from "./values.ts";

/** The height of the column letters, and the width of the row numbers. */
const HEAD = 24;
const GUTTER = 52;
/** How near a column's edge a press takes hold of it. */
const NEAR = 5;
/** Two presses on a cell this close together open it, in ms. */
const TWICE = 400;
/** The most cells one edit may be of. */
const MOST = 50_000;

const ARROWS: Readonly<Record<string, readonly [rows: number, cols: number]>> = { ArrowUp: [-1, 0], ArrowDown: [1, 0], ArrowLeft: [0, -1], ArrowRight: [0, 1] };

export interface GridOptions {
  store: Store;
  picker: ColorPicker;
  /** The window's size, which the grid is no larger than. */
  room: () => { width: number; height: number };
  onProblem: (text: string) => void;
  /** Say what was done, for a while. */
  onSaid: (text: string) => void;
}
export interface Grid {
  node: UiNode;
  /** The name of what's selected, and what's in it as it's typed. */
  bar: UiNode;
  /** What the selected cell looks like. */
  look: () => Look;
  /** What to say about where the keyboard is: how a function is used, or what's wrong with a cell. */
  hint: () => string;
  /** What the numbers selected come to. */
  totals: () => string;
  /** What's selected, and the rows in sight. */
  selected: () => { area: Area; rows: Rows };
  /** How many rows and columns are selected. */
  counts: () => { rows: number; cols: number };
  focus: () => void;
  /** Put in what's being typed, if anything is. */
  commit: () => void;
  toggle: (what: "bold" | "italic" | "wrap") => void;
  align: (to: Look["align"]) => void;
  format: (to: Format | undefined, symbol?: string) => void;
  /** Show this many more digits after the point. */
  places: (more: number) => void;
  paint: (what: "color" | "fill", choose: boolean) => void;
  /** Put lines round the cells selected, or take them away. */
  borders: (where: Lined, line?: string) => void;
  /** Make one cell of those selected, or if it's merged, separate ones again. */
  merge: () => void;
  merged: () => boolean;
  plainLook: () => void;
  /** Put a chart of the cells selected beside them. */
  addChart: () => void;
  /** The chart that's selected, if one is. */
  chart: () => Chart | null;
  setChart: (to: { [K in keyof Chart]?: Chart[K] | undefined }) => void;
  removeChart: () => void;
  /** The cells it's of, as they're named. */
  chartCells: () => string;
  /** Have it be of those typed. */
  setChartCells: (text: string) => void;
  /** Have it be of the next ones dragged over, or not after all. */
  chooseCells: () => void;
  choosing: () => boolean;
  /** What it's called if it isn't given a title. */
  chartTitle: () => string;
  /** What of its cells it leaves out. */
  chartNote: () => string;
  insert: (axis: Axis, after: boolean) => void;
  removeLines: (axis: Axis) => void;
  /** Have the rows selected be as tall as their text needs again. */
  fitRows: () => void;
  /** Have the rows down to the last one selected, or the columns up to it, stay in view. */
  freeze: (axis: Axis) => void;
  /** Have everything scroll. */
  unfreeze: () => void;
  /** Whether some of it stays in view. */
  frozen: () => boolean;
  /** What `freeze` would keep in view, in words: `Rows 1 to 3`. */
  first: (axis: Axis) => string;
  fill: (across: boolean) => void;
  total: () => void;
  /** Put the selected rows, or the table's, in order by the column the keyboard's in. */
  sort: (down: boolean) => void;
  /** The rows shown of the sheet that's shown, if not all of them are to be. */
  filter: () => Filter | null;
  /** Have it be by the column the keyboard's in too. Returns the condition's id. */
  narrow: () => string | null;
  /** Have these be its conditions, and look at each row again. With none, show them all. */
  setConditions: (to: readonly Condition[]) => void;
  /** What the column a condition is of is called. */
  columnOf: (c: Condition) => string;
  selectAll: () => void;
  /** Show the sheet with this id. */
  turn: (tab: string) => void;
  /** Make an edit to the sheets themselves, then show the one with id `then`, if it's given. */
  change: (puts: (b: Book) => BookPuts | null, then?: string) => void;
  undo: () => void;
  redo: () => void;
}

const same = (a: Drawn, b: Drawn) => (Object.keys(a) as (keyof Drawn)[]).every((k) => a[k] === b[k]);
/** Which of the four panes of the grid: the one all of which scrolls, those with the columns
 * or the rows that stay, and the one with both. */
interface Pane {
  readonly top: boolean;
  readonly left: boolean;
}
const PANES: readonly Pane[] = [{ top: false, left: false }, { top: false, left: true }, { top: true, left: false }, { top: true, left: true }];
/** Whether it's whole rows or columns. */
const isLines = (a: Area) => (a.top === 0 && a.bottom === ROWS - 1) || (a.left === 0 && a.right === COLUMNS - 1);
const escaped = (t: string) => t.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
/** The last block copied here, to paste as the cells they were, and where it's from. */
let clip: (Clip & { readonly doc: string; readonly tab: string }) | null = null;

export function grid(o: GridOptions): Grid {
  const { store: s } = o;
  const views = PANES.map(() => canvasControl());
  /** The one that scrolls has the keyboard for them all. */
  const cells = views[0]!;
  const inCells = PANES.map(() => textControl());
  const inBar = textControl();

  // --- What's selected ----------------------------------------------------------------

  /** The cell that's active, and the corner of the selection across from it. */
  const [active, setActive] = signal<Place>({ row: 0, col: 0 });
  const [corner, setCorner] = signal<Place>({ row: 0, col: 0 });
  const blocks = memo(() => blocksOf(s.sheet().merged));
  /** All of any merged cells it takes some of, but for whole rows and columns: they're
   * selected to do something to just those. */
  const area = memo(() => {
    const a = areaOf(active(), corner());
    return isLines(a) ? a : whole(blocks(), a);
  }, sameArea);
  /** The cell at `p`, or the merged ones it's in. */
  const cellAt = (p: Place): Area => blocks().at(p.row, p.col) ?? { top: p.row, left: p.col, bottom: p.row, right: p.col };
  const firstAt = (p: Place): Place => {
    const { top, left } = untrack(() => cellAt(p));
    return { row: top, col: left };
  };
  /** What `a` is called: merged cells go by the first. */
  const naming = (a: Area) => (sameArea(a, cellAt({ row: a.top, col: a.left })) ? nameOf(a.top, a.left) : areaName(a));
  /** Select from `at` to `to`. Both change as one: what's selected on the way would be added up. */
  const select = (at: Place, to: Place) => batch(() => (setPicked(null), setChoosing(null), setActive(at), setCorner(to)));
  const activeName = () => nameOf(active().row, active().col);
  /** The column Enter goes back to after Tab has gone along a row. */
  let home: number | null = null;

  /** How each sheet's rows are filtered, by its id. */
  const [filters, setFilters] = signal<ReadonlyMap<string, Filter>>(new Map());
  const filter = memo(() => filters().get(s.tab()) ?? null);
  const hidden = memo(() => filter()?.hidden ?? NONE);
  /** The row that's `by` from `row`, of those in sight. */
  const along = (row: number, by: number) => {
    const seen = untrack(rows);
    return by === 0 ? row : seen.at(seen.place(row) + by);
  };
  /** The cell so many `down` and across from `p`, or from the merged ones it's in. */
  const step = (p: Place, down: number, cols: number): Place => {
    const [b, seen] = [untrack(() => cellAt(p)), untrack(rows)];
    return {
      row: down > 0 ? seen.at(seen.place(b.bottom + 1) + down - 1) : down < 0 ? seen.at(seen.place(b.top) + down) : p.row,
      col: cols > 0 ? b.right + cols : cols < 0 ? b.left + cols : p.col,
    };
  };
  const rowsOfArea = (a: Area) => rowsIn(untrack(rows), a);
  const setFilter = (tab: string, to: Filter | null) => {
    const all = new Map(untrack(filters));
    if (to) all.set(tab, to);
    else all.delete(tab);
    setFilters(all);
  };
  /** Have the filter go along with rows or columns put in or taken out. */
  const follow = (tab: string, l: Lines | undefined, back = false) => {
    const f = untrack(filters).get(tab);
    if (f && l) setFilter(tab, followedBy(f, l, back));
  };

  /** What was selected on each sheet when it was last shown. */
  const left = new Map<string, readonly [Place, Place]>();
  let showing = untrack(s.tab);
  /** Have what's selected be on the sheet that's shown now. */
  const turned = () => {
    const tab = untrack(s.tab);
    if (tab === showing) return;
    left.set(showing, [untrack(active), untrack(corner)]);
    showing = tab;
    home = null;
    const [at, to] = left.get(tab) ?? [{ row: 0, col: 0 }, { row: 0, col: 0 }];
    select(at, to);
    show(at);
  };

  const [live, setLive] = signal<{ col: number; w: number } | null>(null);
  const edges = memo(() => edgesOf(s.sheet().widths, live()), (a, b) => a.every((x, i) => x === b[i]));
  /** How tall the rows that aren't the usual height are. */
  const fitted = memo(() => tallOf(s.sheet(), s.value, edges()), (a, b) => a.size === b.size && [...a].every(([row, h]) => b.get(row) === h));
  /** The row being dragged taller, and how tall it is. */
  const [liveRow, setLiveRow] = signal<{ row: number; h: number } | null>(null);
  const tall = memo(() => (liveRow() ? new Map([...fitted(), [liveRow()!.row, liveRow()!.h]]) : fitted()));
  const rows = memo(() => without(hidden(), tall()));
  const kept = memo(() => keptOf(edges(), frozenOf(s.sheet(), "row"), frozenOf(s.sheet(), "col"), o.room(), rows()), (a, b) => a.rows === b.rows && a.cols === b.cols);
  /** How large what's kept in view is, which is where the rest starts. */
  const past = { x: () => edges()[kept().cols]!, y: () => rows().top(kept().rows) };
  /** Where on the sheet pane `p` starts. */
  const start = (p: Pane) => ({ x: p.left ? 0 : untrack(past.x), y: p.top ? 0 : untrack(past.y) });
  /** The pane cell `p` is in. */
  const holding = (p: Place) => {
    const k = untrack(kept);
    return (untrack(rows).place(p.row) < k.rows ? 2 : 0) + (p.col < k.cols ? 1 : 0);
  };
  /** The field in the cell the keyboard's in. */
  const inCell = () => inCells[holding(untrack(active))]!;
  const show = (p: Place) => {
    const b = boxOf(untrack(edges), untrack(() => cellAt(p)), untrack(rows));
    const pane = holding(p);
    const { x, y } = start(PANES[pane]!);
    views[pane]!.reveal(b.x - x, b.y - y, b.w + 1, b.h + 1);
  };
  const go = (to: Place, extend = false) => {
    const place = onSheet(to);
    const seen = untrack(rows);
    const there = { ...place, row: seen.at(seen.place(place.row)) };
    const at = extend ? there : firstAt(there);
    select(extend ? untrack(active) : at, at);
    show(at);
  };
  const selectArea = (a: Area) => {
    const seen = untrack(rows);
    const at = firstAt({ row: seen.at(seen.place(a.top)), col: a.left });
    select(at, { row: Math.max(at.row, a.bottom), col: a.right });
    show(at);
  };

  /** The chart that's selected. The keyboard's keys are for it until a cell is. */
  const [picked, setPicked] = signal<string | null>(null);
  const chart = memo(() => (picked() === null ? null : (s.sheet().charts.get(picked()!) ?? null)));
  /** The chart whose cells are to be dragged over, and those that have been. */
  const [choosing, setChoosing] = signal<{ id: string; area: Area | null } | null>(null);
  const chosen = () => (choosing()?.id === picked() ? choosing() : null);
  /** The cells the chart selected is of, or those being dragged over for it. */
  const chartCells = memo(() => chosen()?.area ?? (chart() && areaNamed(chart()!.of)), (a, b) => a === b || (!!a && !!b && sameArea(a, b)));
  /** Where the one being dragged is. */
  const [dragged, setDragged] = signal<{ id: string; x: number; y: number; w: number; h: number } | null>(null);
  /** The part of one that's pointed at. */
  const [overPart, setOverPart] = signal<{ id: string; spot: number } | null>(null);
  const boxOfChart = (id: string, c: Chart) => {
    const live = dragged();
    return live?.id === id ? live : restOfChart(c);
  };
  /** Where a chart is but for a drag of it that's going on. */
  const restOfChart = (c: Chart) => {
    const at = boxOf(edges(), areaNamed(c.at), rows());
    return { x: at.x + c.x, y: at.y + c.y, w: c.w, h: c.h };
  };

  // --- Changing it --------------------------------------------------------------------

  /** Make an edit of `puts`, or say why it can't be. */
  const put = (puts: () => Puts | null, over: number, run?: string): boolean =>
    putAll(() => {
      const p = puts();
      return p && { sheets: [[untrack(s.tab), p]] };
    }, over, run);
  /** The same, of any of the sheets. */
  const putAll = (puts: () => BookPuts | null, over: number, run?: string, lines?: Lines): boolean => {
    if (over > MOST) {
      o.onProblem(`That's ${over.toLocaleString("en")} cells. Select ${MOST.toLocaleString("en")} or fewer.`);
      return false;
    }
    const all = puts();
    if (all && s.edit(all, untrack(area), run, lines)) follow(untrack(s.tab), lines);
    o.onProblem("");
    return all !== null;
  };

  const [draft, setDraft] = signal<string | null>(null);
  const typing = () => draft() !== null;
  /** Whether it's typed in the bar, not in the cell. */
  let inTheBar = false;
  /** Whether it's typed over the cell, with the keyboard left where it was: every key then
   * comes the one way, in order, however quickly they're typed. The field gets the keyboard
   * to change what's there (F2, a double click, or a press in it). */
  let quick = false;
  /** What the field held when it was put in, until the keyboard has left it: what's typed
   * after that is for the next cell. */
  let held: string | null = null;
  /** The draft before the cells being pointed at, while they are. */
  let pointed: { before: string; from: Place } | null = null;

  const begin = (text: string) => {
    [inTheBar, quick, held, pointed] = [false, false, null, null];
    setDraft(text);
    show(untrack(active));
    edit();
  };
  /** Give the field the keyboard, `back` from its end. */
  const edit = (back = 0) => {
    quick = false;
    inCell().focus();
    inCell().select([...untrack(draft)!].length - back);
  };
  /** Have `text` be what's typed over the cell so far. */
  const typeOver = (text: string) => {
    if (!untrack(typing)) show(untrack(active));
    [inTheBar, quick, pointed] = [false, true, null];
    setDraft(text);
    // Its end stays in sight.
    inCell().select([...text].length);
  };
  const open = () => begin(draftOf(untrack(s.sheet).cells.get(untrack(activeName)), lookOf(untrack(s.sheet), untrack(activeName))));
  const cancel = () => {
    held = quick || inTheBar ? null : untrack(draft);
    setDraft(null);
    pointed = null;
    cells.focus();
  };
  const commit = () => {
    const text = untrack(draft);
    if (text === null) return;
    const [sheet, name] = [untrack(s.sheet), untrack(activeName)];
    held = quick || inTheBar ? null : text;
    setDraft(null);
    pointed = null;
    // Left as it was, it stays just what it was.
    if (text !== draftOf(sheet.cells.get(name), lookOf(sheet, name))) put(() => typed(sheet, name, text), 1);
  };
  /** Put in what's typed and go on from it. */
  const enter = (down: number, cols: number) => {
    commit();
    const { row, col } = untrack(active);
    if (cols !== 0) home ??= col;
    const to = step({ row, col }, down, cols);
    go(down !== 0 ? { ...to, col: home ?? col } : to);
    if (down !== 0) home = null;
    cells.focus();
  };

  const restyle = (to: (l: Look) => { [K in keyof Look]: Look[K] | undefined }, run?: string) => {
    commit();
    const all = untrack(area);
    // Whole columns are kept as that, unless it's only for the rows in sight.
    if (all.top === 0 && all.bottom === ROWS - 1 && !untrack(hidden).size) return void put(() => restyledColumns(untrack(s.sheet), all.left, all.right, to), 0, run);
    const a = within(untrack(s.sheet), all, 100);
    put(() => restyled(untrack(s.sheet), a, to, untrack(hidden)), sizeOf(a), run);
  };
  const lookNow = () => lookOf(untrack(s.sheet), untrack(activeName)) ?? {};
  const clear = () => put(() => cleared(untrack(s.sheet), untrack(area), untrack(hidden)), 0);

  const insert = (axis: Axis, after: boolean) => {
    commit();
    const a = untrack(area);
    const [first, last] = axis === "row" ? [a.top, a.bottom] : [a.left, a.right];
    const count = axis === "row" ? rowsOfArea(a).length : last - first + 1;
    const l = { axis, at: after ? last + 1 : first, count };
    if (!putAll(() => movedIn(untrack(s.book), untrack(s.tab), l), 0, undefined, l)) o.onProblem(`There's no room: what's in the last ${axis === "row" ? "rows" : "columns"} would be pushed off the sheet.`);
    else if (after) selectArea(axis === "row" ? { ...a, top: last + 1, bottom: Math.min(ROWS - 1, last + count) } : { ...a, left: last + 1, right: Math.min(COLUMNS - 1, last + count) });
    cells.focus();
  };
  const removeLines = (axis: Axis) => {
    commit();
    const a = untrack(area);
    const [first, last] = axis === "row" ? [a.top, a.bottom] : [a.left, a.right];
    // Those hidden stay.
    const keep = axis === "row" ? [...untrack(hidden)].filter((r) => r >= first && r <= last).sort((x, y) => x - y) : [];
    const l = { axis, at: first, count: first - last - 1, keep };
    putAll(() => movedIn(untrack(s.book), untrack(s.tab), l), 0, undefined, l);
    go({ row: a.top, col: a.left });
    cells.focus();
  };

  const putChart = (id: string, to: Chart | undefined, run?: string) => put(() => ({ charts: [[id, to]] }), 0, run);
  /** The fields that say a chart's corner is at `x`, `y` on the sheet. */
  const anchored = (x: number, y: number) => {
    const [all, seen] = [untrack(edges), untrack(rows)];
    const [col, row] = [colAt(all, x), rowAt(y, seen)];
    return { at: nameOf(row, col), x: Math.round(x - all[col]!), y: Math.round(y - seen.top(seen.place(row))) };
  };
  /** What a chart of `a` is of, and what that comes to: null if it has no numbers. */
  const charting = (a: Area) => {
    // One cell stands for the table it's in.
    const at = { row: a.top, col: a.left };
    const found = sameArea(a, cellAt(at)) ? table((sh, value) => tableAt(sh, value, at)) : null;
    const of = found ? { ...found.area, top: found.heading ?? found.area.top } : within(untrack(s.sheet), a);
    const data = table((sh, value) => dataOf(sh, value, of, rows()));
    return data && { of, data };
  };
  const addChart = () => {
    commit();
    const sheet = untrack(s.sheet);
    const found = charting(untrack(area));
    if (!found) return o.onProblem("There are no numbers here to chart. Select the cells with them, and the names beside them.");
    const { of: all, data } = found;
    const box = boxOf(untrack(edges), all, untrack(rows));
    const size = { w: 480, h: 300 };
    const end = untrack(edges).at(-1)!;
    const id = `c${Date.now().toString(36)}${Math.random().toString(36).slice(2, 6)}`;
    const place = anchored(Math.max(0, Math.min(box.x + box.w + 16, end - size.w)), box.y);
    if (!putChart(id, { kind: kindFor(sheet, all, data), of: areaName(all), ...place, ...size })) return;
    setPicked(id);
    reveal(id);
    cells.focus();
  };
  const reveal = (id: string) => {
    const c = untrack(s.sheet).charts.get(id);
    if (!c) return;
    const b = untrack(() => boxOfChart(id, c));
    const pane = holding(areaPlace(c.at));
    const { x, y } = start(PANES[pane]!);
    views[pane]!.reveal(b.x - x, b.y - y, b.w, b.h);
  };
  const areaPlace = (name: string): Place => ({ row: areaNamed(name).top, col: areaNamed(name).left });
  const setChart = (to: { [K in keyof Chart]?: Chart[K] | undefined }) => {
    const [id, c] = [untrack(picked), untrack(chart)];
    if (!id || !c) return;
    const next = Object.fromEntries(Object.entries({ ...c, ...to }).filter(([, v]) => v !== undefined)) as unknown as Chart;
    // A title's typed as one edit.
    putChart(id, next, "title" in to ? `title ${id}` : undefined);
  };
  const chartOf = (a: Area) => {
    const found = charting(a);
    if (!found) return o.onProblem(`There are no numbers in ${areaName(a)} to chart.`);
    setChart({ of: areaName(found.of) });
  };
  const removeChart = () => {
    const id = untrack(picked);
    setPicked(null);
    if (id) putChart(id, undefined);
  };
  let hold: { x: number; y: number } | null = null;
  /** `id` is dragged, or its corner is. What's heard is from a node that stays put till it's let go. */
  const onChart = (id: string) => (e: TrackEvent, corner: boolean) => {
    const c = untrack(s.sheet).charts.get(id);
    if (!c) return;
    if (e.phase === "start") {
      commit();
      batch(() => (setPicked(id), setChoosing(null)));
      cells.focus();
      hold = { x: e.x, y: e.y };
      return;
    }
    if (!hold) return;
    const b = untrack(() => restOfChart(c));
    const [x, y] = [e.x - hold.x, e.y - hold.y];
    const clamp = (n: number, low: number, high: number) => Math.round(Math.max(low, Math.min(high, n)));
    const to = corner
      ? { ...b, w: clamp(b.w + x, SMALLEST.w, LARGEST), h: clamp(b.h + y, SMALLEST.h, LARGEST) }
      : { ...b, x: clamp(b.x + x, 0, untrack(edges).at(-1)! - b.w), y: clamp(b.y + y, 0, untrack(rows).top(untrack(rows).count) - b.h) };
    if (e.phase === "move") return setDragged({ id, x: to.x, y: to.y, w: to.w, h: to.h });
    const moved = untrack(dragged) !== null;
    hold = null;
    // The edit goes in first, so it isn't drawn where it was in between.
    batch(() => {
      if (e.phase === "end" && moved) putChart(id, { ...c, ...anchored(to.x, to.y), w: to.w, h: to.h });
      setDragged(null);
    });
  };

  const freeze = (axis: Axis) => {
    commit();
    const a = untrack(area);
    const n = (axis === "row" ? a.bottom : a.right) + 1;
    const fits = untrack(() => keptOf(edges(), axis === "row" ? n : 0, axis === "col" ? n : 0, o.room(), rows()));
    const all = axis === "row" ? fits.rows === untrack(rows).place(n) : fits.cols === n;
    if (!all) o.onProblem(`There'd be no room left for the other ${axis === "row" ? "rows" : "columns"} to scroll in. Select fewer to keep in view.`);
    else put(() => ({ frozen: [[KEPT[axis], n]] }), 0);
    show(untrack(active));
    cells.focus();
  };
  const unfreeze = () => {
    commit();
    put(() => ({ frozen: [[KEPT.row, undefined], [KEPT.col, undefined]] }), 0);
    show(untrack(active));
    cells.focus();
  };

  const table = <T>(does: (sheet: Sheet, value: Store["value"]) => T): T => untrack(() => does(s.sheet(), s.value));
  const sort = (down: boolean) => {
    commit();
    cells.focus();
    const { row, col } = untrack(active);
    const t = table((sheet, value) => tableFor(sheet, value, untrack(area), { row, col }));
    const found = t ? rowsOfArea(t.area) : [];
    if (t && found.length > 1 && heldTogether(untrack(s.sheet), t.area)) return o.onProblem("There are merged cells over several of these rows. Split them first to sort.");
    if (!t || found.length < 2) return o.onProblem("There's nothing to sort here. Select a cell in a table, or the rows to sort.");
    const id = untrack(s.tab);
    const here = (name: string) => called(untrack(s.book), name) === id;
    const over = usedIn(untrack(s.sheet).cells, t.area, untrack(hidden)).length;
    if (!put(() => table((sheet, value) => sorted(sheet, value, t.area, found, col, down, here)), over)) return;
    const name = table((sheet, value) => columnName(sheet, value, t.heading, col));
    o.onSaid(`Rows ${found[0]! + 1} to ${found.at(-1)! + 1} are sorted by ${name}${untrack(hidden).size ? ", but for the hidden ones" : ""}.`);
  };

  const setConditions = (to: readonly Condition[]) => {
    const f = untrack(filter);
    if (!f) return;
    commit();
    setFilter(untrack(s.tab), to.length ? table((sheet, value) => filtered(sheet, value, f.at, to)) : null);
    // The keyboard goes to the nearest row over it that's in sight.
    const at = untrack(active);
    const seen = untrack(rows);
    if (untrack(hidden).has(at.row)) go({ ...at, row: seen.at(seen.place(at.row) - 1) });
    else show(at);
  };
  const narrow = (): string | null => {
    commit();
    const at = untrack(active);
    const f = untrack(filter);
    const t = table((sheet, value) => tableAt(sheet, value, f?.at ?? at));
    if (!t || at.col < t.area.left || at.col > t.area.right) {
      o.onProblem(f ? "This column isn't in the table that's filtered. Show all the rows first." : "There's no table here to filter. Select a cell in one.");
      return null;
    }
    o.onProblem("");
    const id = `f${Date.now()}`;
    const how = typeof table((_, value) => value(nameOf(at.row, at.col))) === "number" ? "is over" : "contains";
    if (!f) setFilter(untrack(s.tab), { at: { row: t.heading ?? t.area.top, col: t.area.left }, heading: t.heading !== null, conditions: [], hidden: NONE, of: 0 });
    setConditions([...(f?.conditions ?? []), { id, col: at.col, how, text: "" }]);
    return id;
  };

  // --- Copying ------------------------------------------------------------------------

  const copy = (cut: boolean) => {
    commit();
    const sheet = untrack(s.sheet);
    const a = within(sheet, untrack(area));
    if (sizeOf(a) > MOST) return o.onProblem("That's too many cells to copy at once.");
    const from = rowsOfArea(a);
    // What's cut is moved as a block, with nothing in it left behind unseen.
    if (cut && from.length < a.bottom - a.top + 1) return o.onProblem("There are hidden rows between these. Copy them instead, or show all the rows first.");
    const lines: string[][] = [];
    for (const r of from) {
      const row: string[] = [];
      for (let c = a.left; c <= a.right; c++) row.push(shown(untrack(() => s.value(nameOf(r, c))), lookOf(sheet, nameOf(r, c))));
      lines.push(row);
    }
    const text = textOfRows(lines);
    const html = `<table>${lines.map((r) => `<tr>${r.map((c) => `<td>${escaped(c)}</td>`).join("")}</tr>`).join("")}</table>`;
    const item: Clipboard = { text, html };
    clip = { ...clipOf(sheet, a, cut, text, from), doc: s.id, tab: untrack(s.tab) };
    setClipboard(item).catch((e: Error) => o.onProblem(`Couldn't copy: ${e.message}`));
    const { merged } = clip;
    if (cut) put(() => ({ ...cleared(sheet, a), looks: usedIn(sheet.looks, a).map((n) => [n, undefined] as const), merged: merged.map((b) => [nameOf(b.top, b.left), undefined] as const) }), 0);
  };
  const paste = (e: PasteEvent) => {
    if (quick && untrack(typing)) return typeOver(untrack(draft)! + e.text.trim().replace(/\s*\n\s*/g, " "));
    commit();
    const sheet = untrack(s.sheet);
    const last = clip?.text === e.text ? clip : null;
    // Cells cut from another spreadsheet, or a sheet that's gone, are copied here.
    const mine = last?.cut && (last.doc !== s.id || !untrack(s.book).tabs.has(last.tab)) ? { ...last, cut: false } : last;
    if (!mine && e.text === "") return;
    const text = mine ? null : rowsOf(e.text);
    const [tall, wide] = mine ? [mine.rows.length, mine.area.right - mine.area.left + 1] : [text!.length, Math.max(...text!.map((r) => r.length))];
    const a = within(sheet, untrack(area));
    // Merged cells are one to paste in.
    const at = sameArea(a, untrack(one)) ? { ...a, bottom: a.top, right: a.left } : a;
    // What was cut goes in one place, and once: after that it's as if it was copied there.
    const seen = untrack(rows);
    const top = seen.place(at.top);
    // It goes in the rows in sight, so it's by how far down they are.
    const over = pasteArea(tall, wide, mine?.cut ? { ...at, top, bottom: top, right: at.left } : { ...at, top, bottom: Math.max(top, seen.place(at.bottom + 1) - 1) });
    const into = rowsOfArea({ ...over, top: seen.at(over.top), bottom: seen.at(over.bottom) });
    const to = { ...over, top: into[0]!, bottom: into.at(-1)! };
    if (mine?.cut && into.length < to.bottom - to.top + 1) return o.onProblem("There are hidden rows in the way. Show all the rows first.");
    const tab = untrack(s.tab);
    const good = mine?.cut
      ? putAll(() => cutTo(untrack(s.book), mine, mine.tab, tab, { row: to.top, col: to.left }), sizeOf(to))
      : put(() => putOver(sheet, mine ? pasted(mine, to, into) : pastedText(sheet, text!, over, into), to, mine ? brought(mine, to, into) : tall * wide === 1 ? null : []), sizeOf(over));
    if (!good) return;
    if (mine?.cut) clip = { ...clipOf(sheet, to, false, mine.text), doc: s.id, tab };
    selectArea(to);
  };

  // --- Keys ---------------------------------------------------------------------------

  const move = (down: number, cols: number, e: KeyEvent) => {
    home = null;
    const from = untrack(e.mods.shift ? corner : active);
    const b = untrack(() => cellAt(from));
    const edge = { row: down > 0 ? b.bottom : from.row, col: cols > 0 ? b.right : from.col };
    go(e.mods.logo || e.mods.ctrl ? jump(untrack(s.sheet).cells, edge, down, cols, untrack(rows)) : step(from, down, cols), e.mods.shift);
  };
  const onKey = (e: KeyEvent) => {
    const arrow = ARROWS[e.key];
    held = null;
    if (e.key === "Tab") return enter(0, e.mods.shift ? -1 : 1);
    const letter = [...e.key].length === 1 && !e.mods.logo && !e.mods.ctrl;
    const mine = untrack(picked);
    if (mine && untrack(chart)) {
      if (e.key === "Backspace" || e.key === "Delete") return removeChart();
      if (arrow) {
        const b = untrack(() => boxOfChart(mine, chart()!));
        const by = e.mods.shift ? 1 : 8;
        setChart(anchored(Math.max(0, b.x + arrow[1] * by), Math.max(0, b.y + arrow[0] * by)));
        return reveal(mine);
      }
      if (e.key === "Escape" && untrack(chosen)) return void setChoosing(null);
      batch(() => (setPicked(null), setChoosing(null)));
      if (e.key === "Escape") return;
    }
    if (untrack(typing)) {
      if (e.key === "Escape") cancel();
      else if (e.key === "Enter") enter(e.mods.shift ? -1 : 1, 0);
      else if (!quick) {
        if (arrow && arrow[0] !== 0) enter(arrow[0], 0);
        // Typed before the field had the keyboard.
        else if (letter) {
          setDraft(untrack(draft)! + e.key);
          inCell().select([...untrack(draft)!].length);
        }
      } else if (letter) typeOver(untrack(draft)! + e.key);
      else if (e.key === "Backspace") typeOver([...untrack(draft)!].slice(0, -1).join(""));
      else if (e.key === "F2") edit();
      // Back into a formula, to change it.
      else if (e.key === "ArrowLeft" && untrack(draft)!.startsWith("=")) edit(1);
      else if (arrow) {
        commit();
        move(...arrow, e);
      }
      return;
    }
    if (arrow) return move(...arrow, e);
    const page = Math.max(1, Math.floor(o.room().height / ROW) - 10);
    const at = untrack(e.mods.shift ? corner : active);
    if (e.key === "Enter" || e.key === "F2") open();
    else if (e.key === "Backspace" || e.key === "Delete") clear();
    else if (e.key === "PageUp" || e.key === "PageDown") go({ ...at, row: along(at.row, e.key === "PageUp" ? -page : page) }, e.mods.shift);
    else if (e.key === "Home") go({ row: e.mods.logo || e.mods.ctrl ? 0 : at.row, col: 0 }, e.mods.shift);
    else if (e.key === "End") {
      const used = within(untrack(s.sheet), { top: 0, left: 0, bottom: ROWS - 1, right: COLUMNS - 1 });
      go({ row: e.mods.logo || e.mods.ctrl ? used.bottom : at.row, col: used.right }, e.mods.shift);
    } else if (e.key === "Escape") go(untrack(active));
    else if (letter) typeOver(e.key);
  };

  // --- The pointer --------------------------------------------------------------------

  let pressed = { at: 0, name: "" };
  let selecting = false;
  /** Where on the sheet something is, that's `at` along a pane or its letters or numbers. A
   * drag from what's `still` goes on into what's been scrolled up to it. */
  const placeAt = (axis: "x" | "y", still: boolean, at: number) => {
    const from = untrack(past[axis]);
    return !still ? at + from : at < from ? at : at + untrack(view)[axis];
  };
  /** The cell a drag over those for a chart began in. */
  let choseFrom: Place | null = null;
  const onTrack = (p: Pane) => (e: TrackEvent) => {
    const at = { row: rowAt(placeAt("y", p.top, e.y), untrack(rows)), col: colAt(untrack(edges), placeAt("x", p.left, e.x)) };
    const forChart = untrack(chosen);
    if (e.phase === "start") choseFrom = forChart ? at : null;
    if (choseFrom) {
      if (!forChart) return;
      const a = areaOf(choseFrom, at);
      if (e.phase === "start" || e.phase === "move") return setChoosing({ id: forChart.id, area: a });
      batch(() => {
        if (e.phase === "end") chartOf(a);
        setChoosing(null);
      });
      return;
    }
    if (e.phase === "start") {
      const text = untrack(draft);
      if (text !== null && (wantsCell(text) || pointed)) {
        // A second cell clicked takes the first one's place.
        pointed = { before: pointed ? pointed.before : text, from: at };
      } else {
        commit();
        cells.focus();
        home = null;
        const { row, col } = firstAt(at);
        const twice = Date.now() - pressed.at < TWICE && pressed.name === nameOf(row, col);
        pressed = { at: Date.now(), name: nameOf(row, col) };
        selecting = !twice;
        go(at, e.add_to_selection);
        if (twice) open();
        return;
      }
    }
    if (pointed && untrack(typing)) {
      if (e.phase !== "cancel") setDraft(pointed.before + untrack(() => naming(whole(blocks(), areaOf(pointed!.from, at)))));
      if (e.phase === "move") return;
      if (quick) return cells.focus();
      const typedIn = inTheBar ? inBar : inCell();
      typedIn.focus();
      typedIn.select(untrack(draft)!.length * 2);
      return;
    }
    if (selecting && e.phase === "move" && (at.row !== untrack(corner).row || at.col !== untrack(corner).col)) go(at, true);
    if (e.phase === "end" || e.phase === "cancel") selecting = false;
  };
  /** The first of the lines selected by a drag along the letters or the numbers. */
  let line = 0;
  let sizing: { col: number; from: number; w: number } | null = null;
  const onLetters = (still: boolean) => (e: TrackEvent) => {
    const x = placeAt("x", still, e.x);
    const at = colAt(untrack(edges), x);
    if (e.phase === "start") {
      commit();
      cells.focus();
      const all = untrack(edges);
      const col = all[at + 1]! - x <= NEAR ? at : at > (still ? 0 : untrack(kept).cols) && x - all[at]! <= NEAR ? at - 1 : null;
      sizing = col === null ? null : { col, from: e.x, w: widthOf(untrack(s.sheet), col) };
      line = e.add_to_selection ? untrack(active).col : at;
    }
    if (sizing) {
      const { col, from, w } = sizing;
      const width = Math.round(Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, w + e.x - from)));
      if (e.phase === "start" || e.phase === "move") return setLive({ col, w: width });
      setLive(null);
      sizing = null;
      if (e.phase === "cancel") return;
      // Whole columns selected are sized as one.
      const a = untrack(area);
      const many = a.top === 0 && a.bottom === ROWS - 1 && col >= a.left && col <= a.right;
      const cols = many ? Array.from({ length: a.right - a.left + 1 }, (_, i) => a.left + i) : [col];
      if (width !== w) put(() => ({ widths: cols.map((c) => [letters(c), width] as const) }), 0);
      return;
    }
    select({ row: 0, col: line }, { row: ROWS - 1, col: at });
  };
  /** All the rows selected, if they're whole and `row` is one of them, or only that. */
  const rowsWith = (row: number): number[] => {
    const a = untrack(area);
    return a.left === 0 && a.right === COLUMNS - 1 && row >= a.top && row <= a.bottom ? rowsOfArea(a) : [row];
  };
  const setHeights = (to: readonly number[], h: number | undefined) => put(() => ({ heights: to.map((r) => [String(r + 1), h] as const) }), to.length);
  let tallening: { row: number; from: number; h: number; twice: boolean } | null = null;
  const onNumbers = (still: boolean) => (e: TrackEvent) => {
    const y = placeAt("y", still, e.y);
    const at = rowAt(y, untrack(rows));
    if (e.phase === "start") {
      commit();
      cells.focus();
      const all = untrack(rows);
      const i = all.place(at);
      // The edge under it, or the one over it.
      const edge = all.top(i + 1) - y <= NEAR ? i : i > (still ? 0 : untrack(kept).rows) && y - all.top(i) <= NEAR ? i - 1 : null;
      if (edge !== null) {
        const row = all.at(edge);
        const twice = Date.now() - pressed.at < TWICE && pressed.name === `row ${row}`;
        pressed = { at: Date.now(), name: `row ${row}` };
        tallening = { row, from: e.y, h: all.top(edge + 1) - all.top(edge), twice };
      }
      line = e.add_to_selection ? untrack(active).row : at;
    }
    if (tallening) {
      const { row, from, h, twice } = tallening;
      const height = Math.round(Math.max(MIN_HEIGHT, Math.min(MAX_HEIGHT, h + e.y - from)));
      if (e.phase === "start" || e.phase === "move") return setLiveRow({ row, h: height });
      tallening = null;
      // A drag isn't the first click of two.
      if (height !== h) pressed = { at: 0, name: "" };
      // The edit goes in first, so it isn't drawn as it was in between.
      batch(() => {
        // One clicked twice goes by its text again.
        if (e.phase === "end" && (height !== h || twice)) setHeights(rowsWith(row), height === h ? undefined : height);
        setLiveRow(null);
      });
      return;
    }
    select({ row: line, col: 0 }, { row: at, col: COLUMNS - 1 });
  };
  const selectAll = () => {
    commit();
    select({ row: 0, col: 0 }, { row: ROWS - 1, col: COLUMNS - 1 });
    cells.focus();
  };

  // --- Drawing it ---------------------------------------------------------------------

  const [view, setView] = signal({ x: 0, y: 0 });
  /** Where it's been scrolled to, once what's come meanwhile is heard: only the last place
   * matters, and drawing each on the way would leave a quick scroll blank for longer. */
  let latest: { x: number; y: number } | null = null;
  const scrolled = (v: { x: number; y: number }) => {
    if (!latest) setTimeout(() => {
      if (latest) setView(latest);
      latest = null;
    }, 0);
    latest = { x: v.x, y: v.y };
  };
  /** Its rows are by how far down they are. */
  const ready = memo(() => around(edges(), view().x + past.x(), view().y + past.y(), o.room().width, o.room().height, rows()), sameArea);
  const right = () => edges()[COLUMNS]!;
  const bottom = () => rows().top(rows().count);
  const range = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => from + i);

  /** The cell that's active, with any it's merged with. */
  const one = memo((): Area => cellAt(active()), sameArea);
  /** The cell being typed in is as wide as what's typed, up to a point, and no wider than its pane. */
  const wide = () => {
    const box = boxOf(edges(), one());
    const most = active().col < kept().cols ? past.x() - box.x + 1 : 480;
    return Math.max(box.w + 1, Math.min(most, (draft()?.length ?? 0) * 8 + 24));
  };
  /** Where that is, while there is one. */
  const field = memo(() => (typing() ? { ...active(), to: edges()[active().col]! + wide() - 1 } : null), (a, b) => a?.row === b?.row && a?.col === b?.col && a?.to === b?.to);
  const inPane = memo(() => (rows().place(active().row) < kept().rows ? 2 : 0) + (active().col < kept().cols ? 1 : 0));
  type Item = { readonly key: string; readonly make?: () => UiNode; readonly piece?: Drawn };
  /** The charts that some of is in sight. */
  const inSight = memo(() => {
    const a = boxOf(edges(), { ...ready(), top: rows().at(ready().top), bottom: rows().at(ready().bottom) }, rows());
    const k = { x: past.x(), y: past.y() };
    const seen = (b: Box) => (b.x < k.x || (b.x < a.x + a.w && b.x + b.w > a.x)) && (b.y < k.y || (b.y < a.y + a.h && b.y + b.h > a.y));
    return [...s.sheet().charts].sort(([a], [b]) => (a < b ? -1 : 1)).filter(([id, c]) => seen(boxOfChart(id, c)) || seen(restOfChart(c))).map(([id]) => id);
  }, (a, b) => a.join() === b.join());
  /** What's drawn in each pane, each one that's as it was the very same, so it isn't sent again. */
  const drawnIn = PANES.map((p) => {
    let before = new Map<string, Drawn>();
    return memo(() => {
      const all = drawn(s.sheet(), s.value, edges(), paneOf(ready(), kept(), p.top, p.left), field(), rows()).map((d) => {
        const was = before.get(d.key);
        return was && same(was, d) ? was : d;
      });
      before = new Map(all.map((d) => [d.key, d]));
      return all;
    });
  });

  /** The cells of one pane. What's on it is drawn from its own first cell. */
  const pane = (p: Pane, index: number) => {
    const from = { x: () => (p.left ? 0 : past.x()), y: () => (p.top ? 0 : past.y()) };
    const size = { w: () => (p.left ? past.x() : right() - past.x()), h: () => (p.top ? past.y() : bottom() - past.y()) };
    const block = (a: () => Area, props: Parameters<typeof rect>[0]) => {
      const at = memo(() => boxOf(edges(), a(), rows()));
      return rect({ x: () => at().x - from.x(), y: () => at().y - from.y(), w: () => at().w + 1, h: () => at().h + 1, color: "transparent", ...props });
    };
    /** What's over the cells: the edges of what's kept in view, the selection, what hears the
     * pointer, and the field typed in. */
    const over: readonly Item[] = [
      ...(p.left ? [{ key: "side", make: () => rect({ x: past.x, y: 0, w: 1, h: () => size.h() + 1, class: "edge" }) }] : []),
      ...(p.top ? [{ key: "foot", make: () => rect({ x: 0, y: past.y, w: () => size.w() + 1, h: 1, class: "edge" }) }] : []),
      { key: "selected", make: () => block(area, { class: "selected", hidden: () => sameArea(area(), one()) }) },
      { key: "active", make: () => block(one, { class: "active" }) },
      { key: "charted", make: () => block(() => chartCells() ?? one(), { class: "charted", hidden: () => !chartCells() }) },
      { key: "pointer", make: () => rect({ x: 0, y: 0, w: size.w, h: size.h, color: "transparent", onTrack: onTrack(p) }) },
      {
        key: "field",
        make: () =>
          textField({
            x: () => boxOf(edges(), one()).x - from.x(), y: () => boxOf(edges(), one(), rows()).y - from.y(), w: wide, h: ROW + 1, size: SIZE, class: "field", hidden: () => !typing() || inPane() !== index, value: () => draft() ?? "", control: inCells[index]!,
            onChange: (v) => {
              if (held !== null) return v.startsWith(held) ? typeOver(v.slice(held.length)) : undefined;
              if (!untrack(typing)) return;
              [inTheBar, quick, pointed] = [false, false, null];
              setDraft(v);
            },
            onSubmit: () => enter(1, 0),
          }),
      },
    ];
    const mine = memo(() => paneOf(ready(), kept(), p.top, p.left), sameArea);
    const lines = memo((): Item[] => {
      const a = mine();
      if (a.bottom < a.top || a.right < a.left) return [];
      const [x, w] = [() => edges()[mine().left]! - from.x(), () => edges()[mine().right + 1]! - edges()[mine().left]!];
      const [y, h] = [() => rows().top(mine().top) - from.y(), () => rows().top(mine().bottom + 1) - rows().top(mine().top)];
      return [
        ...range(a.top, a.bottom).map((r) => ({ key: `r${r}`, make: () => rect({ x, y: () => rows().top(Math.min(r + 1, rows().count)) - from.y(), w, h: 1, class: "line" }) })),
        ...range(a.left, a.right).map((c) => ({ key: `c${c}`, make: () => rect({ x: () => edges()[c + 1]! - from.x(), y, w: 1, h, class: "line" }) })),
      ];
    });
    const drawnPiece = (d: () => Drawn): UiNode => {
      const [x, y] = [() => d().x - from.x(), () => d().y - from.y()];
      if (d().text === null) return rect({ x, y, w: () => d().w, h: () => d().h, color: () => d().color });
      const text = (x: () => number, y: () => number) => label({ x, y: () => y() + 4, w: () => d().w, h: ROW - 7, text: () => d().text!, size: SIZE, color: () => d().color, align: () => d().align, weight: () => (d().bold ? "bold" : "normal"), class: () => (d().italic ? "italic" : ""), truncate: true });
      // Whether it's in parts is in its key, so it stays so.
      if (!d().part) return text(x, y);
      return group({ x: () => d().part!.x - from.x(), y, w: () => d().part!.w, h: ROW, clip: true }, text(() => d().x - d().part!.x, () => 0));
    };
    const wrapped = memo(() => {
      // Text in a column that's kept in view runs on into those after it.
      const more = p.left ? [] : drawnIn[index + 1]!().filter((d) => d.text !== null && d.x + d.w > past.x());
      // Merged cells over the edge are in both already.
      const mine = new Set(more.length ? drawnIn[index]!().map((d) => d.key) : []);
      return [...drawnIn[index]!(), ...more.filter((d) => !mine.has(d.key))].map((piece): Item => ({ key: piece.key, piece }));
    });
    /** Each pane draws what of a chart is on it, and hears what's pressed of it where it was before a
     * drag: a drag goes on while the node that hears it is there, so not if that left with the chart. */
    const charts = memo(() =>
      inSight().flatMap((id): Item[] => {
        const c = s.sheet().charts.get(id);
        if (!c) return [];
        const on = partsOn(p, { x: past.x(), y: past.y() }, boxOfChart(id, c), restOfChart(c));
        const part = (where: (c: Chart) => Box, make: (box: () => Box, laid: () => Laid) => UiNode) => () => {
          let last = untrack(s.sheet).charts.get(id)!;
          const c = memo(() => (last = s.sheet().charts.get(id) ?? last));
          const box = memo(() => where(c()), (a, b) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h);
          const size = memo(() => ({ w: box().w, h: box().h }), (a, b) => a.w === b.w && a.h === b.h);
          return make(() => ({ ...box(), x: box().x - from.x(), y: box().y - from.y() }), memo(() => layChart(s.sheet(), s.value, c(), rows(), size().w, size().h)));
        };
        const selected = () => picked() === id;
        const live = (c: Chart) => boxOfChart(id, c);
        return [
          ...(on.drawn ? [{ key: `chart ${id}`, make: part(live, (box, laid) => chartNode({ box, laid, selected, over: () => (overPart()?.id === id ? overPart()!.spot : null) })) }] : []),
          ...(on.held ? [{ key: `hold ${id}`, make: part(restOfChart, (box, laid) => chartHold({ box, laid, selected, onDrag: onChart(id), onOver: (spot, is) => setOverPart((was) => (is ? { id, spot } : was?.id === id && was.spot === spot ? null : was)) })) }] : []),
        ];
      }), (a, b) => a.length === b.length && a.every((x, i) => x.key === b[i]!.key));
    return canvasEach<Item>(
      () => [...lines(), ...wrapped(), ...over, ...charts()],
      (x) => x.key,
      (x) => {
        const first = untrack(x);
        if (first.make) return first.make();
        const piece = memo(() => x().piece!);
        return drawnPiece(piece);
      },
      {
        ...(p.left ? { w: () => still(past.x()) } : { grow: 1, link_x: "x" }),
        ...(p.top ? {} : { link_y: "y" }),
        h: "fill", bounds: () => [size.w() + 1, size.h() + 1], zoom_min: 1, zoom_max: 1, control: views[index]!, class: "cells", tabKey: true, onKey,
        ...(index === 0 ? { focusable: true, onCopy: () => copy(false), onCut: () => copy(true), onPaste: paste, onView: scrolled } : {}),
      },
    );
  };
  /** How much room what's kept in view has, with the line after it. */
  const still = (n: number) => (n ? n + 1 : 0);
  /** The letters or the numbers, of the lines that are `kept` in view or of the rest. */
  const heads = (axis: Axis, stays: boolean) => {
    const col = axis === "col";
    const on = (n: number) => () => (col ? n >= area().left && n <= area().right : n >= area().top && n <= area().bottom);
    const from = () => (stays ? 0 : col ? past.x() : past.y());
    const long = () => (stays ? (col ? past.x() : past.y()) : (col ? right() : bottom()) - from());
    const mine = memo(() => {
      const a = paneOf(ready(), kept(), stays, stays);
      return col ? range(a.left, a.right) : range(a.top, a.bottom).map((i) => rows().at(i));
    });
    return canvasEach(
      () => ["back", ...mine().map(String), "pointer"],
      (k) => k,
      (k) => {
        const key = untrack(k);
        const all = { x: 0, y: 0, w: col ? long : GUTTER, h: col ? HEAD : long };
        if (key === "back") return rect({ ...all, class: "head" });
        if (key === "pointer") return rect({ ...all, color: "transparent", onTrack: (col ? onLetters : onNumbers)(stays) });
        const n = Number(key);
        const lit = memo(on(n));
        const w = () => (col ? edges()[n + 1]! - edges()[n]! : GUTTER);
        // One for the whole of a head: its back, its edge and its name in a stack.
        return vstack(
          { x: () => (col ? edges()[n]! - from() : 0), y: () => (col ? 0 : rows().top(rows().place(n)) - from()), w: () => w() + (col ? 1 : 0), h: () => (col ? HEAD : rows().top(Math.min(rows().place(n) + 1, rows().count)) - rows().top(rows().place(n)) + 1), justify: "center", class: () => (lit() ? "name lit" : "name") },
          label({ text: col ? letters(n) : String(n + 1), size: 12, align: "center", w: "fill", class: () => (lit() ? "lettering bright" : "lettering") }),
        );
      },
      col
        ? { ...(stays ? { w: () => still(long()) } : { grow: 1, link_x: "x" }), h: HEAD, bounds: () => [long() + 1, HEAD], zoom_min: 1, zoom_max: 1 }
        : { ...(stays ? {} : { link_y: "y" }), w: GUTTER, h: "fill", bounds: () => [GUTTER, long() + 1], zoom_min: 1, zoom_max: 1 },
    );
  };
  const [rest, sides, tops, both] = PANES.map(pane) as [UiNode, UiNode, UiNode, UiNode];
  // Those with nothing in them have no size, but are there to scroll along with the rest.
  const node = vstack(
    { grow: 1 },
    hstack({ h: HEAD }, canvas({ w: GUTTER, h: HEAD, page: [GUTTER, HEAD] }, rect({ x: 0, y: 0, w: GUTTER, h: HEAD, class: "head", onClick: selectAll })), heads("col", true), heads("col", false)),
    hstack({ h: () => still(past.y()) }, heads("row", true), both, tops),
    hstack({ grow: 1 }, heads("row", false), sides, rest),
  );

  const nowTyped = memo(() => draft() ?? draftOf(s.sheet().cells.get(activeName()), lookOf(s.sheet(), activeName())));
  const bar = hstack(
    {
      gap: 8, padding: [5, 10], align: "center", class: "bar line-under", tabKey: true,
      // A chart's own bar is in its place, so the grid stays where it is under the pointer.
      hidden: () => chart() !== null,
      onKey: (e) => {
        if (e.key === "Escape") cancel();
        else if (e.key === "Tab") enter(0, e.mods.shift ? -1 : 1);
      },
    },
    label({ text: () => naming(area()).replace(new RegExp(`^([A-Z]+)1:([A-Z]+)${ROWS}$`), "$1:$2"), w: 92, align: "center", truncate: true, class: "where" }),
    textField({
      grow: 1, value: nowTyped, control: inBar, class: "formula", placeholder: "Text, a number, or = and a formula",
      onChange: (v) => {
        [inTheBar, quick, held, pointed] = [true, false, null, null];
        setDraft(v);
      },
      onSubmit: () => enter(1, 0),
    }),
  );

  // The one shown can go, too, if it's deleted elsewhere: what was being typed goes with it.
  effect(() => {
    if (s.tab() === showing) return;
    untrack(() => {
      setDraft(null);
      pointed = null;
      turned();
    });
  });
  /** Show the sheet `e` was made on, with what was selected for it. */
  const back = (e: { tab: string; area: Area; lines?: Lines | undefined } | null, undoing: boolean) => {
    if (!e) return;
    follow(e.tab, e.lines, undoing);
    s.show(e.tab);
    turned();
    if (untrack(s.tab) === e.tab) selectArea(e.area);
  };

  /** What the chart that's selected is of. */
  const charted = memo(() => (chart() ? dataOf(s.sheet(), s.value, areaNamed(chart()!.of), rows()) : null));
  const hint = () => {
    const text = draft();
    if (text !== null) return usageFor(text) ?? "";
    const v = s.value(activeName());
    return isFault(v) ? `${v.code} ${reason(v)}` : "";
  };
  const totals = memo(() => {
    const a = area();
    if (sameArea(a, one())) return "";
    const { sum, numbers, count } = summed(s.value, usedIn(s.sheet().cells, a, hidden()));
    if (count === 0) return "";
    const tidy = (n: number) => plain(Number(n.toPrecision(12)));
    return [...(numbers ? [`Sum ${tidy(sum)}`, `Average ${tidy(sum / numbers)}`] : []), `Count ${count}`].join("    ");
  });

  return {
    node,
    bar,
    look: () => lookOf(s.sheet(), activeName()) ?? {},
    hint,
    totals,
    selected: () => ({ area: area(), rows: rows() }),
    counts: () => ({ rows: rowsIn(rows(), area()).length, cols: area().right - area().left + 1 }),
    focus: () => cells.focus(),
    commit,
    toggle: (what) => {
      const on = lookNow()[what] ? undefined : true;
      restyle((l) => ({ ...l, [what]: on }));
    },
    align: (to) => restyle((l) => ({ ...l, align: lookNow().align === to ? undefined : to })),
    format: (to, symbol) => restyle((l) => ({ ...l, format: to, symbol, places: undefined })),
    places: (more) => {
      const { format, places } = lookNow();
      const v = untrack(() => s.value(untrack(activeName)));
      const have = places ?? (format === "money" ? 2 : format || typeof v !== "number" ? 0 : (plain(v).split(".")[1]?.length ?? 0));
      restyle((l) => ({ ...l, places: Math.max(0, Math.min(MAX_PLACES, have + more)) }));
    },
    paint: (what, choose) => {
      if (!choose) return restyle((l) => ({ ...l, [what]: undefined }));
      commit();
      // Each time it's opened is one edit, however many colours are tried.
      const run = `${what} ${Date.now()}`;
      o.picker.open(lookNow()[what] ?? (what === "fill" ? "#fff3bf" : "#1971c2"), (c) => restyle((l) => ({ ...l, [what]: c }), run));
    },
    borders: (where, line) => {
      commit();
      const a = within(untrack(s.sheet), untrack(area));
      put(() => lined(untrack(s.sheet), a, rowsOfArea(a), where, line), sizeOf(a));
    },
    merge: () => {
      commit();
      cells.focus();
      const [sheet, a] = [untrack(s.sheet), untrack(area)];
      if (untrack(blocks).all.some((b) => meets(a, b))) return void put(() => split(sheet, a), 0);
      if (sizeOf(a) === 1) return o.onProblem("Select the cells to merge.");
      if (isLines(a)) return o.onProblem("Select just the cells to merge, not whole rows or columns.");
      if (rowsOfArea(a).length < a.bottom - a.top + 1) return o.onProblem("There are hidden rows between these. Show all the rows first.");
      const { puts, lost } = joined(sheet, a);
      if (!put(() => puts, sizeOf(a))) return;
      select(firstAt({ row: a.top, col: a.left }), { row: a.bottom, col: a.right });
      if (lost) o.onSaid(`Merged cells hold one value. ${lost === 1 ? "The other one is" : `The other ${lost} are`} gone: undo to have ${lost === 1 ? "it" : "them"} back.`);
    },
    merged: () => sizeOf(one()) > 1,
    plainLook: () => restyle(() => ({})),
    addChart,
    chart,
    setChart,
    removeChart,
    chartTitle: () => (chart() ? titleOf({ ...chart()!, title: undefined } as Chart, charted()) : ""),
    chartCells: () => (chartCells() ? areaName(chartCells()!) : ""),
    setChartCells: (text) => {
      const a = areaTyped(text);
      if (!a) return o.onProblem("Type the first and last of its cells, such as A3:E10.");
      chartOf(a);
      cells.focus();
    },
    chooseCells: () => {
      const id = untrack(picked);
      setChoosing(untrack(chosen) || !id ? null : { id, area: null });
      cells.focus();
    },
    choosing: () => chosen() !== null,
    chartNote: () => {
      const [c, d] = [chart(), charted()];
      if (!c || !d) return "";
      if (d.out) return `${d.out.length > 3 ? `${d.out.length} of them are` : `${d.out.join(" and ")} ${d.out.length > 1 ? "are" : "is"}`} in percent, so not in it.`;
      const of = areaNamed(c.of);
      const [long, short] = [Math.max(of.bottom - of.top, of.right - of.left), Math.min(of.bottom - of.top, of.right - of.left)];
      return d.labels.length === MOST_POINTS && long > MOST_POINTS ? `It shows the first ${MOST_POINTS.toLocaleString("en")}.` : c.kind === "pie" && d.series.length > 1 ? `A pie shows one of them: ${d.series[0]!.name}.` : d.series.length === 8 && short > 8 ? "It shows the first 8 of them." : "";
    },
    insert,
    removeLines,
    fitRows: () => setHeights(rowsOfArea(untrack(area)), undefined),
    freeze,
    unfreeze,
    frozen: () => s.sheet().frozen.size > 0,
    first: (axis) => {
      const [name, last] = axis === "row" ? ["Row", String(area().bottom + 1)] : ["Column", letters(area().right)];
      const one = axis === "row" ? "1" : "A";
      return last === one ? `${name} ${one}` : `${name}s ${one} to ${last}`;
    },
    fill: (across) => {
      commit();
      const a = within(untrack(s.sheet), untrack(area));
      put(() => filled(untrack(s.sheet), a, across, rowsOfArea(a)), sizeOf(a));
    },
    total: () => {
      commit();
      const a = untrack(() => toSum(s.value, active()));
      begin(a ? `=SUM(${areaName(a)})` : "=SUM(");
    },
    sort,
    filter,
    narrow,
    setConditions,
    columnOf: (c) => columnName(s.sheet(), s.value, filter()?.heading ? filter()!.at.row : null, c.col),
    selectAll,
    turn: (tab) => {
      commit();
      s.show(tab);
      turned();
      cells.focus();
    },
    change: (puts, then) => {
      commit();
      const p = puts(untrack(s.book));
      if (p) s.edit(p, untrack(area));
      if (then !== undefined) s.show(then);
      turned();
      cells.focus();
    },
    undo: () => {
      if (untrack(typing)) return cancel();
      back(s.undo(), true);
    },
    redo: () => {
      back(s.redo(), false);
    },
  };
}
