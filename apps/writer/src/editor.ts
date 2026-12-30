// One piece of writing, open: the tools, its pages and the bar under them.
//
// The text area does the typing and the laying out, and tells of each edit; the
// paragraphs here (model.ts) take the same edit, and what's changed here is told back
// (mirror.ts). So typing never waits for the app, and there's one way to change
// anything: make new paragraphs, and `edit`.

import {
  button, checkbox, db, dialog, effect, hstack, label, memo, menu, onCleanup, printing, richControl, richText, select, signal, textControl, textField, untrack, vstack,
  type AppAction, type ColorPicker, type Doc, type ParagraphKey, type PasteEvent, type RichEdit, setClipboard, type UiNode,
} from "@idealos/sdk";
import { countText } from "../../../sdk/src/count.ts";
import { fromHtml, toHtml, toText } from "./html.ts";
import { changeTo, drawn, drawnLook, heardLook, markers, ownOf, told } from "./mirror.ts";
import {
  type Align, atLevel, but, chars, crossed, dressed, edit, found, inStyle, lengthOf, type ListKind, listTyped, lookFor, lookOver, type Para, para, type Paras, pasted, PICTURE, place, plain, PLAIN,
  replaced, reshaped, type Shift, slice, splice, startOf, titleOf, totalOf, touched, wordsIn,
} from "./model.ts";
import { picturePicker } from "./pictures.ts";
import { store } from "./store.ts";
import { FONTS, LINES, type Look, MARGINS, own, PAPERS, type Page, readPage, room, sheet, SIZES, STYLE_IDS, type StyleId, STYLES } from "./styles.ts";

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
  /** Write a node's pages as a PDF; its blob, and what's not in it. */
  exportPdf: (node: UiNode, title: string) => Promise<{ blob: string; left_out: readonly { what: string }[] }>;
  /** Ask to delete it. */
  onDelete: () => void;
}

/** What was last copied here, which the clipboard has only as HTML. */
let clip: { text: string; paras: Paras } | null = null;

