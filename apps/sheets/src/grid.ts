// The grid: cells on a canvas that the compositor scrolls, with the column letters and
// row numbers on two more that scroll along with it. Only what's in sight, and some way
// past it, is drawn. What's typed is a draft, in the cell and in the bar above, until
// Enter, Tab or going elsewhere puts it in.

import {
  type ColorPicker, canvas, canvasControl, canvasEach, type Clipboard, effect, hstack, type KeyEvent, label, memo, type PasteEvent, rect, setClipboard, signal, textControl, textField, type TrackEvent, type UiNode, untrack, vstack,
} from "moxonkit";
import { type Area, areaName, areaOf, COLUMNS, letters, nameOf, type Place, ROWS, sizeOf } from "./address.ts";
import { type Book, type BookPuts, cutTo, movedIn } from "./book.ts";
import { around, boxOf, colAt, type Drawn, drawn, edgesOf, jump, onSheet, ROW, rowAt, SIZE, summed, toSum, usageFor, wantsCell, within } from "./layout.ts";
import { type Axis, cleared, type Clip, clipOf, draftOf, filled, type Look, MAX_PLACES, MAX_WIDTH, MIN_WIDTH, pasteArea, pasted, pastedText, type Puts, restyled, rowsOf, shown, textOfRows, typed, usedIn, widthOf } from "./sheet.ts";
import type { Store } from "./store.ts";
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
  /** How many rows and columns are selected. */
  counts: () => { rows: number; cols: number };
  focus: () => void;
  /** Put in what's being typed, if anything is. */
  commit: () => void;
  toggle: (what: "bold" | "italic") => void;
  align: (to: Look["align"]) => void;
  format: (to: Format | undefined, symbol?: string) => void;
  /** Show this many more digits after the point. */
  places: (more: number) => void;
  paint: (what: "color" | "fill", choose: boolean) => void;
  plainLook: () => void;
  insert: (axis: Axis, after: boolean) => void;
  removeLines: (axis: Axis) => void;
  fill: (across: boolean) => void;
  total: () => void;
  selectAll: () => void;
  /** Show the sheet with this id. */
  turn: (tab: string) => void;
  /** Make an edit to the sheets themselves, then show the one with id `then`, if it's given. */
  change: (puts: (b: Book) => BookPuts | null, then?: string) => void;
  undo: () => void;
  redo: () => void;
}

const same = (a: Drawn, b: Drawn) => (Object.keys(a) as (keyof Drawn)[]).every((k) => a[k] === b[k]);
const equalArea = (a: Area, b: Area) => a.top === b.top && a.left === b.left && a.bottom === b.bottom && a.right === b.right;
const escaped = (t: string) => t.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");
/** The last block copied here, to paste as the cells they were, and where it's from. */
let clip: (Clip & { readonly doc: string; readonly tab: string }) | null = null;

