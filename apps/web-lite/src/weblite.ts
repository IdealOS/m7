// The Web Lite app's logic, apart from its window: what a typed address means,
// where Back and Forward go, and which pages are kept to go back to at once.

import type { WebLitePage } from "../../../sdk/src/protocol.ts";

/** Simple sites to start from: ones that read well without scripts. */
export const STARTS: readonly { title: string; url: string }[] = [
  { title: "Wikipedia", url: "https://en.wikipedia.org/wiki/Main_Page" },
  { title: "Hacker News", url: "https://news.ycombinator.com/" },
  { title: "NPR, text only", url: "https://text.npr.org/" },
  { title: "CNN Lite", url: "https://lite.cnn.com/" },
];

/** What a typed address or a followed link opens: a whole web address, or
 * undefined if it isn't one (words, `mailto:`). `example.com` is
 * `https://example.com/`; `http:` becomes `https:`, the only kind fetched. */
export function addressOf(text: string): string | undefined {
  const t = text.trim();
  if (t === "" || /[\s\\]/.test(t)) return undefined;
  const scheme = /^([a-z][a-z0-9+.-]*):\/\//i.exec(t);
  if (scheme && !/^https?$/i.test(scheme[1]!)) return undefined;
  const rest = scheme ? t.slice(scheme[0].length) : t;
  const m = /^([^/?#]+)([^#]*)(#.*)?$/.exec(rest);
  if (!m) return undefined;
  const host = m[1]!.toLowerCase();
  // A name with a dot in it, and perhaps a port.
  if (!/^[^.:@]+(\.[^.:@]+)+\.?(:\d+)?$/.test(host)) return undefined;
  const path = m[2]!;
  return `https://${host}${path.startsWith("/") ? path : `/${path}`}${m[3] ?? ""}`;
}

/** An address as the window's title and status line say it. */
/** A form's values as a browser writes them to send: `name=value` pairs
 * joined with `&`, a space as `+`, a line end as CR LF. It's the query of a
 * GET form's address and the body of a POST one. */
export function formValues(values: readonly (readonly [string, string])[]): string {
  const part = (text: string) =>
    encodeURIComponent(text.replace(/\r?\n/g, "\r\n"))
      .replace(/%20/g, "+")
      .replace(/[!'()~]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);
  return values.map(([name, value]) => `${part(name)}=${part(value)}`).join("&");
}

/** Where a form goes and what's sent there. A GET form's values are its
 * address's query, in place of the action's own, and nothing is sent; a
 * POST form's go to its action as they are. Nothing follows a `#`. */
export function formRequest(action: string, method: string, values: readonly (readonly [string, string])[]): { url: string; post?: string } {
  const sent = formValues(values);
  const plain = action.split("#")[0];
  if (method === "post") return { url: plain, post: sent };
  const base = plain.split("?")[0];
  return { url: sent === "" ? base : `${base}?${sent}` };
}

export function shortAddress(url: string): string {
  return url.replace(/^https:\/\//, "").replace(/\/$/, "");
}

/** The addresses visited, oldest first, and which is shown. */
export interface History {
  readonly urls: readonly string[];
  readonly at: number;
  /** A number for each visit in `urls`, never used twice: going back to a
   * visit finds its number again, and a new visit to the same address doesn't. */
  readonly ids: readonly number[];
}

/** The most pages Back goes through. */
export const MAX_HISTORY = 200;

export const emptyHistory: History = { urls: [], at: -1, ids: [] };

export type HistoryAction =
  | { kind: "visit"; url: string }
  | { kind: "back" }
  | { kind: "forward" }
  /** The page shown turned out to be at `url` (a redirect). */
  | { kind: "arrived"; url: string };

/** `h` after `a`. Visiting drops whatever was ahead, as browsers do, and a
 * visit to the page already shown adds nothing. */
export function history(h: History, a: HistoryAction): History {
  switch (a.kind) {
    case "visit": {
      if (current(h) === a.url) return h;
      const urls = [...h.urls.slice(0, h.at + 1), a.url].slice(-MAX_HISTORY);
      // Past every number given so far, those of visits since dropped too.
      const ids = [...h.ids.slice(0, h.at + 1), Math.max(0, ...h.ids) + 1].slice(-MAX_HISTORY);
      return { urls, at: urls.length - 1, ids };
    }
    case "back":
      return canGoBack(h) ? { ...h, at: h.at - 1 } : h;
    case "forward":
      return canGoForward(h) ? { ...h, at: h.at + 1 } : h;
    case "arrived":
      return current(h) === undefined ? h : { ...h, urls: h.urls.map((u, i) => (i === h.at ? a.url : u)) };
  }
}

export function current(h: History): string | undefined {
  return h.urls[h.at];
}

/** The visit shown, as a name for its place on the page. */
export function currentVisit(h: History): string {
  return String(h.ids[h.at] ?? 0);
}

export const canGoBack = (h: History): boolean => h.at > 0;
export const canGoForward = (h: History): boolean => h.at < h.urls.length - 1;

/** A page as shown: with the pictures that have come, as blobs by address. */
export interface Shown {
  /** The visit it's shown for ({@link currentVisit}). */
  readonly visit: string;
  readonly page: WebLitePage;
  readonly images: Readonly<Record<string, string>>;
}

/** The last few pages shown, by address, so Back shows one at once. A tree can
 * be a few megabytes, so only `most` are kept. */
export function recentPages(most = 5) {
  const pages = new Map<string, Shown>();
  return {
    get: (url: string): Shown | undefined => pages.get(url),
    /** Its tree isn't held any more: it's to be fetched again. */
    forget: (url: string) => void pages.delete(url),
    keep(shown: Shown) {
      // Put last, as the newest.
      pages.delete(shown.page.url);
      pages.set(shown.page.url, shown);
      for (const oldest of pages.keys()) {
        if (pages.size <= most) break;
        pages.delete(oldest);
      }
    },
  };
}

/** The text sizes Zoom In and Zoom Out step through. */
export const TEXT_SCALES = [0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2] as const;

/** The next size up (`by` 1) or down (-1) from `now`. */
export function stepScale(now: number, by: 1 | -1): number {
  const at = TEXT_SCALES.findIndex((s) => s >= now - 1e-6);
  const from = at === -1 ? TEXT_SCALES.length - 1 : at;
  return TEXT_SCALES[Math.min(TEXT_SCALES.length - 1, Math.max(0, from + by))] ?? 1;
}
