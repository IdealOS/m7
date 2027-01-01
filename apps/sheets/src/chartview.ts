// A chart as it's seen over the cells, and the bar for changing the one that's selected.

import { button, group, hstack, label, layers, memo, path, rect, select, signal, textField, type TrackEvent, type UiNode, untrack } from "moxonkit";
import { type Ink, type Kind, KINDS, type Laid, type Mark, SMALL, type Spot, wide } from "./chart.ts";
import type { Grid } from "./grid.ts";

const inkOf = (ink: Ink | undefined): string => (ink === undefined ? "none" : typeof ink === "number" ? `var(--series-${ink + 1})` : ink === "surface" || ink === "text" || ink === "muted" ? `var(--${ink})` : `var(--chart-${ink})`);
const GRIP = 16;

export interface Box {
  readonly x: number;
  readonly y: number;
  readonly w: number;
  readonly h: number;
}
export interface ChartOptions {
  box: () => Box;
  laid: () => Laid;
  selected: () => boolean;
  /** The part of it that's pointed at, by its place in `laid().spots`. */
  over: () => number | null;
}
export interface HoldOptions {
  /** Where the chart is, but for a drag of it that's going on. */
  box: () => Box;
  laid: () => Laid;
  selected: () => boolean;
  onOver: (spot: number, is: boolean) => void;
  /** It's dragged, or its corner is. */
  onDrag: (e: TrackEvent, corner: boolean) => void;
}

/** Paper with an edge, which covers the letters under it. */
const backing = (size: { w: () => number; h: () => number }, edge: () => number, color: () => string): UiNode =>
  path({ x: 0, y: 0, ...size, d: () => `M${edge() / 2} ${edge() / 2}H${size.w() - edge() / 2}V${size.h() - edge() / 2}H${edge() / 2}Z`, fill: "var(--surface)", stroke: color, stroke_width: edge });

export function chartNode(o: ChartOptions): UiNode {
  const size = { w: () => o.box().w, h: () => o.box().h };
  const spot = memo(() => (o.over() === null ? null : (o.laid().spots[o.over()!] ?? null)));
  const mark = (m: () => Mark): UiNode => {
    const first = untrack(m);
    if (first.kind === "shape") {
      const s = m as () => Extract<Mark, { kind: "shape" }>;
      return path({ x: 0, y: 0, ...size, d: () => s().d, fill: () => inkOf(s().fill), stroke: () => inkOf(s().stroke), stroke_width: () => s().width ?? 1, stroke_cap: "round", stroke_join: "round" });
    }
    const t = m as () => Extract<Mark, { kind: "words" }>;
    return label({ x: () => t().x, y: () => t().y, w: () => t().w, h: () => Math.ceil(t().size * 1.5), text: () => t().text, size: () => t().size, align: () => t().align, color: () => `$${String(t().ink)}`, weight: () => (t().bold ? "bold" : "normal"), truncate: true });
  };
  return group(
    { x: () => o.box().x, y: () => o.box().y, ...size, clip: true },
    // Letters are drawn over all the rects of their layer. A path starts a new one, and so covers the cells'.
    backing(size, () => (o.selected() ? 2 : 1), () => (o.selected() ? "var(--accent)" : "var(--border)")),
    layers(() => [...o.laid().marks.filter((m) => m.kind === "shape"), ...o.laid().marks.filter((m) => m.kind === "words")].map((m, i) => ({ m, key: `${m.kind}${i}` })), (x) => x.key, (x) => mark(() => x().m), { x: 0, y: 0, ...size }),
    readout(spot, size),
    path({ hidden: () => !o.selected(), x: () => o.box().w - GRIP, y: () => o.box().h - GRIP, w: GRIP, h: GRIP, d: "M12 3L3 12M12 8L8 12", stroke: "var(--accent)", stroke_width: 2, stroke_cap: "round" }),
  );
}

/** What's pressed and pointed at of a chart, over where it's drawn. It stays where it was while the
 * chart's dragged: a press is heard from the node's own corner, and only while the node's there. */
export function chartHold(o: HoldOptions): UiNode {
  const size = { w: () => o.box().w, h: () => o.box().h };
  const drags = (corner: boolean) => (e: TrackEvent) => o.onDrag(e, corner);
  const part = (s: () => Spot, i: number) =>
    rect({ x: () => s().x, y: () => s().y, w: () => s().w, h: () => s().h, color: "transparent", onHover: (is) => o.onOver(i, is), onTrack: drags(false) });
  return group(
    { x: () => o.box().x, y: () => o.box().y, ...size, clip: true },
    rect({ x: 0, y: 0, ...size, color: "transparent", onTrack: drags(false) }),
    layers(() => o.laid().spots.map((s, i) => ({ s, i })), (x) => String(x.i), (x) => part(() => x().s, untrack(x).i), { x: 0, y: 0, ...size }),
    rect({ hidden: () => !o.selected(), x: () => o.box().w - GRIP, y: () => o.box().h - GRIP, w: GRIP, h: GRIP, color: "transparent", onTrack: drags(true) }),
  );
}

