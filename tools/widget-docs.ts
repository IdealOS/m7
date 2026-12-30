// Writes the SDK's widget reference, docs/sdk/widgets.md: for each widget a
// picture, the example that drew it, and a table of its props from the SDK's
// own types and doc comments.
//
//   node tools/widget-docs.ts            (make widget-docs) pictures and page
//   node tools/widget-docs.ts --no-shots the page alone, keeping the pictures
//   node tools/widget-docs.ts button     just these widgets' pictures (and the whole page)
//
// The examples are sdk/widget-examples/NAME.ts: a first line `// builder:
// what it is.`, then a module whose default export builds the window's
// content, and which may export `height`, the window's (for a dialog, which
// fills it). Each is bundled into an app of its own (in target/widget-docs/) and
// drawn by app-host's app-shot example, cropped to the example's node, at 2x,
// to docs/sdk/widgets/NAME.png. That needs `cargo build -p app-host --example
// app-shot` (this builds it) and a GPU or Mesa's software Vulkan, as `make
// app-shots` does.
//
// The props come from TypeScript's compiler API (typescript from npx's cache):
// each builder's first parameter's type, less the props every node takes
// (`Common`), which get a table of their own.

import { execFileSync } from "node:child_process";
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { build } from "./build-app.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const EXAMPLES = join(REPO, "sdk", "widget-examples");
const OUT = join(REPO, "docs", "sdk", "widgets");
const PAGE = join(REPO, "docs", "sdk", "widgets.md");

/** The page's sections, and the widgets in each, in order. */
export const SECTIONS: [string, string[]][] = [
  ["Text and controls", ["label", "button", "buttonGroup", "checkbox", "toggle", "slider", "select", "menu", "textField", "textArea", "richText"]],
  ["Shapes and pictures", ["icon", "rect", "path", "image", "graph", "progressBar", "progress", "shader", "magnifier"]],
  ["Layout", ["vstack", "hstack", "pressable", "grid", "toolbar", "split", "scroll", "details", "group", "canvas", "dialog"]],
  ["Lists", ["each", "virtualList", "table", "treeTable", "listStatus"]],
  ["Ready-made dialogs", ["datePicker", "timePicker", "colorPicker"]],
  ["Content from services", ["html", "terminal", "surface"]],
];

/** Why a widget has no picture: it needs a blob, a service or data the example can't make up. */
const NO_PICTURE: Record<string, string> = {
  image: "It shows a picture from a blob: an asset (`asset(\"logo.png\")`) or a document's.",
  magnifier: "It shows the screen under its window.",
  shader: "It runs one of the compositor's effects over a picture from a blob.",
  each: "It makes a column of whatever `render` makes; see [ui.md](ui.md#lists).",
  treeTable: "It needs a tree model (`treeModel`, `loadChildren`); Files and the Inspector use it.",
  html: "It shows a page app-host parsed, such as a help page (`helpPage`) or an email.",
  terminal: "It shows a session from `pty.open()`.",
  surface: "It shows frames a service draws: a web page (`web.open`), a PDF page or a video.",
};

export interface Example {
  name: string;
  description: string;
  /** The example as the page shows it: the file without its first line. */
  code: string;
}

/** An example file's parts. */
export function parseExample(name: string, text: string): Example {
  const [first, ...rest] = text.split("\n");
  const m = /^\/\/ (\w+): (.+)$/.exec(first ?? "");
  if (!m || m[1] !== name) throw new Error(`${name}.ts: the first line is "// ${name}: what it is."`);
  // The window's height is the picture's business, not the reader's.
  const code = rest.join("\n").replace(/^export const height = .*\n\n?/m, "").trim();
  return { name, description: m[2], code };
}

function examples(): Map<string, Example> {
  const out = new Map<string, Example>();
  for (const f of readdirSync(EXAMPLES).sort()) {
    if (!f.endsWith(".ts")) continue;
    const name = f.slice(0, -3);
    out.set(name, parseExample(name, readFileSync(join(EXAMPLES, f), "utf8")));
  }
  return out;
}

