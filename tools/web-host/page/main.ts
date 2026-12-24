// The web host's page: `/?app=clock` runs apps/clock with its test data,
// `&setup=edit` with screenshot-edit.json's instead, `&setup=none` with none,
// and `&theme=dark` (or `light`) in that theme rather than the browser's.
// With no app, a list of them.

import { loadIcons, setKeymap, setTheme } from "./compositor.ts";
import { MemDb } from "./db.ts";
import { makeBus } from "./services.ts";
import { toCss } from "./style.ts";

interface AppInfo {
  name: string;
  manifest: { id: string; name: string };
  main: string;
  assets: Record<string, string>;
  setups: string[];
  keymap: Record<string, string>;
}

const params = new URLSearchParams(location.search);
const appName = params.get("app");
const asked = params.get("theme");
/** `&theme=dark` or `light` shows that theme; left out, the browser's. */
const theme = asked === "dark" || asked === "light" ? asked : undefined;
setTheme(theme);
if (theme) document.documentElement.style.colorScheme = theme;

async function getJson<T>(url: string): Promise<T> {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${url}: ${r.status} ${await r.text()}`);
  return r.json() as Promise<T>;
}

/** Start the page's clock at `now`, moving on from there, as app-shot shows apps
 * at a fixed time: dates in the test data then read as they do in its pictures. */
function startClockAt(now: number) {
  const Real = Date;
  const offset = now - Real.now();
  class Shifted extends Real {
    constructor(...args: unknown[]) {
      if (args.length === 0) super(Real.now() + offset);
      else super(...(args as [string]));
    }
    static now() {
      return Real.now() + offset;
    }
  }
  globalThis.Date = Shifted as DateConstructor;
}

function header(info: AppInfo | null, setup: string) {
  const bar = document.getElementById("bar")!;
  const home = document.createElement("a");
  home.href = "/";
  home.textContent = "Apps";
  bar.append(home);
  if (!info) return;
  const name = document.createElement("strong");
  name.textContent = info.manifest.name;
  bar.append(name);
  if (info.setups.length === 0) return;
  const label = document.createElement("label");
  label.textContent = "Test data ";
  const pick = document.createElement("select");
  for (const s of [...info.setups, "none"]) {
    const o = document.createElement("option");
    o.value = s;
    o.textContent = s === "default" ? "screenshot.json" : s === "none" ? "none" : s === "data" ? "--data file" : `screenshot-${s}.json`;
    pick.append(o);
  }
  pick.value = setup;
  pick.addEventListener("change", () => {
    params.set("setup", pick.value);
    location.search = params.toString();
  });
  label.append(pick);
  bar.append(label);
}

async function list() {
  header(null, "");
  const names = await getJson<string[]>("/__apps.json");
  const ul = document.createElement("ul");
  ul.className = "app-list";
  for (const n of names) {
    const li = document.createElement("li");
    const a = document.createElement("a");
    a.href = `/?app=${encodeURIComponent(n)}`;
    a.textContent = n;
    li.append(a);
    ul.append(li);
  }
  document.getElementById("desktop")!.append(ul);
}

/** The system's style sheet, under every app's. */
async function systemSheet() {
  const css = await (await fetch("/crates/compositor/src/system.css?raw")).text();
  const style = document.createElement("style");
  style.textContent = `@layer system {\n${toCss(css, undefined, theme)}\n}`;
  document.head.append(style);
}

async function run(name: string) {
  const info = await getJson<AppInfo>(`/__app/${encodeURIComponent(name)}.json`);
  const setup = params.get("setup") ?? info.setups[0] ?? "none";
  header(info, setup);
  const [seeded, global] = await Promise.all([
    setup === "none" ? Promise.resolve({ docs: [], now: null }) : getJson<{ docs: never[]; now: number | null }>(`/__setup/${name}/${setup}.json`),
    getJson<{ global: Record<string, string>; [k: string]: Record<string, string> }>("/__keymap.json"),
    loadIcons(),
    systemSheet(),
  ]);
  if (seeded.now !== null) startClockAt(seeded.now);
  setKeymap({ ...global.global, ...(global[`app:${info.manifest.id}`] ?? {}) }, info.keymap);
  const db = new MemDb();
  db.load(seeded.docs);
  const bus = makeBus({ db, desktop: document.getElementById("desktop")!, appId: info.manifest.id, appName: info.manifest.name, answers: {} });
  const g = globalThis as Record<string, unknown>;
  g.__idealos = bus;
  g.__IDEALOS_ASSETS__ = info.assets;
  // For poking at from the console: the database and the bus.
  g.webHost = { db, bus };
  await import(info.main);
}

(appName ? run(appName) : list()).catch((e) => {
  console.error(e);
  const p = document.createElement("pre");
  p.className = "failure";
  p.textContent = e instanceof Error ? `${e.message}\n${e.stack ?? ""}` : String(e);
  document.getElementById("desktop")!.append(p);
});
