// What the Feeds app works out apart from the UI, so it can be tested: feeds
// and items read from their documents, unread counts, which items a sidebar
// choice shows, how dates read, and what a typed address becomes. The app
// needs only the database: feedd fetches the feeds whether it's open or not
// (see crates/protocol/src/feed.rs).

import type { Doc } from "moxonkit";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText, numberText } from "../../../sdk/src/count.ts";
import { dateTimeText, whenText } from "../../../sdk/src/date.ts";

/** A `Feed` document, as the app uses it. */
export interface Feed {
  id: string;
  url: string;
  title: string;
  link: string;
  description: string;
  /** Why the last fetch failed, in words for the user. */
  error: string;
  /** Its items are shown as the full articles from their own pages. */
  fullArticles: boolean;
}

/** A `FeedItem` document, without its HTML. */
export interface Item {
  id: string;
  feed: string;
  title: string;
  link: string;
  author: string;
  date: number;
  summary: string;
  read: boolean;
  /** Kept by the user: feedd never drops it as old. */
  starred: boolean;
  /** Its pictures from the web that feedd fetched: cached blob hashes by URL. */
  images: Record<string, string>;
  /** Its pictures too big for feedd to fetch unasked: sizes in bytes (0 if
   * unknown) by URL. The page offers to load each. */
  tooBig: Record<string, number>;
  /** Its HTML is the full article from its own page (reader mode). */
  fullArticle: boolean;
  /** Why its full article couldn't be had. */
  articleError: string;
}

/** What the sidebar can show: every feed's items, or one feed's. */
export type Choice = { kind: "all" } | { kind: "unread" } | { kind: "starred" } | { kind: "feed"; id: string };

const str = (v: unknown): string => (typeof v === "string" ? v : "");
const num = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? v : 0);
/** The id a link field names. */
const linked = (v: unknown): string =>
  v !== null && typeof v === "object" && typeof (v as { $link?: unknown }).$link === "string" ? (v as { $link: string }).$link : "";

export function feedOf(d: Doc): Feed {
  return {
    id: d.id,
    url: str(d.data.url),
    title: str(d.data.title),
    link: str(d.data.link),
    description: str(d.data.description),
    error: str(d.data.error),
    fullArticles: d.data.fullArticles === true,
  };
}

export function itemOf(d: Doc): Item {
  return {
    id: d.id,
    feed: linked(d.data.feed),
    title: str(d.data.title),
    link: str(d.data.link),
    author: str(d.data.author),
    date: num(d.data.date),
    summary: str(d.data.summary),
    read: d.data.read === true,
    starred: d.data.starred === true,
    images: htmlImages(d.data.htmlImages),
    tooBig: tooBigImages(d.data.htmlImagesTooBig),
    fullArticle: d.data.fullArticle === true,
    articleError: str(d.data.articleError),
  };
}