/** Draw example `name` to docs/sdk/widgets/NAME.png. */
function shoot(name: string, appShot: string) {
  const dir = join(REPO, "target", "widget-docs", name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(join(dir, "src"), { recursive: true });
  writeFileSync(
    join(dir, "package.json"),
    JSON.stringify({ name: `widget-${name}`, version: "0.0.0", idealos: { id: `org.idealos.widget-docs.${name.toLowerCase()}`, name } }),
  );
  writeFileSync(
    join(dir, "src", "main.ts"),
    // The example in a column of its own, at its natural height (or the
    // window's, for one that exports a height: dialogs fill their window),
    // which app-shot crops the picture to by its debug name.
    `import { openWindow, vstack } from "@idealos/sdk";\nimport * as ex from ${JSON.stringify(relative(join(dir, "src"), join(EXAMPLES, `${name}.ts`)))};\n` +
      `const height = Reflect.get(ex, "height") as number | undefined;\n` +
      `await openWindow({ title: ${JSON.stringify(name)}, width: 400, height: height ?? 600 }, () =>\n` +
      `  vstack({ debug: false }, vstack({ debug: "widget-shot", h: height === undefined ? undefined : "fill" }, ex.default())));\n`,
  );
  build(dir);
  mkdirSync(OUT, { recursive: true });
  execFileSync(appShot, [join(dir, "dist", "sources.json"), join(OUT, `${name}.png`), "--scale", "2", "--crop-to", "widget-shot"], { stdio: ["ignore", "ignore", "inherit"] });
  console.log(`drew ${name}`);
}

// ---- Props, from the SDK's types.

// TypeScript's own types aren't installed (it comes from npx's cache when this
// runs), so its API is untyped here.
type TS = any;
type Node = any;

/** TypeScript, from npx's cache, as tools/check-tools uses it. */
function typescript(): TS {
  const tsc = execFileSync("npx", ["--yes", "-p", "typescript@5.9", "sh", "-c", "command -v tsc"], { encoding: "utf8" }).trim();
  // .../node_modules/.bin/tsc -> .../node_modules/typescript
  const lib = join(dirname(dirname(tsc)), "typescript", "lib", "typescript.js");
  return createRequire(import.meta.url)(lib) as TS;
}

export interface PropRow {
  name: string;
  type: string;
  doc: string;
}

/** A table cell: one line, with pipes escaped. */
export function cell(s: string): string {
  return s.replace(/\s*\n\s*/g, " ").replace(/\|/g, "\\|").trim();
}

/** Props of each builder's first parameter, and of Common. */
function props(names: string[]): { byName: Map<string, PropRow[]>; common: PropRow[] } {
  const ts = typescript();
  const program = ts.createProgram([join(REPO, "sdk", "src", "index.ts")], {
    strict: true,
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
    moduleResolution: ts.ModuleResolutionKind.Bundler,
    allowImportingTsExtensions: true,
    noEmit: true,
  });
  const checker = program.getTypeChecker();
  const functions = new Map<string, Node>();
  const interfaces = new Map<string, Node>();
  for (const sf of program.getSourceFiles()) {
    if (!sf.fileName.startsWith(join(REPO, "sdk", "src"))) continue;
    ts.forEachChild(sf, (n: Node) => {
      if (ts.isFunctionDeclaration(n) && n.name) functions.set(n.name.text, n);
      if (ts.isInterfaceDeclaration(n)) interfaces.set(n.name.text, n);
    });
  }
  const isCommon = (d: Node) => ts.isInterfaceDeclaration(d.parent) && d.parent.name.text === "Common";
  const rowsOf = (type: Node, skipCommon: boolean): PropRow[] =>
    checker
      .getPropertiesOfType(type)
      .filter((p: Node) => !(skipCommon && p.declarations?.some(isCommon)))
      .map((p: Node) => {
        const d = p.declarations?.[0];
        const typeText = d && (ts.isPropertySignature(d) || ts.isPropertyDeclaration(d)) && d.type ? d.type.getText() : checker.typeToString(checker.getTypeOfSymbol(p));
        const optional = (p.flags & ts.SymbolFlags.Optional) !== 0;
        return { name: optional ? p.name : `${p.name} (required)`, type: typeText, doc: ts.displayPartsToString(p.getDocumentationComment(checker)) };
      });
  const byName = new Map<string, PropRow[]>();
  for (const name of names) {
    const f = functions.get(name);
    if (!f) throw new Error(`no function ${name} in sdk/src`);
    const param = f.parameters[0];
    if (!param) {
      byName.set(name, []);
      continue;
    }
    byName.set(name, rowsOf(checker.getTypeAtLocation(param), true));
  }
  const common = interfaces.get("Common");
  if (!common) throw new Error("no interface Common in sdk/src");
  return { byName, common: rowsOf(checker.getTypeAtLocation(common.name), false) };
}

function table(rows: PropRow[]): string {
  if (rows.length === 0) return "No props of its own.\n";
  return ["| prop | type | what it does |", "| --- | --- | --- |", ...rows.map((r) => `| \`${r.name.replace(" (required)", "")}\`${r.name.endsWith("(required)") ? " (required)" : ""} | \`${cell(r.type)}\` | ${cell(r.doc)} |`)].join("\n") + "\n";
}

/** The first sentence of a doc comment, for a builder without an example. */
function firstSentence(s: string): string {
  const m = /^[\s\S]*?[.!?](\s|$)/.exec(s.replace(/\s+/g, " ").trim());
  return (m ? m[0] : s).trim();
}

export function page(ex: Map<string, Example>, p: { byName: Map<string, PropRow[]>; common: PropRow[] }, docs: Map<string, string>): string {
  const out: string[] = [];
  out.push(`# Widget reference

Every widget and container the SDK builds, each with a picture, the code that
drew it, and its props. The pictures are drawn by the compositor from the code
beside them, in the light theme. For how to put widgets together, see
[Windows and widgets](ui.md); for colours and fonts, [Styling](styling.md).

Props given as functions of signals follow them: \`text: () => name()\`. A type
written \`Prop<T>\` takes either. Every node also takes the [common
props](#common-props): size, \`grow\`, \`hidden\`, \`class\`, context menus, keys
and dragging.

<!-- Written by tools/widget-docs.ts from sdk/widget-examples/ and the SDK's types: edit those, then run make widget-docs. -->
`);
  for (const [section, names] of SECTIONS) {
    out.push(`- **${section}**: ${names.map((n) => `[${n}](#${n.toLowerCase()})`).join(", ")}`);
  }
  out.push("- [Common props](#common-props)\n");
  for (const [section, names] of SECTIONS) {
    out.push(`## ${section}\n`);
    for (const name of names) {
      const e = ex.get(name);
      out.push(`### ${name}\n`);
      out.push(`${e ? e.description : firstSentence(docs.get(name) ?? "")}\n`);
      if (e) {
        out.push(`![${name}](widgets/${name}.png)\n`);
        out.push("```ts\n" + e.code + "\n```\n");
      } else if (NO_PICTURE[name]) {
        out.push(`No picture: ${NO_PICTURE[name]}\n`);
      }
      out.push(table(p.byName.get(name) ?? []));
    }
  }
  out.push("## Common props\n\nEvery node takes these, as well as its own.\n");
  out.push(table(p.common));
  return out.join("\n");
}

/** Each builder's own doc comment, for those without an example. */
function builderDocs(names: string[]): Map<string, string> {
  const out = new Map<string, string>();
  for (const f of readdirSync(join(REPO, "sdk", "src"))) {
    const text = readFileSync(join(REPO, "sdk", "src", f), "utf8");
    for (const name of names) {
      const m = new RegExp(`/\\*\\*((?:(?!\\*/)[\\s\\S])*)\\*/\\s*export function ${name}\\b`).exec(text);
      if (m) out.set(name, m[1].replace(/^\s*\* ?/gm, "").trim());
    }
  }
  return out;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = process.argv.slice(2);
  const ex = examples();
  const all = SECTIONS.flatMap(([, n]) => n);
  for (const name of ex.keys()) if (!all.includes(name)) throw new Error(`${name}.ts isn't in any of widget-docs.ts's SECTIONS`);
  if (!args.includes("--no-shots")) {
    execFileSync("cargo", ["build", "-q", "-p", "app-host", "--example", "app-shot"], { cwd: REPO, stdio: "inherit" });
    const appShot = join(REPO, "target", "debug", "examples", "app-shot");
    const chosen = args.filter((a) => !a.startsWith("--"));
    for (const name of chosen.length > 0 ? chosen : [...ex.keys()]) shoot(name, appShot);
  }
  writeFileSync(PAGE, page(ex, props(all), builderDocs(all)));
  console.log(`wrote ${PAGE}`);
}
