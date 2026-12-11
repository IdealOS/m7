// Import a subset of web-platform-tests' CSS 2.1 tests into
// crates/simplehtml/tests/wpt/<area>/, with Chrome's layout of each, for the
// `wpt` test in simplehtml to compare its own layout with.
//
//   git clone --depth 1 --filter=blob:none --sparse https://github.com/web-platform-tests/wpt
//   git -C wpt sparse-checkout set css/CSS2
//   node tools/wpt-import.ts path/to/wpt
//
// A test is taken when it uses only what simplehtml supports: no scripts,
// images, forms or embedded documents; selectors of types, classes, ids, `*`,
// descendants and children; and only properties (and `display` values) that
// simplehtml's style code knows. Each element in its body without an `id`
// gets one (`wpt-N`), so that every box is compared, not only the text. The
// page is then measured as tools/css-conformance.ts --layout measures the
// pages in tests/ahem/: 600 px wide, every font Ahem, the border box of each
// element with an id and the line boxes of each text node, into NAME.json.
//
// Run it again to bring the tests up to a newer WPT: it replaces every
// imported page and reference. Then `UPDATE_WPT=1 cargo test -p simplehtml
// --test wpt` records new pages and ones that now match in each area's
// expectations.txt (it never turns a pass into a fail).

import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { findChrome, formatted, LAYOUT_WIDTH, measure } from "./css-conformance.ts";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(REPO, "crates", "simplehtml", "tests", "wpt");

/** Each area: the WPT directories its tests come from, and which of their files. */
const AREAS: { area: string; dirs: string[]; take?: (name: string) => boolean }[] = [
  { area: "block", dirs: ["css/CSS2/normal-flow", "css/CSS2/box-display", "css/CSS2/box"] },
  { area: "inline", dirs: ["css/CSS2/linebox"] },
  {
    area: "margin-collapse",
    dirs: ["css/CSS2/margin-padding-clear"],
    take: (n) => n.startsWith("margin-collapse"),
  },
  {
    area: "margin-padding",
    dirs: ["css/CSS2/margin-padding-clear"],
    take: (n) => !n.startsWith("margin-collapse") && !n.startsWith("clear"),
  },
  { area: "lists", dirs: ["css/CSS2/lists"] },
  { area: "tables", dirs: ["css/CSS2/tables"] },
];

/** The properties simplehtml's `Style::apply` handles (crates/simplehtml/src/style.rs). */
const PROPERTIES = new Set([
  "display", "color", "background-color", "background", "font-family", "font-size", "font-weight",
  "font-style", "font", "line-height", "letter-spacing", "text-align", "vertical-align", "text-decoration",
  "text-decoration-line", "text-transform", "white-space", "text-indent", "margin", "padding", "border",
  "border-width", "border-style", "border-color", "border-radius", "width", "height", "min-width",
  "max-width", "list-style-type", "list-style", "visibility", "overflow", "overflow-x", "overflow-y",
  "opacity", "border-collapse", "border-spacing", "direction",
]);
const SIDES = ["top", "right", "bottom", "left"];
for (const s of SIDES) {
  PROPERTIES.add(`margin-${s}`).add(`padding-${s}`).add(`border-${s}`);
  for (const p of ["width", "style", "color"]) PROPERTIES.add(`border-${s}-${p}`);
}

/** The `display` values simplehtml lays out as CSS 2.1 says (not ones it approximates). */
const DISPLAYS = new Set([
  "none", "block", "inline", "inline-block", "list-item", "table", "table-row-group", "table-header-group",
  "table-footer-group", "table-row", "table-cell", "table-caption", "table-column", "table-column-group",
]);

/** Elements that need something simplehtml doesn't do (scripts, loading, forms). */
const UNSUPPORTED_ELEMENTS = /<(script|object|iframe|embed|svg|math|img|canvas|video|audio|input|button|select|textarea)\b/i;

