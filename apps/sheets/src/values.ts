// What's in a cell once it's worked out, and how one kind is read as another.

/** Something that couldn't be worked out, as Excel names it. */
export type FaultCode = "#DIV/0!" | "#N/A" | "#NAME?" | "#NUM!" | "#REF!" | "#VALUE!" | "#CIRCULAR!" | "#ERROR!";
export class Fault {
  readonly code: FaultCode;
  /** More about it, in words. */
  readonly why: string | undefined;
  constructor(code: FaultCode, why?: string) {
    this.code = code;
    this.why = why;
  }
}
const WHY: Record<FaultCode, string> = {
  "#DIV/0!": "This divides by zero, or by an empty cell.",
  "#N/A": "What this looks for isn't there.",
  "#NAME?": "This uses a name there's no function for.",
  "#NUM!": "This number is too big, or can't be worked out.",
  "#REF!": "This uses a cell that isn't there any more.",
  "#VALUE!": "This needs a number and has something else.",
  "#CIRCULAR!": "This depends on itself.",
  "#ERROR!": "This formula can't be read.",
};
export const reason = (f: Fault): string => f.why ?? WHY[f.code];

export type Scalar = number | string | boolean | null | Fault;
export const isFault = (v: unknown): v is Fault => v instanceof Fault;

/** `v` as a number: nothing is 0, and text that says one is that. */
export function number(v: Scalar): number | Fault {
  if (typeof v === "number") return v;
  if (v === null) return 0;
  if (typeof v === "boolean") return v ? 1 : 0;
  if (isFault(v)) return v;
  const typed = asTyped(v);
  return typeof typed.value === "number" ? typed.value : new Fault("#VALUE!");
}
export function truth(v: Scalar): boolean | Fault {
  if (typeof v === "boolean" || isFault(v)) return v;
  if (typeof v === "string") return /^true$/i.test(v) ? true : /^false$/i.test(v) ? false : new Fault("#VALUE!");
  return v !== null && v !== 0;
}
/** A number as it's shown without a format of its own. */
export function plain(n: number): string {
  const r = Number(n.toPrecision(12));
  const size = Math.abs(r);
  return (size !== 0 && (size >= 1e15 || size < 1e-6) ? r.toExponential().replace("e", "E") : String(r)).replace(/^-0$/, "0");
}
export function textOf(v: Exclude<Scalar, Fault>): string {
  return v === null ? "" : typeof v === "number" ? plain(v) : typeof v === "boolean" ? (v ? "TRUE" : "FALSE") : v;
}

const RANK = { number: 0, string: 1, boolean: 2 } as const;
/** The order of two values, as Excel has it: numbers, text whatever its case, then false
 * and true. Nothing is as the other kind's nothing. */
export function compared(a: Exclude<Scalar, Fault>, b: Exclude<Scalar, Fault>): number {
  const like = (v: typeof a, other: typeof a) => v ?? (typeof other === "string" ? "" : typeof other === "boolean" ? false : 0);
  const [x, y] = [like(a, b), like(b, a)];
  const rank = (v: typeof x) => RANK[typeof v as keyof typeof RANK];
  if (rank(x) !== rank(y)) return rank(x) - rank(y);
  const [p, q] = typeof x === "string" ? [x.toLowerCase(), (y as string).toLowerCase()] : [x, y];
  return p < q ? -1 : p > q ? 1 : 0;
}

// --- Dates ------------------------------------------------------------------------------

