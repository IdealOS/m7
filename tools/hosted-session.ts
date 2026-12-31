// Sets up the private desktop tools/run-hosted runs under session, as the device
// does, so the top bar's app menu can list and launch apps:
//
//   node tools/hosted-session.ts DIR [--no-autostart] [--demo LIBRARY] [--web BROWSER_HOST] [APP...]
//
// It builds every app in apps/ whose bundle is older than its sources or the SDK,
// links each into DIR/apps for `app-host --install` (installed apps are what the
// menu lists), with autostart on for the APPs named and off for the rest (off for
// all with --no-autostart: run-hosted's watchers launch the APPs instead), and
// writes DIR/session.conf: busd, permd, dbd, audiod, maild --fake, btd --fake, pdfd, printd, videod, feedd, weatherd, zimd, weblited, speechd, synthd, schedd, spelld, remoted, computersd, modeld, secretsd, passwordsd, sociald, importd,
// browser-host (the web service, with --web: the binary run-hosted built) and the
// compositor, each with the bus connection session makes for it, and devd, which
// saves the Inspector's edits into this repository's apps. With --demo, importd
// too, allowed to import from LIBRARY (the demo library demo-content writes).
// session then answers the menu's `launch` by running `app-host --app ID`.

import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, symlinkSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { build, codeFile, type Manifest } from "./build-app.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/**
 * session.conf for the private desktop. session splits lines on whitespace, so
 * no path may contain any. The compositor runs through tools/hosted-compositor,
 * which stops session when the window closes, and so everything it started.
 * devd runs ui-save with `node`, this Node unless told otherwise, since session's
 * PATH may not find one.
 */
