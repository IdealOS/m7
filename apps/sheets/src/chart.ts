// A chart laid out: what's to be drawn, in pixels from its top left, as shapes and words.
// It knows nothing of spreadsheets, windows or paper, so each can draw the same one.

import { widthOf } from "./wrap.ts";

export const KINDS = ["column", "line", "pie"] as const;
export type Kind = (typeof KINDS)[number];

export interface Series {
  readonly name: string;
  /** One for each label. Null is a gap. */
  readonly values: readonly (number | null)[];
  /** A value in words, as its cell has it. */
  readonly say: (n: number) => string;
}
export interface ChartData {
  readonly labels: readonly string[];
  readonly series: readonly Series[];
  /** Series that aren't in it, as one axis can't be for them too. */
  readonly out?: readonly string[];
  /** The axis' numbers in words, `step` apart. */
  readonly tick: (n: number, step: number) => string;
}

/** What something's drawn in: a series' colour, by its place, or one of the chart's own. */
export type Ink = number | "text" | "muted" | "grid" | "axis" | "surface";
export type Mark =
  | { readonly kind: "shape"; readonly d: string; readonly fill?: Ink; readonly stroke?: Ink; readonly width?: number }
  | { readonly kind: "words"; readonly x: number; readonly y: number; readonly w: number; readonly text: string; readonly size: number; readonly align: "left" | "center" | "right"; readonly ink: Ink; readonly bold?: boolean };
/** Part of the chart that says what's there when it's pointed at. */
export interface Spot {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
  /** The middle of what it's about, across. */
  readonly at: number;
  /** Whether a line down it shows where that is. Columns show it themselves. */
  readonly rule: boolean;
  readonly title: string;
  readonly lines: readonly { readonly ink: number; readonly name: string; readonly value: string }[];
}
export interface Laid {
  readonly marks: readonly Mark[];
  readonly spots: readonly Spot[];
}

/** The most series that can be told apart by colour. */
export const MOST_SERIES = 8;
export const SMALL = 11;
const TITLE = 14;
const PAD = 12;
/** How tall a line of small words is, and the room one has. */
const LINE = 16;
const GAP = 2;
const THICK = 24;
/** The narrowest part of a chart that can be pointed at. */
const NARROW = 8;

/** About how wide `text` is at `size`. */
export const wide = (text: string, size: number, bold = false): number => ([...text].reduce((sum, ch) => sum + widthOf(ch), 0) / 10) * (size / 13) * (bold ? 1.08 : 1);
/** `text`, cut short if it's wider than `room`. */
function fitted(text: string, room: number, size: number, bold = false): string {
  if (wide(text, size, bold) <= room) return text;
  const all = [...text];
  while (all.length > 1 && wide(`${all.join("")}…`, size, bold) > room) all.pop();
  return `${all.join("").trimEnd()}…`;
}
const n = (v: number) => String(Math.round(v * 100) / 100);

/** Round numbers an even `step` apart, from at or under `low` to at or over `high`, with 0 among them. */
export function ticksFor(low: number, high: number, most: number): { readonly from: number; readonly to: number; readonly step: number; readonly all: readonly number[] } {
  let [a, b] = [Math.min(0, low), Math.max(0, high)];
  if (b - a < 1e-290) b = 1;
  const rough = (b - a) / Math.max(1, most);
  const ten = 10 ** Math.floor(Math.log10(rough));
  const step = ([1, 2, 5, 10].find((k) => k * ten >= rough * 0.9999) ?? 10) * ten;
  const [first, last] = [Math.floor(a / step + 1e-9), Math.ceil(b / step - 1e-9)];
  // Multiplied, not added up, so they stay round.
  const at = (i: number) => Number((i * step).toPrecision(12));
  const all = Array.from({ length: last - first + 1 }, (_, i) => at(first + i) + 0);
  return { from: at(first), to: at(last), step: Number(step.toPrecision(12)), all };
}

/** A column from the baseline `base` to `top`, which may be under it, with that end rounded. */
function column(x: number, w: number, base: number, top: number): string {
  const r = Math.min(4, w / 2, Math.abs(base - top));
  const in_ = top < base ? r : -r;
  const turn = top < base ? 1 : 0;
  return `M${n(x)} ${n(base)}V${n(top + in_)}A${n(r)} ${n(r)} 0 0 ${turn} ${n(x + r)} ${n(top)}H${n(x + w - r)}A${n(r)} ${n(r)} 0 0 ${turn} ${n(x + w)} ${n(top + in_)}V${n(base)}Z`;
}
const dot = (x: number, y: number, r: number) => `M${n(x - r)} ${n(y)}A${r} ${r} 0 1 1 ${n(x + r)} ${n(y)}A${r} ${r} 0 1 1 ${n(x - r)} ${n(y)}Z`;
const swatch = (x: number, y: number) => `M${n(x)} ${n(y)}h10v10h-10Z`;

