// The Mail section's words and choices, apart from the widgets so they can be
// tested: how far back maild keeps mail, read from the account's `backfill`
// object, and the `backfill` call each choice makes.
//
// Dates are midnight UTC, as `osctl mail backfill on --since YYYY-MM-DD` reads
// them, and shown in UTC too, so the day chosen is the day shown wherever the
// clock is.

import type { BackfillParams } from "moxonkit";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";
import { dayText as sdkDayText } from "../../../sdk/src/date.ts";

/** How far back mail is kept: all of it, only what the first sync fetched, the
 * last so many days (a window that moves with the clock), or mail since a day
 * (milliseconds since the Unix epoch). */
export type Keep =
  | { kind: "all" }
  | { kind: "recent" }
  | { kind: "days"; days: number }
  | { kind: "since"; since: number };

/** What maild keeps until told otherwise (DEFAULT_KEEP_DAYS in
 * crates/protocol/src/mail.rs): the last year. */
export const DEFAULT_KEEP_DAYS = 365;

export const ALL_MAIL = "All mail";
export const RECENT_ONLY = "Recent mail only";
export const CHOOSE_DATE = "Choose a date…";

/** The choices that reach back a while from today, and how many days each:
 * windows that move with the clock. */
export const PRESETS: readonly (readonly [string, number])[] = [
  ["Last 6 months", 183],
  ["Last year", 365],
  ["Last 2 years", 730],
  ["Last 5 years", 1826],
];

/** What the account's `backfill` object (`off`, `since`, `keepDays`, `all`)
 * says is kept: with none of the last three, the last [DEFAULT_KEEP_DAYS]. */
export function keepFrom(backfill: unknown): Keep {
  const b = (backfill ?? {}) as Record<string, unknown>;
  if (b.off === true) return { kind: "recent" };
  if (typeof b.since === "number") return { kind: "since", since: b.since };
  if (b.all === true) return { kind: "all" };
  const days = typeof b.keepDays === "number" && b.keepDays > 0 ? b.keepDays : DEFAULT_KEEP_DAYS;
  return { kind: "days", days };
}

/** "3 Jan 2026", in UTC. */
export function dayText(ms: number, locale?: string): string {
  return sdkDayText(ms, locale, "UTC");
}

/** The select's label for what's kept: "All mail", "Since 1 Jan 2026". */
export function keepLabel(k: Keep): string {
  if (k.kind === "all") return ALL_MAIL;
  if (k.kind === "recent") return RECENT_ONLY;
  if (k.kind === "days") return PRESETS.find(([, d]) => d === k.days)?.[0] ?? `Last ${k.days} days`;
  return `Since ${dayText(k.since)}`;
}

/** The select's options: what's kept now (when it's a day, or days no choice
 * names), then the choices. */
export function keepOptions(k: Keep): string[] {
  const presets = PRESETS.map(([l]) => l);
  const label = keepLabel(k);
  const current = k.kind === "since" || (k.kind === "days" && !presets.includes(label)) ? [label] : [];
  return [ALL_MAIL, ...current, ...presets, RECENT_ONLY, CHOOSE_DATE];
}

/** Midnight UTC of an ISO day (`2026-01-01`), or null for anything else. */
export function dayFromIso(iso: string): number | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(iso)) return null;
  try {
    return Temporal.PlainDate.from(iso).toZonedDateTime("UTC").epochMilliseconds;
  } catch {
    return null;
  }
}

/** The ISO day (`2026-01-01`) of a time, in UTC. */
export function dayIso(ms: number): string {
  return Temporal.Instant.fromEpochMilliseconds(ms).toZonedDateTimeISO("UTC").toPlainDate().toString();
}

/** The `backfill` call a choice makes, "date" for one that asks for a day
 * first, or null for one that changes nothing (what's kept now). */
export function choiceParams(choice: string): BackfillParams | "date" | null {
  if (choice === ALL_MAIL) return { on: true };
  if (choice === RECENT_ONLY) return { on: false };
  if (choice === CHOOSE_DATE) return "date";
  const preset = PRESETS.find(([l]) => l === choice);
  return preset ? { on: true, days: preset[1] } : null;
}

/** A size, briefly: "840 KB", "2.4 MB", "184 MB", "1.3 GB". */
export function sizeText(n: number, locale?: string): string {
  return byteText(n, { locale, from: "KB", to: "GB", wholeKB: true });
}

/** What's stored and how far back it reaches, from the account's document:
 * "2,000 emails · 184 MB · back to 3 Jan 2026" ("" before the first sync). */
export function storedLine(data: Record<string, unknown> | undefined): string {
  const st = data?.stored as { emails?: unknown; bytes?: unknown } | undefined;
  if (!st || typeof st.emails !== "number") return "";
  const parts = [countText(st.emails, "email", "emails")];
  if (typeof st.bytes === "number") parts.push(sizeText(st.bytes));
  const b = (data!.backfill ?? {}) as Record<string, unknown>;
  if (typeof b.before === "number") {
    const going = b.done !== true && b.off !== true;
    parts.push(`back to ${dayText(b.before)}${going ? ", getting older mail…" : ""}`);
  }
  return parts.join(" · ");
}

// --- Signing in ------------------------------------------------------------------

/** The sign-in button's label: to sign in, to start a sign-in still waiting
 * over (the Web window was closed, say), or to sign in again (a sign-in Google
 * no longer takes). */
export function signInLabel(waiting: boolean, signedIn: boolean): string {
  if (waiting) return "Start over";
  return signedIn ? "Sign in again" : "Sign in to Gmail";
}

/** What to say when maild's `login` failed with `code` and `message`; "" for
 * one ended by a newer sign-in, which says how it went itself. */
export function signInProblem(code: string, message: string): string {
  switch (code) {
    case "abandoned":
      return message.includes("another sign-in") ? "" : "Nobody signed in within 10 minutes. Try again.";
    case "rejected":
      return `Google didn't sign you in: ${message}`;
    case "unreachable":
      return `Couldn't reach Google: ${message}`;
    case "no_client":
      return "This device has no Google sign-in set up. Run osctl mail login on a computer with a browser once.";
    default:
      return `Couldn't sign in: ${message}`;
  }
}

// --- How the Mail app works --------------------------------------------------------

/** The setting for the app Mail opens web links in: "web-lite", or else Web. */
export const LINKS_KEY = "mail.openLinksIn";
/** The setting that turns on Gmail's keyboard shortcuts in Mail: off unless it's true. */
export const GMAIL_KEYS_KEY = "mail.gmailKeys";
/** The setting with the senders whose pictures from the web Mail always shows. */
export const PICTURE_SENDERS_KEY = "mail.pictureSenders";

const WEB_LITE = "Web Lite";
/** The apps web links can open in, the usual one first. */
export const LINK_APPS: string[] = ["Web", WEB_LITE];
/** The one of them a stored value means. */
export const linkAppFrom = (v: unknown): string => (v === "web-lite" ? WEB_LITE : "Web");
/** What's stored for one of them. */
export const linkValue = (app: string): string => (app === WEB_LITE ? "web-lite" : "web");

/** The senders in a stored value, in order. */
export function sendersFrom(v: unknown): string[] {
  return Array.isArray(v) ? [...new Set(v.filter((x): x is string => typeof x === "string" && x !== ""))].sort() : [];
}
