// Help pages: HTML files in the app's help/ folder, which tools/build-app.ts
// ships as assets named `help-` and their name. `openHelp()` shows them in a
// window of their own, starting at index.html; links between them go from page
// to page, Back goes back, and pictures they show by a relative path (such as
// `<img src="compose.png">`, a file in help/ too) are drawn from their assets.
// A button `<button command="--copy" commandfor="ID">` copies the text of the
// element with that id, such as a code sample; other custom commands go to the
// app's `commands`.
// Links out of help open what they name: `app:terminal` starts that app,
// `settings:bluetooth` opens that section of Settings, and web addresses open
// in Web (the app needs `service:session` for those).
//
//   button({ label: "Help", onClick: () => openHelp({ title: "Mail Help" }) })

import { asset, assetNames } from "./assets.ts";
import { request } from "./bus.ts";
import { openUrl } from "./opens.ts";
import { signal } from "./signals.ts";
import {
  button,
  hstack,
  html,
  label,
  openWindow,
  scroll,
  setClipboard,
  textField,
  toolbar,
  vstack,
  type AppWindow,
  type HtmlCommand,
} from "./ui.ts";

const PREFIX = "help-";

/** The app's help pages, by name (`index.html` and so on), in name order. */
export function helpPages(): string[] {
  return assetNames()
    .filter((n) => n.startsWith(PREFIX) && /\.html?$/i.test(n))
    .map((n) => n.slice(PREFIX.length));
}

/** The other files in help/ (the pictures the pages show): blob hashes by name. */
export function helpImages(): Record<string, string> {
  const out: Record<string, string> = {};
  for (const n of assetNames()) {
    if (n.startsWith(PREFIX) && !/\.html?$/i.test(n)) out[n.slice(PREFIX.length)] = asset(n);
  }
  return out;
}

/** Where a link on a help page goes: another of the pages (by name, ignoring
 * any `#fragment` and a leading `./`), or out of help (`undefined`). */
