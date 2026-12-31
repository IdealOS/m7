// One piece of writing, open: the tools, its pages and the bar under them.
//
// The text area does the typing and the laying out, and tells of each edit; the
// paragraphs here (model.ts) take the same edit, and what's changed here is told back
// (words.ts). So typing never waits for the app, and there's one way to change
// anything: make new paragraphs, and `edit`.

import {
  button, canvasEach, type CanvasEditEvent, checkbox, db, dialog, each, effect, hstack, icon, label, memo, menu, onCleanup, opens, type Pin, pinned, type PlaceOn, printing, richText, scroll, select, signal, spelling, type Stored, textControl, textField, untrack, vstack,
  type AppAction, type ColorPicker, type Doc, type ExportSheet, type ObjectChange, type ParagraphKey, type PasteEvent, setClipboard, type UiNode,
} from "moxonkit";
import { canHaveBacks, canMark, cardPage, CARDS, cardText, kindsFor, pagesOf, sheetsOf, sideName, sidesOf } from "./cards.ts";
import { countText } from "../../../sdk/src/count.ts";
import { copied, moved, restacked, type Shape, styled, type Where } from "../../../sdk/src/shapes.ts";
import { type Raw, shapeNode } from "../../../sdk/src/shapenode.ts";
import { fromHtml, fromTabs, toHtml, toText } from "./html.ts";
import { drawn, drawnLook, markers } from "./mirror.ts";
import {
  type Align, atLevel, but, chars, dressed, edit, found, inStyle, lengthOf, type ListKind, lookFor, lookOver, type Para, para, type Paras, pasted, PICTURE, place, plain, PLAIN,
  replaced, reshaped, slice, startOf, titleOf, totalOf, touched, wordsIn,
} from "./model.ts";
import { picturePicker } from "./pictures.ts";
import { anchors, boxable, boxesIn, dropped, kept, made, NEW, type NewShape, type Placed, pageAdded, pageRemoved, placedPicture, pagesFor, pinnedTo, roomFor, textBox, type Things, unflowed, type Wrap } from "./placed.ts";
import { languageFor, languageName, type Range, speller, wordIn } from "./spelling.ts";
import { address, type Link, linkAt, linked, shownAddress } from "./links.ts";
import { type Changed, columnAdded, columnsRemoved, type Held, held, lifted, MOST, MOST_COLUMNS, put as putTabled, resized, restyled, rowAdded, rowsRemoved, shownTables, tabbed, type Tabled, type Tables, tableAdded, tableRemoved } from "./tables.ts";
import { importedText, savedText } from "./imported.ts";
import { store } from "./store.ts";
import { sheetPicture } from "./sheets.ts";
import { type Card, type CardId, lengthText, margined, MARGINS, onPaper, type Page, PAPERS, readLength, readPage, room, sheet, sized, type Unit } from "./paper.ts";
import { FONTS, LINES, type Look, own, SIZES, STYLE_IDS, type StyleId, STYLES } from "./styles.ts";
import { type Selection, type Words, words } from "./words.ts";

const ZOOMS = [0.5, 0.67, 0.8, 1, 1.25, 1.5, 2];
const HIGHLIGHT = "#fff3a3";
/** How much of the text's width a picture may be made. */
const WIDTHS = [25, 50, 75, 100];
const ALIGNS: readonly { align: Align; icon: string; name: string }[] = [
  { align: "left", icon: "align-left", name: "Align Left" },
  { align: "center", icon: "align-center", name: "Center" },
  { align: "right", icon: "align-right", name: "Align Right" },
  { align: "justify", icon: "align-justify", name: "Justify" },
];

export interface Editor {
  node: UiNode;
  actions: () => AppAction[];
  unsaved: () => boolean;
  flush: () => Promise<void>;
  /** Put the caret in the text. */
  focus: () => void;
}
export interface EditorOptions {
  doc: Doc;
  picker: ColorPicker;
  /** Keep it as a Word file in the database; what's not in it. */
  saveWord: (id: string) => Promise<{ left_out?: Record<string, number> }>;
  /** Write a node's pages as a PDF; its blob, and what's not in it. */
  exportPdf: (node: UiNode, title: string, sheets?: readonly ExportSheet[]) => Promise<{ blob: string; left_out: readonly { what: string }[] }>;
  /** What paper is measured in here, and what new documents start on. */
  unit: Unit;
  starts: Stored<Page>;
  /** Whether to check spelling, and in what language where the document doesn't say. */
  checks: Stored<Checks>;
  locale: string;
  /** Ask to delete it. */
  onDelete: () => void;
}

/** How spelling is checked: the user's choice, for all their writing. */
export interface Checks {
  readonly on: boolean;
  readonly language?: string;
}
export function readChecks(v: unknown): Checks {
  const { on, language } = (v ?? {}) as { on?: unknown; language?: unknown };
  return { on: on !== false, ...(typeof language === "string" ? { language } : {}) };
}
/** A document's language when it's in none to check. */
const NO_LANGUAGE = "none";
/** What to do about a misspelled word, besides what it may have been meant to be. */
const IGNORE = "Ignore Spelling";
const ADD = "Add to Dictionary";

/** What was last copied here, which the clipboard has only as HTML. */
let clip: { text: string; bits: Tabled } | null = null;
/** The same, of things on a page. */
let clipThings: { text: string; things: Things } | null = null;
const NAMES: Partial<Record<Shape["kind"], string>> = { rect: "Rectangle", ellipse: "Ellipse", path: "Line", image: "Picture" };
/** How far a copy is from what it's of. */
const APART = 16;
/** About how tall a new thing is. */
const NEW_TALL = 110;
const WIDE = [0.5, 1, 2, 3, 4, 6, 8, 12];

