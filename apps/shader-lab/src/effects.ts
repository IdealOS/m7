// Reading Shader Lab effect files: their metadata comments and what they cost.
// Ported from Shader Lab's src/effects.ts (github.com/joshmarinacci/shader-lab),
// which the compositor's shader node reads the same way (crates/compositor/src/shader.rs).
//
//   // @name Drop shadow
//   // @category Lighting
//   // @tier shape
//   // @description ...
//   // @param key f32   min max step default "Label"
//   // @param key bool  default "Label"          (0 / 1, read as f32 in WGSL)
//   // @param key color #rrggbb alpha "Label"   (vec4f, linear in WGSL)

export type ParamType = "f32" | "bool" | "color";
export type ParamValue = number | boolean | string;

export interface ParamDef {
  key: string;
  type: ParamType;
  label: string;
  min: number;
  max: number;
  step: number;
  /** A number, a bool, or a colour as `#rrggbb`. */
  def: ParamValue;
  /** A colour's alpha (1 for the rest). */
  alpha: number;
}

export interface EffectMeta {
  name: string;
  category: string;
  description: string;
  tier: string;
  params: ParamDef[];
}

/** The categories in the order Shader Lab lists them. */
export const CATEGORIES = ["Shape", "Glass", "Lighting", "Motion", "Transition", "Color", "Stylize", "Custom"];

const IDENT = /^[A-Za-z_][A-Za-z0-9_]*$/;
const HEX = /^#([0-9a-fA-F]{3}|[0-9a-fA-F]{6})$/;

/** `#rgb` as `#rrggbb`, lower case; anything else as white. */
export function normalHex(s: string): string {
  if (!HEX.test(s)) return "#ffffff";
  const h = s.slice(1).toLowerCase();
  return "#" + (h.length === 3 ? [...h].map((c) => c + c).join("") : h);
}

/** Whether `s` is a colour a param takes: `#rgb` or `#rrggbb`. */
export function isHex(s: string): boolean {
  return HEX.test(s);
}

export function parseMeta(source: string): EffectMeta {
  const meta: EffectMeta = { name: "Untitled", category: "Custom", description: "", tier: "", params: [] };
  for (const line of source.split("\n")) {
    const m = line.match(/^\s*\/\/\s*@(\w+)\s+(.*)$/);
    if (!m) continue;
    const [, tag, rest] = m;
    if (tag === "name") meta.name = rest.trim();
    else if (tag === "category") meta.category = rest.trim();
    else if (tag === "description") meta.description = rest.trim();
    else if (tag === "tier") meta.tier = rest.trim();
    else if (tag === "param") {
      const toks = [...rest.matchAll(/"([^"]*)"|(\S+)/g)].map((t) => t[1] ?? t[2]);
      const [key, type] = toks;
      if (!key || !IDENT.test(key) || meta.params.some((p) => p.key === key)) continue;
      if (type === "f32") {
        const [min, max, step, def] = toks.slice(2, 6).map(Number);
        const n = (v: number | undefined, d: number) => (v === undefined || Number.isNaN(v) ? d : v);
        meta.params.push({
          key,
          type,
          min: n(min, 0),
          max: n(max, 1),
          step: n(step, 0) || 0.01,
          def: n(def, 0),
          alpha: 1,
          label: toks[6] ?? key,
        });
      } else if (type === "bool") {
        meta.params.push({ key, type, min: 0, max: 1, step: 1, def: Number(toks[2]) > 0, alpha: 1, label: toks[3] ?? key });
      } else if (type === "color") {
        const a = Number(toks[3]);
        meta.params.push({
          key,
          type,
          min: 0,
          max: 1,
          step: 0.01,
          def: normalHex(toks[2] ?? "#ffffff"),
          alpha: Number.isNaN(a) ? 1 : a,
          label: toks[4] ?? key,
        });
      }
    }
  }
  return meta;
}

/**
 * The value the shader node gets for each param: the user's, or the default.
 * Colours go as `[r, g, b, a]` in 0 to 1 (sRGB), so their alpha comes along.
 */
export function shaderParams(
  params: ParamDef[],
  values: Readonly<Record<string, ParamValue>>,
): Record<string, number | boolean | number[]> {
  const out: Record<string, number | boolean | number[]> = {};
  for (const p of params) {
    const v = values[p.key] ?? p.def;
    if (p.type === "color") {
      const h = normalHex(String(v)).slice(1);
      const n = parseInt(h, 16);
      out[p.key] = [((n >> 16) & 255) / 255, ((n >> 8) & 255) / 255, (n & 255) / 255, p.alpha];
    } else out[p.key] = v as number | boolean;
  }
  return out;
}

/** A number as a slider's label shows it: no more decimals than its step has. */
export function formatValue(v: number, step: number): string {
  const decimals = Math.min(4, Math.max(0, Math.ceil(-Math.log10(step))));
  return v.toFixed(decimals);
}

