// Excel files, in and out. crates/xlsx reads one, and gives each cell what it had: a
// formula comes with the answer Excel had for it, so one that can't be worked out here, or
// would come to something else, is that answer instead of a wrong one.

import { countText } from "../../../sdk/src/count.ts";
import { type Area, areaName, areaOf, COLUMNS, nameOf, placeOf, ROWS } from "./address.ts";
import { type Book, called, idsOf, readBook } from "./book.ts";
import { Calc, type Cell, constant, isFormula, MAIN } from "./calc.ts";
import { dataOf } from "./charts.ts";
import { copied, FormulaError, read } from "./formula.ts";
import { ALL, edgesOf, inkOn, tallOf, without } from "./layout.ts";
import { areaNamed, type Chart, type Fields, fields, type Look, readChart, type Sheet } from "./sheet.ts";
import { isFault, type Scalar } from "./values.ts";

type Answer = string | number | boolean;
const isAnswer = (v: unknown): v is Answer => typeof v === "string" || typeof v === "boolean" || (typeof v === "number" && Number.isFinite(v));
const ERROR = /^#(?:DIV\/0!|N\/A|NAME\?|NULL!|NUM!|REF!|VALUE!|SPILL!|CALC!|GETTING_DATA)$/;

/** Text that would be read as a formula, or lose its first quote, says it's text. */
const asCell = (v: Answer): Cell => (typeof v === "string" && /^[=']/.test(v) ? `'${v}` : v);

/** Whether `ours` is what Excel had. Its sums are rounded a little differently. */
function agrees(ours: Scalar, excels: Answer): boolean {
  if (isFault(ours)) return ours.code === excels;
  if (typeof ours === "number" && typeof excels === "number") return Math.abs(ours - excels) <= 1e-9 * Math.max(1, Math.abs(ours), Math.abs(excels));
  return ours === excels;
}

/** The cells of one of its sheets: the formulas, and the values Excel had for all of them. */
function given(sheet: Fields): { formulas: Map<string, string>; excels: Map<string, Answer> } {
  const cells = fields(sheet["cells"]);
  const formulas = new Map<string, string>();
  const excels = new Map<string, Answer>();
  for (const [name, v] of Object.entries(cells)) {
    const at = placeOf(name);
    if (!at || at.row >= ROWS || at.col >= COLUMNS) continue;
    const cell = fields(v);
    if (isAnswer(cell["v"])) excels.set(name, cell["v"]);
    let formula = cell["f"];
    if (typeof cell["of"] === "string") {
      const first = placeOf(cell["of"]);
      const text = fields(cells[cell["of"]])["f"];
      if (first && typeof text === "string") formula = copied(text, at.row - first.row, at.col - first.col);
    }
    if (typeof formula === "string" && formula.startsWith("=")) formulas.set(name, formula);
  }
  return { formulas, excels };
}

/** The spreadsheet an Excel file makes (its `Workbook`, from crates/xlsx), and how many of
 * its formulas are only their answers, and how many more charts there were. */
export function fromExcel(data: Fields): { book: Book; answers: number; charts: number } {
  // One made before there were several sheets has only what's in the first.
  const sheets = (Array.isArray(data["sheets"]) ? data["sheets"] : [data]).map(fields);
  // Two devices that open it at once make the same sheets.
  const all = sheets.map((sheet, order) => ({ id: order === 0 ? MAIN : `s${order + 1}`, order, sheet, ...given(sheet) }));

  // Each formula is tried with Excel's answers in the cells it uses, so one that's
  // different here doesn't make those that use it look so too.
  const around = new Map(
    all.map(({ id, formulas, excels }) => {
      const cells = new Map<string, Cell>([...excels].map(([n, v]) => [n, asCell(v)]));
      for (const [name, f] of formulas) {
        const v = excels.get(name);
        if (v === undefined || (typeof v === "string" && ERROR.test(v))) cells.set(name, f);
      }
      return [id, { cells }] as const;
    }),
  );
  const named = readBook({ sheets: Object.fromEntries(all.map(({ id, order, sheet }) => [id, { name: sheet["name"] || `Sheet ${order + 1}`, order }])) });
  const calc = new Calc(around, (name) => called(named, name));
  let answers = 0;
  const made = all.map(({ id, order, sheet, formulas, excels }) => {
    const cells = new Map<string, Cell>([...excels].map(([n, v]) => [n, asCell(v)]));
    for (const [name, text] of formulas) {
      const excel = excels.get(name);
      let good: boolean;
      try {
        const formula = read(text);
        good = excel === undefined || formula.timed || agrees(calc.tried(formula, id), excel);
      } catch (e) {
        if (!(e instanceof FormulaError)) throw e;
        good = excel === undefined;
      }
      if (good) cells.set(name, text);
      else answers++;
    }
    return [id, { name: named.tabs.get(id)!.name, order, cells: Object.fromEntries(cells), looks: sheet["looks"], columns: sheet["columns"], widths: sheet["widths"], heights: sheet["heights"], frozen: sheet["frozen"], merged: sheet["merged"] }] as const;
  });
  const book = readBook({ sheets: Object.fromEntries(made) });
  const values = new Calc(book.sheets, (name) => called(book, name));
  let charts = 0;
  for (const { id, sheet } of all) {
    const s = book.sheets.get(id)!;
    (Array.isArray(sheet["charts"]) ? sheet["charts"] : []).map(fields).forEach((c, i) => {
      const chart = chartFrom(s, (name) => values.value(name, id), c);
      // In this order, they're over each other as they were.
      if (chart) s.charts.set(`x${String(i + 1).padStart(3, "0")}`, chart);
      else charts++;
    });
  }
  return { book, answers, charts };
}

/** The block a file says, such as `A4:A10`, or null. */
const blockOf = (v: unknown): Area | null => {
  const ends = typeof v === "string" ? v.split(":").map(placeOf) : [];
  return ends.length > 0 && ends.length < 3 && ends.every((p) => p !== null) ? areaOf(ends[0]!, ends.at(-1)!) : null;
};

/** A chart of a file as one of `s`, if the cells it's of make the same one here. One here is
 * of a whole block, so with others' numbers between its own it'd have those too. */
function chartFrom(s: Sheet, value: (name: string) => Scalar, c: Fields): Chart | null {
  const pie = c["kind"] === "pie";
  const names = blockOf(c["names"]);
  const series = (Array.isArray(c["series"]) ? c["series"] : []).map(fields).map((x) => ({ name: blockOf(x["name"]), called: x["called"], values: blockOf(x["values"]) }));
  const parts = [names, ...series.flatMap((x) => [x.name, x.values])].filter((a) => a !== null);
  if (!series.length || series.some((x) => !x.values) || (c["names"] !== undefined && !names)) return null;
  const of = parts.reduce((a, b) => ({ top: Math.min(a.top, b.top), left: Math.min(a.left, b.left), bottom: Math.max(a.bottom, b.bottom), right: Math.max(a.right, b.right) }));
  const data = dataOf(s, value, of, ALL);
  if (!data || (pie ? data.cells.length < 1 : data.cells.length !== series.length)) return null;
  const within = (a: Area) => Array.from({ length: a.bottom - a.top + 1 }, (_, r) => Array.from({ length: a.right - a.left + 1 }, (_, k) => nameOf(a.top + r, a.left + k))).flat();
  const numbers = (a: Area) => within(a).filter((name) => typeof value(name) === "number").join();
  const same = series.every((x, i) => {
    const ours = data.cells[i]!;
    return numbers(x.values!) === numbers(areaNamed(ours.values)) && (x.name ? areaName(x.name) === ours.name : ours.name === null);
  });
  // Empty cells past the ends don't count.
  const words = (a: Area) => within(a).filter((name) => value(name) !== null).join();
  if (!same || (names ? words(names) : "") !== (data.names ? words(areaNamed(data.names)) : "")) return null;

  const corner = (v: unknown) => {
    const { cell, x, y } = fields(v);
    const at = blockOf(cell);
    return at && typeof x === "number" && typeof y === "number" ? { at, x, y } : null;
  };
  const [from, to] = [corner(c["from"]), corner(c["to"])];
  if (!from) return null;
  const edges = edgesOf(s.widths);
  // It's over the same cells, whose rows may be another height here.
  const rows = without(new Set(), tallOf(s, value, edges));
  const size = to ? [edges[to.at.left]! + to.x - edges[from.at.left]! - from.x, rows.top(to.at.top) - rows.top(from.at.top) + to.y - from.y] : Array.isArray(c["size"]) ? c["size"] : [];
  const title = typeof c["title"] === "string" ? c["title"] : series.length === 1 && typeof series[0]!.called === "string" ? series[0]!.called : undefined;
  return readChart({ kind: c["kind"], of: areaName(of), at: nameOf(from.at.top, from.at.left), x: from.x, y: from.y, w: size[0], h: size[1], ...(title === undefined ? {} : { title }) }) ?? null;
}

/** `c` as a file has it. One with no numbers is still there, with nothing in it. */
function chartTo(s: Sheet, value: (name: string) => Scalar, c: Chart): Fields {
  const data = dataOf(s, value, areaNamed(c.of), ALL);
  const cells = data ? (c.kind === "pie" ? data.cells.slice(0, 1) : data.cells) : [{ name: null, values: c.of }];
  // A series with no name of its own is called what it is here.
  const series = cells.map(({ name, values }, i) => ({ ...(name ? { name } : data ? { called: data.series[i]!.name } : {}), values }));
  return { kind: c.kind, ...(c.title === undefined ? {} : { title: c.title }), ...(data?.names ? { names: data.names } : {}), series, from: { cell: c.at, x: c.x, y: c.y }, size: [c.w, c.h] };
}

const WHITE = "#ffffff";
/** What crates/xlsx makes an Excel file of: each cell, and what a formula comes to, which
 * programs that don't work them out show. */
export function toExcel(b: Book, value: (name: string, sheet: string) => Scalar): Fields {
  // Sheets has white text on a dark cell without being told. Others don't.
  const inked = (look: Look): Look => (look.fill && !look.color && inkOn(look.fill) === WHITE ? { ...look, color: WHITE } : look);
  const sheets = idsOf(b).map((id) => {
    const s = b.sheets.get(id)!;
    const cells = [...s.cells].map(([name, cell]) => {
      if (!isFormula(cell)) return [name, { v: constant(cell) }] as const;
      const v = value(name, id);
      return [name, { ...(v === null ? {} : { v: isFault(v) ? v.code : v }), f: cell }] as const;
    });
    const charts = [...s.charts].sort(([a], [b]) => (a < b ? -1 : 1)).map(([, c]) => chartTo(s, (name) => value(name, id), c));
    const ofAll = (looks: ReadonlyMap<string, Look>) => Object.fromEntries([...looks].map(([name, look]) => [name, inked(look)] as const));
    return { name: b.tabs.get(id)!.name, cells: Object.fromEntries(cells), looks: ofAll(s.looks), columns: ofAll(s.columns), widths: Object.fromEntries(s.widths), ...(s.heights.size ? { heights: Object.fromEntries(s.heights) } : {}), frozen: Object.fromEntries(s.frozen), merged: Object.fromEntries(s.merged), ...(charts.length ? { charts } : {}) };
  });
  return { sheets };
}

const THINGS: readonly (readonly [kind: string, one: string, many: string])[] = [
  ["sheet", "sheet", "sheets"],
  ["row", "row", "rows"],
  ["column", "column", "columns"],
  ["picture", "picture", "pictures"],
  ["chart", "chart", "charts"],
  ["shape", "shape", "shapes"],
  ["comment", "comment", "comments"],
];
const list = (all: readonly string[]) => (all.length < 2 ? all.join("") : `${all.slice(0, -1).join(", ")} and ${all.at(-1)}`);
/** What of the file isn't in the spreadsheet, or is there another way, in words. */
export function missing(data: Fields, answers: number, charts = 0): string {
  const left = fields(data["left_out"]);
  const count = (kind: string) => (typeof left[kind] === "number" && left[kind] > 0 ? left[kind] : 0) + (kind === "chart" ? charts : 0);
  const gone = THINGS.flatMap(([kind, one, many]) => (count(kind) > 0 ? [countText(count(kind), one, many)] : []));
  return [
    ...(gone.length > 0 ? [`Left out of this copy: ${list(gone)}.`] : []),
    ...(count("hidden") > 0 ? [count("hidden") === 1 ? "A hidden sheet isn't hidden here." : `${countText(count("hidden"), "hidden sheet", "hidden sheets")} aren't hidden here.`] : []),
    ...(count("merged") > 0 ? ["Merged cells are separate."] : []),
    ...(answers > 0 ? [answers === 1 ? "1 formula that would come out differently here is only its answer." : `${countText(answers, "formula", "formulas")} that would come out differently here are only their answers.`] : []),
  ].join(" ");
}
