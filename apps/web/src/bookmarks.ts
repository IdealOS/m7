// Bookmarks: `Bookmark` documents (an address and what to call it), and the
// rules for them apart from the database and the window so they can be tested
// on their own. main.ts reads and writes them; sidebar.ts shows them.

import type { Doc } from "@idealos/sdk";

export const BOOKMARK = "Bookmark";

/** The Setting saying the first bookmarks were made, so deleting them all
 * doesn't bring them back (the manifest lets Web write only this key). */
export const SEEDED_KEY = "web.seeded";

/** What a new install starts with. */
export const SEEDS: readonly { title: string; url: string }[] = [
  { title: "Servo", url: "https://servo.org/" },
  { title: "Wikipedia", url: "https://en.wikipedia.org/" },
  { title: "MDN Web Docs", url: "https://developer.mozilla.org/" },
];

/** The longest title kept; a page's own can be very long. */
export const MAX_TITLE = 200;

export interface Bookmark {
  id: string;
  title: string;
  url: string;
}

/** A document as a bookmark, or undefined if it has no address. An empty or
 * missing title shows the address instead. */
export function bookmarkOf(doc: Doc): Bookmark | undefined {
  const { url, title } = doc.data;
  if (typeof url !== "string" || url.trim() === "") return undefined;
  return { id: doc.id, url, title: typeof title === "string" && title.trim() !== "" ? title : url };
}

/** An address with an authority (`scheme://host/rest`), in parts. Apps run in
 * QuickJS, which has no `URL`; the addresses here come from Servo, already
 * normalised, so this is all the parsing they need. */
const AUTHORITY = /^([a-z][a-z0-9+.-]*:\/\/)([^/?#]*)(.*)$/i;

/** An address as compared: without its fragment, with its scheme and host in
 * lower case, and without the slash a server's root gets (`https://servo.org`
 * and `https://servo.org/#news` are the same page). Anything else is compared
 * as typed, trimmed. */
export function comparable(url: string): string {
  const s = url.trim();
  const m = AUTHORITY.exec(s);
  if (!m) return s;
  const rest = m[3].replace(/#.*$/, "");
  return (m[1] + m[2]).toLowerCase() + (rest === "/" ? "" : rest);
}

/** The host of an address (without a user or port), if it has one. */
function hostOf(url: string): string | undefined {
  const authority = AUTHORITY.exec(url.trim())?.[2];
  const host = authority?.replace(/^.*@/, "").replace(/:\d*$/, "");
  return host ? host.toLowerCase() : undefined;
}

/** The bookmark for the page at `url`, if there is one. */
export function bookmarkFor(list: readonly Bookmark[], url: string): Bookmark | undefined {
  const want = comparable(url);
  return list.find((b) => comparable(b.url) === want);
}

/** What to call a new bookmark: the page's title, or else its host, or else
 * the address itself. */
export function titleFor(pageTitle: string | undefined, url: string): string {
  const t = pageTitle?.trim();
  return clip(t || hostOf(url) || url);
}

/** A typed new name, trimmed and clipped, or undefined if there's nothing. */
export function renamedTo(typed: string): string | undefined {
  const t = typed.trim();
  return t === "" ? undefined : clip(t);
}

function clip(s: string): string {
  const chars = Array.from(s);
  return chars.length <= MAX_TITLE ? s : chars.slice(0, MAX_TITLE - 1).join("") + "…";
}