/** What's at the part that's pointed at: each series' value, and a line down it if it needs one. */
function readout(spot: () => Spot | null, size: { w: () => number; h: () => number }): UiNode {
  const LINE = 18;
  const many = () => spot()?.lines.length ?? 0;
  const values = memo(() => Math.max(0, ...(spot()?.lines ?? []).map((l) => wide(l.value, 12, true))) + 6);
  const w = memo(() => Math.min(size.w() - 8, Math.max(wide(spot()?.title ?? "", SMALL), ...(spot()?.lines ?? []).map((l) => 18 + values() + 6 + wide(l.name, SMALL))) + 22));
  const h = () => 28 + many() * LINE;
  // To the right of it, or to the left if there's no room there.
  const x = () => {
    const at = spot()?.at ?? 0;
    return at + 10 + w() <= size.w() - 4 ? at + 10 : Math.max(4, at - 10 - w());
  };
  const y = () => Math.max(4, Math.min(spot()?.y ?? 0, size.h() - h() - 4));
  return group(
    { x: 0, y: 0, w: size.w, h: size.h, hidden: () => spot() === null },
    path({ x: 0, y: 0, w: size.w, h: size.h, d: () => (spot()?.rule ? `M${Math.round(spot()!.at)} ${spot()!.y}v${spot()!.h}h1v${-spot()!.h}Z` : ""), fill: "var(--muted)" }),
    group(
      { x, y, w, h },
      backing({ w, h }, () => 1, () => "var(--border)"),
      label({ x: 10, y: 6, w: () => w() - 16, h: 17, text: () => spot()?.title ?? "", size: SMALL, color: "$muted", truncate: true }),
      layers(
        () => (spot()?.lines ?? []).map((l, i) => ({ ...l, i })),
        (l) => String(l.i),
        (l) => {
          const top = untrack(l).i * LINE + 24;
          return group(
            { x: 10, y: top, w: () => w() - 16, h: LINE },
            path({ x: 0, y: 0, w: 12, h: LINE, d: "M1 8H11", stroke: () => inkOf(l().ink), stroke_width: 2, stroke_cap: "round" }),
            label({ x: 18, y: 0, w: values, h: LINE, text: () => l().value, size: 12, weight: "bold", truncate: true }),
            label({ x: () => 18 + values() + 6, y: 1, w: () => Math.max(1, w() - 16 - 24 - values()), h: LINE - 1, text: () => l().name, size: SMALL, color: "$muted", truncate: true }),
          );
        },
        { x: 0, y: 0, w, h },
      ),
    ),
  );
}

const NAMES: Readonly<Record<Kind, string>> = { column: "Columns", line: "Lines", pie: "Pie" };
/** What the chart that's selected is, in place of the bar over the grid and as tall. */
export function chartBar(g: Grid): UiNode {
  const c = g.chart;
  /** What's typed for the cells, and those it's been typed over: it goes as they change. */
  const [typed, setTyped] = signal<{ over: string; text: string } | null>(null);
  return hstack(
    { gap: 8, padding: [5, 10], align: "center", class: "bar line-under", hidden: () => c() === null },
    label({ text: "Chart of", class: "hint" }),
    textField({ w: 96, value: () => (typed()?.over === g.chartCells() ? typed()!.text : g.chartCells()), onChange: (text) => setTyped({ over: untrack(g.chartCells), text }), onSubmit: g.setChartCells, onKey: (e) => e.key === "Escape" && (setTyped(null), g.focus()) }),
    button({ label: () => (g.choosing() ? "Drag Over the Cells…" : "Choose Cells"), onClick: g.chooseCells }),
    select({ w: 116, options: KINDS.map((k) => NAMES[k]), value: () => NAMES[c()?.kind ?? "column"], onChange: (to) => g.setChart({ kind: KINDS.find((k) => NAMES[k] === to)! }) }),
    textField({ w: 260, value: () => c()?.title ?? "", placeholder: () => g.chartTitle() || "Title", onChange: (title) => g.setChart({ title: title || undefined }), onSubmit: g.focus, onKey: (e) => e.key === "Escape" && g.focus() }),
    label({ text: g.chartNote, class: "hint", truncate: true, grow: 1 }),
    button({ label: "Delete Chart", onClick: () => (g.removeChart(), g.focus()) }),
  );
}