export function sessionConf(repo: string, dir: string, node: string = process.execPath, demo?: string, web?: string): string {
  const bin = join(repo, "target", "debug");
  for (const path of [bin, dir, node, ...(demo ? [demo] : []), ...(web ? [web] : [])]) {
    if (/\s/.test(path)) throw new Error(`session.conf can't hold a path with spaces: ${path}`);
  }
  return [
    "# Written by tools/hosted-session.ts for tools/run-hosted.",
    `log ${join(dir, "session.log")}`,
    `bus         always  bus=broker  ${bin}/busd`,
    // Grants before the services that enforce them, as on the device.
    `perm        always  bus=system  ${bin}/permd`,
    `db          always  bus=system  ${bin}/dbd`,
    `audio       always  bus=system  ${bin}/audiod`,
    `mail        always  bus=system  ${bin}/maild --fake`,
    // Made-up friends to chat with, for the Chat app.
    `chat-dummy  always  bus=system  ${bin}/chatd-dummy`,
    // The messages of a Mac, through computersd: none until it's turned on.
    `chat-imessage always bus=system  ${bin}/chatd-imessage`,
    // Real Matrix accounts, added in Settings: their stores in DIR/chat-matrix, their
    // sign-ins in DIR/secrets.
    `chat-matrix always  bus=system  ${bin}/chatd-matrix --state ${join(dir, "chat-matrix")}`,
    // Pretend Bluetooth devices, for Settings.
    `bluetooth   always  bus=system  ${bin}/btd --fake`,
    // Its worker, pdf-worker, is beside it.
    `pdf         always  bus=system  ${bin}/pdfd`,
    // Printing on the network's printers, drawn by the same pdf-worker;
    // page-worker, beside it, makes PDFs of apps' pages.
    `print       always  bus=system  ${bin}/printd`,
    // Facts about videos, and cutting them. There's no decoder here, so no picture.
    `video       always  bus=system  ${bin}/videod`,
    // Feeds, fetched from the web by its net-fetch, beside it.
    `feed        always  bus=system  ${bin}/feedd`,
    // The weather, fetched by the same net-fetch.
    `weather     always  bus=system  ${bin}/weatherd`,
    // Offline wikis: the ZIM archives put in ~/.local/share/moxon/zim (with
    // none there, the Wiki app says how to add one).
    `zim         always  bus=system  ${bin}/zimd`,
    // Simple web pages, for the Web Lite app.
    `weblite     always  bus=system  ${bin}/weblited`,
    // Text to speech, with the voices tools/install-voices --local put in
    // ~/.local/share/moxon/voices (it lists none installed without them).
    `speech      always  bus=system  ${bin}/speechd`,
    // Synthesized sounds, played through audiod.
    `synth       always  bus=system  ${bin}/synthd`,
    // Wakeups for apps, kept in DIR/sched.
    `sched       always  bus=system  ${bin}/schedd --state ${join(dir, "sched")}`,
    // Spelling: American English, and any dictionaries put in DIR/dictionaries.
    `spell       always  bus=system  ${bin}/spelld --state ${join(dir, "dictionaries")}`,
    // Files on other machines over SSH; servers kept in DIR/remote.
    `remote      always  bus=system  ${bin}/remoted --state ${join(dir, "remote")}`,
    // Other computers' mouse and keyboard: off, and there's no backup service here for
    // turning it on with. Kept in DIR/computers.
    `computers   always  bus=system  ${bin}/computersd --state ${join(dir, "computers")}`,
    // On-device models: OCR for scanned PDFs by its ocr-worker, beside it, with the
    // models tools/install-ocr-models --local put in ~/.local/share/moxon/models
    // (without them, scans wait); chat with the language model in its llm/
    // directory, through llm-worker and the libidealos-llm run-hosted builds.
    `model       always  bus=system  ${bin}/modeld`,
    // Secrets, sealed in DIR/secrets (not the user's ~/.local/share, which a
    // fresh hosted directory shouldn't share), for sociald's sign-ins.
    `secrets     always  bus=system  ${bin}/secretsd --dir ${join(dir, "secrets")}`,
    // The password vault, likewise in DIR/passwords.
    `passwords   always  bus=system  ${bin}/passwordsd --dir ${join(dir, "passwords")}`,
    // Social accounts on the real Bluesky, signed in with secretsd as on the device.
    `social      always  bus=system  ${bin}/sociald`,
    // The web service (Servo), for the Web app: browser-host built for this Mac,
    // outside the workspace. Without it the Web app can't open a page.
    ...(web ? [`web         always  bus=system  ${web}`] : []),
    // Imports, and the computers and shares Files shows, mounted with this
    // Mac's own SMB client. Shares and scratch files (thumbnails on their way
    // to the database) go in DIR: the default, /run/moxon/import, can't be
    // made on a Mac. Demo mode also imports from the demo library's folder;
    // its music is made up, so no covers are looked up online.
    demo
      ? `import      always  bus=system  ${bin}/importd --dir ${demo} --mounts ${join(dir, "import")} --covers off`
      : `import      always  bus=system  ${bin}/importd --mounts ${join(dir, "import")}`,
    // Only here, never on the device: it writes into the repository's apps.
    `dev         always  bus=system  ${bin}/devd --repo ${repo} --node ${node}`,
    `compositor  never   bus=system  ${repo}/tools/hosted-compositor ${bin}/compositor --inject`,
    "",
  ].join("\n");
}

/** The manifest app-host installs: the app's own, with autostart as asked. */
export function hostedManifest(m: Manifest, autostart: boolean): Manifest {
  return { ...m, autostart };
}

/** The newest modification time of a file, or of any file under a directory (0: none). */
function newest(path: string): number {
  const s = statSync(path, { throwIfNoEntry: false });
  if (!s) return 0;
  if (!s.isDirectory()) return s.mtimeMs;
  let latest = 0;
  for (const name of readdirSync(path)) {
    if (name === "node_modules" || name === "dist") continue;
    latest = Math.max(latest, newest(join(path, name)));
  }
  return latest;
}

