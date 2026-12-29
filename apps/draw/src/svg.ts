// Shapes as an SVG file, to paste into other programs, and an SVG file as shapes.
// The window's own export writes SVG too, but as a blob that apps can't read back.

import type { SvgDrawing, SvgNode } from "@idealos/sdk";
import { bounds, dashes, heads, INSET, newId, outline, ROW, round, TEXT_SIZE, wrap, type Shape } from "./shapes.ts";

const escape = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** Where letters stand in a label's row, in their size. */
const ASCENT = 1.014;

/** The font of a drawing's words. */
const FONT = "Inter Variable";

/** A colour an SVG attribute takes. A CSS gradient isn't one: its first colour stands in. */
function paint(color: string | undefined): string {
  if (!color) return "none";
  return color.includes("(") && /gradient/.test(color) ? (/#[0-9a-f]{6,8}\b/i.exec(color)?.[0] ?? "none") : color;
}

function attributes(all: Record<string, string | number | undefined>): string {
  return Object.entries(all)
    .filter(([, v]) => v !== undefined)
    .map(([k, v]) => ` ${k}="${typeof v === "number" ? round(v) : escape(v!)}"`)
    .join("");
}

/** A shape's words, a row each, where the canvas shows them. */
function words(s: Shape): string {
  if (!s.text) return "";
  const size = s.textSize ?? TEXT_SIZE;
  const inset = s.kind === "text" ? 0 : INSET;
  const align = s.align ?? (s.kind === "text" ? "left" : "center");
  const lines = wrap(s.text, size, s.auto ? Infinity : s.w - inset * 2, s.bold);
  const top = s.kind === "text" ? 0 : (s.h - lines.length * size * ROW) / 2;
  const x = align === "left" ? inset : align === "center" ? s.w / 2 : s.w - inset;
  const spans = lines.map((l, i) => `<tspan${attributes({ x, y: top + i * size * ROW + size * ASCENT })}>${escape(l.trimEnd())}</tspan>`);
  const anchor = { left: undefined, center: "middle", right: "end" }[align];
  return `<text${attributes({ "font-family": `${FONT}, Inter, sans-serif`, "font-size": size, "font-weight": s.bold ? "bold" : undefined, "text-anchor": anchor, fill: s.textColor ?? "#1e1e1e" })}>${spans.join("")}</text>`;
}

function element(s: Shape, miss: (what: string) => void): string {
  const [w, h] = [s.w, s.h];
  let inner = "";
  if (s.kind === "group") {
    const parts = (s.parts ?? []).map((p) => element(p, miss)).join("");
    inner = `<g${attributes({ transform: `scale(${round(w / (s.w0 ?? w))} ${round(h / (s.h0 ?? h))})` })}>${parts}</g>`;
  } else if (s.kind === "image") miss("a picture");
  else if (s.kind === "art") miss("a clipped or slanted part");
  else if (s.kind !== "text") {
    const width = s.strokeWidth ?? 1;
    const line = { stroke: paint(s.stroke), "stroke-width": width, "stroke-linecap": s.dash === "dotted" ? "round" : s.cap, "stroke-linejoin": s.join };
    const dash = dashes(s.dash, width).map(round).join(" ") || undefined;
    if (/gradient/.test(`${s.fill}${s.stroke}`)) miss("a gradient, as one colour");
    inner = `<path${attributes({ d: outline(s), fill: paint(s.fill), "fill-rule": s.rule, ...line, "stroke-dasharray": dash })}/>`;
    const ends = heads(s);
    if (ends) inner += `<path${attributes({ d: ends, fill: "none", ...line, "stroke-linecap": "round", "stroke-linejoin": "round" })}/>`;
  }
  inner += words(s);
  if (!inner) return "";
  const turn = s.rotate ? ` rotate(${round(s.rotate)} ${round(w / 2)} ${round(h / 2)})` : "";
  return `<g${attributes({ transform: `translate(${round(s.x)} ${round(s.y)})${turn}`, opacity: (s.opacity ?? 1) < 1 ? s.opacity : undefined })}>${inner}</g>`;
}

/** `shapes` as an SVG file's text, and what couldn't go in it. */
export function toSvg(shapes: readonly Shape[]): { text: string; missed: string[] } {
  const box = bounds(shapes) ?? { x: 0, y: 0, w: 1, h: 1 };
  // Lines are half outside their shapes.
  const edge = Math.ceil(Math.max(0, ...shapes.map((s) => (s.strokeWidth ?? 0) * 3)));
  const [w, h] = [box.w + edge * 2, box.h + edge * 2].map(round);
  const missed = new Set<string>();
  const body = shapes.map((s) => element(s, (what) => missed.add(what))).join("\n");
  const view = `${round(box.x - edge)} ${round(box.y - edge)} ${w} ${h}`;
  return { text: `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}" viewBox="${view}">\n${body}\n</svg>\n`, missed: [...missed] };
}

/** Whether pasted text is an SVG file. */
export function isSvg(text: string): boolean {
  return /^\s*(?:<\?xml[^>]*>\s*|<!DOCTYPE[^>]*>\s*|<!--[\s\S]*?-->\s*)*<svg[\s>]/i.test(text);
}

/** What `importSvg` read, as shapes in the file's own coordinates: its paths, plain
 * words and pictures as shapes to edit, anything cleverer as it came. */
export function fromSvg(drawing: Pick<SvgDrawing, "width" | "height" | "nodes">, box: (d: string) => { w: number; h: number } | null): Shape[] {
  const whole = { x: 0, y: 0, w: Math.max(1, drawing.width), h: Math.max(1, drawing.height) };
  const one = (n: SvgNode): Shape[] => {
    if (n.kind === "path") {
      const p = n.props;
      const size = box(p.d ?? "");
      // Dashes in lengths of its own, or a line's own end, have no place in a shape.
      if (size && !p.stroke_dash && !p.stroke_miter && !p.view_box) {
        return [{
          id: newId(), kind: "path", x: p.x ?? 0, y: p.y ?? 0, w: Math.max(1, size.w), h: Math.max(1, size.h),
          d: p.d ?? "", fill: p.fill ?? "none", stroke: p.stroke ?? "none", strokeWidth: p.stroke_width ?? 1,
          ...(p.fill_rule === "evenodd" ? { rule: "evenodd" } : {}),
          cap: p.stroke_cap ?? "butt", join: p.stroke_join ?? "miter",
        }];
      }
    }
    const run = n.kind === "label" && n.props.runs?.length === 1 ? n.props.runs[0] : undefined;
    if (n.kind === "label" && run && !n.props.stroke && !run.italic && (!run.font || run.font === FONT)) {
      const { x = 0, y = 0, w, align } = n.props;
      const s: Shape = {
        id: newId(), kind: "text", x, y, w: w === undefined ? 1 : Number(w), h: 1, text: run.text, textSize: run.size ?? 16, textColor: run.color ?? "#000000",
        align: align ?? "left", auto: true, ...(Number(run.weight ?? 400) >= 600 ? { bold: true } : {}),
      };
      return [s];
    }
    if (n.kind === "image" && n.props.blob) {
      const { x = 0, y = 0, w = 1, h = 1, blob } = n.props;
      return [{ id: newId(), kind: "image", x, y, w: Number(w), h: Number(h), blob: { $blob: blob } }];
    }
    // It's drawn from the file's corner.
    return [{ id: newId(), kind: "art", ...whole, w0: whole.w, h0: whole.h, node: keeping(n) }];
  };
  return drawing.nodes.flatMap(one);
}

/** `n` with its pictures' blobs named so that db keeps them. */
function keeping(n: SvgNode): SvgNode {
  if (n.kind === "group") return { ...n, children: n.children.map(keeping) };
  return n.kind === "image" && n.props.blob ? ({ ...n, keep: { $blob: n.props.blob } } as SvgNode) : n;
}

