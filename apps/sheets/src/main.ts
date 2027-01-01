// Sheets: spreadsheets.
//
// On the left the spreadsheets there are, most recently changed first. The one open has
// its tools and the bar for what's in a cell over its grid (grid.ts). It's a Spreadsheet
// document, `{title, sheets: {main: {name, order, cells: {B7: …}, looks: {B7: …}, widths:
// {B: …}, columns, frozen, merged}, …}}`, saved as it's changed: each cell is a field of its own, so edits on two
// devices merge cell by cell (book.ts, sheet.ts, store.ts). Its tabs are tabs.ts. A cell is a number, a yes or no, or text, which
// starting with `=` is a formula (formula.ts, functions.ts, calc.ts).

import style from "./style.css";
import {
  agoText, button, checkbox, colorPicker, db, dialog, each, effect, hstack, icon, installedPalettes, label, listStatus, memo, menu, onCleanup, opens, openWindow, printing, request, select, signal, split, textField, untrack, virtualList, vstack, windowsKept,
  type AppAction, type Doc,
} from "moxonkit";
import { sizeOf } from "./address.ts";
import { bookData, bookOf } from "./book.ts";
import { chartBar } from "./chartview.ts";
import { toCsv } from "./csv.ts";
import { toExcel } from "./excel.ts";
import { type FilterBar, filterBar } from "./filter.ts";
import { type Grid, grid } from "./grid.ts";
import { empty, type Lined } from "./sheet.ts";
import { type How, howFor, type Printed, tableOf, toPrint } from "./print.ts";
import { SPREADSHEET, type Store, store } from "./store.ts";
import { type Tabs, tabs } from "./tabs.ts";
import type { Format } from "./values.ts";

const WIDTH = 1180;
const HEIGHT = 780;
/** The list's share of the window. */
const LIST = 0.17;

/** The most characters of it that go to be printed: a message holds 4 MB. */
const MOST_PRINTED = 3_500_000;

/** Where lines can be put, by what the menu calls it. */
const BORDERS: readonly { name: string; where: Lined; line?: string }[] = [
  { name: "All Borders", where: "all" },
  { name: "Outside Border", where: "outside" },
  { name: "Thick Outside Border", where: "outside", line: "2" },
  { name: "Top Border", where: "top" },
  { name: "Bottom Border", where: "bottom" },
  { name: "No Borders", where: "none" },
];

/** How a number can be shown, by what the menu calls it. */
const FORMATS: readonly { name: string; format?: Format; symbol?: string }[] = [
  { name: "General" },
  { name: "1,000", format: "number" },
  { name: "Dollars", format: "money", symbol: "$" },
  { name: "Euros", format: "money", symbol: "€" },
  { name: "Pounds", format: "money", symbol: "£" },
  { name: "Yen", format: "money", symbol: "¥" },
  { name: "Percent", format: "percent" },
  { name: "Date", format: "date" },
];
const ALIGNS = [
  { align: "left", icon: "align-left", name: "Align Left" },
  { align: "center", icon: "align-center", name: "Center" },
  { align: "right", icon: "align-right", name: "Align Right" },
] as const;

const [openId, setOpenId] = signal<string | null>(null);
const [now, setNow] = signal<{ store: Store; grid: Grid; tabs: Tabs; filter: FilterBar } | null>(null);
/** The window's size, once it has one. */
const [room, setRoom] = signal({ width: WIDTH, height: HEIGHT });
let actions = (): AppAction[] => [];
/** One opened in the app, or open before a restart, comes before the last changed. */
let chosen = false;
const open = (id: string | null) => {
  chosen = true;
  setOpenId(id);
};
const titleOf = (data: Record<string, unknown>) => (typeof data["title"] === "string" && data["title"].trim() ? data["title"] : "Untitled");
const lines = (n: number, what: string) => (n === 1 ? what : `${n.toLocaleString("en")} ${what}s`);

