// The Mail section's words and choices, apart from the widgets so they can be
// tested: how far back maild keeps mail, read from the account's `backfill`
// object, and the `backfill` call each choice makes.
//
// Dates are midnight UTC, as `osctl mail backfill on --since YYYY-MM-DD` reads
// them, and shown in UTC too, so the day chosen is the day shown wherever the
// clock is.

import type { BackfillParams } from "@idealos/sdk";
import { byteText } from "../../../sdk/src/bytes.ts";
import { countText } from "../../../sdk/src/count.ts";
import { dayText as sdkDayText } from "../../../sdk/src/date.ts";

/** How far back mail is kept: all of it, only what the first sync fetched, or
 * mail since a day (milliseconds since the Unix epoch). */
export type Keep = { kind: "all" } | { kind: "recent" } | { kind: "since"; since: number };

export const ALL_MAIL = "All mail";
export const RECENT_ONLY = "Recent mail only";
export const CHOOSE_DATE = "Choose a date…";

/** The choices that reach back a while from today, and how many months each. */
export const PRESETS: readonly (readonly [string, number])[] = [
  ["Last 6 months", 6],
  ["Last year", 12],
  ["Last 2 years", 24],
  ["Last 5 years", 60],
];

/** What the account's `backfill` object (`off`, `since`, ...) says is kept. */
export function keepFrom(backfill: unknown): Keep {
  const b = (backfill ?? {}) as Record<string, unknown>;
  if (b.off === true) return { kind: "recent" };
  return typeof b.since === "number" ? { kind: "since", since: b.since } : { kind: "all" };
}

/** "3 Jan 2026", in UTC. */
export function dayText(ms: number, locale?: string): string {
  return sdkDayText(ms, locale, "UTC");
}

/** The select's label for what's kept: "All mail", "Since 1 Jan 2026". */
export function keepLabel(k: Keep): string {
  if (k.kind === "all") return ALL_MAIL;
  if (k.kind === "recent") return RECENT_ONLY;
  return `Since ${dayText(k.since)}`;
}

/** The select's options: what's kept now (when it's a day), then the choices. */
export function keepOptions(k: Keep): string[] {
  const current = k.kind === "since" ? [keepLabel(k)] : [];
  return [ALL_MAIL, ...current, ...PRESETS.map(([l]) => l), RECENT_ONLY, CHOOSE_DATE];
}

/** Midnight UTC of the day `months` months before `now`'s (the 31st of a short
 * month becomes its last day). */
export function monthsBefore(now: number, months: number): number {
  const d = new Date(now);
  const first = Date.UTC(d.getUTCFullYear(), d.getUTCMonth() - months, 1);
  const f = new Date(first);
  const last = new Date(Date.UTC(f.getUTCFullYear(), f.getUTCMonth() + 1, 0)).getUTCDate();
  return Date.UTC(f.getUTCFullYear(), f.getUTCMonth(), Math.min(d.getUTCDate(), last));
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
export function choiceParams(choice: string, now: number): BackfillParams | "date" | null {
  if (choice === ALL_MAIL) return { on: true };
  if (choice === RECENT_ONLY) return { on: false };
  if (choice === CHOOSE_DATE) return "date";
  const preset = PRESETS.find(([l]) => l === choice);
  return preset ? { on: true, since: monthsBefore(now, preset[1]) } : null;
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
