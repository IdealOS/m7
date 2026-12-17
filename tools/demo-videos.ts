// Demo videos of the apps, to target/demos/NAME.mp4: one for each scene in
// tools/demos/ (NAME.json). Each scene sets up a desktop as tools/desktop-shots/
// does, with stand-in services and made-up documents, then says what to film:
// clicks, drags, typing, captions (see
// crates/app-host/examples/desktop-shot/main.rs). Nothing of this machine is in
// them, and filming one again after the app changes gives the same take.
//
// Usage: node tools/demo-videos.ts [--out DIR] [SCENE...]
// With no SCENE, all of them. Needs ffmpeg. `make demo-videos` runs it.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { build } from "./build-app.ts";
import { appsIn, chosen } from "./desktop-shots.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCENES = join(REPO, "tools", "demos");

export interface Options {
  out: string;
  scenes: string[];
}

export function parse(args: string[]): Options {
  const o: Options = { out: join("target", "demos"), scenes: [] };
  for (let i = 0; i < args.length; i++) {
    const a = args[i]!;
    if (a === "--out") {
      const v = args[++i];
      if (v === undefined) throw new Error("--out needs a value");
      o.out = v;
    } else if (a.startsWith("--")) throw new Error(`unknown option ${a}`);
    else o.scenes.push(a);
  }
  return o;
}

/** The scenes in tools/demos/. */
export function sceneNames(): string[] {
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
    console.error(`demo-videos: ${(e as Error).message}\nusage: node tools/demo-videos.ts [--out DIR] [SCENE...]`);
    process.exit(2);
  }
  // Optimized, to keep up with 60 frames a second; html-worker reads Mail's HTML.
  const crates = ["-p", "app-host", "--example", "desktop-shot", "-p", "maild", "--bin", "html-worker"];
  execFileSync("cargo", ["build", "-q", "--release", ...crates], { cwd: REPO, stdio: "inherit" });
  const shot = join(REPO, "target", "release", "examples", "desktop-shot");
  mkdirSync(options.out, { recursive: true });
  const built = new Set<string>();
  const failed: string[] = [];
  for (const name of scenes) {
    const file = join(SCENES, `${name}.json`);
    const out = resolve(options.out, `${name}.mp4`);
    try {
      for (const app of appsIn(JSON.parse(readFileSync(file, "utf8")))) {
        const dir = join(REPO, "apps", app);
        if (!existsSync(join(dir, "package.json"))) throw new Error(`no app named ${app}`);
        if (!built.has(app)) build(dir);
        built.add(app);
      }
      // In UTC, so the clock and the mail's times are the same wherever it's filmed.
      const env = { ...process.env, TZ: "UTC" };
      execFileSync(shot, [file, out, "--apps", join(REPO, "apps")], { cwd: REPO, env, stdio: ["ignore", "ignore", "inherit"], timeout: 1_800_000 });
      console.log(`${name}: ${relative(process.cwd(), out)}`);
    } catch (e) {
      console.error(`${name}: failed${e instanceof Error && !("status" in e) ? ` (${e.message})` : ""}`);
      failed.push(name);
    }
  }
  if (failed.length > 0) {
    console.error(`demo-videos: ${failed.join(", ")} failed`);
    process.exit(1);
  }
}