/** Why `html` can't be taken, or null if it can. */
export function unsupported(html: string): string | null {
  const element = html.match(UNSUPPORTED_ELEMENTS);
  if (element) return `<${element[1].split(/\s/)[0]}>`;
  const css: string[] = [];
  for (const m of html.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/gi)) css.push(m[1]);
  const inline: string[] = [];
  for (const m of html.matchAll(/\sstyle\s*=\s*("([^"]*)"|'([^']*)')/gi)) inline.push(m[2] ?? m[3]);
  let rules = "";
  for (const sheet of css) {
    const text = sheet.replace(/\/\*[\s\S]*?\*\//g, "").replace(/<!--|-->/g, "");
    if (text.includes("@")) return "an @-rule";
    rules += text;
  }
  const declarations: string[] = [...inline];
  for (const rule of rules.split("}")) {
    if (!rule.trim()) continue;
    const [selectors, body] = rule.split("{");
    if (body === undefined) return "CSS that doesn't parse";
    if (!/^[\w\s.#>,*-]+$/.test(selectors.trim())) return `selector ${selectors.trim()}`;
    declarations.push(body);
  }
  for (const block of declarations) {
    for (const d of block.split(";")) {
      if (!d.trim()) continue;
      const i = d.indexOf(":");
      if (i < 0) return "CSS that doesn't parse";
      const name = d.slice(0, i).trim().toLowerCase();
      const value = d.slice(i + 1).trim().toLowerCase().replace(/\s*!important$/, "");
      if (!PROPERTIES.has(name)) return name;
      if (name === "display" && !DISPLAYS.has(value)) return `display: ${value}`;
      if (/\b(calc|attr|counter|var)\(|\burl\(/.test(value)) return `${name}: ${value}`;
    }
  }
  return null;
}

/**
 * `html` as an HTML parser should read it. An XHTML test (`.xht`) wraps its
 * style sheet in `<![CDATA[ ... ]]>`, which an XML parser drops; read as
 * HTML, as both Chrome here and simplehtml do, it would spoil the first rule.
 */
export function asHtml(html: string): string {
  return html.replace(/(<style[^>]*>)([\s\S]*?)(<\/style>)/gi, (_, open, css: string, close) =>
    open + css.replace(/<!\[CDATA\[|\]\]>/g, "") + close,
  );
}

/** `html` with an `id` on each element in its body that hasn't one. */
export function withIds(html: string): string {
  const body = html.search(/<body[\s>]/i);
  if (body < 0) return html;
  let n = 0;
  const rest = html.slice(body).replace(/<([a-zA-Z][\w-]*)(\s[^>]*?)?(\/?)>/g, (tag, name: string, attrs = "", slash) => {
    if (name.toLowerCase() === "br" || /\sid\s*=/i.test(attrs)) return tag;
    n += 1;
    return `<${name} id="wpt-${n}"${attrs}${slash}>`;
  });
  return html.slice(0, body) + rest;
}

function tests(wpt: string, dir: string): string[] {
  return readdirSync(join(wpt, dir))
    .filter((f) => /\.(xht|xhtml|html?)$/.test(f))
    .filter((f) => !/-(ref|notref)\b|-ref\d*\./.test(f))
    .sort();
}

function main(wpt: string) {
  const chrome = findChrome();
  const sha = execFileSync("git", ["-C", wpt, "rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  const skipped = new Map<string, number>();
  for (const { area, dirs, take } of AREAS) {
    const out = join(OUT, area);
    mkdirSync(out, { recursive: true });
    for (const f of readdirSync(out, { withFileTypes: true }).filter((e) => !e.isDirectory())) {
      if (/\.(html|json)$/.test(f.name)) rmSync(join(out, f.name));
    }
    let taken = 0;
    for (const dir of dirs) {
      for (const file of tests(wpt, dir).filter((f) => !take || take(f))) {
        const html = asHtml(readFileSync(join(wpt, dir, file), "utf8"));
        const why = unsupported(html);
        if (why) {
          skipped.set(why, (skipped.get(why) ?? 0) + 1);
          continue;
        }
        const name = file.replace(/\.[^.]+$/, "");
        const page = withIds(html);
        let result: { width: number; boxes: Record<string, number[]> };
        try {
          result = measure(chrome, page) as typeof result;
        } catch (e) {
          // A page Chrome doesn't finish measuring (one that never loads its
          // font, say) has no reference to compare with.
          console.log(`  ${name}: left out, Chrome didn't measure it: ${String(e).split("\n")[0]}`);
          skipped.set("Chrome didn't measure it", (skipped.get("Chrome didn't measure it") ?? 0) + 1);
          continue;
        }
        if (result.width !== LAYOUT_WIDTH) throw new Error(`${name}: Chrome's viewport is ${result.width} px wide`);
        // An element Chrome draws nothing for (display: none, say) has an
        // empty box there, where simplehtml has none: leave those out.
        for (const [id, b] of Object.entries(result.boxes)) {
          if (id.startsWith("wpt-") && b.every((v) => v === 0)) delete result.boxes[id];
        }
        writeFileSync(join(out, `${name}.html`), page);
        writeFileSync(join(out, `${name}.json`), formatted(result));
        taken += 1;
      }
    }
    console.log(`${area}: ${taken} tests`);
  }
  writeFileSync(join(OUT, "SOURCE"), `https://github.com/web-platform-tests/wpt/tree/${sha}\n`);
  const reasons = [...skipped].sort((a, b) => b[1] - a[1]).slice(0, 20);
  console.log("most common reasons for leaving a test out:");
  for (const [why, n] of reasons) console.log(`  ${n}\t${why}`);
}

if (import.meta.url === `file://${process.argv[1]}`) {
  if (!process.argv[2]) throw new Error("usage: node tools/wpt-import.ts path/to/wpt");
  main(process.argv[2]);
}