/** Whether the effect runs on the clock (`seconds()`), so needs redrawing every frame. */
export function usesTime(source: string): boolean {
  return /\bseconds\s*\(/.test(source.replace(/\/\/.*$/gm, ""));
}

/** Whether the effect reads `progress()`: a transition, played open and closed. */
export function usesProgress(source: string): boolean {
  return /\bprogress\s*\(/.test(source.replace(/\/\/.*$/gm, ""));
}

/** A note on an effect: what it costs on a Pi 4 (`cost`), or how it behaves (`info`). */
export interface Note {
  kind: "cost" | "info";
  text: string;
}

/**
 * What the effect does that bears on what it costs on a Raspberry Pi 4, or on
 * what it needs from the compositor: plain text matching, so a hint.
 */
export function notes(source: string): Note[] {
  const code = source.replace(/\/\/.*$/gm, "");
  const out: Note[] = [];
  const cost = (text: string) => out.push({ kind: "cost", text });
  const info = (text: string) => out.push({ kind: "info", text });
  const reads = (code.match(/\bsrc\s*\(/g) ?? []).length;
  const numbers = parseMeta(source).params.filter((p) => p.type === "f32").map((p) => p.key);
  const slow = ["blurSrc", "blurBg"].filter((f) => blurRadius(code, f, numbers) === null).length;
  const disks = (code.match(/\b(blurSrc|blurBg)\s*\(/g) ?? []).length;
  if (slow > 0) cost(`Too slow for a whole window on a Pi 4: blurs with ${disks * 64} texture reads a pixel. Give each blur one number param as its radius to have it made ahead.`);
  else if (reads > 4) cost(`Heavy for every window on a Pi 4: ${reads} texture reads a pixel.`);
  if (disks > 0 && slow === 0) info("Blurs ahead of time, at reduced size, when the picture or the radius changes.");
  if (/\b(bg|bgScreen|blurBg)\s*\(/.test(code)) info("Reads what's beneath (the backdrop picture).");
  if (usesTime(source)) info("Moves with time: redrawn every frame (Pause holds it still).");
  if (/\blab\.wob/.test(code)) info("Needs window springs, which only the web lab runs: it holds still here.");
  else if (/\blab\./.test(code)) info("Follows the pointer: move it over the preview, or click.");
  return out;
}

/**
 * The number param every call of `func` (blurSrc or blurBg) in `code` passes as its
 * radius, as the compositor reads it (shader.rs, `BlurUses`): "" when it isn't
 * called, null when a call passes anything but the same `P.key`, which then takes
 * the 64-read disk.
 */
export function blurRadius(code: string, func: string, numbers: string[]): string | null {
  let found = "";
  const call = new RegExp(`(^|[^A-Za-z0-9_])${func}\\s*\\(`, "g");
  for (let m = call.exec(code); m; m = call.exec(code)) {
    let depth = 0;
    let comma = -1;
    let end = -1;
    for (let i = m.index + m[0].length; i < code.length && end < 0; i++) {
      const c = code[i];
      if (c === "(" || c === "[") depth++;
      else if ((c === ")" || c === "]") && depth === 0) end = i;
      else if (c === ")" || c === "]") depth--;
      else if (c === "," && depth === 0 && comma < 0) comma = i;
    }
    if (comma < 0 || end < 0) return null;
    const key = /^P\.([A-Za-z_][A-Za-z0-9_]*)$/.exec(code.slice(comma + 1, end).trim())?.[1];
    if (!key || !numbers.includes(key) || (found && found !== key)) return null;
    found = key;
  }
  return found;
}

/** A param's label split into its name and its unit, if it ends in one: "Blur (px)" is "Blur" in px. */
export function splitUnit(label: string): { name: string; unit: string } {
  const m = label.match(/^(.*\S)\s*\(([^()]+)\)$/);
  return m ? { name: m[1], unit: m[2] } : { name: label, unit: "" };
}

/** Whether the effect is too heavy for every window on a Pi 4: it has a `cost` note. */
export function isHeavy(source: string): boolean {
  return notes(source).some((n) => n.kind === "cost");
}

/** Whether any of `values` differs from its param's default. */
export function isEdited(params: ParamDef[], values: Readonly<Record<string, ParamValue>>): boolean {
  return params.some((p) => p.key in values && values[p.key] !== p.def);
}

/** A number typed for a param, kept in its range; null if it isn't a number. */
export function typedNumber(text: string, p: ParamDef): number | null {
  const v = Number(text.trim());
  if (text.trim() === "" || !Number.isFinite(v)) return null;
  return Math.min(p.max, Math.max(p.min, v));
}

/** Whether an effect's name or category has `query` in it, case aside. */
export function matches(meta: EffectMeta, query: string): boolean {
  const q = query.trim().toLowerCase();
  return q === "" || meta.name.toLowerCase().includes(q) || meta.category.toLowerCase().includes(q);
}
