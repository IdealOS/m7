// Render the CSS conformance cases in headless Chrome, as references the
// compositor's own rendering is compared with (the `css_conformance` test in
// crates/compositor). Each case is a box with a `background`, and maybe more
// declarations (`style`: a border, say), on a white page; its PNG goes to
// crates/compositor/tests/css-conformance/chromium/<name>.png, which is checked
// in, so the test needs no browser.
//
//   node tools/css-conformance.ts            # every case
//   node tools/css-conformance.ts radial-    # only cases whose name starts so
//   node tools/css-conformance.ts --layout [PREFIX]
//
// --layout writes layout references instead: each page in
// crates/simplehtml/tests/ahem/ (NAME.html) is loaded at 600 px wide with
// every font made Ahem (the web-platform-tests font whose every glyph is a 1em
// square, public domain, checked in beside them), and NAME.json gets the
// border box of each element with an `id` (getBoundingClientRect) and the line
// boxes of each text node (Range.getClientRects). simplehtml's `ahem` test lays
// the same page out with `AhemMeasure` and compares, to within 1 px, as
// expectations.txt says each page should.
//
// CHROME names the browser if it isn't in the usual place.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..");
const DIR = join(REPO, "crates", "compositor", "tests", "css-conformance");

/**
 * One case: a box `w` by `h` (160 by 100 unless it says) with `background`, and
 * `style`'s declarations if it has any. A border is drawn inside the box, as the
 * compositor draws it.
 */
export interface Case {
  name: string;
  background: string;
  style?: string;
  w?: number;
  h?: number;
}

export const WIDTH = 160;
export const HEIGHT = 100;