export function helpTarget(href: string, pages: readonly string[]): string | undefined {
  const path = href.split("#")[0].replace(/^\.\//, "");
  if (path === "" || /^[a-z][a-z0-9+.-]*:/i.test(path)) return undefined;
  return pages.find((p) => p.toLowerCase() === path.toLowerCase());
}

/** What a link on a help page does: shows another of the pages, starts an
 * app (`app:terminal` is `org.idealos.terminal`), or opens an address in the
 * app for it (a `settings:` section in Settings, a web address in Web). */
export type HelpLink = { page: string } | { app: string } | { url: string };

/** What following `href` on a help page does, or `undefined` for nothing
 * (a `#fragment`, which the compositor scrolls to, or a link it can't follow). */
export function helpLink(href: string, pages: readonly string[]): HelpLink | undefined {
  const page = helpTarget(href, pages);
  if (page) return { page };
  const h = href.trim();
  const app = /^app:([a-z0-9-]+)$/i.exec(h);
  if (app) return { app: `org.idealos.${app[1].toLowerCase()}` };
  if (/^settings:[a-z0-9-]+$/i.test(h) || /^https?:\/\/[^\s/]/i.test(h)) return { url: h };
  return undefined;
}

/** Help page `name` (a file in help/) as a tree for an `html` node. */
export function helpPage(name: string): Promise<unknown> {
  const h = (globalThis as { __idealos?: { htmlPage?(hash: string): Promise<unknown> } }).__idealos;
  if (!h?.htmlPage) return Promise.reject(new Error("help pages need app-host"));
  return h.htmlPage(asset(PREFIX + name));
}

export interface HelpOptions {
  /** The window's title. Defaults to "Help". */
  title?: string;
  /** The page to start at. Defaults to `index.html`. */
  page?: string;
  /** What the pages' buttons' custom commands do, by name with its `--`,
   * such as `{"--open-terminal": () => ...}`. `--copy` is Help's own. */
  commands?: Record<string, (command: HtmlCommand) => void>;
}

/** Carry out command `c` from a help page's button: `--copy` copies the text
 * it's for, and the rest are `commands`'. False if nothing does it. */
export function helpCommand(c: HtmlCommand, commands: HelpOptions["commands"] = {}): boolean {
  if (c.command === "--copy") {
    if (c.text === undefined) return false;
    void setClipboard(c.text);
    return true;
  }
  const run = Object.hasOwn(commands, c.command) ? commands[c.command] : undefined;
  run?.(c);
  return run !== undefined;
}

/** Open the app's help in a window of its own. */
export function openHelp(options: HelpOptions = {}): Promise<AppWindow> {
  const pages = helpPages();
  const start = options.page ?? "index.html";
  if (!pages.includes(start)) return Promise.reject(new Error(`no help page "${start}": put it in the app's help/ folder`));
  const images = helpImages();
  const [history, setHistory] = signal<string[]>([start]);
  const [tree, setTree] = signal<unknown>(null);
  const [problem, setProblem] = signal("");
  // Find in page: what to find, which match is current, and what was found.
  const [query, setQuery] = signal("");
  const [at, setAt] = signal(0);
  const [found, setFound] = signal({ count: 0, at: 0 });
  const step = (by: number) => {
    const { count } = found();
    if (count > 0) setAt((found().at + by + count) % count);
  };
  const show = (page: string) => {
    setProblem("");
    setAt(0);
    helpPage(page).then(
      (t) => {
        const now = history();
        if (now[now.length - 1] === page) setTree(t);
      },
      (e: Error) => setProblem(`This page couldn't be shown: ${e.message}`),
    );
  };
  const go = (page: string) => {
    setHistory([...history(), page]);
    show(page);
  };
  const back = () => {
    const now = history();
    if (now.length < 2) return;
    const next = now.slice(0, -1);
    setHistory(next);
    show(next[next.length - 1]);
  };
  show(start);
  return openWindow({ title: options.title ?? "Help", width: 640, height: 720 }, () =>
    vstack(
      { grow: 1 },
      toolbar(
        { gap: 8, padding: 8, align: "center" },
        // Only once there's somewhere to go back to.
        button({ icon: "arrow-left", label: "Back", onClick: back, hidden: () => history().length < 2 }),
        button({ label: "Contents", onClick: () => go(start), hidden: () => history()[history().length - 1] === start }),
        hstack({ grow: 1 }),
        textField({
          search: true,
          placeholder: "Find in page",
          w: 180,
          onChange: (text) => {
            setQuery(text);
            setAt(0);
          },
          // Return goes to the next match.
          onSubmit: () => step(1),
        }),
        label({
          text: () => (query().trim() === "" ? "" : found().count === 0 ? "Not found" : `${found().at + 1} of ${found().count}`),
          hidden: () => query().trim() === "",
        }),
        button({ label: "Previous", onClick: () => step(-1), hidden: () => found().count < 2 }),
        button({ label: "Next", onClick: () => step(1), hidden: () => found().count < 2 }),
      ),
      vstack({ padding: 12, hidden: () => problem() === "" }, label({ text: problem })),
      scroll(
        { grow: 1 },
        html({
          doc: tree,
          // The app's own pages, normalized as first-party by helpPage.
          firstParty: true,
          images,
          source: () => `help ${history()[history().length - 1]}`,
          hidden: () => tree() === null,
          find: () => ({ text: query(), at: at() }),
          onFound: setFound,
          onCommand: (c) => {
            if (!helpCommand(c, options.commands)) setProblem(`This button does nothing here (${c.command}).`);
          },
          onLink: (l) => {
            const to = helpLink(l.href, pages);
            if (!to) return;
            if ("page" in to) return go(to.page);
            const opened = "app" in to ? request("session", "launch", { app: to.app }) : openUrl(to.url);
            opened.then(
              () => setProblem(""),
              (e: Error) => setProblem(`That link couldn't be opened: ${e.message}`),
            );
          },
        }),
      ),
    ),
  );
}
