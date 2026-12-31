// Excel files, in and out. crates/xlsx reads one, and gives each cell what it had: a
// formula comes with the answer Excel had for it, so one that can't be worked out here, or
// would come to something else, is that answer instead of a wrong one.

import { countText } from "../../../sdk/src/count.ts";
import { COLUMNS, placeOf, ROWS } from "./address.ts";
import { Calc, type Cell, constant, isFormula } from "./calc.ts";
import { copied, FormulaError, read } from "./formula.ts";
import { inkOn } from "./layout.ts";
import { asData, type Fields, type Look, readSheet, type Sheet } from "./sheet.ts";
import { isFault, type Scalar } from "./values.ts";

type Answer = string | number | boolean;
const fields = (v: unknown): Fields => (typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Fields) : {});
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

/** The sheet an Excel file makes (its `Sheet`, from crates/xlsx), and how many of its
 * formulas are only their answers. */
export function fromExcel(data: Fields): { sheet: Sheet; answers: number } {
  const given = fields(data["cells"]);
  const formulas = new Map<string, string>();
  const excels = new Map<string, Answer>();
  for (const [name, v] of Object.entries(given)) {
    const at = placeOf(name);
    if (!at || at.row >= ROWS || at.col >= COLUMNS) continue;
    const cell = fields(v);
    if (isAnswer(cell["v"])) excels.set(name, cell["v"]);
    let formula = cell["f"];
    if (typeof cell["of"] === "string") {
      const first = placeOf(cell["of"]);
      const text = fields(given[cell["of"]])["f"];
      if (first && typeof text === "string") formula = copied(text, at.row - first.row, at.col - first.col);
    }
    if (typeof formula === "string" && formula.startsWith("=")) formulas.set(name, formula);
  }

  // Each formula is tried with Excel's answers in the cells it uses, so one that's
  // different here doesn't make those that use it look so too.
  const around = new Map<string, Cell>([...excels].map(([n, v]) => [n, asCell(v)]));
  for (const [name, f] of formulas) {
    const v = excels.get(name);
    if (v === undefined || (typeof v === "string" && ERROR.test(v))) around.set(name, f);
  }
  const calc = new Calc(around);
  const cells = new Map<string, Cell>([...excels].map(([n, v]) => [n, asCell(v)]));
  let answers = 0;
  for (const [name, text] of formulas) {
    const excel = excels.get(name);
    let good: boolean;
    try {
      const formula = read(text);
      good = excel === undefined || formula.timed || agrees(calc.tried(formula), excel);
    } catch (e) {
      if (!(e instanceof FormulaError)) throw e;
      good = excel === undefined;
    }
    if (good) cells.set(name, text);
    else answers++;
  }
  const { looks, widths } = data;
  const main = fields(fields(asData({ cells, looks: new Map(), widths: new Map() })["sheets"])["main"]);
  return { sheet: readSheet({ sheets: { main: { ...main, looks, widths } } }), answers };
}

const WHITE = "#ffffff";
/** What crates/xlsx makes an Excel file of: each cell, and what a formula comes to, which
 * programs that don't work them out show. */
export function toExcel(s: Sheet, value: (name: string) => Scalar): Fields {
  const cells = [...s.cells].map(([name, cell]) => {
    if (!isFormula(cell)) return [name, { v: constant(cell) }] as const;
    const v = value(name);
    return [name, { ...(v === null ? {} : { v: isFault(v) ? v.code : v }), f: cell }] as const;
  });
  // Sheets has white text on a dark cell without being told. Others don't.
  const inked = (look: Look): Look => (look.fill && !look.color && inkOn(look.fill) === WHITE ? { ...look, color: WHITE } : look);
  const looks = [...s.looks].map(([name, look]) => [name, inked(look)] as const);
  return { name: "", cells: Object.fromEntries(cells), looks: Object.fromEntries(looks), widths: Object.fromEntries(s.widths) };
}

const THINGS: readonly (readonly [kind: string, one: string, many: string])[] = [
  ["sheet", "other sheet", "other sheets"],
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
    ...(count("merged") > 0 ? ["Merged cells are separate."] : []),
    ...(answers > 0 ? [answers === 1 ? "1 formula that would come out differently here is only its answer." : `${countText(answers, "formula", "formulas")} that would come out differently here are only their answers.`] : []),
  ].join(" ");
}
