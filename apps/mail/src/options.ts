// What the user chose for how Mail works, kept in Settings: read here, apart from
// the UI, so it can be tested. Settings > Mail (apps/settings/src/mail-options.ts)
// shows and changes the same ones.

import type { Email } from "./mail.ts";

/** The setting with the senders whose pictures from the web always show. */
export const PICTURE_SENDERS_KEY = "mail.pictureSenders";
/** The setting for the app web links open in: "web-lite", or else Web. */
export const LINKS_KEY = "mail.openLinksIn";
/** The app a link opens in when that's Web Lite. */
const WEB_LITE = "org.moxon-os.web-lite";

const bare = (address: string) => address.trim().toLowerCase();

/** The senders in a stored value: addresses in lower case, each once. */
export function sendersFrom(v: unknown): string[] {
  if (!Array.isArray(v)) return [];
  return [...new Set(v.filter((x): x is string => typeof x === "string").map(bare).filter(Boolean))];
}

/** `senders` with `address` added, in order. */
export const withSender = (senders: readonly string[], address: string): string[] => sendersFrom([...senders, address]).sort();

/** Whether `e`'s pictures from the web show without asking: it's from one of
 * `senders`, and isn't spam, which can say it's from anyone. */
export function alwaysShows(e: Email, senders: readonly string[]): boolean {
  return !e.labels.includes("SPAM") && senders.includes(bare(e.from.address));
}

/** The app web links open in, for `openUrl`: undefined for the usual one, Web. */
export const linkApp = (v: unknown): string | undefined => (v === "web-lite" ? WEB_LITE : undefined);