/** The title, if there's one, and where what's under it starts. */
function headed(title: string, w: number, marks: Mark[]): number {
  if (!title) return PAD;
  marks.push({ kind: "words", x: PAD, y: PAD - 2, w: w - 2 * PAD, text: fitted(title, w - 2 * PAD, TITLE, true), size: TITLE, align: "left", ink: "text", bold: true });
  return PAD + 26;
}

/** Say why there's no chart. */
export function nothing(w: number, h: number, why: string): Laid {
  const room = w - 2 * PAD;
  return { marks: [{ kind: "words", x: PAD, y: h / 2 - LINE / 2, w: room, text: fitted(why, room, 13), size: 13, align: "center", ink: "muted" }], spots: [] };
}

/** `data` as a chart `w` by `h`. */
export function laidOut(kind: Kind, data: ChartData, title: string, w: number, h: number): Laid {
  return kind === "pie" ? pie(data, title, w, h) : axes(kind, data, title, w, h);
}

function axes(kind: "column" | "line", data: ChartData, title: string, w: number, h: number): Laid {
  const marks: Mark[] = [];
  const { labels } = data;
  // The largest numbers there are leave no room to work out an axis for them.
  const series = data.series.map((s) => ({ ...s, values: s.values.map((v) => v && Math.max(-1e300, Math.min(1e300, v))) }));
  let top = headed(title, w, marks);
  if (series.length > 1) {
    // What each colour is, in as many lines as it takes, up to a third of the chart.
    let x = PAD;
    for (const [i, s] of series.entries()) {
      const name = fitted(s.name, Math.min(160, w - 2 * PAD - 16), SMALL);
      const room = Math.ceil(wide(name, SMALL)) + 4;
      if (x > PAD && x + 16 + room > w - PAD) {
        if (top + 2 * LINE > h / 3 + PAD) break;
        [x, top] = [PAD, top + LINE];
      }
      marks.push({ kind: "shape", d: kind === "line" ? `M${n(x)} ${n(top + 7)}h10v2h-10Z` : swatch(x, top + 3), fill: i });
      marks.push({ kind: "words", x: x + 14, y: top, w: room, text: name, size: SMALL, align: "left", ink: "muted" });
      x += 14 + room + 12;
    }
    top += LINE + 8;
  } else top += 4;
  const foot = h - PAD - LINE - 4;
  const tall = Math.max(1, foot - top);

  const numbers = series.flatMap((s) => s.values.filter((v) => v !== null));
  const { from, to, step, all } = ticksFor(numbers.reduce((a, b) => Math.min(a, b), 0), numbers.reduce((a, b) => Math.max(a, b), 0), Math.max(1, Math.floor(tall / 32)));
  const said = all.map((t) => data.tick(t, step));
  const side = Math.min(w / 3, Math.ceil(Math.max(...said.map((t) => wide(t, SMALL)))) + 4);
  const [left, right] = [PAD + side + 6, w - PAD];
  const y = (v: number) => foot - ((v - from) / (to - from)) * tall;
  all.forEach((t, i) => {
    marks.push({ kind: "shape", d: `M${n(left)} ${n(Math.round(y(t)))}H${n(right)}v1H${n(left)}Z`, fill: t === 0 ? "axis" : "grid" });
    marks.push({ kind: "words", x: PAD, y: Math.round(y(t)) - LINE / 2, w: side, text: fitted(said[i]!, side, SMALL), size: SMALL, align: "right", ink: "muted" });
  });

  const band = Math.max(0, right - left) / Math.max(1, labels.length);
  const middle = (i: number) => left + band * (i + 0.5);
  // As many names as have room, evenly apart.
  const widest = Math.min(120, labels.reduce((most, t) => Math.max(most, wide(t, SMALL)), 0) + 8);
  const every = Math.max(1, Math.ceil(Math.min(widest, Math.max(56, band)) / Math.max(band, 0.01)));
  for (let i = 0; i < labels.length; i += every) {
    const room = Math.min(band * every, 2 * (middle(i) - 2), 2 * (w - 2 - middle(i)));
    if (labels[i] && room > 12) marks.push({ kind: "words", x: middle(i) - room / 2, y: foot + 5, w: room, text: fitted(labels[i]!, room - 4, SMALL), size: SMALL, align: "center", ink: "muted" });
  }

  if (kind === "column") {
    const gap = band / series.length > 6 ? GAP : 0;
    const thick = Math.max(0.5, Math.min(THICK, (band * 0.76 - gap * (series.length - 1)) / series.length));
    const group = thick * series.length + gap * (series.length - 1);
    series.forEach((s, k) => {
      const d = s.values.map((v, i) => (v === null || v === 0 ? "" : column(middle(i) - group / 2 + k * (thick + gap), thick, y(0), y(v)))).join("");
      if (d) marks.push({ kind: "shape", d, fill: k });
    });
  } else {
    const dots = band >= 20;
    series.forEach((s, k) => {
      const at = s.values.map((v, i) => (v === null ? null : ([middle(i), y(v)] as const)));
      const d = at.map((p, i) => (p ? `${at[i - 1] ? "L" : "M"}${n(p[0])} ${n(p[1])}` : "")).join("");
      if (d.includes("L")) marks.push({ kind: "shape", d, stroke: k, width: 2 });
      // With too many to mark, one that no line goes to is still marked.
      const shown = at.filter((p, i) => p && (dots || (!at[i - 1] && !at[i + 1]))).map((p) => p!);
      if (shown.length) marks.push({ kind: "shape", d: shown.map((p) => dot(p[0], p[1], 6)).join(""), fill: "surface" }, { kind: "shape", d: shown.map((p) => dot(p[0], p[1], 4)).join(""), fill: k });
    });
  }

  const many = Math.max(1, Math.ceil(NARROW / Math.max(band, 0.01)));
  const spots: Spot[] = [];
  for (let i = 0; i < labels.length; i += many) {
    const count = Math.min(many, labels.length - i);
    const it = i + Math.floor((count - 1) / 2);
    const lines = series.flatMap((s, ink) => (s.values[it] == null ? [] : [{ ink, name: s.name, value: s.say(s.values[it]!) }]));
    if (lines.length) spots.push({ x: left + band * i, y: top, w: band * count, h: tall, at: middle(it), rule: kind === "line", title: labels[it]!, lines });
  }
  return { marks, spots };
}