export function editor(o: EditorOptions): Editor {
  const { id } = o.doc;
  const [problem, setProblem] = signal("");
  const [message, setMessage] = signal("");
  const s = store(o.doc, setProblem);
  const [typing, setTyping] = signal<Look | null>(null);
  const [zoom, setZoom] = signal(1);
  const [at, setAt] = signal({ page: 1, pages: 1 });
  const [busy, setBusy] = signal(false);
  const control = richControl();
  const paras = memo(() => s.now().paras);
  const page = memo(() => readPage(s.doc()?.data.page), (a, b) => JSON.stringify(a) === JSON.stringify(b));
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

  let mirror = drawn(untrack(paras), room(untrack(page)));
  /** The last edit it told of. */
  let rev = 0;
  /** How many changes it's been sent, and those it hadn't made at that edit: what they did
   * to the text. */
  let sent = 0;
  let unseen: { n: number; shift: Shift }[] = [];
  /** What to select once it has the next change. */
  let wanted: readonly [number, number] | null = null;
  const sync = () => {
    const want = drawn(untrack(paras), room(untrack(page)));
    const change = changeTo(mirror, want);
    mirror = want;
    const to = wanted;
    wanted = null;
    if (change) {
      control.change({ rev, ...change.change, ...(to ? { select: to } : {}) });
      sent++;
      if (change.shift) unseen.push({ n: sent, shift: change.shift });
    } else if (to) control.select(...to);
  };
  effect(() => {
    paras();
    page();
    untrack(sync);
  });

  const selection = (): [number, number] => {
    const [a, c] = s.now().selection;
    return a < c ? [a, c] : [c, a];
  };
  const range = () => untrack(selection);
  /** One edit made here, and what's selected after it (the same, unless said). */
  const change = (now: Paras, to: readonly [number, number] = untrack(s.now).selection, run?: string) => {
    wanted = to;
    s.edit(now, to, run);
    sync();
  };
  const step = (go: () => void) => {
    go();
    wanted = untrack(s.now).selection;
    sync();
    control.focus();
  };

  const onEdit = (heard: RichEdit) => {
    rev = heard.rev;
    const look = heardLook(heard.look);
    // It's where it would be had the text area made the changes on their way to it.
    let e = heard;
    unseen = unseen.filter((u) => u.n > heard.seen).map((u) => {
      const [now, shift] = crossed(e, u.shift);
      e = now;
      return { n: u.n, shift };
    });
    mirror = splice(mirror, e, look);
    const was = untrack(paras);
    const caret = e.at + chars(e.insert);
    const now = edit(was, e, ownOf(look));
    setTyping(null);
    if (now === was) wanted = [caret, caret];
    s.edit(now, [caret, caret], e.insert === "\n" ? undefined : e.insert ? "type" : "delete");
    sync();
    const list = e.insert === " " ? listTyped(now, caret) : null;
    if (list) {
      const start = startOf(list, place(now, caret)[0]);
      change(list, [start, start]);
    }
  };
  const onSelect = (to: readonly [number, number]) => {
    const [a, c] = untrack(s.now).selection;
    if (a === to[0] && c === to[1]) return;
    setTyping(null);
    s.select(to);
  };
  const onParagraph = ({ key, at }: ParagraphKey) => {
    const now = untrack(paras);
    if (key === "indent" || key === "outdent") return indent(key === "indent" ? 1 : -1);
    change(reshaped(now, at, at, (p) => {
      if (key === "enter") return p.level ? atLevel(p, -1) : but(p, ["list"]);
      if (p.list) return but(p, ["list"]);
      return p.level ? atLevel(p, -1) : but(p, ["break"]);
    }));
  };
  const onLost = (since: number) => {
    rev = since;
    mirror = drawn(untrack(paras), room(untrack(page)));
    sent++;
    unseen = [];
    control.change({ rev, at: 0, remove: Number.MAX_SAFE_INTEGER, insert: mirror.map(told), select: untrack(s.now).selection });
  };

  // --- Looks and paragraphs -----------------------------------------------------------

  /** The paragraph the selection starts in, and how the text in it looks. */
  const here = memo((): Para => paras()[place(paras(), selection()[0])[0]]!);
  const look = memo((): Look => {
    const [from, to] = selection();
    const next = typing();
    return next && from === to ? { ...STYLES[here().style].look, ...next } : lookOver(paras(), from, to);
  });
  const dress = (to: Partial<Look>, run?: string) => {
    const [from, end] = range();
    const now = untrack(paras);
    const p = untrack(here);
    if (from < end || lengthOf(p) === 0) return change(dressed(now, from, end, to), undefined, run && `${run} ${from} ${end}`);
    const next = own(p.style, { ...(untrack(typing) ?? lookFor(now, from)), ...to });
    setTyping(next);
    control.typeAs(drawnLook(p.style, next));
  };
  /** Do it, and go on typing. */
  const then = (go: () => void) => () => {
    go();
    control.focus();
  };
  const toggle = (k: "bold" | "italic" | "underline" | "strike") => then(() => dress({ [k]: untrack(look)[k] !== true }));
  const shape = (to: (p: Para) => Para) => change(reshaped(untrack(paras), ...range(), to));
  const style = (id: StyleId) => then(() => shape((p) => (p.picture ? p : inStyle(p, id))));
  const align = (to: Align) => then(() => shape((p) => (to === "left" ? but(p, ["align"]) : { ...p, align: to })));
  const list = (kind: ListKind) => then(() => {
    const now = untrack(paras);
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

  const put = (bits: Paras) => {
    const [now, caret] = pasted(untrack(paras), ...range(), bits);
    change(now, [caret, caret]);
  };
  const pageBreak = then(() => {
    const now = untrack(paras);
    const [from, to] = range();
    const [i, off] = place(now, from);
    if (from === to && off === 0 && lengthOf(now[i]!) > 0) return change(now.with(i, { ...now[i]!, break: true }));
    const split = edit(now, { at: from, remove: to - from, insert: "\n" }, lookFor(now, from));
    const k = place(split, from + 1)[0];
    change(split.with(k, { ...split[k]!, break: true }), [from + 1, from + 1]);
  });
  const insertPicture = (blob: string, width: number, height: number) => {
    const { w, h } = room(untrack(page));
    const k = Math.min(1, w / Math.max(1, width), h / Math.max(1, height));
    const picture = { blob, w: Math.max(1, Math.round(width * k)), h: Math.max(1, Math.round(height * k)) };
    put([para({ picture, runs: [{ text: PICTURE, look: PLAIN }], align: "center" })]);
    // There's always somewhere to go on writing.
    const now = untrack(paras);
    if (now.at(-1)?.picture) change([...now, para()], [totalOf(now) + 1, totalOf(now) + 1], "picture");
  };
  const pictures = picturePicker({ onPick: (p) => then(() => insertPicture(p.blob, p.w, p.h))(), fail });
  const resize = (percent: number) => {
    const w = (room(untrack(page)).w * percent) / 100;
    shape((p) => (p.picture ? { ...p, picture: { ...p.picture, w, h: (p.picture.h * w) / p.picture.w } } : p));
  };

  const copy = () => {
    const [from, to] = range();
    if (from === to) return;
    const bits = slice(untrack(paras), from, to);
    const text = toText(bits, bits.length > 1 ? markers(bits) : [""]);
    clip = { text, paras: bits };
    void setClipboard({ text, html: toHtml(bits) }).catch(fail);
  };
  const paste = (e: PasteEvent) => {
    if (e.image) return insertPicture(e.image.blob, e.image.width, e.image.height);
    if (clip && e.text === clip.text) return put(clip.paras);
    const styled = e.html ? fromHtml(e.html) : [];
    put(styled.length > 0 ? styled : plain(e.text));
  };

  // --- Finding --------------------------------------------------------------------------

  const [finding, setFinding] = signal(false);
  const [query, setQuery] = signal("");
  const [instead, setInstead] = signal("");
  const field = textControl();
  const places = memo(() => (finding() ? found(paras(), query()) : []));
  const nth = memo(() => {
    const [from, to] = selection();
    return places().findIndex(([a, b]) => a === from && b === to);
  });
  const go = (by: 1 | -1, focus = true) => {
    const all = untrack(places);
    if (all.length === 0) return;
    const [from, to] = range();
    const next = by > 0 ? all.find(([a]) => a >= (from === to ? from : from + 1)) : all.findLast(([, b]) => b <= from);
    const [a, b] = next ?? (by > 0 ? all[0]! : all.at(-1)!);
    control.select(a, b);
    s.select([a, b]);
    if (focus) control.focus();
  };
  const swap = (every: boolean) => {
    const all = untrack(places);
    const these = every ? all : all.slice(untrack(nth)).slice(0, untrack(nth) < 0 ? 0 : 1);
    if (these.length > 0) {
      const [a] = these[0]!;
      const end = a + chars(untrack(instead));
      change(replaced(untrack(paras), these, untrack(instead)), every ? [a, a] : [end, end]);
      if (every) tell(`Replaced ${countText(these.length, "place", "places")}.`);
    }
    if (!every) go(1, false);
  };
  const closeFind = () => {
    setFinding(false);
    control.focus();
  };

  // --- PDF and print ----------------------------------------------------------------------

  /** It as a PDF in Reader; that document's id. */
  const pdf = async (): Promise<string> => {
    const name = untrack(title);
    const made = await o.exportPdf(text, name);
    const doc = await db.put("Document", { type: "application/pdf", title: name, pages: untrack(at).pages, blob: { $blob: made.blob } });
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
  const print = making("printed", async () => printing.print(await pdf()));

  // --- The window's part --------------------------------------------------------------------

  const zoomBy = (by: 1 | -1) => setZoom((z) => (by > 0 ? ZOOMS.find((x) => x > z) : ZOOMS.findLast((x) => x < z)) ?? z);
  const [setup, setSetup] = signal(false);
  const setPage = (to: Partial<Page>) => void db.update(id, { page: { ...untrack(page), ...to } }).catch(fail);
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
    { id: "writer.picture", label: "Insert Picture…", run: pictures.show },
    { id: "writer.page-break", label: "Insert Page Break", run: pageBreak },
    { id: "writer.page-setup", label: "Page Setup…", run: () => setSetup(true) },
    { id: "writer.export-pdf", label: "Export as PDF", enabled: !busy(), run: exportPdf },
  ];

  const tool = (icon: string, on: () => boolean, onClick: () => void) => button({ icon, class: () => (on() ? "tool on" : "tool"), onClick });
  const flat = (icon: string, onClick: () => void) => button({ icon, class: "flat", onClick });
  const fontName = (family?: string) => FONTS.find((f) => f.family === family)?.name ?? family ?? "";
  const named = <T extends string>(all: Readonly<Record<T, { name: string }>>, name: string) => (Object.keys(all) as T[]).find((k) => all[k].name === name)!;
  const top = hstack(
    { padding: [6, 10, 0, 10], gap: 2, align: "center", class: "bar" },
    textField({ bind: { doc: id, path: "title" }, placeholder: "Untitled", class: "title", grow: 1 }),
    flat("undo-2", () => step(s.undo)),
    flat("redo-2", () => step(s.redo)),
    flat("search", () => (setFinding(true), field.focusAll())),
    button({ icon: "file-cog", label: "Page", class: "flat", onClick: () => setSetup(true) }),
    button({ icon: "file-down", label: "PDF", class: "flat", onClick: exportPdf }),
    flat("printer", print),
    flat("trash-2", o.onDelete),
  );
  const INSERT = ["Picture…", "Page Break"];
  const bar = hstack(
    { gap: 2, padding: [6, 10], align: "center", class: "bar tools", wrap: true },
    select({ w: 108, options: STYLE_IDS.map((x) => STYLES[x].name), value: () => STYLES[here().style].name, onChange: (n) => style(named(STYLES, n))() }),
    // A picture has a width where text has a font and size.
    select({
      w: 228, hidden: () => !here().picture, options: () => [...new Set([...WIDTHS, share()])].sort((a, b) => a - b).map((n) => `${n}% wide`), value: () => `${share()}% wide`,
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
    menu({ label: "Insert", options: INSERT, onChoose: (what) => (what === INSERT[0] ? pictures.show() : pageBreak()) }),
  );
  /** How much of the text's width the picture here is, in percent. */
  function share(): number {
    return Math.round((Math.min(here().picture?.w ?? 0, room(page()).w) / room(page()).w) * 100);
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

  const text = richText({
    paragraphs: mirror.map(told),
    control, onEdit, onSelect, onParagraph, onLost, zoom,
    onPages: setAt,
    pages: () => sheet(page()),
    highlight: places,
    grow: 1,
    class: "desk",
    onCopy: copy,
    onCut: () => {
      const [from, to] = range();
      if (from === to) return;
      copy();
      put([]);
    },
    onPaste: paste,
  });

  const words = memo(() => {
    const [from, to] = selection();
    const all = countText(wordsIn(paras()), "word", "words");
    return from < to ? `${countText(wordsIn(slice(paras(), from, to)), "word", "words")} of ${all}` : all;
  });
  const status = hstack(
    { padding: [4, 12], gap: 12, align: "center", class: "bar status" },
    label({ text: () => `Page ${at().page} of ${at().pages}`, class: "hint" }),
    label({ text: words, class: "hint" }),
    label({ text: () => problem() || (busy() ? "Making the PDF…" : message()), class: () => (problem() ? "err" : "hint"), truncate: true, grow: 1 }),
    button({ label: "Dismiss", hidden: () => problem() === "", onClick: () => setProblem("") }),
    flat("zoom-out", () => zoomBy(-1)),
    label({ text: () => `${Math.round(zoom() * 100)}%`, w: 40, align: "center", class: "hint" }),
    flat("zoom-in", () => zoomBy(1)),
  );

  const line = (name: string, control: UiNode) => hstack({ gap: 10, align: "center" }, label({ text: name, w: 90 }), control);
  const names = (all: Readonly<Record<string, { name: string }>>) => Object.values(all).map((x) => x.name);
  const TURNS = ["Upright", "Sideways"];
  const setupDialog = dialog(
    { hidden: () => !setup(), onCancel: () => setSetup(false), gap: 12, padding: 20, w: 360 },
    label({ text: "Page Setup", size: 18, weight: "bold" }),
    line("Paper", select({ grow: 1, options: names(PAPERS), value: () => PAPERS[page().paper].name, onChange: (n) => setPage({ paper: named(PAPERS, n) }) })),
    line("Turned", select({ grow: 1, options: TURNS, value: () => TURNS[page().landscape ? 1 : 0]!, onChange: (n) => setPage({ landscape: n === TURNS[1] }) })),
    line("Margins", select({ grow: 1, options: names(MARGINS), value: () => MARGINS[page().margins].name, onChange: (n) => setPage({ margins: named(MARGINS, n) }) })),
    checkbox({ label: "Number the pages", checked: () => page().numbers, onChange: (numbers) => setPage({ numbers }) }),
    hstack({ justify: "end" }, button({ label: "Done", class: "primary", onClick: () => setSetup(false) })),
  );

  const node = vstack({ grow: 1, h: "fill" }, top, bar, findBar, printing.status(), text, status, setupDialog, pictures.node);
  return { node, actions, unsaved: s.unsaved, flush: s.flush, focus: () => control.focus() };
}