export function grid(o: GridOptions): Grid {
  const { store: s } = o;
  const cells = canvasControl();
  const [inCell, inBar] = [textControl(), textControl()];

  // --- What's selected ----------------------------------------------------------------

  /** The cell that's active, and the corner of the selection across from it. */
  const [active, setActive] = signal<Place>({ row: 0, col: 0 });
  const [corner, setCorner] = signal<Place>({ row: 0, col: 0 });
  const area = memo(() => areaOf(active(), corner()), equalArea);
  const activeName = () => nameOf(active().row, active().col);
  /** The column Enter goes back to after Tab has gone along a row. */
  let home: number | null = null;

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
    setActive(at);
    setCorner(to);
    show(at);
  };

  const [live, setLive] = signal<{ col: number; w: number } | null>(null);
  const edges = memo(() => edgesOf(s.sheet().widths, live()), (a, b) => a.every((x, i) => x === b[i]));
  const show = (p: Place) => {
    const b = boxOf(untrack(edges), { top: p.row, left: p.col, bottom: p.row, right: p.col });
    cells.reveal(b.x, b.y, b.w + 1, b.h + 1);
  };
  const go = (to: Place, extend = false) => {
    const at = onSheet(to);
    if (!extend) setActive(at);
    setCorner(at);
    show(at);
  };
  const selectArea = (a: Area) => {
    setActive({ row: a.top, col: a.left });
    setCorner({ row: a.bottom, col: a.right });
    show({ row: a.top, col: a.left });
  };

  // --- Changing it --------------------------------------------------------------------

  /** Make an edit of `puts`, or say why it can't be. */
  const put = (puts: () => Puts | null, over: number, run?: string): boolean =>
    putAll(() => {
      const p = puts();
      return p && { sheets: [[untrack(s.tab), p]] };
    }, over, run);
  /** The same, of any of the sheets. */
  const putAll = (puts: () => BookPuts | null, over: number, run?: string): boolean => {
    if (over > MOST) {
      o.onProblem(`That's ${over.toLocaleString("en")} cells. Select ${MOST.toLocaleString("en")} or fewer.`);
      return false;
    }
    const all = puts();
    if (all) s.edit(all, untrack(area), run);
    o.onProblem("");
    return all !== null;
  };

  const [draft, setDraft] = signal<string | null>(null);
  const typing = () => draft() !== null;
  /** Whether it's typed in the bar, not in the cell. */
  let inTheBar = false;
  /** The draft before the cells being pointed at, while they are. */
  let pointed: { before: string; from: Place } | null = null;

  const begin = (text: string) => {
    inTheBar = false;
    pointed = null;
    setDraft(text);
    show(untrack(active));
    inCell.focus();
    inCell.select(text.length * 2);
  };
  const open = () => begin(draftOf(untrack(s.sheet).cells.get(untrack(activeName)), untrack(s.sheet).looks.get(untrack(activeName))));
  const cancel = () => {
    setDraft(null);
    pointed = null;
    cells.focus();
  };
  const commit = () => {
    const text = untrack(draft);
    if (text === null) return;
    const [sheet, name] = [untrack(s.sheet), untrack(activeName)];
    setDraft(null);
    pointed = null;
    // Left as it was, it stays just what it was.
    if (text !== draftOf(sheet.cells.get(name), sheet.looks.get(name))) put(() => typed(sheet, name, text), 1);
  };
  /** Put in what's typed and go on from it. */
  const enter = (rows: number, cols: number) => {
    commit();
    const { row, col } = untrack(active);
    if (cols !== 0) home ??= col;
    go(rows !== 0 ? { row: row + rows, col: home ?? col } : { row, col: col + cols });
    if (rows !== 0) home = null;
    cells.focus();
  };

  const restyle = (to: (l: Look) => { [K in keyof Look]: Look[K] | undefined }, run?: string) => {
    commit();
    const a = within(untrack(s.sheet), untrack(area), 100);
    put(() => restyled(untrack(s.sheet), a, to), sizeOf(a), run);
  };
  const lookNow = () => untrack(s.sheet).looks.get(untrack(activeName)) ?? {};
  const clear = () => put(() => cleared(untrack(s.sheet), untrack(area)), 0);

  const insert = (axis: Axis, after: boolean) => {
    commit();
    const a = untrack(area);
    const [first, last] = axis === "row" ? [a.top, a.bottom] : [a.left, a.right];
    const count = last - first + 1;
    if (!putAll(() => movedIn(untrack(s.book), untrack(s.tab), axis, after ? last + 1 : first, count), 0)) o.onProblem(`There's no room: what's in the last ${axis === "row" ? "rows" : "columns"} would be pushed off the sheet.`);
    else if (after) selectArea(axis === "row" ? { ...a, top: last + 1, bottom: Math.min(ROWS - 1, last + count) } : { ...a, left: last + 1, right: Math.min(COLUMNS - 1, last + count) });
    cells.focus();
  };
  const removeLines = (axis: Axis) => {
    commit();
    const a = untrack(area);
    const [first, last] = axis === "row" ? [a.top, a.bottom] : [a.left, a.right];
    putAll(() => movedIn(untrack(s.book), untrack(s.tab), axis, first, first - last - 1), 0);
    go({ row: a.top, col: a.left });
    cells.focus();
  };

  // --- Copying ------------------------------------------------------------------------

  const copy = (cut: boolean) => {
    commit();
    const sheet = untrack(s.sheet);
    const a = within(sheet, untrack(area));
    if (sizeOf(a) > MOST) return o.onProblem("That's too many cells to copy at once.");
    const rows: string[][] = [];
    for (let r = a.top; r <= a.bottom; r++) {
      const row: string[] = [];
      for (let c = a.left; c <= a.right; c++) row.push(shown(untrack(() => s.value(nameOf(r, c))), sheet.looks.get(nameOf(r, c))));
      rows.push(row);
    }
    const text = textOfRows(rows);
    const html = `<table>${rows.map((r) => `<tr>${r.map((c) => `<td>${escaped(c)}</td>`).join("")}</tr>`).join("")}</table>`;
    const item: Clipboard = { text, html };
    clip = { ...clipOf(sheet, a, cut, text), doc: s.id, tab: untrack(s.tab) };
    setClipboard(item).catch((e: Error) => o.onProblem(`Couldn't copy: ${e.message}`));
    if (cut) put(() => ({ ...cleared(sheet, a), looks: usedIn(sheet.looks, a).map((n) => [n, undefined] as const) }), 0);
  };
  const paste = (e: PasteEvent) => {
    commit();
    const sheet = untrack(s.sheet);
    const last = clip?.text === e.text ? clip : null;
    // Cells cut from another spreadsheet, or a sheet that's gone, are copied here.
    const mine = last?.cut && (last.doc !== s.id || !untrack(s.book).tabs.has(last.tab)) ? { ...last, cut: false } : last;
    if (!mine && e.text === "") return;
    const rows = mine ? null : rowsOf(e.text);
    const [tall, wide] = mine ? [mine.area.bottom - mine.area.top + 1, mine.area.right - mine.area.left + 1] : [rows!.length, Math.max(...rows!.map((r) => r.length))];
    const at = within(sheet, untrack(area));
    // What was cut goes in one place, and once: after that it's as if it was copied there.
    const to = pasteArea(tall, wide, mine?.cut ? { ...at, bottom: at.top, right: at.left } : at);
    const tab = untrack(s.tab);
    const good = mine?.cut
      ? putAll(() => cutTo(untrack(s.book), mine, mine.tab, tab, { row: to.top, col: to.left }), sizeOf(to))
      : put(() => (mine ? pasted(mine, to) : pastedText(sheet, rows!, to)), sizeOf(to));
    if (!good) return;
    if (mine?.cut) clip = { ...clipOf(sheet, to, false, mine.text), doc: s.id, tab };
    selectArea(to);
  };

  // --- Keys ---------------------------------------------------------------------------

  const move = (rows: number, cols: number, e: KeyEvent) => {
    home = null;
    const from = untrack(e.mods.shift ? corner : active);
    go(e.mods.logo || e.mods.ctrl ? jump(untrack(s.sheet).cells, from, rows, cols) : { row: from.row + rows, col: from.col + cols }, e.mods.shift);
  };
  const onKey = (e: KeyEvent) => {
    const arrow = ARROWS[e.key];
    if (e.key === "Tab") return enter(0, e.mods.shift ? -1 : 1);
    if (untrack(typing)) {
      if (e.key === "Escape") cancel();
      else if (e.key === "Enter") enter(e.mods.shift ? -1 : 1, 0);
      else if (arrow && arrow[0] !== 0) enter(arrow[0], 0);
      // Typed before the field had the keyboard.
      else if ([...e.key].length === 1 && !e.mods.logo && !e.mods.ctrl) {
        setDraft(untrack(draft)! + e.key);
        inCell.select(untrack(draft)!.length * 2);
      }
      return;
    }
    if (arrow) return move(...arrow, e);
    const page = Math.max(1, Math.floor(o.room().height / ROW) - 10);
    const at = untrack(e.mods.shift ? corner : active);
    if (e.key === "Enter" || e.key === "F2") open();
    else if (e.key === "Backspace" || e.key === "Delete") clear();
    else if (e.key === "PageUp" || e.key === "PageDown") go({ ...at, row: at.row + (e.key === "PageUp" ? -page : page) }, e.mods.shift);
    else if (e.key === "Home") go({ row: e.mods.logo || e.mods.ctrl ? 0 : at.row, col: 0 }, e.mods.shift);
    else if (e.key === "End") {
      const used = within(untrack(s.sheet), { top: 0, left: 0, bottom: ROWS - 1, right: COLUMNS - 1 });
      go({ row: e.mods.logo || e.mods.ctrl ? used.bottom : at.row, col: used.right }, e.mods.shift);
    } else if (e.key === "Escape") go(untrack(active));
    else if ([...e.key].length === 1 && !e.mods.logo && !e.mods.ctrl) begin(e.key);
  };

  // --- The pointer --------------------------------------------------------------------

  let pressed = { at: 0, name: "" };
  let selecting = false;
  const onTrack = (e: TrackEvent) => {
    const at = { row: rowAt(e.y), col: colAt(untrack(edges), e.x) };
    if (e.phase === "start") {
      const text = untrack(draft);
      if (text !== null && (wantsCell(text) || pointed)) {
        // A second cell clicked takes the first one's place.
        pointed = { before: pointed ? pointed.before : text, from: at };
      } else {
        commit();
        cells.focus();
        home = null;
        const twice = Date.now() - pressed.at < TWICE && pressed.name === nameOf(at.row, at.col);
        pressed = { at: Date.now(), name: nameOf(at.row, at.col) };
        selecting = !twice;
        go(at, e.add_to_selection);
        if (twice) open();
        return;
      }
    }
    if (pointed && untrack(typing)) {
      if (e.phase !== "cancel") setDraft(pointed.before + areaName(areaOf(pointed.from, at)));
      if (e.phase === "move") return;
      const typedIn = inTheBar ? inBar : inCell;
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
  const onLetters = (e: TrackEvent) => {
    const at = colAt(untrack(edges), e.x);
    if (e.phase === "start") {
      commit();
      cells.focus();
      const all = untrack(edges);
      const col = all[at + 1]! - e.x <= NEAR ? at : at > 0 && e.x - all[at]! <= NEAR ? at - 1 : null;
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
    setActive({ row: 0, col: line });
    setCorner({ row: ROWS - 1, col: at });
  };
  const onNumbers = (e: TrackEvent) => {
    const at = rowAt(e.y);
    if (e.phase === "start") {
      commit();
      cells.focus();
      line = e.add_to_selection ? untrack(active).row : at;
    }
    setActive({ row: line, col: 0 });
    setCorner({ row: at, col: COLUMNS - 1 });
  };
  const selectAll = () => {
    commit();
    setActive({ row: 0, col: 0 });
    setCorner({ row: ROWS - 1, col: COLUMNS - 1 });
    cells.focus();
  };

  // --- Drawing it ---------------------------------------------------------------------

  const [view, setView] = signal({ x: 0, y: 0 });
  const ready = memo(() => around(edges(), view().x, view().y, o.room().width, o.room().height), equalArea);
  const right = () => edges()[COLUMNS]!;
  const bottom = ROWS * ROW;
  const range = (from: number, to: number) => Array.from({ length: to - from + 1 }, (_, i) => from + i);

  const one = memo((): Area => ({ top: active().row, left: active().col, bottom: active().row, right: active().col }));
  /** The cell being typed in is as wide as what's typed, up to a point. */
  const wide = () => Math.max(boxOf(edges(), one()).w + 1, Math.min(480, (draft()?.length ?? 0) * 8 + 24));
  /** Where that is, while there is one. */
  const field = memo(() => (typing() ? { ...active(), to: edges()[active().col]! + wide() - 1 } : null), (a, b) => a?.row === b?.row && a?.col === b?.col && a?.to === b?.to);
  let before = new Map<string, Drawn>();
  /** What's drawn, each one that's as it was the very same, so it isn't sent again. */
  const pieces = memo(() => {
    const all = drawn(s.sheet(), s.value, edges(), ready(), field()).map((d) => {
      const was = before.get(d.key);
      return was && same(was, d) ? was : d;
    });
    before = new Map(all.map((d) => [d.key, d]));
    return all;
  });
  type Item = { readonly key: string; readonly make?: () => UiNode; readonly piece?: Drawn };
  const block = (a: () => Area, props: Parameters<typeof rect>[0]) => {
    const at = memo(() => boxOf(edges(), a()));
    return rect({ x: () => at().x, y: () => at().y, w: () => at().w + 1, h: () => at().h + 1, color: "transparent", ...props });
  };
  /** What's over the cells: the selection, what hears the pointer, and the field typed in. */
  const over: readonly Item[] = [
    { key: "selected", make: () => block(area, { class: "selected", hidden: () => sizeOf(area()) === 1 }) },
    { key: "active", make: () => block(one, { class: "active" }) },
    { key: "pointer", make: () => rect({ x: 0, y: 0, w: right, h: bottom, color: "transparent", onTrack }) },
    {
      key: "field",
      make: () =>
        textField({
          x: () => boxOf(edges(), one()).x, y: () => boxOf(edges(), one()).y, w: wide, h: ROW + 1, size: SIZE, class: "field", hidden: () => !typing(), value: () => draft() ?? "", control: inCell,
          onChange: (v) => {
            if (!untrack(typing)) return;
            [inTheBar, pointed] = [false, null];
            setDraft(v);
          },
          onSubmit: () => enter(1, 0),
        }),
    },
  ];
  const lines = memo((): Item[] => {
    const a = ready();
    return [
      ...range(a.top, a.bottom).map((r) => ({ key: `r${r}`, make: () => rect({ x: () => edges()[ready().left]!, y: (r + 1) * ROW, w: () => edges()[ready().right + 1]! - edges()[ready().left]!, h: 1, class: "line" }) })),
      ...range(a.left, a.right).map((c) => ({ key: `c${c}`, make: () => rect({ x: () => edges()[c + 1]!, y: () => ready().top * ROW, w: 1, h: () => (ready().bottom - ready().top + 1) * ROW, class: "line" }) })),
    ];
  });
  const drawnPiece = (d: () => Drawn): UiNode =>
    d().text === null
      ? rect({ x: () => d().x, y: () => d().y, w: () => d().w + 1, h: ROW + 1, color: () => d().color })
      : label({ x: () => d().x, y: () => d().y + 4, w: () => d().w, h: ROW - 7, text: () => d().text!, size: SIZE, color: () => d().color, align: () => d().align, weight: () => (d().bold ? "bold" : "normal"), class: () => (d().italic ? "italic" : ""), truncate: true });
  const wrapped = memo(() => pieces().map((piece): Item => ({ key: piece.key, piece })));
  const main = canvasEach<Item>(
    () => [...lines(), ...wrapped(), ...over],
    (x) => x.key,
    (x) => {
      const first = untrack(x);
      if (first.make) return first.make();
      const piece = memo(() => x().piece!);
      return drawnPiece(piece);
    },
    {
      grow: 1, h: "fill", bounds: () => [right() + 1, bottom + 1], zoom_min: 1, zoom_max: 1, link_x: "x", link_y: "y", control: cells, class: "cells",
      focusable: true, tabKey: true, onKey, onCopy: () => copy(false), onCut: () => copy(true), onPaste: paste,
      onView: (v) => setView({ x: v.x, y: v.y }),
    },
  );
  const heads = (axis: Axis) => {
    const col = axis === "col";
    const on = (n: number) => () => (col ? n >= area().left && n <= area().right : n >= area().top && n <= area().bottom);
    return canvasEach(
      () => ["back", ...(col ? range(ready().left, ready().right) : range(ready().top, ready().bottom)).map(String), "pointer"],
      (k) => k,
      (k) => {
        const key = untrack(k);
        if (key === "back") return rect({ x: 0, y: 0, w: col ? right : GUTTER, h: col ? HEAD : bottom, class: "head" });
        if (key === "pointer") return rect({ x: 0, y: 0, w: col ? right : GUTTER, h: col ? HEAD : bottom, color: "transparent", onTrack: col ? onLetters : onNumbers });
        const n = Number(key);
        const lit = memo(on(n));
        const w = () => (col ? edges()[n + 1]! - edges()[n]! : GUTTER);
        // One for the whole of a head: its back, its edge and its name in a stack.
        return vstack(
          { x: () => (col ? edges()[n]! : 0), y: col ? 0 : n * ROW, w: () => w() + (col ? 1 : 0), h: col ? HEAD : ROW + 1, justify: "center", class: () => (lit() ? "name lit" : "name") },
          label({ text: col ? letters(n) : String(n + 1), size: 12, align: "center", w: "fill", class: () => (lit() ? "lettering bright" : "lettering") }),
        );
      },
      col
        ? { grow: 1, h: HEAD, bounds: () => [right() + 1, HEAD], zoom_min: 1, zoom_max: 1, link_x: "x" }
        : { w: GUTTER, h: "fill", bounds: [GUTTER, bottom + 1], zoom_min: 1, zoom_max: 1, link_y: "y" },
    );
  };
  const node = vstack(
    { grow: 1 },
    hstack({ h: HEAD }, canvas({ w: GUTTER, h: HEAD, page: [GUTTER, HEAD] }, rect({ x: 0, y: 0, w: GUTTER, h: HEAD, class: "head", onClick: selectAll })), heads("col")),
    hstack({ grow: 1 }, heads("row"), main),
  );

  const nowTyped = memo(() => draft() ?? draftOf(s.sheet().cells.get(activeName()), s.sheet().looks.get(activeName())));
  const bar = hstack(
    {
      gap: 8, padding: [5, 10], align: "center", class: "bar line-under", tabKey: true,
      onKey: (e) => {
        if (e.key === "Escape") cancel();
        else if (e.key === "Tab") enter(0, e.mods.shift ? -1 : 1);
      },
    },
    label({ text: () => areaName(area()).replace(new RegExp(`^([A-Z]+)1:([A-Z]+)${ROWS}$`), "$1:$2"), w: 92, align: "center", truncate: true, class: "where" }),
    textField({
      grow: 1, value: nowTyped, control: inBar, class: "formula", placeholder: "Text, a number, or = and a formula",
      onChange: (v) => {
        [inTheBar, pointed] = [true, null];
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
  const back = (e: { tab: string; area: Area } | null) => {
    if (!e) return;
    s.show(e.tab);
    turned();
    if (untrack(s.tab) === e.tab) selectArea(e.area);
  };

  const hint = () => {
    const text = draft();
    if (text !== null) return usageFor(text) ?? "";
    const v = s.value(activeName());
    return isFault(v) ? `${v.code} ${reason(v)}` : "";
  };
  const totals = memo(() => {
    const a = area();
    if (sizeOf(a) === 1) return "";
    const { sum, numbers, count } = summed(s.value, usedIn(s.sheet().cells, a));
    if (count === 0) return "";
    const tidy = (n: number) => plain(Number(n.toPrecision(12)));
    return [...(numbers ? [`Sum ${tidy(sum)}`, `Average ${tidy(sum / numbers)}`] : []), `Count ${count}`].join("    ");
  });

  return {
    node,
    bar,
    look: () => s.sheet().looks.get(activeName()) ?? {},
    hint,
    totals,
    counts: () => ({ rows: area().bottom - area().top + 1, cols: area().right - area().left + 1 }),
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
    plainLook: () => restyle(() => ({})),
    insert,
    removeLines,
    fill: (across) => {
      commit();
      const a = within(untrack(s.sheet), untrack(area));
      put(() => filled(untrack(s.sheet), a, across), sizeOf(a));
    },
    total: () => {
      commit();
      const a = untrack(() => toSum(s.value, active()));
      begin(a ? `=SUM(${areaName(a)})` : "=SUM(");
    },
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
      back(s.undo());
    },
    redo: () => {
      back(s.redo());
    },
  };
}