const kept = (await windowsKept())[0];
if (typeof kept === "string") open(kept);

const main = await openWindow(
  {
    title: "Sheets",
    width: WIDTH,
    height: HEIGHT,
    style,
    keep: () => openId() ?? undefined,
    menu: [{ action: "new-document" }, { action: "sheets.total" }, { action: "sheets.chart" }, { action: "sheets.fill-down" }, { action: "sheets.fill-right" }, { action: "sheets.sort-up" }, { action: "sheets.sort-down" }, { action: "sheets.filter" }, { action: "sheets.show-all" }, { action: "sheets.row-above" }, { action: "sheets.row-below" }, { action: "sheets.column-left" }, { action: "sheets.column-right" }, { action: "sheets.delete-rows" }, { action: "sheets.delete-columns" }, { action: "sheets.fit-rows" }, { action: "sheets.freeze-rows" }, { action: "sheets.freeze-columns" }, { action: "sheets.unfreeze" }, { action: "sheets.plain" }, { action: "sheets.new-sheet" }, { action: "sheets.rename-sheet" }, { action: "sheets.delete-sheet" }, { action: "sheets.save-excel" }, { action: "sheets.save-csv" }, { action: "print" }, { action: "sheets.delete" }],
    actions: () => [...actions(), ...editing()],
    onClose: () => {
      const e = now();
      e?.grid.commit();
      if (!e?.store.unsaved()) return;
      void e.store.flush().finally(() => main.close());
      return false;
    },
  },
  () => {
    const all = db.live({ type: SPREADSHEET, orderBy: [["$updated", "desc"]], limit: 2000, fields: ["title"] });
    onCleanup(() => all.close());
    const [problem, setProblem] = signal("");
    const [confirming, setConfirming] = signal(false);
    const [time, setTime] = signal(Date.now());
    const clock = setInterval(() => setTime(Date.now()), 60_000);
    onCleanup(() => clearInterval(clock));
    const fail = (e: Error) => setProblem(e.message);
    const picker = colorPicker({ palettes: installedPalettes() });

    const current = memo(() => all().find((d) => d.id === openId()));
    effect(() => {
      if (!chosen && all.ready()) open(all()[0]?.id ?? null);
    });
    const create = async () => open((await db.put(SPREADSHEET, { title: "", ...bookData(bookOf(empty())) })).id);
    const remove = async () => {
      setConfirming(false);
      const id = openId();
      if (!id) return;
      open(all().find((d) => d.id !== id)?.id ?? null);
      await db.remove(id);
    };
    /** What was just done, for a while. */
    const [said, setSaid] = signal("");
    let quiet: ReturnType<typeof setTimeout> | undefined;
    onCleanup(() => quiet !== undefined && clearTimeout(quiet));
    const say = (text: string) => {
      setSaid(text);
      if (quiet !== undefined) clearTimeout(quiet);
      quiet = setTimeout(() => setSaid(""), 10_000);
    };
    const saveAs = async (kind: "CSV" | "Excel") => {
      const { store: s, grid: g } = untrack(now)!;
      g.commit();
      const title = titleOf(untrack(current)?.data ?? {});
      try {
        const file = untrack(() => (kind === "CSV" ? { text: toCsv(s.sheet(), s.value) } : { book: toExcel(s.book(), s.value) }));
        await request("import", kind === "CSV" ? "save_csv" : "save_excel", { doc: s.id, ...file }, { timeoutMs: 60_000 });
        say(`“${title}” is ${kind === "CSV" ? "a CSV" : "an Excel"} file in the database now.`);
      } catch (e) {
        setProblem(`Couldn't save it as ${kind}: ${(e as Error).message}`);
      }
    };
    /** What's about to be printed, and how, while that's being chosen. */
    const [printed, setPrinted] = signal<{ what: Printed; how: How; part: boolean } | null>(null);
    const askPrint = () => {
      const { store: s, grid: g } = untrack(now)!;
      g.commit();
      const { area, rows } = untrack(g.selected);
      const what = untrack(() => toPrint(s.sheet(), s.value, area, rows));
      if (!what) return setProblem("There's nothing here to print.");
      setProblem("");
      setPrinted({ what, how: untrack(() => howFor(s.sheet(), what)), part: sizeOf(area) > 1 });
    };
    const print = async () => {
      const [p, e] = [untrack(printed), untrack(now)];
      setPrinted(null);
      if (!p || !e) return;
      const { store: s } = e;
      const [title, book] = [titleOf(untrack(current)?.data ?? {}), untrack(s.book)];
      const page = { title: book.tabs.size > 1 ? `${title}: ${book.tabs.get(untrack(s.tab))!.name}` : title, table: untrack(() => tableOf(s.sheet(), s.value, p.what, p.how)) };
      if (JSON.stringify(page).length > MOST_PRINTED) return setProblem("That's too much to print at once. Select some of it, and print that.");
      try {
        await printing.print(page);
      } catch (err) {
        if ((err as { code?: string }).code !== "limit_exceeded") setProblem(`Couldn't print it: ${(err as Error).message}`);
      }
    };
    actions = () => [
      { id: "new-document", label: "New Spreadsheet", run: () => void create().catch(fail) },
      { id: "sheets.save-excel", label: "Save as Excel", enabled: now() !== null, run: () => void saveAs("Excel") },
      { id: "sheets.save-csv", label: "Save as CSV", enabled: now() !== null, run: () => void saveAs("CSV") },
      { id: "print", enabled: now() !== null, run: askPrint },
      { id: "sheets.delete", label: "Delete Spreadsheet…", enabled: current() !== undefined, run: () => setConfirming(true) },
    ];

    const row = (i: number) => {
      const d = () => all()[i];
      const text = (of: (d: Doc) => string) => () => (d() ? of(d()!) : "");
      return vstack(
        { gap: 1, padding: [5, 12], hidden: () => d() === undefined },
        label({ text: text((x) => titleOf(x.data)), truncate: true }),
        label({ text: text((x) => agoText(x.updated, time())), size: 12, color: "$muted", truncate: true }),
      );
    };
    const list = vstack(
      { grow: 1, class: "side" },
      hstack({ gap: 8, padding: [8, 10, 8, 12], align: "center" }, label({ text: "Spreadsheets", weight: "bold", grow: 1 }), button({ icon: "plus", class: "primary", onClick: () => void create().catch(fail) })),
      listStatus({ loading: all.loading, empty: () => (all.ready() && all().length === 0 ? "No spreadsheets yet." : ""), padding: [4, 12] }),
      virtualList(
        {
          count: () => all().length,
          rowHeight: 44,
          grow: 1,
          selectable: "single",
          selected: () => {
            const i = all().findIndex((d) => d.id === openId());
            return i >= 0 ? [i] : [];
          },
          onSelectionChange: (rows) => {
            const d = all()[rows[0] ?? -1];
            if (d && d.id !== openId()) open(d.id);
          },
        },
        row,
      ),
    );

    /** The one open, once it's here. */
    const [loaded, setLoaded] = signal<Doc | null>(null);
    effect(() => {
      const id = openId();
      if (!id) return setLoaded(null);
      db.get(id).then((d) => untrack(openId) === id && setLoaded(d), fail);
    });
    const one = (doc: Doc) => {
      setProblem("");
      const s = store(doc, setProblem);
      const g = grid({ store: s, picker, room, onProblem: setProblem, onSaid: say });
      const t = tabs(s, g, setProblem);
      const f = filterBar(g);
      const mine = { store: s, grid: g, tabs: t, filter: f };
      setNow(mine);
      setTimeout(g.focus, 0);
      onCleanup(() => {
        g.commit();
        setNow((was) => (was === mine ? null : was));
      });
      const look = memo(g.look);
      const then = (does: () => void) => () => (does(), g.focus());
      const flat = (icon: string, does: () => void) => button({ icon, class: "flat", onClick: does });
      const tool = (icon: string, on: () => boolean, does: () => void) => button({ icon, class: () => (on() ? "tool on" : "tool"), onClick: then(does) });
      const { rows, cols } = { rows: () => g.counts().rows, cols: () => g.counts().cols };
      const LINES: readonly { name: () => string; run: () => void }[] = [
        { name: () => `Insert ${lines(rows(), "Row")} Above`, run: () => g.insert("row", false) },
        { name: () => `Insert ${lines(rows(), "Row")} Below`, run: () => g.insert("row", true) },
        { name: () => `Insert ${lines(cols(), "Column")} Left`, run: () => g.insert("col", false) },
        { name: () => `Insert ${lines(cols(), "Column")} Right`, run: () => g.insert("col", true) },
        { name: () => `Delete ${lines(rows(), "Row")}`, run: () => g.removeLines("row") },
        { name: () => `Delete ${lines(cols(), "Column")}`, run: () => g.removeLines("col") },
        { name: () => `Fit ${lines(rows(), "Row")} to Text`, run: g.fitRows },
        { name: () => `Freeze ${g.first("row")}`, run: () => g.freeze("row") },
        { name: () => `Freeze ${g.first("col")}`, run: () => g.freeze("col") },
        { name: () => "Unfreeze", run: g.unfreeze },
      ];
      const SORTS: readonly { name: string; run: () => void }[] = [
        { name: "Sort Ascending", run: () => g.sort(false) },
        { name: "Sort Descending", run: () => g.sort(true) },
        { name: "Filter by This Column", run: f.add },
        { name: "Show All Rows", run: f.clear },
      ];
      const paints = (icon: string, what: "color" | "fill") => menu({ icon, options: ["Colour…", "None"], onChoose: (c) => g.paint(what, c !== "None") });
      return vstack(
        { grow: 1 },
        hstack({ padding: [6, 10, 0, 10], gap: 2, align: "center", class: "bar" }, textField({ bind: { doc: doc.id, path: "title" }, placeholder: "Untitled", class: "title", grow: 1 })),
        hstack(
          { gap: 2, padding: [6, 10], align: "center", class: "bar line-under", wrap: true },
          button({ icon: "undo-2", class: () => (s.canUndo() ? "flat" : "flat spent"), onClick: then(g.undo) }),
          button({ icon: "redo-2", class: () => (s.canRedo() ? "flat" : "flat spent"), onClick: then(g.redo) }),
          select({
            w: 108, options: FORMATS.map((f) => f.name), value: () => FORMATS.find((f) => f.format === look().format && f.symbol === look().symbol)?.name ?? "General",
            onChange: (n) => {
              const f = FORMATS.find((x) => x.name === n)!;
              g.format(f.format, f.symbol);
              g.focus();
            },
          }),
          flat("decimals-arrow-left", then(() => g.places(-1))),
          flat("decimals-arrow-right", then(() => g.places(1))),
          tool("bold", () => look().bold === true, () => g.toggle("bold")),
          tool("italic", () => look().italic === true, () => g.toggle("italic")),
          ...ALIGNS.map((a) => tool(a.icon, () => look().align === a.align, () => g.align(a.align))),
          tool("wrap-text", () => look().wrap === true, () => g.toggle("wrap")),
          tool("table-cells-merge", g.merged, g.merge),
          paints("baseline", "color"),
          paints("paint-bucket", "fill"),
          menu({ icon: "grid-2x2", options: BORDERS.map((b) => b.name), onChoose: (n) => { const b = BORDERS.find((x) => x.name === n); if (b) then(() => g.borders(b.where, b.line))(); } }),
          button({ icon: "chart-column", label: "Chart", class: "flat", onClick: g.addChart }),
          button({ icon: "sigma", label: "Total", class: "flat", onClick: g.total }),
          menu({ label: "Rows & Columns", options: () => LINES.map((x) => x.name()).filter((n) => n !== "Unfreeze" || g.frozen()), onChoose: (n) => LINES.find((x) => untrack(x.name) === n)?.run() }),
          menu({ label: "Sort & Filter", options: SORTS.map((x) => x.name), onChoose: (n) => SORTS.find((x) => x.name === n)?.run() }),
        ),
        // What the file it's a copy of had that it hasn't.
        hstack(
          { gap: 8, padding: [6, 12], align: "center", hidden: () => s.imported() === "" },
          icon({ name: "info", color: "$muted" }),
          label({ text: s.imported, size: 12, color: "$muted", grow: 1 }),
          button({ label: "Dismiss", onClick: () => void db.update(doc.id, { imported: null }).catch(fail) }),
        ),
        f.node,
        chartBar(g),
        g.bar,
        g.node,
        t.node,
        hstack(
          { padding: [4, 12], gap: 12, align: "center", class: "bar status" },
          label({ text: () => problem() || said() || g.hint(), class: () => (problem() ? "err" : "hint"), truncate: true, grow: 1 }),
          label({ text: g.totals, class: "hint" }),
          button({ label: "Dismiss", hidden: () => problem() === "", onClick: () => setProblem("") }),
        ),
      );
    };
    const right = vstack(
      { grow: 1 },
      each(() => (loaded() && current()?.id === loaded()!.id ? [loaded()!] : []), (d) => d.id, (d) => one(untrack(d)), { grow: 1, hidden: () => current() === undefined }),
      vstack(
        { grow: 1, align: "center", justify: "center", gap: 12, hidden: () => current() !== undefined || !all.ready() },
        label({ text: "Add up a budget, plan a trip, or keep the scores.", color: "$muted" }),
        button({ icon: "plus", label: "New Spreadsheet", class: "primary", onClick: () => void create().catch(fail) }),
        label({ text: problem, class: "err", hidden: () => problem() === "" }),
      ),
    );
    const confirm = dialog(
      { hidden: () => !confirming(), onCancel: () => setConfirming(false), gap: 14, padding: 20, w: 400 },
      label({ text: () => `Delete “${titleOf(current()?.data ?? {})}”?`, size: 18, weight: "bold" }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setConfirming(false) }),
        button({ label: "Delete", class: "danger", onClick: () => void remove().catch(fail) }),
      ),
    );
    const setHow = (to: Partial<How>) => setPrinted((p) => p && { ...p, how: { ...p.how, ...to } });
    const heads = () => {
      const { headRows, headCols } = printed()?.what ?? { headRows: 0, headCols: 0 };
      const all = [headRows && lines(headRows, "row"), headCols && lines(headCols, "column")].filter(Boolean).join(" and ");
      return all && `The ${all} you’ve frozen ${headRows + headCols === 1 ? "is" : "are"} on every page.`;
    };
    const printDialog = dialog(
      { hidden: () => !printed(), onCancel: () => setPrinted(null), gap: 12, padding: 20, w: 420 },
      label({ text: () => (printed()?.part ? "Print the Cells Selected" : "Print the Sheet"), size: 18, weight: "bold" }),
      checkbox({ label: "Shrink it to fit the page’s width", checked: () => printed()?.how.fit === true, onChange: (fit) => setHow({ fit }) }),
      checkbox({ label: "Turn the page sideways", checked: () => printed()?.how.sideways === true, onChange: (sideways) => setHow({ sideways }) }),
      label({ text: heads, color: "$muted", hidden: () => !heads() }),
      label({ text: "To print only some of it, select those cells first.", color: "$muted", hidden: () => printed()?.part !== false }),
      hstack(
        { gap: 8, justify: "end" },
        button({ label: "Cancel", onClick: () => setPrinted(null) }),
        button({ label: "Continue…", class: "primary", onClick: () => void print() }),
      ),
    );
    return vstack({ grow: 1 }, split({ ratio: LIST, grow: 1 }, list, right), printing.status(), confirm, printDialog, picker.node);
  },
);
effect(() => setRoom(main.size()));