export function editor(o: EditorOptions): Editor {
  const { id } = o.doc;
  const [problem, setProblem] = signal("");
  const [setup, setSetup] = signal(false);
  const [message, setMessage] = signal("");
  const s = store(o.doc, setProblem);
  const [typing, setTyping] = signal<Look | null>(null);
  const [zoom, setZoom] = signal(1);
  const [at, setAt] = signal<{ page: number; pages: number; y?: number }>({ page: 1, pages: 1 });
  const [busy, setBusy] = signal(false);
  const paras = memo(() => s.now().paras);
  const placed = memo(() => s.now().placed);
  /** The text box being typed in, if one is: the tools for text are for its words then. */
  const box = memo(() => boxesIn(placed()).find((t) => t.id === s.now().box?.id));
  /** Whether there's no text on its pages, only what's placed there. */
  const bare = memo(() => s.now().sheets !== undefined);
  const nothing: Paras = [para()];
  /** The paragraphs that show on its pages. */
  const flowing = memo((): Paras => (bare() ? nothing : paras()));
  /** The paragraphs typed in: the page's, or that box's. */
  const typed = memo((): Paras => box()?.paras ?? flowing());
  const page = memo(() => readPage(s.doc()?.data.page), (a, b) => JSON.stringify(a) === JSON.stringify(b));
  /** The paragraph that starts the section the caret is in, or -1 in the first. */
  const part = memo((): number => {
    const now = flowing();
    const i = place(now, s.now().selection[0])[0];
    return now.findLastIndex((p, k) => k <= i && p.section !== undefined);
  });
  /** The page there. */
  const pageHere = memo((): Page => {
    const own = flowing()[part()]?.section;
    return own ? { ...own, ...(page().facing ? { facing: true } : {}) } : page();
  }, (a, b) => JSON.stringify(a) === JSON.stringify(b));
  const card = () => page().card;
  const title = () => titleOf(s.doc()?.data ?? {});
  const fail = (e: Error) => setProblem(e.message);

  let telling: ReturnType<typeof setTimeout> | undefined;
  const tell = (text: string) => {
    if (telling !== undefined) clearTimeout(telling);
    setMessage(text);
    telling = setTimeout(() => setMessage(""), 8000);
  };
  onCleanup(() => {
    if (telling !== undefined) clearTimeout(telling);
  });

  // --- Keeping the text area the same ------------------------------------------------

  /** Where typing left the caret, until it's moved: a word isn't wrong while it's typed. */
  let typedTo: { box?: string; at: number } | null = null;
  const main = words({
    paras: () => untrack(paras),
    drawn: () => untrack(() => drawn(flowing(), page(), anchors(placed()))),
    selection: () => untrack(s.now).selection,
    onEdit: (now, to, run) => {
      setTyping(null);
      typedTo = { at: to[1] };
      s.edit({ paras: now, placed: kept(untrack(placed), untrack(paras), now), selection: to, box: undefined }, run);
    },
  });
  effect(() => {
    flowing();
    placed();
    page();
    untrack(main.sync);
  });
  /** Each text box's. */
  const boxes = new Map<string, Words>();
  /** What was selected in each, the last time it was typed in. */
  const left = new Map<string, Selection>();
  const inBox = (id: string): Paras | undefined => untrack(placed).find((t) => t.id === id)?.paras;
  const putInBox = (id: string, now: Paras, to: Selection, run?: string) => {
    left.set(id, to);
    s.edit({ placed: untrack(placed).map((t) => (t.id === id ? { ...t, paras: now } : t)), box: { id, selection: to } }, run && `${run} ${id}`);
  };
  const current = () => boxes.get(untrack(box)?.id ?? "") ?? main;
  /** Go on typing where that was. */
  const back = () => current().control.focus();

  const selection = (): [number, number] => {
    const [a, c] = (box() && s.now().box?.selection) ?? s.now().selection;
    return a < c ? [a, c] : [c, a];
  };
  const range = () => untrack(selection);
  /** One edit made here to what's typed in, and what's selected after it (the same,
   * unless said). */
  const change = (now: Paras, to?: Selection, run?: string) => {
    const [on, at] = [current(), untrack(s.now)];
    const id = untrack(box)?.id;
    if (id === undefined && untrack(bare)) return;
    const next = to ?? (id === undefined ? at.selection : at.box!.selection);
    on.want(next);
    if (id === undefined) s.edit({ paras: now, placed: kept(untrack(placed), untrack(paras), now), selection: next }, run);
    else putInBox(id, now, next, run);
    on.sync();
  };
  const step = (go: () => void) => {
    const on = !untrack(box) && untrack(holding).length > 0;
    go();
    const now = untrack(box);
    if (now) {
      setChosen([now.id]);
      return typeIn(now.id, untrack(s.now).box!.selection);
    }
    // What's selected on the page stays so, if it's still there.
    if (on && untrack(holding).length > 0) return main.sync();
    main.want(untrack(s.now).selection);
    main.sync();
    main.control.focus();
  };
  /** Type in text box `id`, with `to` selected. */
  const typeIn = (id: string, to: Selection) => {
    const on = boxes.get(id);
    if (!on) return;
    left.set(id, to);
    s.select({ box: { id, selection: to } });
    on.want(to);
    on.sync();
    on.control.focus();
  };

  const onSelect = (to: Selection) => {
    const [a, c] = untrack(s.now).selection;
    if (a === to[0] && c === to[1]) return;
    setTyping(null);
    s.select({ selection: to });
  };
  const onParagraph = ({ key, at }: ParagraphKey) => {
    const now = untrack(typed);
    if (now[place(now, at)[0]]?.cell) {
      if (key === "indent" || key === "outdent") return tab(at, key === "indent" ? 1 : -1);
    }
    if (key === "indent" || key === "outdent") return indent(key === "indent" ? 1 : -1);
    change(reshaped(now, at, at, (p) => {
      if (key === "enter") return p.level ? atLevel(p, -1) : but(p, ["list"]);
      if (p.list) return but(p, ["list"]);
      return p.level ? atLevel(p, -1) : but(p, ["break"]);
    }));
  };

  // --- Looks and paragraphs -----------------------------------------------------------

  /** The paragraph the selection starts in, and how the text in it looks. */
  const here = memo((): Para => typed()[place(typed(), selection()[0])[0]]!);
  const look = memo((): Look => {
    const [from, to] = selection();
    const next = typing();
    return next && from === to ? { ...STYLES[here().style].look, ...next } : lookOver(typed(), from, to);
  });
  const dress = (to: Partial<Look>, run?: string) => {
    const [from, end] = range();
    const now = untrack(typed);
    const p = untrack(here);
    if (from < end || lengthOf(p) === 0) return change(dressed(now, from, end, to), undefined, run && `${run} ${from} ${end}`);
    const next = own(p.style, { ...(untrack(typing) ?? lookFor(now, from)), ...to });
    setTyping(next);
    current().control.typeAs(drawnLook(p.style, next));
  };
  /** Do it, and go on typing. */
  const then = (go: () => void) => () => {
    go();
    back();
  };
  const toggle = (k: "bold" | "italic" | "underline" | "strike") => then(() => dress({ [k]: untrack(look)[k] !== true }));
  const shape = (to: (p: Para) => Para) => change(reshaped(untrack(typed), ...range(), to));
  const style = (id: StyleId) => then(() => shape((p) => (p.picture ? p : inStyle(p, id))));
  const align = (to: Align) => then(() => shape((p) => (to === "left" ? but(p, ["align"]) : { ...p, align: to })));
  const list = (kind: ListKind) => then(() => {
    const now = untrack(typed);
    const [i, j] = touched(now, ...range());
    const all = now.slice(i, j + 1).every((p) => p.list === kind || p.picture);
    shape((p) => (p.picture ? p : all ? but(p, ["list"]) : { ...p, list: kind }));
  });
  function indent(by: number) {
    shape((p) => atLevel(p, by));
  }
  const colour = () => {
    const now = untrack(look).color ?? "#000000";
    o.picker.open(now, (color) => dress({ color }, "color"));
  };
  const highlight = () => {
    if (untrack(look).highlight) return then(() => dress({ highlight: undefined }))();
    dress({ highlight: HIGHLIGHT });
    o.picker.open(HIGHLIGHT, (c) => dress({ highlight: c }, "highlight"));
  };
  const clear = then(() => dress({ font: undefined, size: undefined, bold: undefined, italic: undefined, underline: undefined, strike: undefined, color: undefined, highlight: undefined }));

  // --- Putting things in ----------------------------------------------------------------

  const put = (bits: Paras, tables: Tables = {}) => {
    if (!untrack(box) && !untrack(bare)) return retable(putTabled(tabled(), ...range(), { paras: bits, tables }));
    const [now, caret] = pasted(untrack(typed), ...range(), bits);
    change(now, [caret, caret]);
  };
  /** Start a page at the caret, with `more` of the paragraph there. */
  const newPage = (more: Partial<Para>) => {
    const now = untrack(paras);
    const [from, to] = range();
    const [i, off] = place(now, from);
    if (from === to && off === 0 && lengthOf(now[i]!) > 0) return change(now.with(i, { ...now[i]!, ...more }));
    const split = edit(now, { at: from, remove: to - from, insert: "\n" }, lookFor(now, from));
    const k = place(split, from + 1)[0];
    change(split.with(k, { ...split[k]!, ...more }), [from + 1, from + 1]);
  };
  const pageBreak = then(() => {
    if (untrack(box)) return;
    if (untrack(bare)) return addPage();
    if (untrack(here).cell) return tell("A page can’t start inside a table.");
    newPage({ break: true });
  });
  /** Pages from the caret on that have a size and margins of their own, to choose now. */
  const newSection = () => {
    if (untrack(box) || untrack(bare) || untrack(card)) return;
    if (untrack(here).cell) return tell("A section can’t start inside a table.");
    const { facing: _, ...own } = untrack(pageHere);
    newPage({ section: own });
    setSetup(true);
  };
  /** The section here goes on from the one before, on its paper. */
  const joinSection = () => {
    const [now, i] = [untrack(paras), untrack(part)];
    if (i >= 0) change(now.with(i, but(now[i]!, ["break", "section"])));
  };
  const insertPicture = (blob: string, width: number, height: number) => {
    const { w, h } = room(untrack(pageHere));
    const k = Math.min(1, w / Math.max(1, width), h / Math.max(1, height));
    const picture = { blob, w: Math.max(1, Math.round(width * k)), h: Math.max(1, Math.round(height * k)) };
    put([para({ picture, runs: [{ text: PICTURE, look: PLAIN }], align: "center" })]);
    // There's always somewhere to go on writing.
    const now = untrack(paras);
    if (now.at(-1)?.picture) change([...now, para()], [totalOf(now) + 1, totalOf(now) + 1], "picture");
  };
  /** Whether the picture being picked goes on the page, not in the text. */
  let onPage = false;
  const pictures = picturePicker({
    onPick: (p) => (onPage ? placePicture(p.blob, p.w, p.h) : then(() => insertPicture(p.blob, p.w, p.h))()),
    fail,
  });
  const pick = (page: boolean) => {
    // A text box has no pictures in it.
    onPage = page || untrack(box) !== undefined || untrack(bare);
    pictures.show();
  };
  const resize = (percent: number) => {
    const w = (room(untrack(pageHere)).w * percent) / 100;
    shape((p) => (p.picture ? { ...p, picture: { ...p.picture, w, h: (p.picture.h * w) / p.picture.w } } : p));
  };

  // --- Tables ---------------------------------------------------------------------------

  /** The rows and columns of a table that what's selected is in. */
  const inTable = memo((): Held | null => (box() || bare() ? null : held(paras(), ...selection())), (a, b) => JSON.stringify(a) === JSON.stringify(b));
  const tabled = (): Tabled => ({ paras: untrack(paras), tables: untrack(s.now).tables });
  /** Make `to`, a change to a table; null is one that would make it too large. */
  const retable = (to: Changed | null) => {
    if (!to) return tell(`A table can have up to ${MOST.toLocaleString()} cells, and ${MOST_COLUMNS} columns.`);
    const was = tabled();
    main.want(to.to);
    if (to.paras === was.paras) s.select({ selection: to.to });
    else s.edit({ paras: to.paras, tables: to.tables, placed: kept(untrack(placed), was.paras, to.paras), selection: to.to, box: undefined });
    main.sync();
  };
  const tab = (at: number, by: 1 | -1) => {
    const [now, to] = [tabled(), tabbed(tabled(), at, by)];
    // There's nowhere before the first cell.
    if (to || by > 0) retable(to && to.paras === now.paras ? { ...now, to: to.to } : to);
  };
  const TABLE = {
    "Row Above": (on: Held) => rowAdded(tabled(), on, false),
    "Row Below": (on: Held) => rowAdded(tabled(), on, true),
    "Column Left": (on: Held) => columnAdded(tabled(), on, false),
    "Column Right": (on: Held) => columnAdded(tabled(), on, true),
    "Delete Row": (on: Held) => rowsRemoved(tabled(), on),
    "Delete Column": (on: Held) => columnsRemoved(tabled(), on),
    "Delete Table": (on: Held) => tableRemoved(tabled(), on),
  };
  type TableCommand = keyof typeof TABLE;
  const COMMANDS = Object.keys(TABLE) as TableCommand[];
  /** The table the caret is in. */
  const tableHere = () => s.now().tables[inTable()?.table ?? ""];
  /** How it looks can change: what each thing does, by what it's called now. */
  const tableLooks = (): Record<string, { id: string; to: Parameters<typeof restyled>[2] }> => {
    const t = tableHere();
    return {
      [t?.head ? "Remove Heading" : "First Row as Heading"]: { id: "table-heading", to: { head: !t?.head } },
      [t?.bare ? "Show Lines" : "Hide Lines"]: { id: "table-lines", to: { bare: !t?.bare } },
      "Even Columns": { id: "table-even", to: { even: true } },
    };
  };
  const dressTable = (to: Parameters<typeof restyled>[2]) => {
    const on = untrack(inTable);
    if (on) s.edit({ tables: restyled(untrack(s.now).tables, on.table, to) });
    back();
  };
  /** Selecting over cells takes whole rows, so then no one column is meant. */
  const canTable = (what: TableCommand) => {
    const on = inTable();
    return on !== null && (!what.includes("Column") || on.columns.length === 1);
  };
  const doTable = (what: TableCommand) => {
    const on = untrack(inTable);
    if (on && untrack(() => canTable(what))) retable(TABLE[what](on));
    back();
  };
  /** The Insert Table dialog's rows and columns, as typed. */
  const [newTable, setNewTable] = signal<{ rows: string; columns: string } | null>(null);
  const rowsField = textControl();
  const canInsertTable = () => !bare() && !box() && !card() && !here().cell;
  const askTable = () => {
    if (!untrack(canInsertTable)) return tell("A table can’t go there.");
    setNewTable({ rows: "3", columns: "3" });
    rowsField.focusAll();
  };
  const closeTable = () => {
    setNewTable(null);
    back();
  };
  /** The size typed, if a table may be that. */
  const tableSize = (): [number, number] | null => {
    const [r, c] = [newTable()?.rows, newTable()?.columns].map((x) => (/^\s*\d{1,4}\s*$/.test(x ?? "") ? Number(x) : 0)) as [number, number];
    return r > 0 && c > 0 && c <= MOST_COLUMNS && r * c <= MOST ? [r, c] : null;
  };
  const insertTable = () => {
    const size = untrack(tableSize);
    if (!size) return;
    setNewTable(null);
    retable(tableAdded(tabled(), range()[1], ...size));
    back();
  };

  // --- Links ----------------------------------------------------------------------------

  /** The link the caret is in, or all that's selected is. */
  const linkHere = memo((): Link | null => {
    const [from, to] = selection();
    if (!box() && bare()) return null;
    const at = linkAt(typed(), from);
    return at && from >= at.from && to <= at.to ? at : null;
  }, (a, b) => a === b || (a !== null && b !== null && a.link === b.link && a.from === b.from && a.to === b.to));
  /** What the Link dialog is about: where it goes, and whether there's one there. */
  const [linking, setLinking] = signal<{ from: number; to: number; was?: string } | null>(null);
  const [linkText, setLinkText] = signal("");
  const [linkTo, setLinkTo] = signal("");
  const linkField = textControl();
  const wordsField = textControl();
  const editLink = () => {
    if (untrack(bare) && !untrack(box)) return;
    const [is, [from, to]] = [untrack(linkHere), range()];
    setLinkText("");
    setLinkTo(is ? shownAddress(is.link) : "");
    setLinking(is ? { from: is.from, to: is.to, was: is.link } : { from, to });
    (is || from < to ? linkField : wordsField).focusAll();
  };
  const closeLink = () => {
    setLinking(null);
    back();
  };
  const makeLink = () => {
    const [on, link] = [untrack(linking), address(untrack(linkTo))];
    if (!on || !link) return;
    const text = untrack(linkText).trim() || shownAddress(link);
    const [now, end] = linked(untrack(typed), on.from, on.to, link, on.from === on.to ? text : "", lookFor(untrack(typed), on.from));
    setLinking(null);
    change(now, [end, end]);
    back();
  };
  const unlink = then(() => {
    const [is, [from, to]] = [untrack(linkHere), range()];
    setLinking(null);
    if (is) change(linked(untrack(typed), is.from, is.to, undefined)[0]);
    else if (from < to) change(linked(untrack(typed), from, to, undefined)[0]);
  });
  /** A document's from anywhere, so only a safe kind of address is opened. */
  const follow = (to: string) => {
    const link = address(to);
    if (link) opens.openUrl(link).catch((e: Error) => fail(new Error(`${shownAddress(link)} couldn’t be opened: ${e.message}`)));
  };

  const copy = () => {
    const [from, to] = range();
    if (from === to) return;
    const cut = lifted(slice(untrack(typed), from, to), untrack(s.now).tables);
    const bits = cut.paras;
    const text = toText(bits, bits.length > 1 ? markers(bits) : [""]);
    clip = { text, bits: cut };
    clipThings = null;
    void setClipboard({ text, html: toHtml(bits, cut.tables) }).catch(fail);
  };
  const paste = (e: PasteEvent) => {
    if (pasteThings(e.text)) return;
    const inside = untrack(box) !== undefined || untrack(bare);
    if (e.image) return (inside ? placePicture : insertPicture)(e.image.blob, e.image.width, e.image.height);
    const styled = clip && e.text === clip.text ? clip.bits : e.html ? fromHtml(e.html) : null;
    const { paras: bits, tables } = styled && styled.paras.length > 0 ? styled : (fromTabs(e.text) ?? { paras: plain(e.text), tables: {} });
    if (!inside) return put(bits, tables);
    if (boxable(bits).length === 0) return;
    // With nowhere to put it, it's in a box of its own.
    if (!untrack(box)) insertBox();
    put(boxable(bits));
  };

  // --- On the page ----------------------------------------------------------------------

  const [chosen, setChosen] = signal<readonly string[]>([]);
  /** What's selected on the page, the lowest first. */
  const holding = memo((): Things => placed().filter((t) => chosen().includes(t.id)));
  const layersOf = [true, false].map((behind) => ({ behind, keys: textControl(), places: {} as Readonly<Record<string, PlaceOn>> }));
  const isIn = (behind: boolean) => (t: Placed) => (t.behind === true) === behind;
  /** Where `t`, selected, could be pinned. */
  const placeOf = (t: Placed): PlaceOn | undefined => layersOf.find((l) => isIn(l.behind)(t))!.places[t.id];
  const focusThings = () => {
    const top = untrack(holding).at(-1);
    if (top) layersOf.find((l) => isIn(l.behind)(top))!.keys.focus();
    else main.control.focus();
  };

  const putThings = (now: Things, run?: string) => {
    s.edit({ placed: now }, run);
    main.sync();
  };
  /** How tall each text box's words are. */
  const [tall, setTall] = signal<ReadonlyMap<string, number>>(new Map());
  /** `t` as it's shown: a text box is as tall as its words. */
  const shown = (t: Placed): Placed => (t.paras && (tall().get(t.id) ?? 0) > t.h ? { ...t, h: tall().get(t.id)! } : t);
  /** `t` as an edit on the page left it. */
  const letGo = (t: Placed, c: ObjectChange): Placed => {
    const now = dropped(untrack(() => shown(t)), c, untrack(bare) ? [] : untrack(paras));
    return c.scale_x === undefined && c.scale_y === undefined ? { ...now, h: t.h } : now;
  };
  const add = (things: Things) => {
    putThings([...untrack(placed), ...things]);
    setChosen(things.map((t) => t.id));
    focusThings();
  };
  /** What's selected, each as `to` makes it. */
  const adjust = (to: (t: Placed) => Placed, run?: string) => {
    const ids = untrack(holding).map((t) => t.id);
    if (ids.length === 0) return;
    putThings(untrack(placed).map((t) => (ids.includes(t.id) ? to(t) : t)), run && `${run} ${ids.join()}`);
  };

  // The canvas scales a shape by a transform, and shows its own until the app's props say
  // the same. So they do, for one commit, and in the next it's worked in (as in Draw).
  const [raw, setRaw] = signal<ReadonlyMap<string, ReturnType<Raw>> | null>(null);
  let working: (() => void) | null = null;
  const settle = () => {
    const work = working;
    working = null;
    work?.();
  };
  onCleanup(settle);
  const onThings = (e: CanvasEditEvent) => {
    settle();
    const by = new Map(e.changes.map((c) => [c.object, c]));
    if (e.duplicate) return add(untrack(placed).flatMap((t) => (by.has(t.id) ? [copied(letGo(t, by.get(t.id)!)) as Placed] : [])));
    const work = () => {
      setRaw(null);
      putThings(untrack(placed).map((t) => (by.has(t.id) ? letGo(t, by.get(t.id)!) : t)));
    };
    if (e.by !== "scale" && e.by !== "points") return work();
    setRaw(by);
    working = work;
    setTimeout(settle, 0);
  };

  const across = () => sheet(untrack(pageHere)).w;
  /** Where a new thing goes: by the caret, or a little down the text box that's in. On
   * pages with no text, where they're looked at. */
  const byCaret = (): [Pin, number] => {
    const t = untrack(box);
    if (t) return [t.on, t.y + APART];
    if (untrack(bare)) {
      // In view: a little above the middle of it.
      const { h, margins } = sheet(untrack(page));
      const { page: n, y = 0 } = untrack(at);
      return [{ page: n - 1 }, Math.max(margins[0], Math.min(h - margins[2] - NEW_TALL, y - NEW_TALL / 2))];
    }
    const now = untrack(paras);
    return [{ para: now[place(now, untrack(s.now).selection[0])[0]]!.id }, 0];
  };
  const insertShape = (what: NewShape) => {
    const [on, down] = byCaret();
    add([made(what, on, across(), down)]);
  };
  const insertBox = () => {
    const [on, down] = byCaret();
    const t = textBox(on, across(), down);
    add([t]);
    typeIn(t.id, [0, 0]);
  };
  /** A picture as large as it is, but no more than half the text's width. */
  const placePicture = (blob: string, width: number, height: number) => {
    const { w, h } = room(untrack(pageHere));
    const k = Math.min(1, w / 2 / Math.max(1, width), h / 2 / Math.max(1, height));
    const [on, down] = byCaret();
    add([placedPicture(blob, Math.max(1, width * k), Math.max(1, height * k), on, (across() - width * k) / 2, down)]);
  };
  /** The picture the caret is by, out of the text and onto the page. */
  const free = () => {
    const now = untrack(paras);
    const i = place(now, range()[0])[0];
    const p = now[i];
    if (!p?.picture) return;
    const { margins } = sheet(untrack(pageHere));
    const { w: most } = room(untrack(pageHere));
    const k = Math.min(1, most / p.picture.w);
    const [w, h] = [p.picture.w * k, p.picture.h * k];
    const rest = now.length > 1 ? now.toSpliced(i, 1) : [para()];
    const by = rest[i] ?? rest.at(-1)!;
    const spare = p.align === "center" ? (most - w) / 2 : p.align === "right" ? most - w : 0;
    const t = placedPicture(p.picture.blob, w, h, { para: by.id }, margins[3] + spare);
    const at = startOf(rest, rest.indexOf(by));
    s.edit({ paras: rest, placed: [...kept(untrack(placed), now, rest), t], selection: [at, at] });
    main.sync();
    setChosen([t.id]);
    focusThings();
  };
  /** And back: the picture selected, in a paragraph of its own by where it was. */
  const intoText = () => {
    const [t, more] = untrack(holding);
    if (!t?.blob || more) return;
    const now = untrack(paras);
    const by = "para" in t.on ? t.on.para : undefined;
    const i = Math.max(0, by === undefined ? Math.min(now.length - 1, placeOf(t)?.para ?? 0) : now.findIndex((p) => p.id === by));
    const next = now.toSpliced(i, 0, para({ picture: { blob: t.blob.$blob, w: t.w, h: t.h }, runs: [{ text: PICTURE, look: PLAIN }], align: "center" }));
    const at = startOf(next, i);
    main.want([at, at + 1]);
    s.edit({ paras: next, placed: untrack(placed).filter((x) => x !== t), selection: [at, at + 1] });
    main.sync();
    setChosen([]);
    main.control.focus();
  };

  const removeThings = () => {
    const gone = untrack(holding);
    if (gone.length === 0) return;
    putThings(untrack(placed).filter((t) => !gone.includes(t)));
    setChosen([]);
    s.select({ box: undefined });
    main.control.focus();
  };
  const another = (t: Placed): Placed => moved(copied(t), APART, APART) as Placed;
  const duplicate = () => untrack(holding).length > 0 && add(untrack(holding).map(another));
  const arrange = (where: Where) => {
    const ids = untrack(holding).map((t) => t.id);
    // Those behind the words and those in front have an order of their own.
    putThings([true, false].flatMap((behind) => restacked(untrack(placed).filter(isIn(behind)), ids, where)));
    focusThings();
  };
  /** Put what's selected in front of the text, behind it, or with the text above and
   * below it, or all around. */
  const putBy = (how: "front" | "behind" | Wrap) => {
    adjust(({ behind: _, wrap: __, ...t }) => (how === "behind" ? { ...t, behind: true } : how === "front" ? t : { ...t, wrap: how }));
    focusThings();
  };

  /** Where the paragraphs are that things go with. */
  let parasAt: Readonly<Record<string, { page: number; y: number }>> = {};
  /** Have only what's placed on the pages, or text on them again. */
  const setBare = (on: boolean) => {
    if (on === untrack(bare)) return;
    const now = untrack(placed);
    const things = on ? unflowed(now, parasAt) : now;
    s.edit({ placed: things, sheets: on ? pagesFor(things) : undefined, box: undefined });
    main.sync();
  };
  /** With no text, its pages are put in and taken out by hand: after the one looked at,
   * and that one with what's on it. */
  const addPage = () => {
    const { sheets } = untrack(s.now);
    if (sheets === undefined) return;
    s.edit({ placed: pageAdded(untrack(placed), untrack(at).page - 1), sheets: sheets + 1 });
    tell(`Page ${untrack(at).page + 1} is new.`);
  };
  const removePage = () => {
    const { sheets } = untrack(s.now);
    if (sheets === undefined || sheets < 2) return;
    s.edit({ placed: pageRemoved(untrack(placed), untrack(at).page - 1), sheets: sheets - 1, box: undefined });
    setChosen([]);
    main.control.focus();
  };
  const pinTo = (toPage: boolean) => {
    const now = untrack(paras);
    adjust((t) => {
      const on = placeOf(t);
      return on && "page" in t.on !== toPage ? pinnedTo(t, on, now, toPage) : t;
    });
    focusThings();
  };
  const wear = (look: Partial<Shape>, run?: string) => adjust((t) => styled(t, look) as Placed, run);
  const ink = (key: "fill" | "stroke") => {
    const now = untrack(holding).find((t) => t.kind !== "image")?.[key];
    o.picker.open(now?.startsWith("#") ? now : "#1a4f8b", (c) => wear(key === "stroke" ? { stroke: c, strokeWidth: untrack(holding)[0]?.strokeWidth ?? 2 } : { fill: c }, key));
  };
  /** Select the thing after the one selected, or the first. */
  const nextThing = () => {
    const all = untrack(placed);
    if (all.length === 0) return;
    const last = untrack(holding).at(-1);
    setChosen([all[last ? (all.indexOf(last) + 1) % all.length : 0]!.id]);
    focusThings();
  };

  const copyThings = () => {
    const things = untrack(holding);
    if (things.length === 0) return;
    const text = things.map((t) => (t.paras ? toText(t.paras, markers(t.paras)) : NAMES[t.kind])).join(", ");
    clipThings = { text, things };
    clip = null;
    void setClipboard({ text }).catch(fail);
  };
  function pasteThings(text: string): boolean {
    if (!clipThings || text !== clipThings.text) return false;
    const ids = new Set(untrack(paras).map((p) => p.id));
    // Each paste is a step on from the last. In other writing, they go with the caret.
    const things = clipThings.things.map((t) => {
      const there = "para" in t.on ? !untrack(bare) && ids.has(t.on.para) : !untrack(bare) || t.on.page < untrack(at).pages;
      return there ? another(t) : { ...another(t), on: byCaret()[0] };
    });
    clipThings = { text, things };
    add(things.map((t) => copied(t) as Placed));
    return true;
  }

  /** Text box `t`'s words. */
  const wordsOf = (t: () => Placed): UiNode => {
    const { id, paras: first } = untrack(t);
    const now = () => inBox(id) ?? first!;
    const on = words({
      paras: now,
      drawn: () => drawn(now(), untrack(() => ({ w: t().w, h: sheet(page()).h }))),
      selection: () => left.get(id) ?? [0, 0],
      onEdit: (paras, to, run) => {
        setTyping(null);
        typedTo = { box: id, at: to[1] };
        putInBox(id, paras, to, run);
      },
    });
    boxes.set(id, on);
    // Put behind the text or in front, it's made anew before this one goes.
    onCleanup(() => {
      if (boxes.get(id) === on) boxes.delete(id);
    });
    effect(() => {
      t();
      untrack(on.sync);
    });
    return richText({
      ...on.props, x: 0, y: 0, w: () => t().w, h: () => shown(t()).h, fits: true, class: "boxed", onParagraph,
      highlight: () => places().flatMap((p) => (p.box === id ? [p.at] : [])),
      onLink: follow,
      marks: () => misspelled(t().paras ?? [], id),
      ...spelled(id),
      onTall: (h) => setTall((all) => new Map(all).set(id, h)),
      onSelect: (to) => {
        const [a, c] = left.get(id) ?? [];
        if (a !== to[0] || c !== to[1]) setTyping(null);
        left.set(id, to);
        if (untrack(s.now).box?.id === id) s.select({ box: { id, selection: to } });
      },
      ...clipboard,
    });
  };

  const thingsOn = ({ behind, keys }: (typeof layersOf)[number], n: number) =>
    canvasEach(
      () => placed().filter(isIn(behind)),
      (t) => t.id,
      (t) => pinned(() => t().on, shapeNode(() => shown(t()), (id) => raw()?.get(id), { keep_shape: untrack(t).kind === "image" }, ...(untrack(t).paras ? [wordsOf(t)] : []))),
      {
        edit: true,
        control: keys,
        selected: () => holding().filter(isIn(behind)).map((t) => t.id),
        onObjects: (names) => setChosen([...untrack(holding).filter((t) => !isIn(behind)(t)).map((t) => t.id), ...names]),
        onTyping: (id) => s.select({ box: id === null ? undefined : { id, selection: left.get(id) ?? [0, 0] } }),
        onPlaces: (places) => {
          layersOf[n]!.places = places;
        },
        onEdit: onThings,
        onCopy: copyThings,
        onCut: () => {
          copyThings();
          removeThings();
        },
        onPaste: (e) => {
          if (!pasteThings(e.text) && e.image) placePicture(e.image.blob, e.image.width, e.image.height);
        },
        onKey: (e) => {
          if (e.key === "Delete" || e.key === "Backspace") removeThings();
        },
        contextMenu: () => [{ action: "writer.duplicate" }, { action: "writer.to-front" }, { action: "writer.to-back" }, { action: "writer.delete" }],
      },
    );

  // --- Finding --------------------------------------------------------------------------

  const [finding, setFinding] = signal(false);
  const [query, setQuery] = signal("");
  const [instead, setInstead] = signal("");
  const field = textControl();
  /** The places found: in the page's text, and then in each text box. */
  const places = memo((): readonly { box?: string; at: Selection }[] => {
    if (!finding()) return [];
    const inThem = boxesIn(placed()).flatMap((t) => found(t.paras, query()).map((at) => ({ box: t.id, at })));
    return [...found(flowing(), query()).map((at) => ({ at })), ...inThem];
  });
  const nth = memo(() => {
    const [from, to] = selection();
    return places().findIndex((p) => p.box === box()?.id && p.at[0] === from && p.at[1] === to);
  });
  const go = (by: 1 | -1, focus = true) => {
    const all = untrack(places);
    if (all.length === 0) return;
    const [from, to] = range();
    const order = [undefined, ...boxesIn(untrack(placed)).map((t) => t.id)];
    const [at, rank] = [order.indexOf(untrack(box)?.id), (p: { box?: string }) => order.indexOf(p.box)];
    const next = by > 0
      ? all.find((p) => rank(p) > at || (rank(p) === at && p.at[0] >= (from === to ? from : from + 1)))
      : all.findLast((p) => rank(p) < at || (rank(p) === at && p.at[1] <= from));
    const p = next ?? (by > 0 ? all[0]! : all.at(-1)!);
    if (p.box === undefined) s.select({ selection: p.at, box: undefined });
    else {
      left.set(p.box, p.at);
      s.select({ box: { id: p.box, selection: p.at } });
    }
    setChosen(p.box === undefined ? [] : [p.box]);
    current().control.select(...p.at);
    if (focus) back();
  };
  const swap = (every: boolean) => {
    const all = untrack(places);
    const these = every ? all : all.slice(untrack(nth)).slice(0, untrack(nth) < 0 ? 0 : 1);
    if (these.length > 0) {
      const text = untrack(instead);
      const swapped = (was: Paras, id?: string) => {
        const mine = these.filter((p) => p.box === id).map((p) => p.at);
        return mine.length > 0 ? replaced(was, mine, text) : was;
      };
      if (every) {
        const now = untrack(bare) ? untrack(paras) : swapped(untrack(paras));
        const things = kept(untrack(placed), untrack(paras), now);
        s.edit({ paras: now, placed: things.map((t) => (t.paras ? { ...t, paras: swapped(t.paras, t.id) } : t)) });
        main.sync();
        tell(`Replaced ${countText(these.length, "place", "places")}.`);
      } else {
        const end = these[0]!.at[0] + chars(text);
        change(swapped(untrack(typed), untrack(box)?.id), [end, end]);
      }
    }
    if (!every) go(1, false);
  };
  const closeFind = () => {
    setFinding(false);
    back();
  };

  // --- Spelling ---------------------------------------------------------------------------

  const [languages, setLanguages] = signal<readonly string[]>([]);
  const [spellingSetup, setSpellingSetup] = signal(false);
  const [mine, setMine] = signal<readonly string[]>([]);
  /** What it's written in, or null if that's nothing to check. */
  const language = memo((): string | null => {
    const own = s.doc()?.data.language ?? o.checks.value().language;
    if (typeof own === "string") return own === NO_LANGUAGE ? null : own;
    return languageFor(o.locale, languages());
  });
  const ignored = memo((): readonly string[] => {
    const own = s.doc()?.data.ignored;
    return Array.isArray(own) ? own.filter((w) => typeof w === "string") : [];
  }, (a, b) => a.join(" ") === b.join(" "));
  const ignoring = memo(() => new Set(ignored()));
  const checker = speller({
    language: memo(() => (o.checks.value().on ? language() : null)),
    paras: () => [...flowing(), ...boxesIn(placed()).flatMap((t) => t.paras)],
    ignored: ignoring,
    check: spelling.check,
  });
  onCleanup(checker.stop);
  spelling.languages().then(setLanguages, () => {});
  /** The misspelled words of the page's text, or of text box `id`. */
  const misspelled = (now: Paras, id?: string): Range[] => {
    const all = checker.marks(now);
    const [a, c] = (id === undefined ? s.now().selection : s.now().box?.id === id ? s.now().box!.selection : undefined) ?? [-1, -1];
    const typing = typedTo?.box === id && typedTo?.at === c && a === c;
    return typing ? all.filter(([from, to]) => c < from || c > to) : all;
  };
  const parasIn = (id?: string): Paras => (id === undefined ? untrack(flowing) : (inBox(id) ?? []));
  const wordAt = (at: Range, id?: string) => toText(slice(parasIn(id), ...at), [""]);
  const suggested = async (at: Range, id?: string): Promise<string[]> => {
    const [word, tag] = [wordAt(at, id), untrack(language)];
    const found = tag === null ? [] : await spelling.suggest(tag, word).catch(() => []);
    return [...found, IGNORE, ADD];
  };
  const respell = (item: string, at: Range, id?: string) => {
    const word = wordIn(wordAt(at, id));
    if (item === IGNORE) return void db.update(o.doc.id, { ignored: [...new Set([...untrack(ignored), word])] }).catch(fail);
    if (item === ADD) return void spelling.learn(word).then(() => checker.learned(word)).catch(fail);
    const now = replaced(parasIn(id), [at], item);
    const end = at[0] + chars(item);
    if (id === undefined) s.edit({ paras: now, placed: kept(untrack(placed), untrack(paras), now), selection: [end, end] });
    else putInBox(id, now, [end, end]);
    const on = id === undefined ? main : boxes.get(id)!;
    on.want([end, end]);
    on.sync();
  };
  const spelled = (id?: string) => ({
    onMark: (at: Range) => suggested(at, id),
    onMarkMenu: (item: string, at: Range) => respell(item, at, id),
  });
  /** Select the misspelled word after the caret, or the first. */
  const nextMisspelling = () => {
    const id = untrack(box)?.id;
    const all = untrack(() => misspelled(parasIn(id), id));
    const p = all.find(([from]) => from >= range()[1]) ?? all[0];
    if (!p) return tell("No misspelled words here.");
    current().control.select(...p);
    back();
  };
  const openSpelling = () => {
    setSpellingSetup(true);
    spelling.languages().then(setLanguages, fail);
    spelling.words().then(setMine, fail);
  };
  const forget = (word: string) =>
    void spelling.forget(word).then(() => {
      setMine((all) => all.filter((w) => w !== word));
      checker.again();
    }).catch(fail);

  // --- PDF and print ----------------------------------------------------------------------

  /** It as a PDF in Reader; that document's id. */
  const pdf = async (): Promise<string> => {
    const [name, cards, { pages }] = [untrack(title), untrack(card), untrack(at)];
    const sheets = cards && sheetsOf(cards, pages);
    const made = await o.exportPdf(text, name, sheets);
    const doc = await db.put("Document", { type: "application/pdf", title: name, pages: sheets?.length ?? pages, blob: { $blob: made.blob } });
    const left = made.left_out.map((l) => l.what);
    tell(`“${name}” is a PDF in Reader now${left.length > 0 ? `, without ${left.join(", ")}` : ""}.`);
    return doc.id;
  };
  const making = (what: string, go: () => Promise<unknown>) => () => {
    if (untrack(busy)) return;
    setBusy(true);
    go()
      .catch((e: Error & { code?: string }) => {
        if (e.code !== "limit_exceeded") setProblem(`It couldn't be ${what}: ${e.message}`);
      })
      .finally(() => setBusy(false));
  };
  const exportPdf = making("exported", pdf);
  const saveWord = making("saved as a Word file", async () => {
    await s.flush();
    if (untrack(s.unsaved)) throw new Error("what's here can't be saved.");
    const { left_out } = await o.saveWord(id);
    tell(savedText(untrack(title), left_out ?? {}));
  });
  const print = making("printed", async () => {
    const cards = untrack(card);
    await printing.print(await pdf(), cards ? { sides: sidesOf(cards) } : {});
  });

  // --- The window's part --------------------------------------------------------------------

  const zoomBy = (by: 1 | -1) => setZoom((z) => (by > 0 ? ZOOMS.find((x) => x > z) : ZOOMS.findLast((x) => x < z)) ?? z);
  const setDocument = (to: Partial<Page>) => void db.update(id, { page: readPage({ ...untrack(page), ...to }) }).catch(fail);
  /** Have at least `n` pages, blank ones at the end. */
  const havePages = (n: number) => {
    const missing = n - untrack(at).pages;
    if (missing <= 0) return;
    if (untrack(bare)) s.edit({ sheets: n });
    else s.edit({ paras: [...untrack(paras), ...Array.from({ length: missing }, () => para({ break: true }))] });
    main.sync();
  };
  const setCard = (to: Card) => {
    setDocument({ card: to });
    havePages(pagesOf(to));
  };
  /** Make its pages cards of kind `kind`, or ordinary pages again. */
  const setKind = (kind: CardId | null) => {
    if (kind === untrack(card)?.id) return;
    if (!kind) return setDocument({ card: undefined, size: undefined, sides: undefined, ...readPage({ ...untrack(o.starts.value), card: undefined }) });
    setDocument({ facing: undefined, ...cardPage(kind) });
    havePages(pagesOf({ id: kind }));
  };
  /** Change the pages of the section the caret is in. */
  const setPage = (to: Partial<Page>) => {
    const [now, i] = [untrack(paras), untrack(part)];
    if (i < 0) return setDocument(to);
    const { facing: _, ...own } = readPage({ ...now[i]!.section, ...to });
    s.edit({ paras: now.with(i, { ...now[i]!, section: own }) }, "section");
    main.sync();
  };
  const actions = (): AppAction[] => [
    { id: "undo", enabled: s.canUndo(), run: () => step(s.undo) },
    { id: "redo", enabled: s.canRedo(), run: () => step(s.redo) },
    { id: "find", label: "Find and Replace", run: () => (setFinding(true), field.focusAll()) },
    { id: "find-next", enabled: places().length > 0, run: () => go(1) },
    { id: "find-previous", enabled: places().length > 0, run: () => go(-1) },
    { id: "print", run: print },
    { id: "zoom-in", run: () => zoomBy(1) },
    { id: "zoom-out", run: () => zoomBy(-1) },
    { id: "zoom-reset", run: () => setZoom(1) },
    { id: "writer.bold", label: "Bold", run: toggle("bold") },
    { id: "writer.italic", label: "Italic", run: toggle("italic") },
    { id: "writer.underline", label: "Underline", run: toggle("underline") },
    { id: "writer.strike", label: "Strikethrough", run: toggle("strike") },
    ...STYLE_IDS.map((x) => ({ id: `writer.${x}`, label: `${STYLES[x].name} Style`, run: style(x) })),
    { id: "writer.bullet", label: "Bulleted List", run: list("bullet") },
    { id: "writer.number", label: "Numbered List", run: list("number") },
    { id: "writer.picture", label: "Insert Picture…", run: () => pick(false) },
    { id: "writer.placed-picture", label: "Insert Picture on Page…", run: () => pick(true) },
    { id: "writer.table", label: "Insert Table…", enabled: canInsertTable(), run: askTable },
    ...COMMANDS.map((what) => ({ id: `writer.${what.toLowerCase().replace(" ", "-")}`, label: what.startsWith("Delete") ? what : `Add ${what}`, enabled: canTable(what), run: () => doTable(what) })),
    ...Object.entries(tableLooks()).map(([label, x]) => ({ id: `writer.${x.id}`, label, enabled: inTable() !== null, run: () => dressTable(x.to) })),
    { id: "writer.text-box", label: "Insert Text Box", run: insertBox },
    ...NEW.map((what) => ({ id: `writer.${what.toLowerCase()}`, label: `Insert ${what}`, run: () => insertShape(what) })),
    { id: "writer.next-object", label: "Select Next Object", enabled: placed().length > 0, run: nextThing },
    { id: "writer.duplicate", label: "Duplicate Object", enabled: holding().length > 0, run: duplicate },
    { id: "writer.to-front", label: "Bring to Front", enabled: holding().length > 0, run: () => arrange("front") },
    { id: "writer.to-back", label: "Send to Back", enabled: holding().length > 0, run: () => arrange("back") },
    { id: "writer.delete", label: "Delete Object", enabled: holding().length > 0, run: removeThings },
    { id: "writer.page-break", label: bare() ? "Add Page" : "Insert Page Break", run: pageBreak },
    { id: "writer.section", label: "Insert Section…", enabled: !bare() && !box() && !card(), run: newSection },
    { id: "writer.remove-page", label: "Remove Page", enabled: (s.now().sheets ?? 1) > 1, run: removePage },
    { id: "writer.page-setup", label: "Page Setup…", run: () => setSetup(true) },
    { id: "writer.link", label: linkHere() ? "Edit Link…" : "Add Link…", enabled: !bare() || box() !== undefined, run: editLink },
    { id: "writer.open-link", label: "Open Link", enabled: linkHere() !== null, run: () => follow(untrack(linkHere)?.link ?? "") },
    { id: "writer.remove-link", label: "Remove Link", enabled: linkHere() !== null, run: unlink },
    { id: "writer.spelling", label: "Spelling…", run: openSpelling },
    { id: "writer.next-misspelling", label: "Next Misspelled Word", run: nextMisspelling },
    { id: "writer.export-pdf", label: "Export as PDF", enabled: !busy(), run: exportPdf },
    // Word has nothing like a card that's laid out on a sheet.
    { id: "writer.save-word", label: "Save as Word", enabled: !busy() && !card(), run: saveWord },
  ];

  const tool = (icon: string, on: () => boolean, onClick: () => void) => button({ icon, class: () => (on() ? "tool on" : "tool"), onClick });
  const flat = (icon: string, onClick: () => void) => button({ icon, class: "flat", onClick });
  const fontName = (family?: string) => FONTS.find((f) => f.family === family)?.name ?? family ?? "";
  const named = <T extends string>(all: Readonly<Record<T, { name: string }>>, name: string) => (Object.keys(all) as T[]).find((k) => all[k].name === name)!;
  const top = hstack(
    { padding: [6, 10, 0, 10], gap: 2, align: "center", class: "bar" },
    textField({ bind: { doc: id, path: "title" }, placeholder: "Untitled", class: "title", grow: 1 }),
    // Here it takes no room from the tools, which would move the page under a click in a table.
    menu({ label: "Table", options: () => [...COMMANDS.filter(canTable), ...Object.keys(tableLooks())], hidden: () => inTable() === null,
      onChoose: (what) => {
        const look = untrack(tableLooks)[what];
        if (look) dressTable(look.to);
        else doTable(what as TableCommand);
      },
    }),
    flat("undo-2", () => step(s.undo)),
    flat("redo-2", () => step(s.redo)),
    flat("search", () => (setFinding(true), field.focusAll())),
    button({ icon: "file-cog", label: "Page", class: "flat", onClick: () => setSetup(true) }),
    button({ icon: "file-down", label: "PDF", class: "flat", onClick: exportPdf }),
    flat("printer", print),
    flat("trash-2", o.onDelete),
  );
  const INSERT = ["Picture…", "Picture on Page…", "Table…", "Text Box", ...NEW, "Page Break", "Section…"];
  const INSERT_BARE = ["Picture…", "Text Box", ...NEW, "Page"];
  const insert = () =>
    menu({
      label: "Insert", options: () => (bare() ? INSERT_BARE : INSERT),
      onChoose: (what) => {
        const shape = NEW.find((x) => x === what);
        if (shape) insertShape(shape);
        else if (what === "Text Box") insertBox();
        else if (what === "Page Break" || what === "Page") pageBreak();
        else if (what === "Section…") newSection();
        else if (what === "Table…") askTable();
        else pick(what === INSERT[1]);
      },
    });
  const bar = hstack(
    { gap: 2, padding: [6, 10], align: "center", class: "bar tools", wrap: true, hidden: () => (holding().length > 0 || bare()) && !box() },
    select({ w: 108, options: STYLE_IDS.map((x) => STYLES[x].name), value: () => STYLES[here().style].name, onChange: (n) => style(named(STYLES, n))() }),
    // A picture has a width where text has a font and size.
    select({
      w: 116, hidden: () => !here().picture, options: () => [...new Set([...WIDTHS, share()])].sort((a, b) => a - b).map((n) => `${n}% wide`), value: () => `${share()}% wide`,
      onChange: (n) => then(() => resize(parseInt(n, 10)))(),
    }),
    select({ w: 164, hidden: () => here().picture !== undefined, options: () => [...new Set([...FONTS.map((f) => f.name), fontName(look().font)])], value: () => fontName(look().font), onChange: (n) => then(() => dress({ font: FONTS.find((f) => f.name === n)?.family ?? n }))() }),
    select({
      w: 62, hidden: () => here().picture !== undefined, options: () => [...new Set([...SIZES, look().size ?? 0])].sort((a, b) => a - b).map((n) => (n ? String(n) : "")), value: () => String(look().size ?? ""),
      onChange: (n) => then(() => dress({ size: Number(n) || undefined }))(),
    }),
    tool("bold", () => look().bold === true, toggle("bold")),
    tool("italic", () => look().italic === true, toggle("italic")),
    tool("underline", () => look().underline === true, toggle("underline")),
    tool("strikethrough", () => look().strike === true, toggle("strike")),
    tool("baseline", () => false, colour),
    tool("highlighter", () => look().highlight !== undefined, highlight),
    tool("link", () => linkHere() !== null, editLink),
    flat("remove-formatting", clear),
    ...ALIGNS.map((a) => tool(a.icon, () => (here().align ?? "left") === a.align, align(a.align))),
    tool("list", () => here().list === "bullet", list("bullet")),
    tool("list-ordered", () => here().list === "number", list("number")),
    flat("indent-decrease", then(() => indent(-1))),
    flat("indent-increase", then(() => indent(1))),
    select({
      w: 68, icon: "list-chevrons-up-down", options: () => [...new Set([...LINES, here().line ?? STYLES[here().style].line])].sort((a, b) => a - b).map(String), value: () => String(here().line ?? STYLES[here().style].line),
      onChange: (n) => then(() => shape((p) => (Number(n) === STYLES[p.style].line ? but(p, ["line"]) : { ...p, line: Number(n) })))(),
    }),
    button({ label: "Place on Page", class: "flat", hidden: () => !here().picture, onClick: free }),
    insert(),
  );
  /** The tools for pages with no text, with nothing on them selected. */
  const pageBar = hstack(
    { gap: 6, padding: [6, 10], align: "center", class: "bar tools", wrap: true, hidden: () => !bare() || box() !== undefined || holding().length > 0 },
    insert(),
    button({ icon: "file-plus", label: "Add Page", class: "flat", onClick: addPage }),
    button({ icon: "file-minus", label: "Remove Page", class: "flat", hidden: () => (s.now().sheets ?? 1) < 2, onClick: removePage }),
  );
  const COLOURS = ["Colour…", "None"];
  const ORDER: readonly { name: string; where: Where }[] = [
    { name: "Bring to Front", where: "front" }, { name: "Bring Forward", where: "forward" }, { name: "Send Backward", where: "backward" }, { name: "Send to Back", where: "back" },
  ];
  const DEPTHS = ["In front of text", "Behind text", "Text above and below", "Text around"];
  const HOW = ["front", "behind", "apart", "around"] as const;
  const how = (t?: Placed) => HOW.indexOf(t?.wrap ?? (t?.behind ? "behind" : "front"));
  const STAYS = ["Moves with text", "Stays on page"];
  const drawnOnes = () => holding().some((t) => t.kind !== "image");
  /** The tools for what's selected on the page, in place of the text's. */
  const thingBar = hstack(
    { gap: 6, padding: [6, 10], align: "center", class: "bar tools", wrap: true, hidden: () => holding().length === 0 || box() !== undefined },
    menu({ label: "Fill", options: COLOURS, hidden: () => !holding().some((t) => t.kind === "rect" || t.kind === "ellipse"), onChoose: (c) => (c === COLOURS[0] ? ink("fill") : (wear({ fill: "none" }), focusThings())) }),
    menu({ label: "Line", options: COLOURS, hidden: () => !drawnOnes(), onChoose: (c) => (c === COLOURS[0] ? ink("stroke") : (wear({ stroke: "none" }), focusThings())) }),
    select({
      w: 84, hidden: () => !drawnOnes(), options: () => [...new Set([...WIDE, lineWide()])].sort((a, b) => a - b).map((n) => `${n} px`), value: () => `${lineWide()} px`,
      onChange: (n) => (wear({ strokeWidth: parseFloat(n) }), focusThings()),
    }),
    select({ w: 170, hidden: bare, options: DEPTHS, value: () => DEPTHS[how(holding()[0])]!, onChange: (n) => putBy(HOW[DEPTHS.indexOf(n)]!) }),
    select({ w: 150, hidden: bare, options: STAYS, value: () => STAYS["page" in (holding()[0]?.on ?? {}) ? 1 : 0]!, onChange: (n) => pinTo(n === STAYS[1]) }),
    menu({ label: "Arrange", options: ORDER.map((x) => x.name), onChoose: (n) => arrange(ORDER.find((x) => x.name === n)!.where) }),
    button({ label: "Put in Text", class: "flat", hidden: () => bare() || holding().length !== 1 || holding()[0]!.kind !== "image", onClick: intoText }),
    flat("copy", duplicate),
    flat("trash-2", removeThings),
    insert(),
  );
  function lineWide(): number {
    return holding().find((t) => t.kind !== "image")?.strokeWidth ?? 1;
  }
  /** How much of the text's width the picture here is, in percent. */
  function share(): number {
    return Math.round((Math.min(here().picture?.w ?? 0, room(pageHere()).w) / room(pageHere()).w) * 100);
  }

  const findBar = hstack(
    { gap: 6, padding: [6, 10], align: "center", class: "bar tools", hidden: () => !finding(), onKey: (e) => e.key === "Escape" && closeFind() },
    textField({ search: true, placeholder: "Find", control: field, value: query, onChange: setQuery, onSubmit: () => go(1, false), w: 200 }),
    label({ text: () => (query() === "" ? "" : places().length === 0 ? "Not found" : nth() >= 0 ? `${nth() + 1} of ${places().length}` : countText(places().length, "place", "places")), class: "hint", w: 80 }),
    flat("chevron-up", () => go(-1)),
    flat("chevron-down", () => go(1)),
    textField({ placeholder: "Replace with", value: instead, onChange: setInstead, onSubmit: () => swap(false), w: 200 }),
    button({ label: "Replace", onClick: () => swap(false) }),
    button({ label: "Replace All", onClick: () => swap(true) }),
    label({ text: "", grow: 1 }),
    flat("x", closeFind),
  );

  const clipboard = {
    onCopy: copy,
    onCut: () => {
      const [from, to] = range();
      if (from === to) return;
      copy();
      put([]);
    },
    onPaste: paste,
  };
  const text = richText({
    ...main.props, onSelect, onParagraph, zoom,
    onPages: setAt,
    pages: () => ({ ...sheet(page()), least: Math.max(s.now().sheets ?? 1, pagesFor(placed())), bare: bare() }),
    tables: () => shownTables(s.now().tables),
    onTable: ({ table, columns }) => s.edit({ tables: resized(untrack(s.now).tables, table, columns) }),
    avoid: () => (bare() ? [] : placed().filter((t) => t.wrap).map((t) => roomFor(shown(t)))),
    onParas: (at) => {
      parasAt = at;
    },
    things: { behind: thingsOn(layersOf[0]!, 0), front: thingsOn(layersOf[1]!, 1) },
    highlight: () => places().flatMap((p) => (p.box === undefined ? [p.at] : [])),
    onLink: follow,
    marks: () => misspelled(flowing()),
    ...spelled(),
    grow: 1,
    class: "desk",
    ...clipboard,
  });

  const counted = memo(() => {
    const [from, to] = selection();
    const all = countText(wordsIn(flowing()) + boxesIn(placed()).reduce((n, t) => n + wordsIn(t.paras), 0), "word", "words");
    return from < to ? `${countText(wordsIn(slice(typed(), from, to)), "word", "words")} of ${all}` : all;
  });
  const status = hstack(
    { padding: [4, 12], gap: 12, align: "center", class: "bar status" },
    label({ text: () => `Page ${at().page} of ${at().pages}`, class: "hint" }),
    label({ text: () => (card() ? sideName(card()!, at().page, at().pages) : ""), class: "hint", hidden: () => !card() }),
    label({ text: counted, class: "hint" }),
    label({ text: () => problem() || (busy() ? "Making the file…" : message() || (linkHere() ? shownAddress(linkHere()!.link) : "")), class: () => (problem() ? "err" : "hint"), truncate: true, grow: 1 }),
    button({ label: "Dismiss", hidden: () => problem() === "", onClick: () => setProblem("") }),
    button({ icon: "spell-check", class: "flat", onClick: openSpelling }),
    flat("zoom-out", () => zoomBy(-1)),
    label({ text: () => `${Math.round(zoom() * 100)}%`, w: 40, align: "center", class: "hint" }),
    flat("zoom-in", () => zoomBy(1)),
  );

  const line = (name: string, ...controls: UiNode[]) => hstack({ gap: 10, align: "center" }, label({ text: name, w: 90 }), ...controls);
  const names = (all: Readonly<Record<string, { name: string }>>) => Object.values(all).map((x) => x.name);
  const nameIn = (all: Readonly<Record<string, { name: string }>>, id: string) => all[id]?.name ?? OWN;
  const OWN = "Custom";
  const TURNS = ["Upright", "Sideways"];
  /** What's being typed as one of the lengths. It shows as typed while the page has one of
   * `seen`, what it was and what's been typed since: each takes a moment to be saved.
   * What isn't a length it can have puts the page back as it was. */
  const [draft, setDraft] = signal<{ key: string; text: string; ok: boolean; seen: readonly number[]; was: Page } | null>(null);
  const choose = (to: Partial<Page>) => {
    setDraft(null);
    setPage(to);
  };
  const length = (key: string, w: number, now: () => number, change: (n: number) => Partial<Page> | null) => {
    const mine = () => (draft()?.key === key ? draft() : null);
    const type = (text: string) => {
      const px = readLength(text, o.unit);
      const to = px === null ? null : change(px);
      const { seen, was } = untrack(mine) ?? { seen: [untrack(now)], was: untrack(pageHere) };
      setDraft({ key, text, ok: to !== null, seen: to ? [...seen, px!] : seen, was });
      setPage(to ?? { size: undefined, sides: undefined, ...was });
    };
    return textField({
      w, onChange: type, onScrub: type,
      scrub: { min: 0, step: 0.1 },
      value: () => {
        const d = mine();
        return d?.seen.includes(now()) ? d.text : lengthText(now(), o.unit);
      },
      class: () => (mine()?.ok === false ? "err" : ""),
    });
  };
  const side = (name: string, i: number, facing = name) =>
    hstack({ gap: 6, align: "center" }, label({ text: () => (page().facing ? facing : name), w: 48, class: "hint" }), length(name, 80, () => sheet(pageHere()).margins[i]!, (n) => margined(untrack(pageHere), i, n)));
  const closeSetup = () => {
    setDraft(null);
    setSetup(false);
  };
  const sections = memo(() => flowing().some((p) => p.section !== undefined));
  const isStart = () => JSON.stringify(readPage(pageHere())) === JSON.stringify(readPage(o.starts.value()));
  const PLAIN_PAGES = "Ordinary pages";
  const kinds = kindsFor(o.starts.value().paper === "a4" || o.unit === "cm" ? "a4" : "letter");
  /** What cards have no use for: their kind says it. */
  const ordinary = (what: UiNode) => vstack({ hidden: () => card() !== undefined }, what);
  const setupDialog = dialog(
    { hidden: () => !setup(), onCancel: closeSetup, gap: 12, padding: 20, w: 420 },
    label({ text: "Page Setup", size: 18, weight: "bold" }),
    label({ text: () => `The section with page ${at().page}. The rest of the document stays as it is.`, class: "hint", hidden: () => part() < 0 && !sections() }),
    line("Pages", select({ grow: 1, options: [PLAIN_PAGES, ...kinds.map((k) => CARDS[k].name)], value: () => (card() ? CARDS[card()!.id].name : PLAIN_PAGES), onChange: (n) => setKind(kinds.find((k) => CARDS[k].name === n) ?? null), hidden: () => part() >= 0 || sections() })),
    vstack(
      { gap: 10, hidden: () => !card() },
      label({ text: () => (card() ? cardText(card()!) : ""), class: "hint" }),
      sheetPicture(() => (setup() ? card() : undefined), () => at().pages),
      checkbox({ label: "Every second page is the back of the one before", checked: () => card()?.back === true, onChange: (back) => setCard({ ...untrack(card)!, back }), hidden: () => !card() || !canHaveBacks(card()!.id) }),
      checkbox({ label: "Marks to cut by", checked: () => card()?.marks === true, onChange: (marks) => setCard({ ...untrack(card)!, marks }), hidden: () => !card() || !canMark(card()!.id) }),
    ),
    ordinary(line("Paper", select({ grow: 1, options: [...names(PAPERS), OWN], value: () => nameIn(PAPERS, pageHere().paper), onChange: (n) => choose(onPaper(untrack(pageHere), n === OWN ? "custom" : named(PAPERS, n))) }))),
    ordinary(line("Size", length("w", 126, () => sheet(pageHere()).w, (n) => sized(untrack(pageHere), "w", n)), label({ text: "×" }), length("h", 126, () => sheet(pageHere()).h, (n) => sized(untrack(pageHere), "h", n)))),
    ordinary(line("Turned", select({ grow: 1, options: TURNS, value: () => TURNS[pageHere().landscape ? 1 : 0]!, onChange: (n) => choose({ landscape: n === TURNS[1] }) }))),
    line("Margins", select({ grow: 1, options: [...names(MARGINS), OWN], value: () => nameIn(MARGINS, pageHere().margins), onChange: (n) => choose(n === OWN ? { margins: "custom", sides: sheet(untrack(pageHere)).margins } : { margins: named(MARGINS, n), sides: undefined }) })),
    line("", side("Top", 0), side("Bottom", 2)),
    line("", side("Left", 3, "Inside"), side("Right", 1, "Outside")),
    ordinary(checkbox({ label: "Number the pages", checked: () => pageHere().numbers, onChange: (numbers) => setPage({ numbers }) })),
    ordinary(checkbox({ label: "Facing pages, as in a book", checked: () => page().facing === true, onChange: (facing) => setDocument({ facing }) })),
    checkbox({ label: "No flowing text, only what you place", checked: bare, onChange: setBare }),
    label({ text: "The text is kept. It shows again when you turn this off.", class: "hint", hidden: () => !bare() || wordsIn(paras()) === 0 }),
    hstack({ hidden: () => part() < 0 }, button({ label: "Join to the Section Before", onClick: joinSection })),
    hstack(
      { gap: 8, align: "center" },
      button({ label: "Use for New Documents", hidden: () => isStart() || card() !== undefined, onClick: () => o.starts.save(untrack(pageHere)) }),
      label({ text: () => (isStart() ? "New documents start like this." : ""), class: "hint", grow: 1 }),
      button({ label: "Done", class: "primary", onClick: closeSetup }),
    ),
  );

  const linkDialog = dialog(
    { hidden: () => linking() === null, onCancel: closeLink, gap: 12, padding: 20, w: 440 },
    label({ text: () => (linking()?.was ? "Edit Link" : "Add Link"), size: 18, weight: "bold" }),
    vstack({ hidden: () => linking()?.from !== linking()?.to }, line("Text", textField({ grow: 1, value: linkText, onChange: setLinkText, onSubmit: makeLink, control: wordsField, placeholder: "The address, if you leave this empty" }))),
    line("Address", textField({ grow: 1, value: linkTo, onChange: setLinkTo, onSubmit: makeLink, control: linkField, placeholder: "www.example.com or name@example.com" })),
    label({ text: () => (linkTo().trim() !== "" && !address(linkTo()) ? "That isn’t a web or email address." : "Command-click a link to open it."), class: () => (linkTo().trim() !== "" && !address(linkTo()) ? "err" : "hint") }),
    hstack(
      { gap: 8 },
      button({ label: "Remove Link", hidden: () => !linking()?.was, onClick: unlink }),
      label({ text: "", grow: 1 }),
      button({ label: "Cancel", onClick: closeLink }),
      button({ label: () => (linking()?.was ? "Save" : "Add"), class: "primary", onClick: makeLink }),
    ),
  );

  const counts = (k: "rows" | "columns", more: object = {}) =>
    textField({ w: 80, value: () => newTable()?.[k] ?? "", onChange: (v) => setNewTable((t) => t && { ...t, [k]: v }), onSubmit: insertTable, ...more });
  const tableDialog = dialog(
    { hidden: () => newTable() === null, onCancel: closeTable, gap: 12, padding: 20, w: 360 },
    label({ text: "Insert Table", size: 18, weight: "bold" }),
    line("Rows", counts("rows", { control: rowsField })),
    line("Columns", counts("columns")),
    label({ text: () => (tableSize() ? "The first row is a heading. Tab goes to the next cell." : `Up to ${MOST_COLUMNS} columns, and ${MOST.toLocaleString()} cells in all.`), class: () => (tableSize() ? "hint" : "err") }),
    hstack(
      { gap: 8 },
      label({ text: "", grow: 1 }),
      button({ label: "Cancel", onClick: closeTable }),
      button({ label: "Insert", class: "primary", onClick: insertTable }),
    ),
  );

  const NOT_CHECKED = "Not checked";
  const calledIn = (tag: string | null) => (tag === null ? NOT_CHECKED : languageName(tag));
  /** A row for each word, with a way to take it out. */
  const wordRows = (all: () => readonly string[], out: (word: string) => void) =>
    scroll({ h: () => Math.min(150, 30 * all().length), hidden: () => all().length === 0 }, vstack({}, each(() => [...all()], (w) => w, (w) => hstack({ h: 30, align: "center", gap: 8 }, label({ text: w, grow: 1 }), button({ icon: "x", class: "flat", onClick: () => out(untrack(w)) })))));
  const spellingDialog = dialog(
    { hidden: () => !spellingSetup(), onCancel: () => setSpellingSetup(false), gap: 12, padding: 20, w: 420 },
    label({ text: "Spelling", size: 18, weight: "bold" }),
    checkbox({ label: "Underline misspelled words", checked: () => o.checks.value().on, onChange: (on) => o.checks.save({ ...untrack(o.checks.value), on }) }),
    line("Written in", select({
      grow: 1, options: () => [...new Set([...languages(), ...(language() ? [language()!] : [])])].map(languageName).concat(NOT_CHECKED), value: () => calledIn(language()),
      onChange: (n) => void db.update(id, { language: untrack(languages).find((l) => languageName(l) === n) ?? NO_LANGUAGE }).catch(fail),
    })),
    label({ text: checker.problem, class: "err", hidden: () => checker.problem() === "" }),
    label({ text: "Right-click an underlined word for suggestions. What you write is checked on this device.", class: "hint" }),
    label({ text: "Your dictionary", class: "hint", hidden: () => mine().length === 0 }),
    wordRows(mine, forget),
    label({ text: "Ignored in this document", class: "hint", hidden: () => ignored().length === 0 }),
    wordRows(ignored, (word) => void db.update(id, { ignored: untrack(ignored).filter((w) => w !== word) }).catch(fail)),
    hstack(
      { gap: 8, align: "center" },
      button({ label: "Use for Other Documents", hidden: () => (language() ?? NO_LANGUAGE) === o.checks.value().language, onClick: () => o.checks.save({ ...untrack(o.checks.value), language: untrack(language) ?? NO_LANGUAGE }) }),
      label({ text: "", grow: 1 }),
      button({ label: "Done", class: "primary", onClick: () => setSpellingSetup(false) }),
    ),
  );

  // What the Word file it's a copy of had that it hasn't.
  const imported = memo(() => importedText(s.doc()?.data.imported));
  const importedBar = hstack(
    { gap: 8, padding: [6, 12], align: "center", hidden: () => imported() === "" },
    icon({ name: "info", color: "$muted" }),
    label({ text: imported, size: 12, color: "$muted", grow: 1 }),
    button({ label: "Dismiss", onClick: () => void db.update(o.doc.id, { imported: null }).catch((e: Error) => setProblem(e.message)) }),
  );
  const node = vstack({ grow: 1, h: "fill" }, top, bar, thingBar, pageBar, findBar, importedBar, printing.status(), text, status, setupDialog, linkDialog, tableDialog, spellingDialog, pictures.node);
  return { node, actions, unsaved: s.unsaved, flush: s.flush, focus: back };
}