/** The cases, checked: a name that's safe as a file name, once each. */
export function readCases(text: string): Case[] {
  const cases: unknown = JSON.parse(text);
  if (!Array.isArray(cases)) throw new Error("cases.json: a list of cases");
  const seen = new Set<string>();
  return cases.map((c: unknown, i) => {
    if (typeof c !== "object" || c === null) throw new Error(`case ${i}: an object`);
    const { name, background, style, w, h } = c as Record<string, unknown>;
    if (typeof name !== "string" || !/^[a-z0-9-]+$/.test(name)) throw new Error(`case ${i}: a name of a-z, 0-9 and -`);
    if (seen.has(name)) throw new Error(`case ${name}: twice`);
    seen.add(name);
    if (typeof background !== "string" || /[<>"]/.test(background)) {
      throw new Error(`case ${name}: a background without < > or "`);
    }
    // Declarations only: nothing that ends the rule or the page.
    if (style !== undefined && (typeof style !== "string" || /[<>"{}]/.test(style))) {
      throw new Error(`case ${name}: a style of declarations, without < > " { or }`);
    }
    const size = (v: unknown, d: number) => {
      if (v === undefined) return d;
      if (typeof v !== "number" || !Number.isInteger(v) || v < 1 || v > 1000) throw new Error(`case ${name}: a size of 1 to 1000`);
      return v;
    };
    return { name, background, ...(style === undefined ? {} : { style }), w: size(w, WIDTH), h: size(h, HEIGHT) };
  });
}

/** The page a case is drawn on: its box alone, filling the window. */
export function page(c: Case): string {
  return (
    `<!DOCTYPE html><html><head><style>html,body{margin:0;background:#ffffff}` +
    `div{box-sizing:border-box;width:${c.w ?? WIDTH}px;height:${c.h ?? HEIGHT}px;` +
    `background:${c.background};${c.style ?? ""}}</style></head>` +
    `<body><div></div></body></html>`
  );
}

export function findChrome(): string {
  if (process.env.CHROME) return process.env.CHROME;
  const mac = "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome";
  if (existsSync(mac)) return mac;
  for (const name of ["google-chrome", "chromium", "chromium-browser"]) {
    if (spawnSync("sh", ["-c", `command -v ${name}`]).status === 0) return name;
  }
  throw new Error("Chrome not found: set CHROME to its path");
}

function render(chrome: string, c: Case, out: string) {
  const dir = mkdtempSync(join(tmpdir(), "css-conformance-"));
  try {
    const html = join(dir, "page.html");
    writeFileSync(html, page(c));
    const r = spawnSync(
      chrome,
      [
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        // sRGB, whatever the display, as the compositor's target is.
        "--force-color-profile=srgb",
        "--force-device-scale-factor=1",
        `--user-data-dir=${join(dir, "profile")}`,
        `--window-size=${c.w},${c.h}`,
        `--screenshot=${out}`,
        `file://${html}`,
      ],
      { encoding: "utf8" },
    );
    if (r.status !== 0 || !existsSync(out)) throw new Error(`Chrome failed on ${c.name}:\n${r.stderr}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

const AHEM_DIR = join(REPO, "crates", "simplehtml", "tests", "ahem");
export const LAYOUT_WIDTH = 600;

/**
 * A layout case's page as Chrome loads it: every font Ahem, and a script that,
 * once the font is in, measures the page and replaces it with the result as
 * JSON in `#ahem-result`, for `--dump-dom` to print.
 */
export function measuringPage(html: string, fontUrl: string): string {
  const head =
    `<style>@font-face{font-family:Ahem;src:url("${fontUrl}")}` + `*{font-family:Ahem !important}</style>`;
  const script = `<script>
document.fonts.load("16px Ahem").then(() => document.fonts.ready).then(() => {
  const r = (b) => [b.x, b.y, b.width, b.height].map((v) => Math.round(v * 100) / 100);
  const out = { width: innerWidth, boxes: {}, texts: [] };
  for (const el of document.body.querySelectorAll("[id]")) out.boxes[el.id] = r(el.getBoundingClientRect());
  const shut = (el) => {
    for (let e = el; e && e !== document.body; e = e.parentElement) {
      const st = getComputedStyle(e);
      if (st.overflow !== "visible" && e.clientHeight === 0 && parseFloat(st.paddingBottom) === 0) return true;
    }
    return false;
  };
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  for (let n; (n = walk.nextNode()); ) {
    if (!n.data.trim()) continue;
    // Text that isn't drawn has boxes, but nothing to compare.
    if (getComputedStyle(n.parentElement).visibility !== "visible") continue;
    // Without the spaces at either end, which simplehtml's runs of text
    // leave out (a space between two words of one run stays).
    const range = document.createRange();
    range.setStart(n, n.data.search(/\\S/));
    range.setEnd(n, n.data.trimEnd().length);
    const all = [...range.getClientRects()].filter((b) => b.width > 0 && b.height > 0);
    // Nor has text inside an overflow-clipping box with no room at all (an
    // email's preheader, kept 0 high), which simplehtml doesn't lay out.
    if (all.length && shut(n.parentElement)) continue;
    const rects = all.map(r);
    if (rects.length) out.texts.push({ text: n.data.replace(/\\s+/g, " ").trim().slice(0, 40), rects });
  }
  document.body.innerHTML = '<pre id="ahem-result"></pre>';
  document.getElementById("ahem-result").textContent = JSON.stringify(out);
});
</script>`;
  const withHead = /<head[^>]*>/i.test(html) ? html.replace(/<head[^>]*>/i, (m) => m + head) : head + html;
  return /<\/body>/i.test(withHead) ? withHead.replace(/<\/body>/i, script + "</body>") : withHead + script;
}

/** The JSON a measured page left in `#ahem-result`, from Chrome's `--dump-dom`. */
export function resultOf(dom: string): unknown {
  const m = dom.match(/<pre id="ahem-result">([\s\S]*?)<\/pre>/);
  if (!m) throw new Error("no #ahem-result: the page didn't finish measuring");
  const text = m[1].replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");
  return JSON.parse(text);
}

/** `v` as JSON, indented, with each rectangle (a list of numbers) on one line. */
export function formatted(v: unknown): string {
  return JSON.stringify(v, null, 1).replace(/\[\s*(-?[\d.]+(?:,\s*-?[\d.]+)*)\s*\]/g, (_, nums: string) =>
    `[${nums.split(/,\s*/).join(", ")}]`,
  ) + "\n";
}

export function measure(chrome: string, html: string): unknown {
  const dir = mkdtempSync(join(tmpdir(), "css-layout-"));
  try {
    const file = join(dir, "page.html");
    writeFileSync(file, measuringPage(html, `file://${join(AHEM_DIR, "Ahem.ttf")}`));
    const r = spawnSync(
      chrome,
      [
        "--headless=new",
        "--disable-gpu",
        "--hide-scrollbars",
        "--force-device-scale-factor=1",
        "--allow-file-access-from-files",
        "--host-resolver-rules=MAP * ~NOTFOUND",
        `--user-data-dir=${join(dir, "profile")}`,
        `--window-size=${LAYOUT_WIDTH},800`,
        "--virtual-time-budget=5000",
        "--dump-dom",
        `file://${file}`,
      ],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    );
    return resultOf(r.stdout);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

function layoutReferences(only: string) {
  const chrome = findChrome();
  const names = readdirSync(AHEM_DIR)
    .filter((f) => f.endsWith(".html") && f.startsWith(only))
    .map((f) => f.slice(0, -5))
    .sort();
  for (const name of names) {
    const result = measure(chrome, readFileSync(join(AHEM_DIR, `${name}.html`), "utf8")) as { width: number };
    if (result.width !== LAYOUT_WIDTH) throw new Error(`${name}: Chrome's viewport is ${result.width} px wide`);
    writeFileSync(join(AHEM_DIR, `${name}.json`), formatted(result));
    console.log(name);
  }
  console.log(`wrote ${names.length} layout references to ${AHEM_DIR}`);
}

if (import.meta.url === `file://${process.argv[1]}` && process.argv[2] === "--layout") {
  layoutReferences(process.argv[3] ?? "");
} else if (import.meta.url === `file://${process.argv[1]}`) {
  const only = process.argv[2] ?? "";
  const chrome = findChrome();
  const out = join(DIR, "chromium");
  mkdirSync(out, { recursive: true });
  const cases = readCases(readFileSync(join(DIR, "cases.json"), "utf8")).filter((c) => c.name.startsWith(only));
  for (const c of cases) {
    render(chrome, c, join(out, `${c.name}.png`));
    console.log(`${c.name}: ${c.w}x${c.h}`);
  }
  console.log(`wrote ${cases.length} references to ${out}`);
}
