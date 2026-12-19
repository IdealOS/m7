// Render the CSS conformance cases in headless Chrome, as references the
// compositor's own rendering is compared with (the `css_conformance` test in
// crates/compositor). Each case is a box with a `background`, and maybe more
// declarations (`style`: a border, say), on a white page; its PNG goes to
// crates/compositor/tests/css-conformance/chromium/<name>.png, which is checked
// in, so the test needs no browser.
//
//   node tools/css-conformance.ts            # every case
//   node tools/css-conformance.ts radial-    # only cases whose name starts so
//
// The Ahem layout references (--layout) are simplehtml's, and its copy of this
// script in IdealOS/simplehtml writes them.
//
// CHROME names the browser if it isn't in the usual place.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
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

if (import.meta.url === `file://${process.argv[1]}`) {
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
