// The compositor's CSS dialect (crates/compositor/src/style.rs) as browser CSS.
//
// The dialect is CSS with node kinds for type selectors (`button`, `text_field`),
// a few states of its own (`:pressed`, `:selected`, `:odd`) and `@dark` /
// `@light` blocks for the themes. The web host names each node's element after
// its kind and marks those states with attributes, so a sheet only needs those
// few words changed to work in a browser. Pure string work: Node's tests run it.

/** The states the dialect has that CSS doesn't, as the web host marks them. */
const STATES: [RegExp, string][] = [
  [/:pressed\b/g, ":active"],
  [/:selected\b/g, "[data-selected]"],
  [/:odd\b/g, "[data-odd]"],
  [/:checked\b/g, "[data-checked]"],
];

/** Sheet `css` in the dialect as CSS a browser reads alike. With `scope`, the
 * sheet is for what's inside that selector alone, and its `:root` is that
 * element (a window's sheet, or a node's own `style`). With `theme`, its
 * `@dark` or `@light` blocks hold whatever the browser prefers. */
export function toCss(css: string, scope?: string, theme?: "light" | "dark"): string {
  // A theme block holds while the browser prefers it, or with `theme`, always
  // (the other's never).
  const when = (t: "light" | "dark") => (theme === undefined ? `(prefers-color-scheme: ${t})` : theme === t ? "all" : "not all");
  let out = css.replace(/@dark\s*\{/g, `@media ${when("dark")} {`).replace(/@light\s*\{/g, `@media ${when("light")} {`);
  for (const [from, to] of STATES) out = out.replace(from, to);
  if (scope === undefined) return out;
  return `@scope (${scope}) {\n${out.replace(/:root\b/g, ":scope")}\n}`;
}

/** A colour prop: CSS as written, or a theme token (`$accent`) as its variable. */
export function color(value: unknown): string | undefined {
  if (typeof value !== "string" || value === "") return undefined;
  return value.startsWith("$") ? `var(--${value.slice(1)})` : value;
}

/** A size prop (`w`, `h`): pixels, a percentage, or `fill` (left to the caller). */
export function size(value: unknown): string | undefined {
  if (typeof value === "number" && Number.isFinite(value)) return `${value}px`;
  if (typeof value === "string" && /^-?\d+(\.\d+)?%$/.test(value.trim())) return value.trim();
  return undefined;
}

/** A `gap`, or one length of a `padding`: pixels, or `"8px"` or `"0.5rem"`. */
export function length(value: unknown): string | undefined {
  if (typeof value === "number" && Number.isFinite(value)) return `${value}px`;
  if (typeof value === "string" && /^\d*\.?\d+(px|rem)$/.test(value.trim())) return value.trim();
  return undefined;
}

/** A `padding` prop (one length, `[v, h]` or `[t, r, b, l]`) as CSS. */
export function padding(value: unknown): string | undefined {
  if (!Array.isArray(value)) return length(value);
  const sides = value.map(length);
  return (sides.length === 2 || sides.length === 4) && sides.every((s) => s !== undefined) ? sides.join(" ") : undefined;
}

/** A rect's `gradient` (one colour or a list) from `color`, as CSS. */
export function gradient(from: unknown, to: unknown, shape: unknown, angle: unknown): string | undefined {
  const stops = (Array.isArray(to) ? to : [from, to]).map(color).filter((c): c is string => c !== undefined);
  if (stops.length < 2) return undefined;
  if (shape === "radial") return `radial-gradient(${stops.join(", ")})`;
  const deg = typeof angle === "number" ? angle : 180;
  return `linear-gradient(${deg}deg, ${stops.join(", ")})`;
}

/** A label's shadow (`{dx, dy, blur, color}`) as a CSS text-shadow. */
export function textShadow(value: unknown): string | undefined {
  if (value === null || typeof value !== "object") return undefined;
  const s = value as { dx?: number; dy?: number; blur?: number; color?: string };
  return `${s.dx ?? 0}px ${s.dy ?? 0}px ${s.blur ?? 0}px ${color(s.color) ?? "#00000080"}`;
}

/** Key names the keymap writes differently from the web's `KeyboardEvent.key`. */
const KEY_NAMES: Record<string, string> = {
  ArrowLeft: "Left",
  ArrowRight: "Right",
  ArrowUp: "Up",
  ArrowDown: "Down",
  " ": "Space",
  "+": "Plus",
};

/** A key event as the keymap writes chords (`Mod+Shift+Z`, docs/keymap.md),
 * Mac-style: Mod is Command and Sys is Ctrl. A letter or digit goes by its key
 * (`code`), so Shift and Option don't change it. */
export function chord(e: { key: string; code: string; metaKey: boolean; ctrlKey: boolean; altKey: boolean; shiftKey: boolean }): string {
  const parts: string[] = [];
  if (e.metaKey) parts.push("Mod");
  if (e.ctrlKey) parts.push("Sys");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  const letter = /^Key([A-Z])$/.exec(e.code)?.[1] ?? /^Digit(\d)$/.exec(e.code)?.[1];
  parts.push(letter ?? KEY_NAMES[e.key] ?? (e.key.length === 1 ? e.key.toUpperCase() : e.key));
  return parts.join("+");
}
