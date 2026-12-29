// Formulas for computed columns: `round(duration / 60, 1)`, `artist & ": " & title`.
// Read into a tree once, then worked out for each row. There's nothing in one but
// the row's fields, constants and the functions below, so a formula can only
// compute: it can't loop, call out or change anything.

/** What a formula works with. A list is a field's list of text or numbers. */
export type Value = number | string | boolean | null | readonly Value[];

type Node =
  | { kind: "value"; value: Value }
  | { kind: "field"; path: string }
  | { kind: "not"; of: Node }
  | { kind: "minus"; of: Node }
  | { kind: "binary"; op: string; left: Node; right: Node }
  | { kind: "call"; name: string; args: Node[] };

/** A formula read and ready to work out. */
export interface Formula {
  /** The fields it uses, as paths (`from.name`, `$updated`). */
  fields: string[];
  /** Its value for a row, given how to read a field and what time it is.
   * Throws a `FormulaError` if the row's values don't suit it. */
  value: (field: (path: string) => unknown, now: number) => Value;
}

/** What's wrong with a formula, or with a row's values for it, in words. */
export class FormulaError extends Error {}

const fail = (message: string): never => {
  throw new FormulaError(message);
};

/** The longest formula read, and how deep one may nest. */
export const MAX_FORMULA = 1000;
const MAX_DEPTH = 40;

type Token = { kind: "number" | "text" | "name" | "field" | "op" | "end"; text: string };

const TOKEN = /\s*(?:(\d+(?:\.\d+)?|\.\d+)|"((?:[^"\\]|\\.)*)"|\[([^\]]+)\]|(\$?[A-Za-z_][A-Za-z0-9_]*(?:\.[A-Za-z_][A-Za-z0-9_]*)*)|(<=|>=|!=|[-+*/%&=<>(),]))/y;

function tokens(text: string): Token[] {
  if (text.length > MAX_FORMULA) fail(`A formula can have at most ${MAX_FORMULA} characters.`);
  const out: Token[] = [];
  const end = text.trimEnd().length;
  TOKEN.lastIndex = 0;
  let at = 0;
  while (at < end) {
    TOKEN.lastIndex = at;
    const m = TOKEN.exec(text);
    if (!m) {
      const rest = text.slice(at).trimStart();
      fail(rest.startsWith('"') ? "A text is missing its closing quote." : `Can't read "${rest.slice(0, 12)}".`);
      break;
    }
    at = TOKEN.lastIndex;
    if (m[1] !== undefined) out.push({ kind: "number", text: m[1] });
    else if (m[2] !== undefined) out.push({ kind: "text", text: m[2].replace(/\\(.)/g, "$1") });
    else if (m[3] !== undefined) out.push({ kind: "field", text: m[3].trim() });
    else if (m[4] !== undefined) out.push({ kind: "name", text: m[4] });
    else out.push({ kind: "op", text: m[5]! });
  }
  out.push({ kind: "end", text: "" });
  return out;
}

/** The operators of two values, loosest first; those on a line bind alike. */
const LEVELS: readonly (readonly string[])[] = [["or"], ["and"], ["=", "!=", "<", "<=", ">", ">="], ["&"], ["+", "-"], ["*", "/", "%"]];

class Reader {
  private at = 0;
  private depth = 0;
  readonly fields = new Set<string>();
  private readonly list: Token[];

  constructor(list: Token[]) {
    this.list = list;
  }

  read(): Node {
    if (this.peek().kind === "end") fail("Write a formula, such as pages * 2.");
    const n = this.level(0);
    if (this.peek().kind !== "end") fail(`Didn't expect "${this.peek().text}".`);
    return n;
  }

  private peek(): Token {
    return this.list[this.at]!;
  }

  private take(text: string): boolean {
    const t = this.peek();
    if ((t.kind !== "op" && t.kind !== "name") || t.text !== text) return false;
    this.at++;
    return true;
  }

  private need(text: string) {
    if (!this.take(text)) fail(this.peek().kind === "end" ? `It ends before its "${text}".` : `Expected "${text}" before "${this.peek().text}".`);
  }

  private level(i: number): Node {
    if (i === LEVELS.length) return this.unary();
    let left = this.level(i + 1);
    for (;;) {
      const op = LEVELS[i]!.find((o) => this.take(o));
      if (op === undefined) return left;
      left = { kind: "binary", op, left, right: this.level(i + 1) };
    }
  }

  private unary(): Node {
    if (++this.depth > MAX_DEPTH) fail("It nests too deep.");
    try {
      if (this.take("-")) return { kind: "minus", of: this.unary() };
      if (this.take("not")) return { kind: "not", of: this.unary() };
      return this.primary();
    } finally {
      this.depth--;
    }
  }