/** The slices of a pie of the first series: those there's a colour for, and the rest as one. */
export function slicesOf(data: ChartData): { readonly name: string; readonly value: number; readonly ink: Ink }[] {
  const all = (data.series[0]?.values ?? []).flatMap((value, i) => (value !== null && value > 0 ? [{ name: data.labels[i]!, value, i }] : []));
  if (all.length <= MOST_SERIES) return all.map(({ name, value }, ink) => ({ name, value, ink }));
  const large = new Set([...all].sort((a, b) => b.value - a.value || a.i - b.i).slice(0, MOST_SERIES - 1).map((s) => s.i));
  const rest = all.filter((s) => !large.has(s.i));
  return [...all.filter((s) => large.has(s.i)).map(({ name, value }, ink) => ({ name, value, ink })), { name: `Other (${rest.length})`, value: rest.reduce((sum, s) => sum + s.value, 0), ink: "axis" }];
}

function pie(data: ChartData, title: string, w: number, h: number): Laid {
  const marks: Mark[] = [];
  const top = headed(title, w, marks);
  const slices = slicesOf(data);
  // Shares first, so that numbers near the largest there are don't add up to more.
  const most = Math.max(...slices.map((s) => s.value));
  const sum = slices.reduce((all, s) => all + s.value / most, 0);
  if (!slices.length) return nothing(w, h, "A pie needs numbers over 0.");
  const tall = h - top - PAD;
  // What each slice is goes beside it, if there's room for that and a pie.
  const beside = w >= 220;
  const r = Math.max(8, Math.min(tall, beside ? w * 0.5 - PAD : w - 2 * PAD) / 2);
  const [cx, cy] = [beside ? PAD + r : w / 2, top + tall / 2];
  let turn = 0;
  const on = (t: number) => `${n(cx + r * Math.sin(t * 2 * Math.PI))} ${n(cy - r * Math.cos(t * 2 * Math.PI))}`;
  for (const s of slices) {
    const share = s.value / most / sum;
    marks.push({ kind: "shape", d: share > 0.99999 ? dot(cx, cy, r) : `M${n(cx)} ${n(cy)}L${on(turn)}A${n(r)} ${n(r)} 0 ${share > 0.5 ? 1 : 0} 1 ${on(turn + share)}Z`, fill: s.ink, ...(slices.length > 1 ? { stroke: "surface" as const, width: GAP } : {}) });
    turn += share;
  }
  if (beside) {
    const x = cx + r + 20;
    const room = w - PAD - x;
    const line = Math.min(22, tall / slices.length);
    const from = cy - (line * slices.length) / 2;
    const shares = slices.map((s) => percent(s.value / most / sum));
    const side = Math.ceil(Math.max(...shares.map((t) => wide(t, SMALL + 1, true)))) + 4;
    slices.forEach((s, i) => {
      if (line < 13) return;
      const y = from + line * i + line / 2;
      marks.push({ kind: "shape", d: swatch(x, y - 5), fill: s.ink });
      marks.push({ kind: "words", x: x + 16, y: y - LINE / 2, w: side, text: shares[i]!, size: SMALL + 1, align: "right", ink: "text", bold: true });
      const names = room - 24 - side;
      if (names > 16) marks.push({ kind: "words", x: x + 24 + side, y: y - LINE / 2, w: names, text: fitted(s.name, names, SMALL + 1), size: SMALL + 1, align: "left", ink: "muted" });
    });
  }
  return { marks, spots: [] };
}
const percent = (share: number): string => (share > 0 && share < 0.01 ? "<1%" : `${Math.round(share * 100)}%`);
