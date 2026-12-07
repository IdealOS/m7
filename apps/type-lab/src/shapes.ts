// SVG path data for the Paths panel, worked out here so it can be tested
// without the compositor. Coordinates are rounded to hundredths: path data is
// sent as text, and finer adds bytes without changing what's drawn.

const n = (v: number) => String(Math.round(v * 100) / 100);
const pt = (x: number, y: number) => `${n(x)} ${n(y)}`;

/** A star of `points` points drawn in one stroke, each line skipping a point,
 * so it crosses itself: its middle winds twice, filled by nonzero and open by
 * even-odd. `points` should be odd. */
export function star(cx: number, cy: number, r: number, points = 5): string {
  const parts: string[] = [];
  for (let i = 0; i < points; i++) {
    const a = -Math.PI / 2 + (i * 2 * 2 * Math.PI) / points;
    parts.push(`${i === 0 ? "M" : "L"}${pt(cx + r * Math.cos(a), cy + r * Math.sin(a))}`);
  }
  return parts.join(" ") + " Z";
}

/** A circle by two arcs, clockwise unless `back`. */
function circle(cx: number, cy: number, r: number, back = false): string {
  const sweep = back ? 0 : 1;
  return `M${pt(cx + r, cy)} A${pt(r, r)} 0 1 ${sweep} ${pt(cx - r, cy)} A${pt(r, r)} 0 1 ${sweep} ${pt(cx + r, cy)} Z`;
}

/** A ring: a circle with a circular hole. The hole wound the same way as the
 * outside is open only by even-odd; wound the other way, by either rule. */
export function ring(cx: number, cy: number, outer: number, inner: number, sameWay = true): string {
  return `${circle(cx, cy, outer)} ${circle(cx, cy, inner, !sameWay)}`;
}

/** A heart of two cubic lobes, `s` across. */
export function heart(cx: number, cy: number, s: number): string {
  const k = s / 2;
  const top = cy - k * 0.45;
  return [
    `M${pt(cx, top + k * 0.25)}`,
    `C${pt(cx, top - k * 0.35)} ${pt(cx - k * 1.1, top - k * 0.35)} ${pt(cx - k, top + k * 0.3)}`,
    `C${pt(cx - k * 0.9, top + k * 0.85)} ${pt(cx - k * 0.2, top + k * 1.15)} ${pt(cx, top + k * 1.45)}`,
    `C${pt(cx + k * 0.2, top + k * 1.15)} ${pt(cx + k * 0.9, top + k * 0.85)} ${pt(cx + k, top + k * 0.3)}`,
    `C${pt(cx + k * 1.1, top - k * 0.35)} ${pt(cx, top - k * 0.35)} ${pt(cx, top + k * 0.25)}`,
    "Z",
  ].join(" ");
}

/** A gear of `teeth` teeth with a round hole wound the other way, so it's open
 * by either rule. */
export function gear(cx: number, cy: number, r: number, teeth: number, hole: number): string {
  const parts: string[] = [];
  const steps = teeth * 4;
  for (let i = 0; i < steps; i++) {
    // Up a tooth's side, across its top, down, across the gap.
    const a = (i / steps) * 2 * Math.PI;
    const rr = i % 4 === 1 || i % 4 === 2 ? r : r * 0.82;
    parts.push(`${i === 0 ? "M" : "L"}${pt(cx + rr * Math.cos(a), cy + rr * Math.sin(a))}`);
  }
  return `${parts.join(" ")} Z ${circle(cx, cy, hole, true)}`;
}

/** A rose curve, r = cos(k θ), as `steps` quadratic pieces through midpoints:
 * one path crossing itself many times, with many curves. */
export function rose(cx: number, cy: number, r: number, k: number, steps: number): string {
  // A whole k closes in one turn; one in quarters, by four.
  const turns = Number.isInteger(k) ? 1 : 4;
  const at = (i: number): [number, number] => {
    const t = (i / steps) * 2 * Math.PI * turns;
    const rr = r * Math.cos(k * t);
    return [cx + rr * Math.cos(t), cy + rr * Math.sin(t)];
  };
  const mid = (a: [number, number], b: [number, number]) => pt((a[0] + b[0]) / 2, (a[1] + b[1]) / 2);
  const parts = [`M${mid(at(0), at(1))}`];
  for (let i = 1; i <= steps; i++) {
    const p = at(i);
    parts.push(`Q${pt(p[0], p[1])} ${mid(p, at(i + 1))}`);
  }
  return parts.join(" ") + " Z";
}

/** How many curves path data `d` draws, roughly: one per command letter, past
 * the first move. (The compositor splits arcs and cubics into more.) */
export function commands(d: string): number {
  return Math.max(0, (d.match(/[a-df-z]/gi) ?? []).length - 1);
}
