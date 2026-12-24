// How long apps take to load from their sources, and from an esbuild bundle of
// them, and the memory each takes:
//
//   node tools/load-bench.ts [--runs N] [--prepare] [APP...]
//
// It puts each app (all of apps/ unless some are named) both ways in
// target/load-bench/APP/: sources.json, as tools/build-app.ts makes it, and
// app.js, bundled with esbuild (from npx's cache, only for this comparison),
// then times them with crates/app-host/examples/load-bench.rs. --prepare stops
// before timing: copy target/load-bench and an aarch64 load-bench to a device to
// run it there.

import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

import { build, isRust, type Sources } from "./build-app.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = join(REPO, "target", "load-bench");

/** The app in `dir` bundled to `out`, as tools/build-app.ts did before apps ran from their sources. */
function bundle(dir: string, out: string) {
  const { assets } = JSON.parse(readFileSync(join(dir, "dist", "sources.json"), "utf8")) as Sources;
  execFileSync(
    "npx",
    [
      "--yes", "esbuild@0.28.2", join(dir, "src", "main.ts"),
      "--bundle", "--format=esm", "--target=es2022", "--log-level=warning",
      `--alias:@idealos/sdk=${join(REPO, "sdk", "src", "index.ts")}`,
      "--loader:.css=text", "--loader:.wgsl=text",
      `--define:__IDEALOS_ASSETS__=${JSON.stringify(assets)}`, `--outfile=${out}`,
    ],
    { stdio: ["ignore", "inherit", "inherit"] },
  );
}

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { runs: { type: "string", default: "5" }, prepare: { type: "boolean", default: false } },
});
const names = positionals.length > 0 ? positionals : readdirSync(join(REPO, "apps")).filter((n) => existsSync(join(REPO, "apps", n, "package.json")) && !isRust(join(REPO, "apps", n)));
rmSync(OUT, { recursive: true, force: true });
for (const name of names) {
  const dir = join(REPO, "apps", name);
  mkdirSync(join(OUT, name), { recursive: true });
  build(dir);
  copyFileSync(join(dir, "dist", "sources.json"), join(OUT, name, "sources.json"));
  bundle(dir, join(OUT, name, "app.js"));
}
console.log(`prepared ${names.length} apps in target/load-bench`);
if (!values.prepare) {
  execFileSync("cargo", ["run", "--release", "-q", "-p", "app-host", "--example", "load-bench", "--", "--runs", values.runs, OUT], { cwd: REPO, stdio: "inherit" });
}
