// Excel files, in and out. crates/xlsx reads one, and gives each cell what it had: a
// formula comes with the answer Excel had for it, so one that can't be worked out here, or
// would come to something else, is that answer instead of a wrong one.

import { countText } from "../../../sdk/src/count.ts";
import { COLUMNS, placeOf, ROWS } from "./address.ts";
import { type Book, called, idsOf, readBook } from "./book.ts";
import { Calc, type Cell, constant, isFormula, MAIN } from "./calc.ts";
import { copied, FormulaError, read } from "./formula.ts";
import { inkOn } from "./layout.ts";
import { type Fields, fields, type Look } from "./sheet.ts";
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
 * its formulas are only their answers. */
export function fromExcel(data: Fields): { book: Book; answers: number } {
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
    return [id, { name: named.tabs.get(id)!.name, order, cells: Object.fromEntries(cells), looks: sheet["looks"], columns: sheet["columns"], widths: sheet["widths"], frozen: sheet["frozen"], merged: sheet["merged"] }] as const;
  });
  return { book: readBook({ sheets: Object.fromEntries(made) }), answers };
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
    const ofAll = (looks: ReadonlyMap<string, Look>) => Object.fromEntries([...looks].map(([name, look]) => [name, inked(look)] as const));
    return { name: b.tabs.get(id)!.name, cells: Object.fromEntries(cells), looks: ofAll(s.looks), columns: ofAll(s.columns), widths: Object.fromEntries(s.widths), frozen: Object.fromEntries(s.frozen), merged: Object.fromEntries(s.merged) };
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
export function missing(data: Fields, answers: number): string {
  const left = fields(data["left_out"]);
  const count = (kind: string) => (typeof left[kind] === "number" && left[kind] > 0 ? left[kind] : 0);
  const gone = THINGS.flatMap(([kind, one, many]) => (count(kind) > 0 ? [countText(count(kind), one, many)] : []));
  return [
    ...(gone.length > 0 ? [`Left out of this copy: ${list(gone)}.`] : []),
    ...(count("hidden") > 0 ? [count("hidden") === 1 ? "A hidden sheet isn't hidden here." : `${countText(count("hidden"), "hidden sheet", "hidden sheets")} aren't hidden here.`] : []),
    ...(count("merged") > 0 ? ["Merged cells are separate."] : []),
    ...(answers > 0 ? [answers === 1 ? "1 formula that would come out differently here is only its answer." : `${countText(answers, "formula", "formulas")} that would come out differently here are only their answers.`] : []),
  ].join(" ");
}