/** A feed's name: its title, else its address without the scheme. */
export function feedName(f: Feed | undefined): string {
  if (!f) return "";
  return f.title || f.url.replace(/^https?:\/\//i, "").replace(/\/$/, "");
}

/** Feeds in the sidebar's order: by name, case ignored. */
export function sortedFeeds(feeds: Feed[]): Feed[] {
  return [...feeds].sort((a, b) => feedName(a).localeCompare(feedName(b), undefined, { sensitivity: "base" }));
}

/** Unread items, by feed id. */
export function unreadCounts(items: Item[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (const i of items) if (!i.read) counts.set(i.feed, (counts.get(i.feed) ?? 0) + 1);
  return counts;
}

/** The items `choice` shows, matching every word of the search, newest first. */
export function shownItems(items: Item[], choice: Choice, ws: string[]): Item[] {
  return items
    .filter((i) =>
      choice.kind === "feed" ? i.feed === choice.id : choice.kind === "unread" ? !i.read : choice.kind === "starred" ? i.starred : true,
    )
    .filter((i) => {
      if (ws.length === 0) return true;
      const text = `${i.title} ${i.summary} ${i.author}`.toLowerCase();
      return ws.every((w) => text.includes(w));
    })
    .sort((a, b) => b.date - a.date);
}

/** A search's words, lower case. */
export function words(search: string): string[] {
  return search.toLowerCase().split(/\s+/).filter((w) => w !== "");
}

/**
 * What a typed feed address becomes: `https://` added if it has no scheme;
 * `http:` kept (feedd tries it once as `https:`, never as `http:`). Anything else, or something that
 * isn't an address, is a problem to show.
 */
export function feedUrl(typed: string): { url: string } | { problem: string } {
  let t = typed.trim();
  if (t === "") return { problem: "Type the feed's address." };
  if (/^feed:/i.test(t)) t = t.replace(/^feed:(\/\/)?/i, "https://");
  if (!/^[a-z][a-z0-9+.-]*:/i.test(t)) t = `https://${t}`;
  if (!/^https?:\/\//i.test(t)) return { problem: "Feeds can only subscribe to web addresses (https:)." };
  const rest = t.replace(/^https?:\/\//i, "");
  const host = rest.split(/[/?#]/, 1)[0];
  if (host === "" || /\s/.test(t) || !/^[a-z0-9.-]+(:\d+)?$/i.test(host) || !host.includes(".")) {
    return { problem: "That doesn't look like a web address." };
  }
  return { url: t };
}

/** Whether `url` is already subscribed to (scheme, case and a final slash ignored). */
export function subscribed(feeds: Feed[], url: string): Feed | undefined {
  const norm = (u: string) => u.toLowerCase().replace(/^https?:\/\//, "").replace(/\/$/, "");
  return feeds.find((f) => norm(f.url) === norm(url));
}

/** A date in a list: the time today, the day this year, else the day and year. */
export function dateText(ms: number, now: number, locale?: string): string {
  return ms <= 0 ? "" : whenText(ms, now, locale);
}

/** A date in full: "Mon, 7 Dec 2026, 10:00". */
export function fullDate(ms: number, locale?: string): string {
  return ms <= 0 ? "" : dateTimeText(ms, locale);
}

/** The line under an article's title: its feed, author and date. */
export function byline(item: Item, feed: Feed | undefined): string {
  return [feedName(feed), item.author, fullDate(item.date)].filter((s) => s !== "").join("  ·  ");
}

/** A link followed in an article, if it's a web page to open in the Web app. */
export function webLink(href: string): string | null {
  return /^https?:/i.test(href) ? href : null;
}

/** A live query that ended in an error, in words. */
export function loadProblem(errors: readonly (Error | undefined)[]): string {
  const e = errors.find((x) => x !== undefined);
  return e ? `Couldn’t load the feeds: ${e.message}` : "";
}

/** The pictures from the web an item's HTML shows, from its `htmlImages`:
 * blob hashes by URL, which feedd fetched safely and keeps as cached copies
 * (plain hashes; a `{"$blob": hash}` from before then works too), for the
 * html node. Anything else is left out. */
export function htmlImages(v: unknown): Record<string, string> {
  const out: Record<string, string> = {};
  if (!v || typeof v !== "object" || Array.isArray(v)) return out;
  for (const [url, ref] of Object.entries(v as Record<string, unknown>)) {
    const hash = typeof ref === "string" ? ref : (ref as { $blob?: unknown } | null)?.$blob;
    if (typeof hash === "string" && /^[0-9a-f]{64}$/.test(hash)) out[url] = hash;
  }
  return out;
}

/** The pictures too big to fetch unasked, from an item's `htmlImagesTooBig`:
 * sizes in bytes by URL. Anything else is left out. */
export function tooBigImages(v: unknown): Record<string, number> {
  const out: Record<string, number> = {};
  if (!v || typeof v !== "object" || Array.isArray(v)) return out;
  for (const [url, n] of Object.entries(v as Record<string, unknown>)) {
    if (typeof n === "number" && Number.isFinite(n) && n >= 0) out[url] = n;
  }
  return out;
}

/** An article's HTML tree with its pictures at most as wide as the article: feeds
 * often give a picture's full size, meant for a page whose styles shrink it. The
 * height follows. A tree it can't read is left as it is. */
export function fitPictures(tree: unknown): unknown {
  const { nodes, sets, styles } = (tree ?? {}) as { nodes?: unknown; sets?: unknown; styles?: unknown };
  if (!Array.isArray(nodes) || !Array.isArray(sets) || !Array.isArray(styles)) return tree;
  const [newSets, newStyles] = [[...sets], [...styles]];
  // A node's style is a set: a style for each range of widths it's shown at. The
  // fitted copy of each set pictures use, and the width in pixels it gave.
  const made = new Map<number, { set: number; px: number | undefined } | null>();
  const fit = (set: number) => {
    const own: any[] = Array.isArray(sets[set]) ? sets[set].map((s: number) => styles[s]) : [];
    const px: number | undefined = own[0]?.width?.Px;
    if (own.length === 0 || own.some((s) => !s || s.max_width !== undefined || s.width?.Px !== px)) return null;
    const fitted = own.map(({ width, ...rest }) => newStyles.push({ ...rest, ...(width && px === undefined ? { width } : {}), max_width: { Percent: 100 } }) - 1);
    return { set: newSets.push(fitted) - 1, px };
  };
  const out = nodes.map((node) => {
    const image = node?.kind?.Image;
    if (!image || image.background) return node;
    if (!made.has(node.style)) made.set(node.style, fit(node.style));
    const to = made.get(node.style);
    if (!to) return node;
    // A width in pixels moves from the style to the picture: in the style, it
    // would be the least width of the article too.
    return { ...node, style: to.set, kind: { Image: to.px === undefined ? image : { ...image, width: Math.round(to.px) } } };
  });
  return { ...(tree as object), nodes: out, sets: newSets, styles: newStyles };
}

/** How loading a too-big picture is going: how much has come (bytes, of
 * how many if the server said), or that it failed. */
export type LoadState = { done: number; total?: number } | "failed";

const megabytes = (bytes: number): string => byteText(bytes, { base: 1024, from: "MB", to: "MB" });

/** The button on a too-big picture's box, for the html node's `largeImages`:
 * "Load picture (19 MB)"; while loading, how far along, filling as a bar when
 * the size is known; or that it couldn't be loaded. */
export function loadButton(bytes: number, state?: LoadState): string | { label: string; progress: number } {
  if (state === "failed") return "Couldn’t load it. Try again";
  if (state) {
    const total = state.total ?? (bytes > 0 ? bytes : undefined);
    if (total === undefined || total <= 0) return state.done > 0 ? `Loading… ${megabytes(state.done)}` : "Loading…";
    const progress = Math.min(1, state.done / total);
    return { label: `Loading… ${Math.floor(progress * 100)}%`, progress };
  }
  return bytes > 0 ? `Load picture (${megabytes(bytes)})` : "Load picture";
}

const xmlText = (s: string): string =>
  s
    .replace(/[\u0000-\u0008\u000b\u000c\u000e-\u001f]/g, "")
    .replace(/[\t\n\r]/g, " ")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");

/** `feeds` as an OPML 2.0 subscription list, which other readers import. */
export function opmlOf(feeds: Feed[]): string {
  const lines = sortedFeeds(feeds).map((f) => {
    const name = xmlText(feedName(f));
    const site = f.link ? ` htmlUrl="${xmlText(f.link)}"` : "";
    return `    <outline type="rss" text="${name}" title="${name}" xmlUrl="${xmlText(f.url)}"${site}/>`;
  });
  return [
    `<?xml version="1.0" encoding="UTF-8"?>`,
    `<opml version="2.0">`,
    `  <head><title>Feeds subscriptions</title></head>`,
    `  <body>`,
    ...lines,
    `  </body>`,
    `</opml>`,
    ``,
  ].join("\n");
}

/** What an import did, in words: feedd's `import_opml` answer. */
export function importedText(r: { found?: unknown; added?: unknown }, locale?: string): string {
  const found = typeof r.found === "number" ? r.found : 0;
  const added = typeof r.added === "number" ? r.added : 0;
  const feedsWord = (n: number) => countText(n, "feed", "feeds", locale);
  if (added === 0) return found === 1 ? "You already follow its feed." : `You already follow all ${numberText(found, locale)} of its feeds.`;
  if (added === found) return `Subscribed to ${feedsWord(added)}.`;
  return `Subscribed to ${feedsWord(added)}. You already followed the other ${numberText(found - added, locale)}.`;
}

/** A subscription list among the user's files: an imported `.opml` file, a
 * `TextDocument` in XML. */
export interface ListFile {
  id: string;
  title: string;
}

/** The subscription lists in `docs` (XML `TextDocument`s), by title. */
export function listFiles(docs: readonly Doc[]): ListFile[] {
  return docs
    .filter((d) => d.data.format === "xml")
    .map((d) => {
      const t = typeof d.data.title === "string" ? d.data.title.trim() : "";
      return { id: d.id, title: t || "Untitled" };
    })
    .sort((a, b) => a.title.localeCompare(b.title) || a.id.localeCompare(b.id));
}
