// Formulas, written as in Excel: `=SUM(B2:B9)*1.08`. One is read into a tree once, then
// worked out each time a cell it uses changes. There's nothing in one but cells,
// constants and the functions in functions.ts, so a formula can only compute: it can't
// loop, call out or change anything.

import { type Area, areaOf, COLUMNS, columnOf, letters, type Place, ROWS } from "./address.ts";
import { FUNCTIONS } from "./functions.ts";
import { compared, Fault, isFault, number, type Scalar, textOf } from "./values.ts";

/** A place in a formula, and which parts of it stay as the formula's copied. */
export interface Ref extends Place {
  readonly fixedRow: boolean;
  readonly fixedCol: boolean;
}
/** What a formula names: a cell, a block, or whole columns (`A:C`), on its own sheet or the
 * one called `sheet` (`Costs!B4`). */
export type Target = { readonly sheet?: string } & ({ readonly kind: "cell"; readonly at: Ref } | { readonly kind: "area"; readonly from: Ref; readonly to: Ref; readonly columns?: boolean });
/** A block a formula uses. */
export interface Use extends Area {
  readonly sheet?: string;
}

type Node =
  | { kind: "value"; value: Scalar }
  | { kind: "target"; target: Target }
  | { kind: "minus" | "plus" | "percent"; of: Node }
  | { kind: "binary"; op: string; left: Node; right: Node }
  | { kind: "call"; name: string; args: Node[] };

export interface Formula {
  readonly root: Node;
  /** The cells and blocks it uses. */
  readonly uses: readonly Use[];
  /** Whether it changes with the time, so it's worked out at each edit. */
  readonly timed: boolean;
}

/** What's wrong with how a formula's written, in words. */
export class FormulaError extends Error {}
const fail = (message: string): never => {
  throw new FormulaError(message);
};

export const MAX_FORMULA = 4000;
/** How deep one may nest: working it out goes as deep. */
const MAX_DEPTH = 120;

type Token =
  | { kind: "number" | "text" | "name" | "op" | "space"; text: string; at: number }
  | { kind: "target"; text: string; at: number; target: Target | null }
  | { kind: "end"; text: ""; at: number };

const CELL = String.raw`\$?[A-Za-z]{1,3}\$?[1-9]\d{0,6}`;
/** A sheet's name before a place on it: in quotes if it's more than a word. */
const SHEET = String.raw`(?:'(?:[^']|'')+'|[\p{L}_][\p{L}\p{N}_.]*)!`;
const COLUMN = String.raw`\$?[A-Za-z]{1,3}`;
const TOKEN = new RegExp(
  [
    String.raw`(\s+)`,
    String.raw`"((?:[^"]|"")*)"`,
    String.raw`((?:${SHEET})?(?:${CELL}\s*:\s*${CELL}(?![\w(.])|${COLUMN}:${COLUMN}(?![\w(.$])|${CELL}(?![\w(.])|#REF!))`,
    String.raw`(\d+(?:\.\d*)?(?:[eE][-+]?\d+)?|\.\d+(?:[eE][-+]?\d+)?)`,
    String.raw`([A-Za-z_][\w.]*)`,
    String.raw`(<=|>=|<>|[-+*/^%&=<>(),;])`,
  ].join("|"),
  "yu",
);

function refOf(text: string): Ref | null {
  const m = /^(\$?)([A-Za-z]{1,3})(\$?)(\d+)$/.exec(text)!;
  const ref = { row: Number(m[4]) - 1, col: columnOf(m[2]!), fixedCol: m[1] === "$", fixedRow: m[3] === "$" };
  return ref.row < ROWS && ref.col < COLUMNS ? ref : null;
}
const NAMED = new RegExp(`^(${SHEET})?(.*)$`, "su");
function targetOf(whole: string): Target | null {
  const [, before, place] = NAMED.exec(whole)!;
  const text = place!.toUpperCase();
  if (text === "#REF!") return null;
  const name = before?.slice(0, -1);
  const on = name === undefined ? {} : { sheet: name.startsWith("'") ? name.slice(1, -1).replaceAll("''", "'") : name };
  const [a, b] = text.split(":").map((t) => t.trim());
  if (b === undefined) {
    const at = refOf(a!);
    return at && { ...on, kind: "cell", at };
  }
  const columns = !/\d/.test(text);
  const from = refOf(columns ? `${a}$1` : a!);
  const to = refOf(columns ? `${b}$${ROWS}` : b);
  return from && to && { ...on, kind: "area", from, to, ...(columns ? { columns } : {}) };
}

/** `text`, a formula without its `=`, in pieces. */
function tokens(text: string): Token[] {
  if (text.length > MAX_FORMULA) fail(`A formula can have at most ${MAX_FORMULA} characters.`);
  const out: Token[] = [];
  let at = 0;
  while (at < text.length) {
    TOKEN.lastIndex = at;
    const m = TOKEN.exec(text);
    if (!m) return fail(text[at] === '"' ? "A text is missing its closing quote." : `Can't read "${text.slice(at, at + 12)}".`);
    if (m[1] !== undefined) out.push({ kind: "space", text: m[1], at });
    else if (m[2] !== undefined) out.push({ kind: "text", text: m[2].replaceAll('""', '"'), at });
    else if (m[3] !== undefined) out.push({ kind: "target", text: m[3], at, target: targetOf(m[3]) });
    else if (m[4] !== undefined) out.push({ kind: "number", text: m[4], at });
    else if (m[5] !== undefined) out.push({ kind: "name", text: m[5], at });
    else out.push({ kind: "op", text: m[6]!, at });
    at = TOKEN.lastIndex;
  }
  out.push({ kind: "end", text: "", at });
  return out;
}

