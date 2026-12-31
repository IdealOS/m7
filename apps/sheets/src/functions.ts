// The functions formulas have, by their names in Excel, and doing what they do there.
// Each hears its arguments as functions, and works out the ones it needs.

import { type Arg, type Around, type Block, isBlock, single } from "./formula.ts";
import { asTyped, compared, dateOf, dayOf, Fault, isFault, number, roundTo, type Scalar, textOf, truth } from "./values.ts";

type Lazy = () => Arg;
export interface Fn {
  /** How it's written, for the help. */
  readonly usage: string;
  readonly min: number;
  readonly max: number;
  readonly timed?: boolean;
  readonly run: (args: readonly Lazy[], s: Around) => Arg;
}

/** Thrown to give up on a function with the fault as its value. */
class Stop {
  readonly fault: Fault;
  constructor(fault: Fault) {
    this.fault = fault;
  }
}
const stop = (code: ConstructorParameters<typeof Fault>[0]): never => {
  throw new Stop(new Fault(code));
};
/** `v`, unless it's a fault: then that's what the function comes to. */
function ok<T>(v: T | Fault): T {
  if (isFault(v)) throw new Stop(v);
  return v;
}
type Good = Exclude<Scalar, Fault>;
const value = (a: Lazy | undefined): Good => (a ? ok(single(a())) : null);
const num = (a: Lazy | undefined, or = 0): number => (a ? ok(number(value(a))) : or);
const whole = (a: Lazy | undefined, or = 0): number => Math.trunc(num(a, or));
const text = (a: Lazy | undefined, or = ""): string => (a ? textOf(value(a)) : or);
const yes = (a: Lazy | undefined, or = false): boolean => (a ? ok(truth(value(a))) : or);
const finite = (n: number): Scalar => (Number.isFinite(n) ? n : new Fault("#NUM!"));

/** The numbers in the arguments. Only numbers count in a block; one written in the
 * formula itself may be text or a yes too. */
function numbers(args: readonly Lazy[]): number[] {
  const out: number[] = [];
  for (const a of args) {
    const v = a();
    if (!isBlock(v)) out.push(ok(number(ok(v))));
    else for (const c of v.filled()) if (typeof ok(c) === "number") out.push(c as number);
  }
  return out;
}
/** Every value in the arguments that isn't nothing, faults too. */
function* filled(args: readonly Lazy[]): Generator<Scalar> {
  for (const a of args) {
    const v = a();
    if (isBlock(v)) yield* v.filled();
    else if (v !== null) yield v;
  }
}
const block = (a: Lazy): Block => {
  const v = a();
  if (isBlock(v)) return v;
  const one = ok(v);
  return { rows: 1, cols: 1, at: () => one, filled: () => (one === null ? [] : [one]) };
};

