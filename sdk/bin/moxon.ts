#!/usr/bin/env node
// The SDK's command line: make, build, check and install an app.
//
//   node sdk/bin/moxon.ts create DIR [--template window|list] [--id ID] [--name NAME]
//   node sdk/bin/moxon.ts build [DIR]
//   node sdk/bin/moxon.ts check [DIR]
//   node sdk/bin/moxon.ts install [DIR] [--socket PATH] [--watch]
//   node sdk/bin/moxon.ts install [DIR] --device HOST [--port N] [--user U] [--key FILE] [--known-hosts FILE]
//
// It works the same in the Moxon repository and in the SDK download, which keeps
// the repository's layout (sdk/ and tools/build-app.ts side by side). See
// docs/sdk/cli.md.

import { execFileSync, spawn, spawnSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { basename, dirname, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

import { build } from "../../tools/build-app.ts";

/** The SDK download's top folder, or the repository's. */
export const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const SDK = join(ROOT, "sdk");
const TEMPLATES = join(SDK, "templates");

const USAGE = `usage: moxon COMMAND [...]

  create DIR [--template window|list] [--id ID] [--name NAME]
                     make a new app in DIR from a template (window by default)
  build [DIR]        gather the app's sources into DIR/dist (sources.json, manifest.json, assets)
  check [DIR]        type-check the app and its tests, and run the tests
  install [DIR] [--socket PATH] [--watch]
                     build, then install and launch it with osctl on this computer
                     (--watch: again whenever its files change)
  install [DIR] --device HOST [--port N] [--user U] [--key FILE] [--known-hosts FILE]
                     build, copy it to a device over ssh and install it there

DIR is the current folder if left out. osctl is found as $MOXON_OSCTL, or on PATH.`;

/** Positional arguments and --flags (a flag takes the next word unless it's boolean). */
export function parseArgs(args: string[], booleans: string[] = []): { rest: string[]; flags: Record<string, string> } {
  const rest: string[] = [];
  const flags: Record<string, string> = {};
  for (let i = 0; i < args.length; i++) {
    const a = args[i];
    if (!a.startsWith("--")) {
      rest.push(a);
      continue;
    }
    const name = a.slice(2);
    if (booleans.includes(name)) flags[name] = "yes";
    else if (i + 1 < args.length) flags[name] = args[++i];
    else throw new Error(`--${name} needs a value`);
  }
  return { rest, flags };
}

/** "my-notes" or "My Notes" as words: ["my", "notes"]. */
function words(s: string): string[] {
  return s
    .replace(/([a-z])([A-Z])/g, "$1 $2")
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((w) => w.toLowerCase());
}

/** What a new app is called, from its folder's name unless told. */
export function names(dir: string, id?: string, name?: string): { id: string; name: string; pkg: string; type: string } {
  const w = words(basename(resolve(dir)));
  if (w.length === 0) throw new Error(`can't make an app name from "${dir}"; give --name and --id`);
  const title = name ?? w.map((x) => x[0].toUpperCase() + x.slice(1)).join(" ");
  const pascal = words(title)
    .map((x) => x[0].toUpperCase() + x.slice(1))
    .join("");
  return {
    id: id ?? `org.example.${w.join("-")}`,
    name: title,
    pkg: w.join("-"),
    // The list template's document type: types are shared by every app, so
    // it's named after the app.
    type: `${pascal}Item`,
  };
}

/** `to` as `from` should name it in a tsconfig: relative when they share a
 * top folder (so the pair can move together), else absolute. */
export function pathFrom(from: string, to: string): string {
  const top = (p: string) => resolve(p).split("/")[1];
  return top(from) === top(to) ? relative(resolve(from), to).split("\\").join("/") : resolve(to);
}

/** tsconfig.json for an app in `dir`, pointing at this SDK. */
export function tsconfig(dir: string, sdk: string = SDK): string {
  const rel = (p: string) => pathFrom(dir, p);
  return (
    JSON.stringify(
      {
        extends: rel(join(sdk, "tsconfig.json")),
        compilerOptions: { paths: { "moxonkit": [rel(join(sdk, "src", "index.ts"))] } },
        include: ["src", rel(join(sdk, "app-env.d.ts"))],
      },
      null,
      2,
    ) + "\n"
  );
}

/** test/tsconfig.json: the app's settings, with Node's types for node:test. */
export function testTsconfig(testDir: string, sdk: string = SDK): string {
  // Only the tests: tsc follows their imports into src/, and Node's types
  // (setTimeout giving a Timeout) don't meet app code they don't test.
  const include = [".", pathFrom(testDir, join(sdk, "app-env.d.ts"))];
  return JSON.stringify({ extends: "../tsconfig.json", compilerOptions: { types: ["node"] }, include }, null, 2) + "\n";
}

function create(args: string[]) {
  const { rest, flags } = parseArgs(args);
  if (rest.length !== 1) throw new Error("usage: moxon create DIR [--template window|list] [--id ID] [--name NAME]");
  const dir = resolve(rest[0]);
  const template = flags.template ?? "window";
  const from = join(TEMPLATES, template);
  if (!existsSync(from)) throw new Error(`no template "${template}"; there are: ${readdirSync(TEMPLATES).join(", ")}`);
  if (existsSync(dir) && readdirSync(dir).length > 0) throw new Error(`${dir} isn't empty`);
  const n = names(dir, flags.id, flags.name);
  copyTemplate(from, dir, { ID: n.id, NAME: n.name, PKG: n.pkg, TYPE: n.type });
  writeFileSync(join(dir, "tsconfig.json"), tsconfig(dir));
  if (existsSync(join(dir, "test"))) writeFileSync(join(dir, "test", "tsconfig.json"), testTsconfig(join(dir, "test")));
  // In the download, the moxon script at its top; in the repository, node and the script.
  const script = join(ROOT, "moxon");
  const cli = existsSync(script) ? pathFrom(process.cwd(), script) : `node ${pathFrom(process.cwd(), join(SDK, "bin", "moxon.ts"))}`;
  console.log(`made ${n.name} (${n.id}) in ${rest[0]} from the ${template} template.
Next:
  ${cli} check ${rest[0]}
  ${cli} install ${rest[0]} --watch`);
}

/** Copy a template, filling in {{NAME}}-style placeholders in its text files. */
function copyTemplate(from: string, to: string, values: Record<string, string>) {
  mkdirSync(to, { recursive: true });
  for (const entry of readdirSync(from)) {
    const src = join(from, entry);
    const dst = join(to, entry === "gitignore" ? ".gitignore" : entry);
    if (statSync(src).isDirectory()) copyTemplate(src, dst, values);
    else if (/\.(ts|json|css|md|html)$|^gitignore$/.test(entry)) {
      writeFileSync(dst, readFileSync(src, "utf8").replace(/\{\{(\w+)\}\}/g, (m, k: string) => values[k] ?? m));
    } else cpSync(src, dst);
  }
}

function buildApp(dir: string) {
  const m = build(dir);
  console.log(`built ${m.id} -> ${relative(process.cwd(), join(dir, "dist")) || "dist"}/sources.json`);
  return m;
}

function check(dir: string) {
  // TypeScript and Node's types come from npx's cache, so the app needs no
  // node_modules. The same as each app's check script in the repository.
  const tests = existsSync(join(dir, "test")) ? readdirSync(join(dir, "test")).filter((f) => f.endsWith(".test.ts")) : [];
  const tsc = `types="$(dirname "$(dirname "$(command -v tsc)")")/@types"; tsc -p . ${tests.length > 0 ? '&& tsc -p test --typeRoots "$types"' : ""}`;
  run("npx", ["--yes", "-p", "typescript@5.9", "-p", "@types/node@26", "sh", "-c", tsc], dir);
  // resolve-sdk.ts lets the tests import moxonkit from this SDK.
  const hooks = pathToFileURL(join(SDK, "bin", "resolve-sdk.ts")).href;
  if (tests.length > 0) run(process.execPath, ["--import", hooks, "--test", ...tests.map((t) => join("test", t))], dir);
  else console.log("type-checked; no tests in test/");
}

function run(cmd: string, args: string[], cwd: string) {
  const r = spawnSync(cmd, args, { cwd, stdio: "inherit" });
  if (r.error) throw r.error;
  if (r.status !== 0) process.exit(r.status ?? 1);
}

function osctl(): string {
  // IDEALOS_OSCTL is its name before SDK 0.2.
  return process.env.MOXON_OSCTL ?? process.env.IDEALOS_OSCTL ?? "osctl";
}

/** The newest change to the files a build reads. */
function newest(dir: string): number {
  let t = 0;
  const walk = (p: string) => {
    if (!existsSync(p)) return;
    const s = statSync(p);
    if (s.isDirectory()) for (const e of readdirSync(p)) walk(join(p, e));
    else t = Math.max(t, s.mtimeMs);
  };
  for (const p of ["package.json", "src", "assets", "help"]) walk(join(dir, p));
  walk(join(SDK, "src"));
  return t;
}

function install(args: string[]) {
  const { rest, flags } = parseArgs(args, ["watch"]);
  const dir = resolve(rest[0] ?? ".");
  if (flags.device) return installOnDevice(dir, flags);
  buildApp(dir);
  const socket = flags.socket ? ["--socket", flags.socket] : [];
  if (!flags.watch) {
    run(osctl(), [...socket, "app", "install", join(dir, "dist")], dir);
    return;
  }
  // osctl watches dist/ and reinstalls when it changes; this rebuilds dist/
  // when the sources change.
  const child = spawn(osctl(), [...socket, "app", "install", "--watch", join(dir, "dist")], { stdio: "inherit" });
  child.on("exit", (code) => process.exit(code ?? 0));
  let seen = newest(dir);
  setInterval(() => {
    const now = newest(dir);
    if (now === seen) return;
    seen = now;
    try {
      buildApp(dir);
    } catch (e) {
      console.error(e instanceof Error ? e.message : e);
    }
  }, 500);
}

/** The ssh command and its options for a device. */
export function sshArgs(flags: Record<string, string>): string[] {
  const args = ["-o", "BatchMode=yes"];
  if (flags.port) args.push("-p", flags.port);
  if (flags.key) args.push("-i", flags.key);
  // A device reflashed with a new host key: the image's known_hosts, not ~/.ssh's.
  if (flags["known-hosts"]) args.push("-o", `UserKnownHostsFile=${flags["known-hosts"]}`);
  args.push(`${flags.user ?? "root"}@${flags.device}`);
  return args;
}

function installOnDevice(dir: string, flags: Record<string, string>) {
  const m = buildApp(dir);
  // The sources and assets go to a scratch folder on the device, which osctl
  // stores in the database as it installs; then the folder goes.
  const remote = `/tmp/moxon-install-${m.id}`;
  const tar = execFileSync("tar", ["-C", join(dir, "dist"), "--exclude", "app.js.map", "-cf", "-", "."]);
  // The scratch folder goes whether or not the install worked.
  const script = `rm -rf ${remote} && mkdir -p ${remote} && tar -C ${remote} -xf - && osctl app install ${remote}; s=$?; rm -rf ${remote}; exit $s`;
  const r = spawnSync("ssh", [...sshArgs(flags), script], { input: tar, stdio: ["pipe", "inherit", "inherit"] });
  if (r.error) throw r.error;
  if (r.status !== 0) process.exit(r.status ?? 1);
}

function main(argv: string[]) {
  const [cmd, ...args] = argv;
  switch (cmd) {
    case "create":
      return create(args);
    case "build":
      return void buildApp(resolve(parseArgs(args).rest[0] ?? "."));
    case "check":
      return check(resolve(parseArgs(args).rest[0] ?? "."));
    case "install":
      return install(args);
    case undefined:
    case "help":
    case "--help":
    case "-h":
      console.log(USAGE);
      return;
    default:
      console.error(`moxon: no command "${cmd}"\n\n${USAGE}`);
      process.exit(2);
  }
}

if (import.meta.url === `file://${process.argv[1]}` || process.argv[1]?.endsWith("/moxon.ts")) {
  try {
    main(process.argv.slice(2));
  } catch (e) {
    console.error(`moxon: ${e instanceof Error ? e.message : e}`);
    process.exit(1);
  }
}