const refText = (r: Ref) => `${r.fixedCol ? "$" : ""}${letters(r.col)}${r.fixedRow ? "$" : ""}${r.row + 1}`;
/** `name` as a formula has it before a cell's: in quotes if it could be read as something else. */
export const sheetText = (name: string): string =>
  `${/^[\p{L}_][\p{L}\p{N}_.]*$/u.test(name) && !/^(?:[a-z]{1,3}\d+|r?\d*c?\d*|r|c|true|false)$/i.test(name) ? name : `'${name.replaceAll("'", "''")}'`}!`;
function targetText(t: Target | null): string {
  if (!t) return "#REF!";
  if (t.sheet !== undefined) {
    const { sheet, ...here } = t;
    return sheetText(sheet) + targetText(here);
  }
  if (t.kind === "cell") return refText(t.at);
  if (t.columns) return `${t.from.fixedCol ? "$" : ""}${letters(t.from.col)}:${t.to.fixedCol ? "$" : ""}${letters(t.to.col)}`;
  return `${refText(t.from)}:${refText(t.to)}`;
}

/** The formula `text` (with its `=`) with each place it names changed by `to`, null for
 * one that's gone. The rest stays as it was typed; so does all of one that can't be read. */
export function rewritten(text: string, to: (t: Target) => Target | null): string {
  let list: Token[];
  try {
    list = tokens(text.slice(1));
  } catch {
    return text;
  }
  let out = "=";
  list.forEach((t, i) => {
    const raw = text.slice(1 + t.at, 1 + (list[i + 1]?.at ?? t.at));
    const next = t.kind === "target" && t.target ? to(t.target) : null;
    out += t.kind !== "target" || !t.target || next === t.target ? raw : targetText(next);
  });
  return out;
}

const inSheet = (r: Ref): Ref | null => (r.row >= 0 && r.row < ROWS && r.col >= 0 && r.col < COLUMNS ? r : null);
/** The formula `text` as it reads copied `rows` down and `cols` along. */
export function copied(text: string, rows: number, cols: number): string {
  if (rows === 0 && cols === 0) return text;
  const move = (r: Ref) => inSheet({ ...r, row: r.fixedRow ? r.row : r.row + rows, col: r.fixedCol ? r.col : r.col + cols });
  return rewritten(text, (t) => {
    if (t.kind === "cell") {
      const at = move(t.at);
      return at && { ...t, at };
    }
    const [from, to] = [move(t.from), move(t.to)];
    return from && to && { ...t, from, to };
  });
}

/** The operators of two values, loosest first; those on a line bind alike. */
const LEVELS: readonly (readonly string[])[] = [["=", "<>", "<", "<=", ">", ">="], ["&"], ["+", "-"], ["*", "/"], ["^"]];

class Reader {
  private at = 0;
  private depth = 0;
  readonly uses: Use[] = [];
  timed = false;
  private readonly list: Token[];

  constructor(list: Token[]) {
    this.list = list.filter((t) => t.kind !== "space");
  }

