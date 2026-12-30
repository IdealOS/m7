// Screenshots of the apps, each window alone, to target/app-shots/NAME.png.
// Each app is built and captured by app-host's app-shot example, with the
// services standing in for a device and the documents and clicks in the app's
// screenshot.json, if it has one (see crates/app-host/examples/app-shot.rs).
// An app may have more pictures: screenshot-NAME.json gives APP-NAME.png.
// The same app gives the same picture every time.
//
// CI captures them into docs/screenshots/apps/ on every push to main and commits
// the ones that changed, so that folder's history is a record of how the apps
// looked. Only CI writes there: a Mac renders a little differently from CI's
// software Vulkan, so pictures from both would differ without the apps changing.
//
// Usage: node tools/app-shots.ts [--out DIR] [--scale S] [--theme light|dark] [APP...]
// With no APP, every app but the skipped ones below. `make app-shots` runs it.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { build, codeFile } from "./build-app.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");

/** Apps left out unless named: the web browser needs Servo's browser-host,
 * which app-shot doesn't run; and Mandelbrot shows how long its picture took,
 * which is different every time. */
export const SKIPPED = ["mandelbrot", "web"];

export interface Options {
  out: string;
  scale: string;
  theme: "light" | "dark";
  apps: string[];
}

export function parse(args: string[]): Options {
  const o: Options = { out: join("target", "app-shots"), scale: "2", theme: "light", apps: [] };
  for (let i = 0; i < args.length; i++) {
    const a = args[i]!;
    const value = () => {
      const v = args[++i];
      if (v === undefined) throw new Error(`${a} needs a value`);
      return v;
    };
    if (a === "--out") o.out = value();
    else if (a === "--scale") o.scale = value();
    else if (a === "--theme") {
      const t = value();
      if (t !== "light" && t !== "dark") throw new Error("--theme is light or dark");
      o.theme = t;
    } else if (a.startsWith("--")) throw new Error(`unknown option ${a}`);
    else o.apps.push(a);
  }
  return o;
}

/** The apps to capture: the ones `asked` for (each must be one of `all`), or
 * with none asked for, all but the skipped ones, sorted. */
export function chosen(all: string[], asked: string[]): string[] {
  const unknown = asked.filter((a) => !all.includes(a));
  if (unknown.length > 0) throw new Error(`no app named ${unknown.join(", ")}`);
  return asked.length > 0 ? asked : all.filter((a) => !SKIPPED.includes(a)).sort();
}

/** An app's pictures, from the setup files in its folder (`files`): APP.png
 * (with screenshot.json, if there is one) and APP-NAME.png for each
 * screenshot-NAME.json. */
export function shotsOf(app: string, files: string[]): { name: string; setup?: string }[] {
  const main = files.includes("screenshot.json") ? { name: app, setup: "screenshot.json" } : { name: app };
  const more = files
    .map((f) => /^screenshot-([a-z0-9-]+)\.json$/.exec(f)?.[1])
    .filter((v): v is string => v !== undefined)
    .sort()
    .map((v) => ({ name: `${app}-${v}`, setup: `screenshot-${v}.json` }));
  return [main, ...more];
}

/** The app a setup file (its text) opens behind the one captured, if any. */
export function behindOf(setup: string): string | undefined {
  return (JSON.parse(setup) as { behind?: { app?: string } }).behind?.app;
}

/** The apps in apps/: the folders with a package.json. */
function appNames(): string[] {
  const dir = join(REPO, "apps");
  return readdirSync(dir).filter((n) => existsSync(join(dir, n, "package.json")));
}

if (import.meta.url === `file://${process.argv[1]}`) {
  let options: Options;
  let apps: string[];
  try {
    options = parse(process.argv.slice(2));
    apps = chosen(appNames(), options.apps);
  } catch (e) {
    console.error(`app-shots: ${(e as Error).message}\nusage: node tools/app-shots.ts [--out DIR] [--scale S] [--theme light|dark] [APP...]`);
    process.exit(2);
  }
  // Mail's HTML emails are read by maild's html-worker, and PDFs by pdfd's
  // pdf-worker, which app-shot finds beside it.
  execFileSync("cargo", ["build", "-q", "-p", "app-host", "--example", "app-shot", "-p", "maild", "--bin", "html-worker", "-p", "pdfd", "--bin", "pdf-worker"], {
    cwd: REPO,
    stdio: "inherit",
  });
  const shot = join(REPO, "target", "debug", "examples", "app-shot");
  mkdirSync(options.out, { recursive: true });
  const failed: string[] = [];
  for (const app of apps) {
    const dir = join(REPO, "apps", app);
    build(dir);
    for (const { name, setup } of shotsOf(app, readdirSync(dir))) {
      const out = join(options.out, `${name}.png`);
      const args = [codeFile(dir)!, out, "--scale", options.scale, "--theme", options.theme];
      if (setup) {
        args.push("--setup", join(dir, setup));
        // The app it opens behind needs building too.
        const behind = behindOf(readFileSync(join(dir, setup), "utf8"));
        if (behind) build(join(REPO, "apps", behind));
      }
      try {
        // The same language and time zone everywhere, so dates read the same on
        // any machine (CI runs in UTC).
        const env = { ...process.env, TZ: "UTC", LANG: "en_US.UTF-8", LC_ALL: "", LC_MESSAGES: "" };
        execFileSync(shot, args, { stdio: ["ignore", "ignore", "inherit"], timeout: 90_000, env });
        console.log(`${name}: ${relative(process.cwd(), out)}`);
      } catch {
        console.error(`${name}: failed`);
        failed.push(name);
      }
    }
  }
  if (failed.length > 0) {
    console.error(`app-shots: ${failed.join(", ")} failed`);
    process.exit(1);
  }
}
