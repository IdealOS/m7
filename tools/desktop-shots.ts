// Screenshots of whole desktops, several apps' windows arranged just so, to
// target/desktop-shots/NAME.png: one for each scene in tools/desktop-shots/
// (NAME.json). Each is captured by app-host's desktop-shot example, with the
// services standing in for a device, each app's screenshot.json documents and
// the scene's settings, windows and clicks (see
// crates/app-host/examples/desktop-shot/main.rs). The same scene gives the same
// picture every time: the clock, the snow and animated shaders stand still.
//
// A scene can ask for a video too, with `"video": {"seconds": 8, "fps": 30,
// "scale": 1.2}`: the same desktop with the snow and animated shaders moving,
// its frames rendered one by one (so no frame is dropped) and put together by
// ffmpeg into NAME.mp4 in the videos folder. The scale is the video's own (1.2
// makes a 1600x1000 scene 1920x1200); without one it's the pictures'.
//
// CI captures them into docs/screenshots/desktops/ on every push to main and
// commits the ones that changed, as it does the app shots, so that folder's
// history shows how the desktop evolved. Only CI writes there: a Mac renders a
// little differently from CI's software Vulkan. CI keeps the videos as the
// run's "desktop-videos" artifact rather than committing them, as they're big.
//
// Usage: node tools/desktop-shots.ts [--out DIR] [--videos DIR|none] [--scale S] [SCENE...]
// With no SCENE, all of them. Videos go to the pictures' folder unless
// --videos says where; `--videos none` makes none. `make desktop-shots` runs it.

import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

import { build } from "./build-app.ts";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SCENES = join(REPO, "tools", "desktop-shots");

export interface Options {
  out: string;
  /** Where videos go: the pictures' folder when null, none when "none". */
  videos: string | null;
  scale: string;
  scenes: string[];
}

export function parse(args: string[]): Options {
  const o: Options = { out: join("target", "desktop-shots"), videos: null, scale: "2", scenes: [] };
  for (let i = 0; i < args.length; i++) {
    const a = args[i]!;
    const value = () => {
      const v = args[++i];
      if (v === undefined) throw new Error(`${a} needs a value`);
      return v;
    };
    if (a === "--out") o.out = value();
    else if (a === "--videos") o.videos = value();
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

/** A scene's video: how long, how many frames a second, and at what scale. */
export interface Video {
  seconds: number;
  fps: number;
  scale: string | null;
}

/** The video `scene` asks for, if any, with its defaults filled in. */
export function videoOf(scene: { video?: unknown }): Video | null {
  const v = scene.video;
  if (v === undefined || v === null || v === false) return null;
  if (typeof v !== "object") throw new Error('"video" is {"seconds": ..., "fps": ..., "scale": ...}');
  const { seconds = 6, fps = 30, scale = null } = v as Record<string, unknown>;
  const positive = (n: unknown, what: string) => {
    if (typeof n !== "number" || !(n > 0)) throw new Error(`a video's ${what} is a number above 0`);
    return n;
  };
  return {
    seconds: positive(seconds, "seconds"),
    fps: positive(fps, "fps"),
    scale: scale === null ? null : String(positive(scale, "scale")),
  };
}

/** ffmpeg's arguments to put `frames` (frame-0000.png...) at `fps` into `out`:
 * H.264 that phones, browsers and social sites all play. */
export function ffmpegArgs(frames: string, fps: number, out: string): string[] {
  return [
    "-y", "-loglevel", "error", "-framerate", String(fps), "-i", join(frames, "frame-%04d.png"),
    // H.264 wants even sizes.
    "-vf", "pad=ceil(iw/2)*2:ceil(ih/2)*2",
    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "18", "-preset", "slow", "-movflags", "+faststart", out,
  ];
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
    console.error(`desktop-shots: ${(e as Error).message}\nusage: node tools/desktop-shots.ts [--out DIR] [--videos DIR|none] [--scale S] [SCENE...]`);
    process.exit(2);
  }
  execFileSync("cargo", ["build", "-q", "-p", "app-host", "--example", "desktop-shot"], { cwd: REPO, stdio: "inherit" });
  const shot = join(REPO, "target", "debug", "examples", "desktop-shot");
  mkdirSync(options.out, { recursive: true });
  const videos = options.videos === "none" ? null : (options.videos ?? options.out);
  const built = new Set<string>();
  const failed: string[] = [];
  for (const name of scenes) {
    const file = join(SCENES, `${name}.json`);
    const out = resolve(options.out, `${name}.png`);
    try {
      const scene = JSON.parse(readFileSync(file, "utf8"));
      const video = videoOf(scene);
      for (const app of appsIn(scene)) {
        const dir = join(REPO, "apps", app);
        if (!existsSync(join(dir, "package.json"))) throw new Error(`no app named ${app}`);
        if (!built.has(app)) build(dir);
        built.add(app);
      }
      const args = [file, out, "--scale", options.scale, "--apps", join(REPO, "apps")];
      execFileSync(shot, args, { cwd: REPO, stdio: ["ignore", "ignore", "inherit"], timeout: 120_000 });
      console.log(`${name}: ${relative(process.cwd(), out)}`);
      if (video && videos) {
        mkdirSync(videos, { recursive: true });
        const movie = resolve(videos, `${name}.mp4`);
        const frames = mkdtempSync(join(tmpdir(), `desktop-shots-${name}-`));
        try {
          const count = String(Math.round(video.seconds * video.fps));
          const scale = video.scale ?? options.scale;
          const frameArgs = [file, frames, "--scale", scale, "--apps", join(REPO, "apps"), "--frames", count, "--fps", String(video.fps)];
          execFileSync(shot, frameArgs, { cwd: REPO, stdio: ["ignore", "ignore", "inherit"], timeout: 1_800_000 });
          execFileSync("ffmpeg", ffmpegArgs(frames, video.fps, movie), { stdio: ["ignore", "inherit", "inherit"] });
        } finally {
          rmSync(frames, { recursive: true, force: true });
        }
        console.log(`${name}: ${relative(process.cwd(), movie)}`);
      }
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