  private primary(): Node {
    const t = this.peek();
    this.at++;
    if (t.kind === "number") return { kind: "value", value: Number(t.text) };
    if (t.kind === "text") return { kind: "value", value: t.text };
    if (t.kind === "field") return this.field(t.text);
    if (t.kind === "name") {
      if (t.text === "true" || t.text === "false") return { kind: "value", value: t.text === "true" };
      return this.take("(") ? this.call(t.text) : this.field(t.text);
    }
    if (t.kind === "op" && t.text === "(") {
      const inside = this.level(0);
      this.need(")");
      return inside;
    }
    return fail(t.kind === "end" ? "It ends too soon." : `Didn't expect "${t.text}".`);
  }

  private field(path: string): Node {
    this.fields.add(path);
    return { kind: "field", path };
  }

  private call(name: string): Node {
    const f = FUNCTIONS.get(name) ?? fail(`There's no function ${name}.`);
    const args: Node[] = [];
    if (!this.take(")")) {
      do args.push(this.level(0));
      while (this.take(","));
      this.need(")");
    }
    if (args.length < f.min || args.length > f.max) fail(`${f.usage} is how ${name} is used.`);
    return { kind: "call", name, args };
  }
}

/** Read a formula. Throws a `FormulaError` saying what's wrong with it. */
export function parseFormula(text: string): Formula {
  const reader = new Reader(tokens(text));
  const root = reader.read();
  return {
    fields: [...reader.fields],
    value: (field, now) => evaluate(root, { field, now }),
  };
}

interface Row {
  field: (path: string) => unknown;
  now: number;
}

/** A field's value as a formula sees it: an object, link or blob is nothing. */
function fieldValue(v: unknown): Value {
  if (typeof v === "number" || typeof v === "string" || typeof v === "boolean") return v;
  if (Array.isArray(v)) return v.map(fieldValue);
  return null;
}

/** `v` as a number; nothing stays nothing, and anything else isn't one. */
function num(v: Value): number | null {
  if (v === null || typeof v === "number") return v;
  return fail(`${typeof v === "string" ? `"${v.slice(0, 20)}"` : Array.isArray(v) ? "A list" : String(v)} isn't a number.`);
}

/** `v` as text: nothing is "", a list is its items with commas. */
export function textOf(v: Value): string {
  if (v === null) return "";
  if (typeof v === "string") return v;
  if (typeof v === "object") return v.map(textOf).join(", ");
  if (typeof v === "number") return String(Number(v.toPrecision(12)));
  return v ? "true" : "false";
}

/** Whether `v` counts as true: not false, nothing, 0, "" or an empty list. */
const truth = (v: Value): boolean => (typeof v === "object" && v !== null ? v.length > 0 : Boolean(v));

const RANKS = ["object", "boolean", "number", "string"];
/** The order of two values, as the database sorts them: nothing first, then
 * false and true, numbers, text, and lists last. */
export function compareValues(a: Value, b: Value): number {
  const rank = (v: Value) => (Array.isArray(v) ? RANKS.length : RANKS.indexOf(typeof v));
  if (rank(a) !== rank(b)) return rank(a) - rank(b);
  if (a === null || b === null) return 0;
  const [x, y] = Array.isArray(a) ? [textOf(a), textOf(b)] : [a, b];
  return x < y ? -1 : x > y ? 1 : 0;
}

/** A calculation's result: one that isn't a number (dividing by 0) is nothing. */
const finite = (n: number): number | null => (Number.isFinite(n) ? n : null);

function binary(op: string, a: Value, b: Value): Value {
  switch (op) {
    case "&":
      return textOf(a) + textOf(b);
    case "=":
      return compareValues(a, b) === 0;
    case "!=":
      return compareValues(a, b) !== 0;
    case "<":
    case "<=":
    case ">":
    case ">=": {
      if (a === null || b === null) return null;
      const c = compareValues(a, b);
      return op === "<" ? c < 0 : op === "<=" ? c <= 0 : op === ">" ? c > 0 : c >= 0;
    }
  }
  const x = num(a);
  const y = num(b);
  if (x === null || y === null) return null;
  if (op === "+") return finite(x + y);
  if (op === "-") return finite(x - y);
  if (op === "*") return finite(x * y);
  return finite(op === "/" ? x / y : x % y);
}