  read(): Node {
    if (this.peek().kind === "end") fail("Write a formula after the =, such as =A1*2.");
    const n = this.level(0);
    if (this.peek().kind !== "end") fail(`Didn't expect "${this.peek().text}".`);
    return n;
  }
  private peek(): Token {
    return this.list[this.at]!;
  }
  private take(text: string): boolean {
    const t = this.peek();
    if (t.kind !== "op" || t.text !== text) return false;
    this.at++;
    return true;
  }
  private deeper<T>(f: () => T): T {
    if (++this.depth > MAX_DEPTH) fail("It nests too deep.");
    const out = f();
    this.depth--;
    return out;
  }
  private level(i: number): Node {
    if (i === LEVELS.length) return this.unary();
    let left = this.level(i + 1);
    // A long chain nests to its left, so it counts as deep too.
    for (let chain = 1; ; chain++) {
      const op = LEVELS[i]!.find((o) => this.take(o));
      if (op === undefined) return left;
      if (this.depth + chain > MAX_DEPTH) fail("It's too long a sum: use SUM.");
      left = { kind: "binary", op, left, right: this.level(i + 1) };
    }
  }
  // As in Excel, a minus binds tighter than ^: =-2^2 is 4.
  private unary(): Node {
    return this.deeper(() => {
      if (this.take("-")) return { kind: "minus", of: this.unary() };
      if (this.take("+")) return { kind: "plus", of: this.unary() };
      let n = this.primary();
      while (this.take("%")) n = { kind: "percent", of: n };
      return n;
    });
  }
  private primary(): Node {
    const t = this.peek();
    this.at++;
    if (t.kind === "number") return { kind: "value", value: Number(t.text) };
    if (t.kind === "text") return { kind: "value", value: t.text };
    if (t.kind === "target") {
      if (!t.target) return { kind: "value", value: new Fault("#REF!") };
      const area = t.target.kind === "cell" ? areaOf(t.target.at, t.target.at) : areaOf(t.target.from, t.target.to);
      this.uses.push(t.target.sheet === undefined ? area : { ...area, sheet: t.target.sheet });
      return { kind: "target", target: t.target };
    }
    if (t.kind === "name") return this.named(t.text.toUpperCase());
    if (t.kind === "op" && t.text === "(") {
      const inside = this.deeper(() => this.level(0));
      this.close();
      return inside;
    }
    return fail(t.kind === "end" ? "It ends too soon." : `Didn't expect "${t.text}".`);
  }
  private close() {
    if (!this.take(")")) fail(this.peek().kind === "end" ? "It's missing a closing bracket." : `Expected ")" before "${this.peek().text}".`);
  }
  private named(name: string): Node {
    if (!this.take("(")) return { kind: "value", value: name === "TRUE" ? true : name === "FALSE" ? false : new Fault("#NAME?") };
    const args: Node[] = [];
    if (!this.take(")")) {
      do {
        // One left out, as in IF(A1,,2), is nothing.
        const next = this.peek();
        args.push(next.kind === "op" && [",", ";", ")"].includes(next.text) ? { kind: "value", value: null } : this.deeper(() => this.level(0)));
      } while (this.take(",") || this.take(";"));
      this.close();
    }
    const f = FUNCTIONS.get(name);
    if (!f) return { kind: "value", value: new Fault("#NAME?") };
    if (args.length < f.min || args.length > f.max) fail(`${name} is used as ${f.usage}.`);
    if (f.timed) this.timed = true;
    return { kind: "call", name, args };
  }
}

/** Read a formula, with its `=`. Throws a `FormulaError` saying what's wrong with it. */
export function read(text: string): Formula {
  const reader = new Reader(tokens(text.slice(1)));
  const root = reader.read();
  return { root, uses: reader.uses, timed: reader.timed };
}

/** A block of cells as a function sees it. */
export interface Block {
  readonly rows: number;
  readonly cols: number;
  /** The cell `row` down and `col` along in it. */
  at(row: number, col: number): Scalar;
  /** Those with something in them, by row. */
  filled(): Iterable<Scalar>;
}
export type Arg = Scalar | Block;
export const isBlock = (a: Arg): a is Block => typeof a === "object" && a !== null && !isFault(a);

/** The sheets, as a formula on one of them sees them: its own, or the one called `sheet`. */
export interface Around {
  cell(row: number, col: number, sheet?: string): Scalar;
  block(area: Area, sheet?: string): Block;
  /** The time now, as a day number. */
  now: number;
}

function binary(op: string, a: Scalar, b: Scalar): Scalar {
  if (isFault(a)) return a;
  if (isFault(b)) return b;
  if (op === "&") return textOf(a) + textOf(b);
  const c = LEVELS[0]!.includes(op) ? compared(a, b) : 0;
  switch (op) {
    case "=": return c === 0;
    case "<>": return c !== 0;
    case "<": return c < 0;
    case "<=": return c <= 0;
    case ">": return c > 0;
    case ">=": return c >= 0;
  }
  const [x, y] = [number(a), number(b)];
  if (isFault(x)) return x;
  if (isFault(y)) return y;
  if (op === "/" && y === 0) return new Fault("#DIV/0!");
  const n = op === "+" ? x + y : op === "-" ? x - y : op === "*" ? x * y : op === "/" ? x / y : x ** y;
  return Number.isFinite(n) ? n : new Fault("#NUM!");
}

/** One value of `a`: a block of one cell is that cell, and a larger one isn't a value. */
export const single = (a: Arg): Scalar => (!isBlock(a) ? a : a.rows === 1 && a.cols === 1 ? a.at(0, 0) : new Fault("#VALUE!"));

function evaluate(n: Node, s: Around): Arg {
  switch (n.kind) {
    case "value":
      return n.value;
    case "target":
      return n.target.kind === "cell" ? s.cell(n.target.at.row, n.target.at.col, n.target.sheet) : s.block(areaOf(n.target.from, n.target.to), n.target.sheet);
    case "plus":
      return single(evaluate(n.of, s));
    case "minus":
    case "percent": {
      const v = number(single(evaluate(n.of, s)));
      return isFault(v) ? v : n.kind === "minus" ? -v : v / 100;
    }
    case "binary":
      return binary(n.op, single(evaluate(n.left, s)), single(evaluate(n.right, s)));
    case "call":
      // Each argument is worked out when it's asked for, so an IF works out one side.
      return FUNCTIONS.get(n.name)!.run(n.args.map((a) => () => evaluate(a, s)), s);
  }
}

/** What `f` comes to. A cell that has nothing counts as 0, as in Excel. */
export function worked(f: Formula, s: Around): Exclude<Scalar, null> {
  return single(evaluate(f.root, s)) ?? 0;
}