const DAY = 86_400_000;
/** Day 0, as Excel counts (from March 1900 on, after its leap year that wasn't). */
const ZERO = Date.UTC(1899, 11, 30);
/** The day number of a date; months and days past their end run on into the next. */
export function dayOf(year: number, month: number, day: number): number {
  return Math.round((new Date(0).setUTCFullYear(year, month - 1, day) - ZERO) / DAY);
}
export function dateOf(serial: number): { year: number; month: number; day: number; weekday: number } {
  const d = new Date(ZERO + Math.floor(serial) * DAY);
  return { year: d.getUTCFullYear(), month: d.getUTCMonth() + 1, day: d.getUTCDate(), weekday: d.getUTCDay() };
}
/** The day number of a moment, by the clock on the wall. */
export function serialOf(d: Date): number {
  return dayOf(d.getFullYear(), d.getMonth() + 1, d.getDate()) + (d.getHours() * 3600 + d.getMinutes() * 60 + d.getSeconds()) / 86_400;
}
const pad = (n: number) => String(n).padStart(2, "0");
export function dateText(serial: number): string {
  const { year, month, day } = dateOf(serial);
  return Number.isNaN(year) ? "#####" : `${year}-${pad(month)}-${pad(day)}`;
}

// --- What's typed -----------------------------------------------------------------------

export type Format = "number" | "money" | "percent" | "date";
/** What typed text means, and the format its writing asks for (`12%`, `$4.50`). */
export interface Typed {
  readonly value: number | string | boolean | null;
  readonly format?: Format;
  readonly symbol?: string;
  readonly places?: number;
}
export const SYMBOLS = ["$", "€", "£", "¥"] as const;
const NUMBER = /^([-+]?)([$€£¥]?)([-+]?)(\d{1,3}(?:,\d{3})+|\d+)?(?:\.(\d*))?(?:[eE]([-+]?\d{1,3}))?(%?)$/;
const DATE = /^(\d{4})-(\d{1,2})-(\d{1,2})$|^(\d{1,2})\/(\d{1,2})\/(\d{4})$/;

export function asTyped(text: string): Typed {
  const t = text.trim();
  if (t === "") return { value: text === "" ? null : text };
  if (/^(true|false)$/i.test(t)) return { value: t.toLowerCase() === "true" };
  const d = DATE.exec(t);
  if (d) {
    const [year, month, day] = d[1] ? [d[1], d[2], d[3]].map(Number) : [d[6], d[4], d[5]].map(Number);
    const serial = dayOf(year!, month!, day!);
    const back = dateOf(serial);
    // The 31st of June is only text.
    if (serial > 0 && back.month === month && back.day === day) return { value: serial, format: "date" };
    return { value: text };
  }
  const m = NUMBER.exec(t);
  if (!m || (m[4] === undefined && !m[5]) || (m[1] && m[3])) return { value: text };
  const n = Number(`${m[1] || m[3] || ""}${(m[4] ?? "0").replaceAll(",", "")}.${m[5] || "0"}e${m[6] ?? 0}`);
  if (!Number.isFinite(n)) return { value: text };
  const places = m[5]?.length ?? 0;
  if (m[7]) return m[2] ? { value: text } : { value: Number((n / 100).toPrecision(15)), format: "percent", places };
  if (m[2]) return { value: n, format: "money", symbol: m[2], places: places === 0 ? 0 : 2 };
  return m[4]?.includes(",") ? { value: n, format: "number", places } : { value: n };
}

/** `n` with `places` after the point and commas in its thousands. */
export function grouped(n: number, places: number): string {
  if (Math.abs(n) >= 1e21) return plain(n);
  // Rounded as it's written: 1.005 to two places is 1.01.
  const [whole, rest] = Math.abs(roundTo(n, places)).toFixed(places).split(".");
  const text = whole!.replace(/\B(?=(\d{3})+$)/g, ",") + (rest ? `.${rest}` : "");
  return n < 0 && /[1-9]/.test(text) ? `-${text}` : text;
}
/** `n` to `places` (which may be under 0), half away from zero. */
export function roundTo(n: number, places: number, how: (n: number) => number = Math.round): number {
  const shifted = Number(`${Math.abs(n)}e${places}`);
  // One written with an exponent of its own is shifted by sums.
  const up = Number.isNaN(shifted) ? Math.abs(n) * 10 ** places : shifted;
  const back = how(Number(up.toPrecision(15)));
  const text = Number(`${back}e${-places}`);
  return Math.sign(n) * (Number.isNaN(text) ? back / 10 ** places : text);
}