/** Whether the app in `dir` needs building: not built, or sources newer than the build. */
export function stale(dir: string, sdk: string): boolean {
  const built = Math.min(newest(codeFile(dir) ?? ""), newest(join(dir, "dist", "manifest.json")));
  if (built === 0) return true;
  return Math.max(newest(join(dir, "src")), newest(join(dir, "assets")), newest(join(dir, "package.json")), newest(join(dir, "Cargo.toml")), newest(sdk)) > built;
}

/** Every app folder in `apps` (one with a package.json), sorted. */
export function appNames(apps: string): string[] {
  return readdirSync(apps)
    .filter((name) => statSync(join(apps, name, "package.json"), { throwIfNoEntry: false })?.isFile())
    .sort();
}

/** What the command line asks for. */
export interface Args {
  dir: string;
  named: string[];
  /** Whether the APPs named autostart; false when something else launches them. */
  autostart: boolean;
  /** The demo library's folder, for importd (--demo). */
  demo?: string;
  /** browser-host, the web service (--web). */
  web?: string;
}

/** `DIR [--no-autostart] [--demo LIBRARY] [--web BROWSER_HOST] [APP...]`, or undefined for a bad command line. */
export function parseArgs(argv: string[]): Args | undefined {
  const rest = [...argv];
  /** The value of `flag` taken out of `rest`: undefined if absent, null if it has none. */
  const option = (flag: string): string | undefined | null => {
    const at = rest.indexOf(flag);
    if (at < 0) return undefined;
    const value = rest[at + 1];
    if (!value || value.startsWith("-")) return null;
    rest.splice(at, 2);
    return value;
  };
  const demo = option("--demo");
  const web = option("--web");
  if (demo === null || web === null) return undefined;
  const autostart = !rest.includes("--no-autostart");
  const [dir, ...named] = rest.filter((a) => a !== "--no-autostart");
  if (!dir || dir.startsWith("-") || named.some((a) => a.startsWith("-"))) return undefined;
  return { dir, named, autostart, ...(demo === undefined ? {} : { demo }), ...(web === undefined ? {} : { web }) };
}

/** Builds what's stale and stages every app under `dir/apps`, autostarting those `named` if `autostart`. */
function stageApps(dir: string, named: string[], autostart: boolean): void {
  const apps = join(REPO, "apps");
  const all = appNames(apps);
  const missing = named.filter((n) => !all.includes(n));
  if (missing.length > 0) throw new Error(`No app ${missing.map((n) => `apps/${n}`).join(", ")}`);
  const sdk = join(REPO, "sdk", "src");
  const out = join(dir, "apps");
  rmSync(out, { recursive: true, force: true });
  for (const name of all) {
    const src = join(apps, name);
    if (stale(src, sdk)) {
      build(src);
      console.log(`built apps/${name}`);
    }
    const m = JSON.parse(readFileSync(join(src, "dist", "manifest.json"), "utf8")) as Manifest;
    mkdirSync(join(out, name), { recursive: true });
    writeFileSync(join(out, name, "manifest.json"), JSON.stringify(hostedManifest(m, autostart && named.includes(name)), null, 2) + "\n");
    const code = codeFile(src)!;
    symlinkSync(code, join(out, name, basename(code)));
    // The images it ships with, which installing stores as blobs.
    if (existsSync(join(src, "dist", "assets"))) symlinkSync(join(src, "dist", "assets"), join(out, name, "assets"));
  }
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const args = parseArgs(process.argv.slice(2));
  if (!args) {
    console.error("usage: node tools/hosted-session.ts DIR [--no-autostart] [--demo LIBRARY] [--web BROWSER_HOST] [APP...]");
    process.exit(2);
  }
  try {
    const out = resolve(args.dir);
    mkdirSync(out, { recursive: true });
    writeFileSync(join(out, "session.conf"), sessionConf(REPO, out, process.execPath, args.demo && resolve(args.demo), args.web && resolve(args.web)));
    stageApps(out, args.named, args.autostart);
  } catch (e) {
    console.error(e instanceof Error ? e.message : e);
    process.exit(1);
  }
}