/** Whether a value meets `rule`, as SUMIF has them: `5`, `">=5"`, `"<>paid"`, `"a*"`. */
function meets(rule: Good): (v: Scalar) => boolean {
  if (typeof rule !== "string") return (v) => !isFault(v) && v !== null && typeof v === typeof (rule ?? 0) && compared(v, rule) === 0;
  const [, op = "=", rest = ""] = /^(<=|>=|<>|=|<|>)?(.*)$/s.exec(rule)!;
  const want = asTyped(rest).value;
  if (op === "=" || op === "<>") {
    let same: (v: Good) => boolean;
    if (want === null) same = (v) => v === null || v === "";
    else if (typeof want === "string") {
      const like = pattern(want, true);
      same = (v) => typeof v === "string" && like.test(v);
    } else same = (v) => v !== null && compared(v, want) === 0;
    return (v) => (op === "=" ? !isFault(v) && same(v) : isFault(v) || !same(v));
  }
  return (v) => {
    if (isFault(v) || v === null || typeof v !== typeof want) return false;
    const c = compared(v, want);
    return op === "<" ? c < 0 : op === "<=" ? c <= 0 : op === ">" ? c > 0 : c >= 0;
  };
}
/** `*` for any letters, `?` for one, and `~` before either for itself. */
function pattern(like: string, all: boolean): RegExp {
  // Several stars in a row are one, so there's nothing to go back and forth over.
  const source = like.replace(/\*+/g, "*").replace(/~[*?~]|[*?]|[^*?~]+|~/g, (m) => (m === "*" ? "[^]*" : m === "?" ? "[^]" : (m.length === 2 && m[0] === "~" ? m[1]! : m).replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
  return new RegExp(all ? `^${source}$` : source, "i");
}

/** The numbers of `sums` (or of `tests[0]`) where every test is met. */
function where(tests: readonly (readonly [Lazy, Lazy])[], sums: Lazy | undefined, adds = true): { count: number; numbers: number[] } {
  const blocks = tests.map(([b, rule]) => ({ b: block(b), is: meets(value(rule)) }));
  const { rows, cols } = blocks[0]!.b;
  if (blocks.some(({ b }) => b.rows !== rows || b.cols !== cols)) stop("#VALUE!");
  const from = sums ? block(sums) : blocks[0]!.b;
  let count = 0;
  const out: number[] = [];
  for (let r = 0; r < rows; r++) {
    for (let c = 0; c < cols; c++) {
      if (!blocks.every(({ b, is }) => is(b.at(r, c)))) continue;
      count++;
      if (!adds) continue;
      const v = from.at(r, c);
      if (typeof ok(v) === "number") out.push(v as number);
    }
  }
  return { count, numbers: out };
}
const pairs = (args: readonly Lazy[]) => {
  if (args.length % 2) stop("#VALUE!");
  return Array.from({ length: args.length / 2 }, (_, i) => [args[i * 2]!, args[i * 2 + 1]!] as const);
};
const sum = (list: readonly number[]) => list.reduce((s, n) => s + n, 0);
const mean = (list: readonly number[]) => (list.length ? sum(list) / list.length : stop("#DIV/0!"));
const sorted = (list: number[]) => list.sort((a, b) => a - b);

/** Where `want` is among `n` values: the same, or for a sorted list the last not past it. */
function found(want: Good, n: number, at: (i: number) => Scalar, near: -1 | 0 | 1): number {
  let best = -1;
  const like = near === 0 && typeof want === "string" && /[*?~]/.test(want) ? pattern(want, true) : null;
  for (let i = 0; i < n; i++) {
    const v = at(i);
    if (v === null || isFault(v)) continue;
    if (like ? typeof v === "string" && like.test(v) : compared(v, want) === 0 && typeof v === typeof (want ?? 0)) {
      if (near === 0) return i;
      best = i;
    } else if (near !== 0 && typeof v === typeof want) {
      if (near * compared(v, want) > 0) break;
      best = i;
    }
  }
  return best;
}
const orNone = (i: number): number => (i < 0 ? stop("#N/A") : i);
const lookup = (down: boolean): Fn["run"] => ([want, table, index, near]) => {
  const t = block(table!);
  const i = whole(index) - 1;
  if (i < 0) stop("#VALUE!");
  if (i >= (down ? t.cols : t.rows)) stop("#REF!");
  const at = orNone(found(value(want), down ? t.rows : t.cols, (k) => (down ? t.at(k, 0) : t.at(0, k)), yes(near, true) ? 1 : 0));
  return down ? t.at(at, i) : t.at(i, at);
};

const MANY = 200;
const one = (usage: string, run: (n: number) => number): Omit<Fn, "min" | "max"> & { min: 1; max: 1 } => ({ usage, min: 1, max: 1, run: ([a]) => finite(run(num(a))) });
const ofNumbers = (usage: string, run: (list: number[]) => number): Fn => ({ usage, min: 1, max: MANY, run: (args) => finite(run(numbers(args))) });
const ofText = (usage: string, run: (t: string) => Scalar): Fn => ({ usage, min: 1, max: 1, run: ([a]) => run(text(a)) });
const asks = (usage: string, run: (v: Scalar) => boolean): Fn => ({ usage, min: 1, max: 1, run: ([a]) => run(single(a!())) });
const ofDate = (usage: string, run: (d: ReturnType<typeof dateOf>) => number): Fn => ({
  usage, min: 1, max: 1, run: ([a]) => { const n = num(a); return n < 0 ? new Fault("#NUM!") : finite(run(dateOf(n))); },
});
const months = (at: number, by: number, end: boolean): number => {
  const { year, month, day } = dateOf(at);
  const last = dateOf(dayOf(year, month + by + 1, 0)).day;
  return dayOf(year, month + by, end ? last : Math.min(day, last));
};
const variance = (list: number[], less: 0 | 1) => {
  if (list.length <= less) stop("#DIV/0!");
  const m = mean(list);
  return sum(list.map((n) => (n - m) ** 2)) / (list.length - less);
};
const letters = (t: string) => Array.from(t);
/** Where `what` is in `t` from letter `from` (counting from 1), counting letters. */
const placeIn = (t: string, from: number, find: (rest: string) => number): Scalar => {
  const all = letters(t);
  if (from < 1 || from > all.length + 1) return new Fault("#VALUE!");
  const rest = all.slice(from - 1).join("");
  const at = find(rest);
  return at < 0 ? new Fault("#VALUE!") : from + letters(rest.slice(0, at)).length;
};
const LONGEST = 32_767;
const short = (t: string): Scalar => (t.length > LONGEST ? new Fault("#VALUE!") : t);

const LIST: Record<string, Fn> = {
  SUM: ofNumbers("SUM(numbers, …)", sum),
  AVERAGE: ofNumbers("AVERAGE(numbers, …)", mean),
  MIN: ofNumbers("MIN(numbers, …)", (l) => l.reduce((m, n) => Math.min(m, n), l[0] ?? 0)),
  MAX: ofNumbers("MAX(numbers, …)", (l) => l.reduce((m, n) => Math.max(m, n), l[0] ?? 0)),
  COUNT: { usage: "COUNT(cells, …)", min: 1, max: MANY, run: (args) => [...filled(args)].filter((v) => typeof v === "number").length },
  COUNTA: { usage: "COUNTA(cells, …)", min: 1, max: MANY, run: (args) => [...filled(args)].length },
  COUNTBLANK: { usage: "COUNTBLANK(cells)", min: 1, max: 1, run: ([a]) => { const b = block(a!); return b.rows * b.cols - [...b.filled()].filter((v) => v !== "").length; } },
  PRODUCT: ofNumbers("PRODUCT(numbers, …)", (l) => (l.length ? l.reduce((p, n) => p * n, 1) : 0)),
  MEDIAN: ofNumbers("MEDIAN(numbers, …)", (l) => {
    if (!l.length) stop("#NUM!");
    sorted(l);
    return (l[Math.floor((l.length - 1) / 2)]! + l[Math.ceil((l.length - 1) / 2)]!) / 2;
  }),
  STDEV: ofNumbers("STDEV(numbers, …)", (l) => Math.sqrt(variance(l, 1))),
  STDEVP: ofNumbers("STDEVP(numbers, …)", (l) => Math.sqrt(variance(l, 0))),
  VAR: ofNumbers("VAR(numbers, …)", (l) => variance(l, 1)),
  LARGE: { usage: "LARGE(numbers, nth)", min: 2, max: 2, run: ([a, k]) => sorted(numbers([a!])).reverse()[whole(k) - 1] ?? new Fault("#NUM!") },
  SMALL: { usage: "SMALL(numbers, nth)", min: 2, max: 2, run: ([a, k]) => sorted(numbers([a!]))[whole(k) - 1] ?? new Fault("#NUM!") },
  RANK: {
    usage: "RANK(number, numbers, ascending)", min: 2, max: 3,
    run: ([a, list, up]) => {
      const [n, all, asc] = [num(a), numbers([list!]), yes(up)];
      return all.includes(n) ? all.filter((m) => (asc ? m < n : m > n)).length + 1 : new Fault("#N/A");
    },
  },
  SUMIF: { usage: "SUMIF(cells, rule, sum cells)", min: 2, max: 3, run: ([b, rule, sums]) => finite(sum(where([[b!, rule!]], sums).numbers)) },
  COUNTIF: { usage: "COUNTIF(cells, rule)", min: 2, max: 2, run: (args) => count(args) },
  AVERAGEIF: { usage: "AVERAGEIF(cells, rule, average cells)", min: 2, max: 3, run: ([b, rule, of]) => finite(mean(where([[b!, rule!]], of).numbers)) },
  SUMIFS: { usage: "SUMIFS(sum cells, cells, rule, …)", min: 3, max: MANY, run: ([sums, ...rest]) => finite(sum(where(pairs(rest), sums).numbers)) },
  COUNTIFS: { usage: "COUNTIFS(cells, rule, …)", min: 2, max: MANY, run: (args) => count(args) },
  SUMPRODUCT: {
    usage: "SUMPRODUCT(cells, cells, …)", min: 1, max: MANY,
    run: (args) => {
      const blocks = args.map(block);
      const { rows, cols } = blocks[0]!;
      if (blocks.some((b) => b.rows !== rows || b.cols !== cols)) return new Fault("#VALUE!");
      let total = 0;
      for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) total += blocks.reduce((p, b) => { const v = ok(b.at(r, c)); return p * (typeof v === "number" ? v : 0); }, 1);
      return finite(total);
    },
  },

  ROUND: { usage: "ROUND(number, places)", min: 1, max: 2, run: ([a, p]) => finite(roundTo(num(a), whole(p))) },
  ROUNDUP: { usage: "ROUNDUP(number, places)", min: 1, max: 2, run: ([a, p]) => finite(roundTo(num(a), whole(p), Math.ceil)) },
  ROUNDDOWN: { usage: "ROUNDDOWN(number, places)", min: 1, max: 2, run: ([a, p]) => finite(roundTo(num(a), whole(p), Math.floor)) },
  INT: one("INT(number)", Math.floor),
  TRUNC: { usage: "TRUNC(number, places)", min: 1, max: 2, run: ([a, p]) => finite(roundTo(num(a), whole(p), Math.floor)) },
  CEILING: { usage: "CEILING(number, step)", min: 1, max: 2, run: ([a, s]) => { const step = num(s, 1); return step === 0 ? 0 : finite(roundTo(Math.ceil(num(a) / step - 1e-12) * step, 10)); } },
  FLOOR: { usage: "FLOOR(number, step)", min: 1, max: 2, run: ([a, s]) => { const step = num(s, 1); return step === 0 ? new Fault("#DIV/0!") : finite(roundTo(Math.floor(num(a) / step + 1e-12) * step, 10)); } },
  ABS: one("ABS(number)", Math.abs),
  SIGN: one("SIGN(number)", Math.sign),
  SQRT: one("SQRT(number)", Math.sqrt),
  EXP: one("EXP(number)", Math.exp),
  LN: one("LN(number)", Math.log),
  LOG10: one("LOG10(number)", Math.log10),
  LOG: { usage: "LOG(number, base)", min: 1, max: 2, run: ([a, b]) => finite(roundTo(Math.log(num(a)) / Math.log(num(b, 10)), 14)) },
  POWER: { usage: "POWER(number, power)", min: 2, max: 2, run: ([a, b]) => finite(num(a) ** num(b)) },
  MOD: { usage: "MOD(number, by)", min: 2, max: 2, run: ([a, b]) => { const [n, d] = [num(a), num(b)]; return d === 0 ? new Fault("#DIV/0!") : finite(n - d * Math.floor(n / d)); } },
  PI: { usage: "PI()", min: 0, max: 0, run: () => Math.PI },
  SIN: one("SIN(angle)", Math.sin),
  COS: one("COS(angle)", Math.cos),
  TAN: one("TAN(angle)", Math.tan),
  RADIANS: one("RADIANS(degrees)", (n) => (n * Math.PI) / 180),
  DEGREES: one("DEGREES(angle)", (n) => (n * 180) / Math.PI),

  IF: { usage: "IF(test, then, else)", min: 2, max: 3, run: ([test, a, b]) => (yes(test) ? a!() : b ? b() : false) },
  IFS: { usage: "IFS(test, then, …)", min: 2, max: MANY, run: (args) => { for (const [test, then] of pairs(args)) if (yes(test)) return then(); return new Fault("#N/A"); } },
  IFERROR: { usage: "IFERROR(value, otherwise)", min: 2, max: 2, run: ([a, b]) => { const v = single(a!()); return isFault(v) ? b!() : v; } },
  IFNA: { usage: "IFNA(value, otherwise)", min: 2, max: 2, run: ([a, b]) => { const v = single(a!()); return isFault(v) && v.code === "#N/A" ? b!() : v; } },
  AND: { usage: "AND(test, …)", min: 1, max: MANY, run: (args) => tests(args).every(Boolean) },
  OR: { usage: "OR(test, …)", min: 1, max: MANY, run: (args) => tests(args).some(Boolean) },
  NOT: { usage: "NOT(test)", min: 1, max: 1, run: ([a]) => !yes(a) },
  ISBLANK: asks("ISBLANK(cell)", (v) => v === null),
  ISNUMBER: asks("ISNUMBER(value)", (v) => typeof v === "number"),
  ISTEXT: asks("ISTEXT(value)", (v) => typeof v === "string"),
  ISERROR: asks("ISERROR(value)", isFault),

  CONCAT: { usage: "CONCAT(text, …)", min: 1, max: MANY, run: (args) => short([...filled(args)].map((v) => textOf(ok(v))).join("")) },
  TEXTJOIN: {
    usage: "TEXTJOIN(between, skip empty, text, …)", min: 3, max: MANY,
    run: ([between, skip, ...rest]) => {
      const all: string[] = [];
      for (const a of rest) {
        const b = block(a);
        for (let r = 0; r < b.rows; r++) for (let c = 0; c < b.cols; c++) all.push(textOf(ok(b.at(r, c))));
      }
      return short((yes(skip) ? all.filter((t) => t !== "") : all).join(text(between)));
    },
  },
  LEN: ofText("LEN(text)", (t) => letters(t).length),
  UPPER: ofText("UPPER(text)", (t) => t.toUpperCase()),
  LOWER: ofText("LOWER(text)", (t) => t.toLowerCase()),
  PROPER: ofText("PROPER(text)", (t) => t.toLowerCase().replace(/(^|[^\p{L}\p{M}])(\p{L})/gu, (_, a: string, b: string) => a + b.toUpperCase())),
  TRIM: ofText("TRIM(text)", (t) => t.trim().replace(/ +/g, " ")),
  VALUE: ofText("VALUE(text)", (t) => number(t)),
  LEFT: { usage: "LEFT(text, letters)", min: 1, max: 2, run: ([t, n]) => letters(text(t)).slice(0, some(n)).join("") },
  RIGHT: { usage: "RIGHT(text, letters)", min: 1, max: 2, run: ([t, n]) => { const [all, k] = [letters(text(t)), some(n)]; return all.slice(Math.max(0, all.length - k)).join(""); } },
  MID: { usage: "MID(text, from, letters)", min: 3, max: 3, run: ([t, from, n]) => { const at = whole(from); return at < 1 ? new Fault("#VALUE!") : letters(text(t)).slice(at - 1, at - 1 + some(n)).join(""); } },
  REPT: { usage: "REPT(text, times)", min: 2, max: 2, run: ([t, n]) => { const [s, k] = [text(t), some(n)]; return s.length * k > LONGEST ? new Fault("#VALUE!") : s.repeat(k); } },
  FIND: { usage: "FIND(what, text, from)", min: 2, max: 3, run: ([what, t, from]) => placeIn(text(t), whole(from, 1), (rest) => rest.indexOf(text(what))) },
  SEARCH: { usage: "SEARCH(what, text, from)", min: 2, max: 3, run: ([what, t, from]) => placeIn(text(t), whole(from, 1), (rest) => rest.search(pattern(text(what), false))) },
  SUBSTITUTE: {
    usage: "SUBSTITUTE(text, old, new, which)", min: 3, max: 4,
    run: ([t, old, to, which]) => {
      const [s, from, into] = [text(t), text(old), text(to)];
      if (from === "") return s;
      if (!which) return short(s.replaceAll(from, () => into));
      let n = 0;
      const k = whole(which);
      return short(s.replaceAll(from, () => (++n === k ? into : from)));
    },
  },
  EXACT: { usage: "EXACT(text, text)", min: 2, max: 2, run: ([a, b]) => text(a) === text(b) },

  TODAY: { usage: "TODAY()", min: 0, max: 0, timed: true, run: (_, s) => Math.floor(s.now) },
  NOW: { usage: "NOW()", min: 0, max: 0, timed: true, run: (_, s) => s.now },
  DATE: { usage: "DATE(year, month, day)", min: 3, max: 3, run: ([y, m, d]) => finite(dayOf(whole(y), whole(m), whole(d))) },
  YEAR: ofDate("YEAR(date)", (d) => d.year),
  MONTH: ofDate("MONTH(date)", (d) => d.month),
  DAY: ofDate("DAY(date)", (d) => d.day),
  WEEKDAY: { usage: "WEEKDAY(date, kind)", min: 1, max: 2, run: ([a, k]) => { const { weekday } = dateOf(num(a)); const kind = whole(k, 1); return kind === 1 ? weekday + 1 : kind === 2 ? ((weekday + 6) % 7) + 1 : kind === 3 ? (weekday + 6) % 7 : new Fault("#NUM!"); } },
  DAYS: { usage: "DAYS(end, start)", min: 2, max: 2, run: ([a, b]) => Math.floor(num(a)) - Math.floor(num(b)) },
  EDATE: { usage: "EDATE(date, months)", min: 2, max: 2, run: ([a, n]) => finite(months(num(a), whole(n), false)) },
  EOMONTH: { usage: "EOMONTH(date, months)", min: 2, max: 2, run: ([a, n]) => finite(months(num(a), whole(n), true)) },

  VLOOKUP: { usage: "VLOOKUP(what, cells, column, near)", min: 3, max: 4, run: lookup(true) },
  HLOOKUP: { usage: "HLOOKUP(what, cells, row, near)", min: 3, max: 4, run: lookup(false) },
  XLOOKUP: {
    usage: "XLOOKUP(what, look in, give, otherwise)", min: 3, max: 4,
    run: ([want, look, give, otherwise]) => {
      const [a, b] = [block(look!), block(give!)];
      const down = a.cols === 1;
      const n = down ? a.rows : a.cols;
      if ((!down && a.rows !== 1) || a.rows !== b.rows || a.cols !== b.cols) return new Fault("#VALUE!");
      const i = found(value(want), n, (k) => (down ? a.at(k, 0) : a.at(0, k)), 0);
      return i >= 0 ? (down ? b.at(i, 0) : b.at(0, i)) : otherwise ? otherwise() : new Fault("#N/A");
    },
  },
  MATCH: {
    usage: "MATCH(what, cells, near)", min: 2, max: 3,
    run: ([want, cells, near]) => {
      const b = block(cells!);
      if (b.rows !== 1 && b.cols !== 1) return new Fault("#N/A");
      return orNone(found(value(want), b.rows * b.cols, (k) => (b.cols === 1 ? b.at(k, 0) : b.at(0, k)), Math.sign(num(near, 1)) as -1 | 0 | 1)) + 1;
    },
  },
  INDEX: {
    usage: "INDEX(cells, row, column)", min: 2, max: 3,
    run: ([cells, row, col]) => {
      const b = block(cells!);
      // A single row is counted along.
      const [r, c] = b.rows === 1 && !col ? [1, whole(row)] : [whole(row, 1), whole(col, 1)];
      return r < 1 || c < 1 || r > b.rows || c > b.cols ? new Fault("#REF!") : b.at(r - 1, c - 1);
    },
  },

  PMT: { usage: "PMT(rate, payments, amount)", min: 3, max: 3, run: ([r, n, p]) => { const [rate, times, amount] = [num(r), num(n), num(p)]; return finite(rate === 0 ? -amount / times : (-amount * rate) / (1 - (1 + rate) ** -times)); } },
  FV: { usage: "FV(rate, payments, payment, amount)", min: 3, max: 4, run: ([r, n, p, a]) => { const [rate, times, pay] = [num(r), num(n), num(p)]; const grown = (1 + rate) ** times; return finite(-(num(a) * grown + (rate === 0 ? pay * times : (pay * (grown - 1)) / rate))); } },
};
function count(args: readonly Lazy[]): number {
  return where(pairs(args), undefined, false).count;
}
function some(n: Lazy | undefined): number {
  const k = whole(n, 1);
  return k < 0 ? stop("#VALUE!") : k;
}
function tests(args: readonly Lazy[]): boolean[] {
  const out: boolean[] = [];
  for (const a of args) {
    const v = a();
    if (!isBlock(v)) out.push(ok(truth(v)));
    else for (const c of v.filled()) if (typeof ok(c) !== "string") out.push(ok(truth(c)));
  }
  return out.length ? out : stop("#VALUE!");
}
LIST["CONCATENATE"] = { ...LIST["CONCAT"]!, usage: "CONCATENATE(text, …)" };

/** Every function by its name. One that gives up comes to the fault it gave up with. */
export const FUNCTIONS: ReadonlyMap<string, Fn> = new Map(
  Object.entries(LIST).map(([name, f]) => [
    name,
    {
      ...f,
      run: (args, s) => {
        try {
          return f.run(args, s);
        } catch (e) {
          if (e instanceof Stop) return e.fault;
          throw e;
        }
      },
    } satisfies Fn,
  ]),
);
