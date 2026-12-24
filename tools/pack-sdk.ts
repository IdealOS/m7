// Pack the app SDK into a tarball developers download:
//
//   node tools/pack-sdk.ts [OUT_DIR]      (make sdk-pack; target/sdk by default)
//
// It writes OUT_DIR/idealos-sdk-VERSION.tar.gz (VERSION from sdk/package.json),
// one folder, idealos-sdk-VERSION/, laid out as the repository is so the CLI and
// build-app.ts find the SDK the same way in both:
//
//   idealos                   the CLI (a shell script running sdk/bin/idealos.ts)
//   README.md                 docs/sdk/README.md
//   docs/                     the developer guide (docs/sdk/*.md), and api.md
//   sdk/                      src/, bin/, templates/, widget-examples/, app-env.d.ts, tsconfig.json
//   tools/build-app.ts        gathers an app's sources for app-host
//   examples/                 fixtures/apps' counter and notes, and apps/todo
//
// Nothing in it is built: app-host runs apps and the SDK straight from their
// TypeScript, and build-app.ts only gathers the files an app imports.

import { execFileSync } from "node:child_process";
import { chmodSync, cpSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { testTsconfig, tsconfig } from "../sdk/bin/idealos.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** The example apps the download carries, from the repository, by the name they get. */
export const EXAMPLES: Record<string, string> = {
  counter: "fixtures/apps/counter",
  notes: "fixtures/apps/notes",
  tasks: "apps/todo",
};

/** What a copied app leaves behind: build output and the repository's own wiring. */
const SKIP = new Set(["dist", "node_modules", "check", "tsconfig.json"]);

/** Lay the SDK out in `dir` (which must not exist), from repository `repo`. */
export function layout(dir: string, repo: string = REPO): void {
  mkdirSync(dir, { recursive: true });
  const sdk = join(dir, "sdk");
  for (const p of ["src", "bin", "templates", "widget-examples", "app-env.d.ts", "tsconfig.json", "package.json"]) {
    cpSync(join(repo, "sdk", p), join(sdk, p), { recursive: true });
  }
  mkdirSync(join(dir, "tools"));
  cpSync(join(repo, "tools", "build-app.ts"), join(dir, "tools", "build-app.ts"));
  mkdirSync(join(dir, "docs"));
  for (const f of readdirSync(join(repo, "docs", "sdk"))) {
    // api.md sits beside the guide's pages here, not a folder up.
    if (f.endsWith(".md")) writeFileSync(join(dir, "docs", f), readFileSync(join(repo, "docs", "sdk", f), "utf8").replace(/\]\(\.\.\/api\.md/g, "](api.md"));
  }
  // The widget reference's pictures.
  cpSync(join(repo, "docs", "sdk", "widgets"), join(dir, "docs", "widgets"), { recursive: true });
  // The guide's index is beside api.md here, not in sdk/.
  writeFileSync(join(dir, "docs", "api.md"), readFileSync(join(repo, "docs", "api.md"), "utf8").replace(/\]\(sdk\/README\.md\)/g, "](README.md)"));
  // The guide's index is the download's README; its links go into docs/.
  writeFileSync(join(dir, "README.md"), readmeFrom(readFileSync(join(repo, "docs", "sdk", "README.md"), "utf8")));
  for (const [name, from] of Object.entries(EXAMPLES)) {
    const to = join(dir, "examples", name);
    cpSync(join(repo, from), to, { recursive: true, filter: (src) => !SKIP.has(src.slice(join(repo, from).length + 1).split("/")[0]) });
    // tsconfig.json pointing at this SDK instead of the repository's.
    writeFileSync(join(to, "tsconfig.json"), tsconfig(to, sdk));
    if (existsSync(join(to, "test"))) writeFileSync(join(to, "test", "tsconfig.json"), testTsconfig(join(to, "test"), sdk));
    // The repository's scripts run its tools; the download's CLI does instead.
    const pkg = JSON.parse(readFileSync(join(to, "package.json"), "utf8")) as Record<string, unknown>;
    delete pkg.scripts;
    delete pkg.devDependencies;
    writeFileSync(join(to, "package.json"), JSON.stringify(pkg, null, 2) + "\n");
  }
  writeFileSync(join(dir, "idealos"), '#!/bin/sh\n# The SDK\'s command line; see docs/cli.md.\nexec node "$(dirname "$0")/sdk/bin/idealos.ts" "$@"\n');
  chmodSync(join(dir, "idealos"), 0o755);
}

/** docs/sdk/README.md as the download's top README: links to sibling pages go into docs/. */
export function readmeFrom(text: string): string {
  return text.replace(/\]\((?!https?:|#|\.\.\/)([\w-]+\.md(#[\w-]*)?)\)/g, "](docs/$1)").replace(/\]\(\.\.\/api\.md/g, "](docs/api.md");
}

/** Pack the SDK into `out`, giving the tarball's path. */
export function pack(out: string, repo: string = REPO): string {
  const version = (JSON.parse(readFileSync(join(repo, "sdk", "package.json"), "utf8")) as { version: string }).version;
  const name = `idealos-sdk-${version}`;
  const staging = join(out, name);
  rmSync(staging, { recursive: true, force: true });
  layout(staging, repo);
  const tarball = join(out, `${name}.tar.gz`);
  execFileSync("tar", ["-C", out, "-czf", tarball, name]);
  rmSync(staging, { recursive: true, force: true });
  return tarball;
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const out = resolve(process.argv[2] ?? join(REPO, "target", "sdk"));
  mkdirSync(out, { recursive: true });
  console.log(`packed ${pack(out)}`);
}
