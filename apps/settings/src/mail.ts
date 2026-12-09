// The Mail section's words and choices, apart from the widgets so they can be
// tested: how far back maild keeps mail, read from the account's `backfill`
// object, and the `backfill` call each choice makes.
//
// Dates are midnight UTC, as `osctl mail backfill on --since YYYY-MM-DD` reads
// them, and shown in UTC too, so the day chosen is the day shown wherever the
// clock is.

import type { BackfillParams } from "@idealos/sdk";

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

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/** What the account's `backfill` object (`off`, `since`, ...) says is kept. */
export function keepFrom(backfill: unknown): Keep {
  const b = (backfill ?? {}) as Record<string, unknown>;
  if (b.off === true) return { kind: "recent" };
  return typeof b.since === "number" ? { kind: "since", since: b.since } : { kind: "all" };
}

/** "3 Jan 2026", in UTC. */
export function dayText(ms: number): string {
  const d = new Date(ms);
  return `${d.getUTCDate()} ${MONTHS[d.getUTCMonth()]} ${d.getUTCFullYear()}`;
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
  const m = /^(\d{4})-(\d{2})-(\d{2})$/.exec(iso);
  if (!m) return null;
  const ms = Date.UTC(Number(m[1]), Number(m[2]) - 1, Number(m[3]));
  return dayIso(ms) === iso ? ms : null;
}

/** The ISO day (`2026-01-01`) of a time, in UTC. */
export function dayIso(ms: number): string {
  return new Date(ms).toISOString().slice(0, 10);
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
export function sizeText(n: number): string {
  const [v, unit] = n >= 1e9 ? [n / 1e9, "GB"] : n >= 1e6 ? [n / 1e6, "MB"] : [n / 1e3, "KB"];
  return `${v.toFixed(v < 10 && unit !== "KB" ? 1 : 0)} ${unit}`;
}

/** What's stored and how far back it reaches, from the account's document:
 * "2,000 emails · 184 MB · back to 3 Jan 2026" ("" before the first sync). */
export function storedLine(data: Record<string, unknown> | undefined): string {
  const st = data?.stored as { emails?: unknown; bytes?: unknown } | undefined;
  if (!st || typeof st.emails !== "number") return "";
  const n = String(st.emails).replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  const parts = [`${n} ${st.emails === 1 ? "email" : "emails"}`];
  if (typeof st.bytes === "number") parts.push(sizeText(st.bytes));
  const b = (data!.backfill ?? {}) as Record<string, unknown>;
  if (typeof b.before === "number") {
    const going = b.done !== true && b.off !== true;
    parts.push(`back to ${dayText(b.before)}${going ? ", getting older mail…" : ""}`);
  }
  return parts.join(" · ");
}