function evaluate(n: Node, row: Row): Value {
  switch (n.kind) {
    case "value":
      return n.value;
    case "field":
      return fieldValue(row.field(n.path));
    case "not":
      return !truth(evaluate(n.of, row));
    case "minus": {
      const v = num(evaluate(n.of, row));
      return v === null ? null : -v;
    }
    case "binary": {
      const left = evaluate(n.left, row);
      if (n.op === "and") return truth(left) && truth(evaluate(n.right, row));
      if (n.op === "or") return truth(left) || truth(evaluate(n.right, row));
      return binary(n.op, left, evaluate(n.right, row));
    }
    case "call": {
      // Only the side of an `if` that's chosen is worked out.
      if (n.name === "if") {
        const side = truth(evaluate(n.args[0]!, row)) ? n.args[1] : n.args[2];
        return side ? evaluate(side, row) : null;
      }
      return FUNCTIONS.get(n.name)!.run(n.args.map((a) => evaluate(a, row)), row.now);
    }
  }
}

interface Fn {
  usage: string;
  min: number;
  max: number;
  run: (args: Value[], now: number) => Value;
}

const DAY = 86_400_000;
const NUMBERS = 20;

/** A function of one number, which gives nothing for nothing. */
const math = (usage: string, f: (n: number) => number): Fn => ({
  usage,
  min: 1,
  max: 1,
  run: ([a]) => {
    const n = num(a!);
    return n === null ? null : finite(f(n));
  },
});

/** The numbers among the arguments, lists' items too. */
const numbers = (args: Value[]): number[] => args.flatMap((a) => (Array.isArray(a) ? a : [a])).flatMap((a) => num(a as Value) ?? []);

/** A time in ms since the epoch, from one or from a date as text. */
function time(v: Value): number | null {
  if (typeof v !== "string") return num(v);
  const ms = Date.parse(v);
  return Number.isNaN(ms) ? fail(`"${v.slice(0, 20)}" isn't a date.`) : ms;
}

const pad = (n: number) => String(n).padStart(2, "0");

const FUNCTIONS: ReadonlyMap<string, Fn> = new Map<string, Fn>([
  ["if", { usage: "if(test, then, else)", min: 2, max: 3, run: () => null }],
  [
    "round",
    {
      usage: "round(number, places)",
      min: 1,
      max: 2,
      run: ([a, p]) => {
        const n = num(a!);
        const scale = 10 ** Math.max(0, Math.min(10, Math.trunc(num(p ?? 0) ?? 0)));
        return n === null ? null : finite(Math.round(n * scale) / scale);
      },
    },
  ],
  ["floor", math("floor(number)", Math.floor)],
  ["ceil", math("ceil(number)", Math.ceil)],
  ["abs", math("abs(number)", Math.abs)],
  ["min", { usage: "min(a, b, ...)", min: 1, max: NUMBERS, run: (args) => numbers(args).reduce<number | null>((m, n) => (m === null || n < m ? n : m), null) }],
  ["max", { usage: "max(a, b, ...)", min: 1, max: NUMBERS, run: (args) => numbers(args).reduce<number | null>((m, n) => (m === null || n > m ? n : m), null) }],
  ["sum", { usage: "sum(a, b, ...)", min: 1, max: NUMBERS, run: (args) => finite(numbers(args).reduce((s, n) => s + n, 0)) }],
  ["len", { usage: "len(text or list)", min: 1, max: 1, run: ([a]) => (Array.isArray(a) ? a.length : Array.from(textOf(a!)).length) }],
  ["upper", { usage: "upper(text)", min: 1, max: 1, run: ([a]) => textOf(a!).toUpperCase() }],
  ["lower", { usage: "lower(text)", min: 1, max: 1, run: ([a]) => textOf(a!).toLowerCase() }],
  [
    "contains",
    {
      usage: "contains(text or list, what)",
      min: 2,
      max: 2,
      run: ([a, b]) => (Array.isArray(a) ? a.some((v) => compareValues(v, b!) === 0) : textOf(a!).toLowerCase().includes(textOf(b!).toLowerCase())),
    },
  ],
  ["first", { usage: "first(a, b, ...)", min: 1, max: NUMBERS, run: (args) => args.find((a) => a !== null && a !== "") ?? null }],
  ["now", { usage: "now()", min: 0, max: 0, run: (_, now) => now }],
  [
    "date",
    {
      usage: "date(time)",
      min: 1,
      max: 1,
      run: ([a]) => {
        const ms = time(a!);
        if (ms === null) return null;
        const d = new Date(ms);
        return Number.isNaN(d.getTime()) ? null : `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}`;
      },
    },
  ],
  [
    "days",
    {
      usage: "days(from, to)",
      min: 2,
      max: 2,
      run: ([a, b]) => {
        const from = time(a!);
        const to = time(b!);
        return from === null || to === null ? null : Math.floor((to - from) / DAY);
      },
    },
  ],
]);

/** Each function as it's used, for the formula dialog's help. */
export const USAGES: readonly string[] = [...FUNCTIONS.values()].map((f) => f.usage);
