// Screenshots of whole desktops, several apps' windows arranged just so, to
// target/desktop-shots/NAME.png: one for each scene in tools/desktop-shots/
// (NAME.json). Each is captured by app-host's desktop-shot example, with the
// services standing in for a device, each app's screenshot.json documents and
// the scene's settings, windows and clicks (see
// crates/app-host/examples/desktop-shot.rs). The same scene gives the same
// picture every time: the clock, the snow and animated shaders stand still.
//
// CI captures them into docs/screenshots/desktops/ on every push to main and
// commits the ones that changed, as it does the app shots, so that folder's
// history shows how the desktop evolved. Only CI writes there: a Mac renders a
// little differently from CI's software Vulkan.
//
// Usage: node tools/desktop-shots.ts [--out DIR] [--scale S] [SCENE...]
// With no SCENE, all of them. `make desktop-shots` runs it.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { build } from "./build-app.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCENES = join(REPO, "tools", "desktop-shots");

export interface Options {
  out: string;
  scale: string;
  scenes: string[];
}

export function parse(args: string[]): Options {
  const o: Options = { out: join("target", "desktop-shots"), scale: "2", scenes: [] };
  for (let i = 0; i < args.length; i++) {
    const a = args[i]!;
    const value = () => {
      const v = args[++i];
      if (v === undefined) throw new Error(`${a} needs a value`);
      return v;
    };
    if (a === "--out") o.out = value();
    else if (a === "--scale") o.scale = value();
    else if (a.startsWith("--")) throw new Error(`unknown option ${a}`);
    else o.scenes.push(a);
  }
  return o;
}

/** The scenes to capture: the ones `asked` for (each must be one of `all`), or
 * with none asked for, all of them, sorted. */
export function chosen(all: string[], asked: string[]): string[] {
  const unknown = asked.filter((a) => !all.includes(a));
  if (unknown.length > 0) throw new Error(`no scene named ${unknown.join(", ")}`);
  return asked.length > 0 ? asked : [...all].sort();
}

/** The apps a scene's windows show, each once, in order. */
export function appsIn(scene: { windows?: { app?: unknown }[] }): string[] {
  const apps = (scene.windows ?? []).map((w) => w.app).filter((a): a is string => typeof a === "string");
  return [...new Set(apps)];
}

/** The scenes in tools/desktop-shots/. */
function sceneNames(): string[] {
  return readdirSync(SCENES)
    .filter((n) => n.endsWith(".json"))
    .map((n) => n.slice(0, -".json".length));
}

if (import.meta.url === `file://${process.argv[1]}`) {
  let options: Options;
  let scenes: string[];
  try {
    options = parse(process.argv.slice(2));
    scenes = chosen(sceneNames(), options.scenes);
  } catch (e) {
    console.error(`desktop-shots: ${(e as Error).message}\nusage: node tools/desktop-shots.ts [--out DIR] [--scale S] [SCENE...]`);
    process.exit(2);
  }
  execFileSync("cargo", ["build", "-q", "-p", "app-host", "--example", "desktop-shot"], { cwd: REPO, stdio: "inherit" });
  const shot = join(REPO, "target", "debug", "examples", "desktop-shot");
  mkdirSync(options.out, { recursive: true });
  const built = new Set<string>();
  const failed: string[] = [];
  for (const name of scenes) {
    const file = join(SCENES, `${name}.json`);
    const out = resolve(options.out, `${name}.png`);
    try {
      for (const app of appsIn(JSON.parse(readFileSync(file, "utf8")))) {
        const dir = join(REPO, "apps", app);
        if (!existsSync(join(dir, "package.json"))) throw new Error(`no app named ${app}`);
        if (!built.has(app)) build(dir);
        built.add(app);
      }
      const args = [file, out, "--scale", options.scale, "--apps", join(REPO, "apps")];
      execFileSync(shot, args, { cwd: REPO, stdio: ["ignore", "ignore", "inherit"], timeout: 120_000 });
      console.log(`${name}: ${relative(process.cwd(), out)}`);
    } catch (e) {
      console.error(`${name}: failed${e instanceof Error && !("status" in e) ? ` (${e.message})` : ""}`);
      failed.push(name);
    }
  }
  if (failed.length > 0) {
    console.error(`desktop-shots: ${failed.join(", ")} failed`);
    process.exit(1);
  }
}
