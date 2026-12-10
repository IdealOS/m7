// Add a real-world page to simplehtml's corpus (crates/simplehtml/tests/corpus/
// EMBEDDER/NAME.html), with where it came from and its license recorded in
// that directory's SOURCES.tsv.
//
//   node tools/html-corpus-import.ts EMBEDDER NAME FILE --source TEXT --license SPDX [--keep]
//
// EMBEDDER is mail, feeds, help or store. Template syntax (`{{ name }}`,
// `{% if %}`, `{{#each}}`) is taken out, as an email built from the template
// wouldn't have it, and the page goes through tools/anonymize-email, which
// keeps its structure, styles and word lengths and replaces its words, links,
// pictures and names. --keep skips that, for the repo's own pages (help).
//
// Only pages whose license lets them be copied here: an open-source template, a
// public-domain or openly licensed feed, the repo's own pages. Never mail from
// anyone's mailbox. Then `UPDATE_DUMPS=1 cargo test -p simplehtml` writes its
// dumps; read them, and the page, before committing.

import { spawnSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = join(dirname(fileURLToPath(import.meta.url)), "..");
const CORPUS = join(REPO, "crates", "simplehtml", "tests", "corpus");
export const EMBEDDERS = ["mail", "feeds", "help", "store"];
const HEADER = "file\tsource\tlicense";

/** `html` without template syntax: tags dropped, a value made a word. */
export function untemplate(html: string): string {
  return html
    .replace(/\{%[\s\S]*?%\}/g, "")
    .replace(/\{\{\{?\s*[#/^>!][\s\S]*?\}\}\}?/g, "")
    .replace(/\{\{\{?[\s\S]*?\}\}\}?/g, "Sample")
    .replace(/\*\|[A-Z_:]+\|\*/g, "Sample");
}

/** SOURCES.tsv's rows by file, with `row` put in (replacing one of its file). */
export function withSource(text: string, row: [string, string, string]): string {
  for (const v of row) {
    if (/[\t\n]/.test(v)) throw new Error(`no tabs or newlines in ${JSON.stringify(v)}`);
  }
  const rows = new Map<string, string>();
  for (const line of text.split("\n").slice(1)) {
    if (line.trim()) rows.set(line.split("\t")[0], line);
  }
  rows.set(row[0], row.join("\t"));
  return [HEADER, ...[...rows.keys()].sort().map((k) => rows.get(k))].join("\n") + "\n";
}

function main(argv: string[]) {
  const pos: string[] = [];
  let source = "";
  let license = "";
  let keep = false;
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === "--source") source = argv[++i] ?? "";
    else if (a === "--license") license = argv[++i] ?? "";
    else if (a === "--keep") keep = true;
    else pos.push(a);
  }
  const [embedder, name, file] = pos;
  if (pos.length !== 3 || !source || !license) {
    console.error("usage: html-corpus-import.ts EMBEDDER NAME FILE --source TEXT --license SPDX [--keep]");
    process.exit(2);
  }
  if (!EMBEDDERS.includes(embedder)) throw new Error(`EMBEDDER is one of ${EMBEDDERS.join(", ")}`);
  if (!/^[a-z0-9-]+$/.test(name)) throw new Error("NAME: a-z, 0-9 and -");
  const dir = join(CORPUS, embedder);
  mkdirSync(dir, { recursive: true });
  const out = join(dir, `${name}.html`);
  const html = untemplate(readFileSync(file, "utf8"));
  if (keep) {
    writeFileSync(out, html);
  } else {
    // The anonymizer salts its made-up words with the output's file name.
    const tmp = mkdtempSync(join(tmpdir(), "corpus-import-"));
    try {
      const input = join(tmp, "in.html");
      writeFileSync(input, html);
      const run = spawnSync("python3", ["-I", join(REPO, "tools", "anonymize-email"), input, out], { encoding: "utf8" });
      if (run.status !== 0) throw new Error(`anonymize-email: ${run.stderr}`);
      const check = spawnSync("python3", ["-I", join(REPO, "tools", "anonymize-email"), "--check", out], {
        encoding: "utf8",
      });
      if (check.status !== 0) console.warn(`${out}: look at:\n${check.stdout}${check.stderr}`);
    } finally {
      rmSync(tmp, { recursive: true, force: true });
    }
  }
  const sources = join(dir, "SOURCES.tsv");
  const text = existsSync(sources) ? readFileSync(sources, "utf8") : HEADER + "\n";
  writeFileSync(sources, withSource(text, [`${name}.html`, source, license]));
  console.log(`${embedder}/${name}.html: ${source} (${license})`);
}

if (import.meta.url === `file://${process.argv[1]}`) main(process.argv.slice(2));