/** What can be done to the spreadsheet open. */
function editing(): AppAction[] {
  const e = now();
  if (!e) return [];
  const { store: s, grid: g, tabs: t, filter: f } = e;
  return [
    { id: "undo", enabled: s.canUndo(), run: g.undo },
    { id: "redo", enabled: s.canRedo(), run: g.redo },
    { id: "select-all", run: g.selectAll },
    { id: "sheets.bold", label: "Bold", run: () => g.toggle("bold") },
    { id: "sheets.italic", label: "Italic", run: () => g.toggle("italic") },
    ...ALIGNS.map((a) => ({ id: `sheets.${a.align}`, label: a.name, run: () => g.align(a.align) })),
    { id: "sheets.money", label: "Show as Money", run: () => g.format("money", "$") },
    { id: "sheets.percent", label: "Show as a Percentage", run: () => g.format("percent") },
    { id: "sheets.plain", label: "Clear Formatting", run: g.plainLook },
    { id: "sheets.total", label: "Total", run: g.total },
    { id: "sheets.chart", label: "Chart of These Cells", run: g.addChart },
    { id: "sheets.fill-down", label: "Fill Down", run: () => g.fill(false) },
    { id: "sheets.fill-right", label: "Fill Right", run: () => g.fill(true) },
    { id: "sheets.sort-up", label: "Sort Ascending", run: () => g.sort(false) },
    { id: "sheets.sort-down", label: "Sort Descending", run: () => g.sort(true) },
    { id: "sheets.filter", label: "Filter by This Column", run: f.add },
    { id: "sheets.show-all", label: "Show All Rows", enabled: g.filter() !== null, run: f.clear },
    { id: "sheets.row-above", label: "Insert Row Above", run: () => g.insert("row", false) },
    { id: "sheets.row-below", label: "Insert Row Below", run: () => g.insert("row", true) },
    { id: "sheets.column-left", label: "Insert Column Left", run: () => g.insert("col", false) },
    { id: "sheets.column-right", label: "Insert Column Right", run: () => g.insert("col", true) },
    { id: "sheets.delete-rows", label: "Delete Rows", run: () => g.removeLines("row") },
    { id: "sheets.delete-columns", label: "Delete Columns", run: () => g.removeLines("col") },
    { id: "sheets.fit-rows", label: "Fit Rows to Text", run: g.fitRows },
    { id: "sheets.freeze-rows", label: `Freeze ${g.first("row")}`, run: () => g.freeze("row") },
    { id: "sheets.freeze-columns", label: `Freeze ${g.first("col")}`, run: () => g.freeze("col") },
    { id: "sheets.unfreeze", label: "Unfreeze", enabled: g.frozen(), run: g.unfreeze },
    { id: "sheets.new-sheet", label: "New Sheet", run: t.add },
    { id: "sheets.rename-sheet", label: "Rename Sheet…", run: t.rename },
    { id: "sheets.sheet-left", label: "Move Sheet Left", run: () => t.move(-1) },
    { id: "sheets.sheet-right", label: "Move Sheet Right", run: () => t.move(1) },
    { id: "sheets.delete-sheet", label: "Delete Sheet", enabled: s.book().tabs.size > 1, run: t.remove },
    { id: "sheets.next-sheet", label: "Next Sheet", run: () => t.step(1) },
    { id: "sheets.last-sheet", label: "Previous Sheet", run: () => t.step(-1) },
  ];
}

const stop = opens.onOpen((doc, type) => {
  if (type !== SPREADSHEET) return;
  open(doc);
  void main.raise();
});
// Still listening, it would go on with no window, and show what it was sent nowhere.
void main.closed.then(stop);
