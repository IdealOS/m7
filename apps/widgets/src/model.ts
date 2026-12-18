// The Widgets app's model, apart from the widgets so it can be tested: the
// clock's hands, which to-dos are on for today, the weather's icon, what's
// playing, how busy the device is, and how times and sizes read.

import type { AudioStatus, Doc, Sample } from "@idealos/sdk";

// --- Clocks ------------------------------------------------------------------

/** The hands of a clock at `ms`, in degrees clockwise from 12. The hour hand
 * moves on with the minutes, and the minute hand with the seconds only when
 * `seconds` is shown (else it steps once a minute, as it's redrawn). */
export function handAngles(ms: number, seconds: boolean): { hour: number; minute: number; second: number } {
  const d = new Date(ms);
  const s = d.getSeconds();
  const m = d.getMinutes() + (seconds ? s / 60 : 0);
  return { hour: ((d.getHours() % 12) + m / 60) * 30, minute: m * 6, second: s * 6 };
}

/** A line from the centre (`c`, `c`) out `length` at `degrees` (clockwise from
 * 12), starting `tail` behind the centre: a hand, as path data. */
export function handPath(c: number, degrees: number, length: number, tail = 0): string {
  const a = (degrees * Math.PI) / 180;
  const [dx, dy] = [Math.sin(a), -Math.cos(a)];
  const at = (r: number) => `${round(c + dx * r)} ${round(c + dy * r)}`;
  return `M ${at(-tail)} L ${at(length)}`;
}

/** The twelve hour marks of a face `size` across, as path data: longer at 12, 3, 6 and 9. */
export function tickPath(size: number): string {
  const c = size / 2;
  const parts: string[] = [];
  for (let i = 0; i < 12; i++) {
    const a = (i * 30 * Math.PI) / 180;
    const outer = c - 6;
    const inner = outer - (i % 3 === 0 ? 10 : 5);
    const p = (r: number) => `${round(c + Math.sin(a) * r)} ${round(c - Math.cos(a) * r)}`;
    parts.push(`M ${p(inner)} L ${p(outer)}`);
  }
  return parts.join(" ");
}

const round = (n: number) => Math.round(n * 100) / 100;

/** "9:41", "09:41" with 24-hour time, with ":05" seconds if asked. */
export function digitalTime(ms: number, twentyFour: boolean, seconds: boolean): string {
  const d = new Date(ms);
  const h = d.getHours();
  const two = (n: number) => String(n).padStart(2, "0");
  const hour = twentyFour ? two(h) : String(h % 12 === 0 ? 12 : h % 12);
  return `${hour}:${two(d.getMinutes())}${seconds ? `:${two(d.getSeconds())}` : ""}`;
}

/** "AM" or "PM" for 12-hour time; "" for 24-hour. */
export function meridiem(ms: number, twentyFour: boolean): string {
  return twentyFour ? "" : new Date(ms).getHours() < 12 ? "AM" : "PM";
}

const WEEKDAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
const MONTHS = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];

/** "Friday, 18 December". */
export function longDate(ms: number): string {
  const d = new Date(ms);
  return `${WEEKDAYS[d.getDay()]}, ${d.getDate()} ${MONTHS[d.getMonth()]}`;
}

// --- Tasks -------------------------------------------------------------------

/** A calendar day, "YYYY-MM-DD", local. */
export function dayOf(ms: number): string {
  const d = new Date(ms);
  const two = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** A to-do on the Today list, as the widget shows it. */
export interface TodayTask {
  readonly id: string;
  readonly title: string;
  /** Its deadline is today or past. */
  readonly due: boolean;
}

const dayField = (v: unknown) => (typeof v === "string" && /^\d{4}-\d{2}-\d{2}$/.test(v) ? v : null);

/** The open to-dos on the Tasks app's Today list on `today`: those with a
 * `when` of today or before, or a deadline that's here, in the list's order. */
export function todayTasks(docs: readonly Doc[], today: string): TodayTask[] {
  return docs
    .filter((d) => typeof d.data.completed !== "number")
    .map((d) => ({ d, when: dayField(d.data.when), deadline: dayField(d.data.deadline) }))
    .filter(({ when, deadline }) => (when !== null && when <= today) || (deadline !== null && deadline <= today))
    .sort((a, b) => order(a.d) - order(b.d))
    .map(({ d, deadline }) => ({
      id: d.id,
      title: typeof d.data.title === "string" && d.data.title.trim() !== "" ? d.data.title : "New To-Do",
      due: deadline !== null && deadline <= today,
    }));
}

const order = (d: Doc) => (typeof d.data.order === "number" ? d.data.order : d.created);

/** The query for to-dos that may be on Today: the rest is sorted out by `todayTasks`. */
export function todayQuery(today: string) {
  return {
    type: "Todo",
    where: { $or: [{ when: { $lte: today } }, { deadline: { $lte: today } }] },
    limit: 500,
  };
}

// --- Weather -----------------------------------------------------------------

/** A Lucide icon for WMO weather code `code`, by day or night. */
export function weatherIcon(code: number, isDay: boolean): string {
  if (code === 0) return isDay ? "sun" : "moon";
  if (code <= 2) return isDay ? "cloud-sun" : "cloud-moon";
  if (code === 3) return "cloud";
  if (code === 45 || code === 48) return "cloud-fog";
  if (code >= 51 && code <= 57) return "cloud-drizzle";
  if ((code >= 61 && code <= 67) || (code >= 80 && code <= 82)) return "cloud-rain";
  if ((code >= 71 && code <= 77) || code === 85 || code === 86) return "cloud-snow";
  if (code >= 95) return "cloud-lightning";
  return "cloud";
}

/** A temperature in °C as whole degrees, in °F if asked: "8°". */
export function degrees(celsius: number, fahrenheit: boolean): string {
  const n = Math.round(fahrenheit ? (celsius * 9) / 5 + 32 : celsius);
  return `${n === 0 ? 0 : n}°`;
}

/** A place's name from the `location.place` setting's value, if it is one. */
export function placeOf(v: unknown): { name: string; latitude: number; longitude: number } | null {
  if (typeof v !== "object" || v === null) return null;
  const p = v as { name?: unknown; latitude?: unknown; longitude?: unknown };
  return typeof p.name === "string" && typeof p.latitude === "number" && typeof p.longitude === "number"
    ? { name: p.name, latitude: p.latitude, longitude: p.longitude }
    : null;
}

// --- Music -------------------------------------------------------------------

/** What's playing (or paused, or next), from audiod's status. */
export function nowPlaying(s: AudioStatus | null): { title: string; artist: string; artwork: string | null; playing: boolean } | null {
  const t = s && typeof s.current === "number" ? s.queue[s.current] : undefined;
  if (!s || !t) return null;
  return {
    title: t.title,
    artist: [t.artist, t.album].filter((x): x is string => typeof x === "string" && x !== "").join(" — "),
    artwork: typeof t.artwork === "string" && t.artwork !== "" ? t.artwork : null,
    playing: s.state === "playing",
  };
}

/** The speaker icon for a volume from 0 to 1. */
export function volumeIcon(volume: number): string {
  return volume <= 0 ? "volume-x" : volume < 0.34 ? "volume" : volume < 0.67 ? "volume-1" : "volume-2";
}

// --- The display -------------------------------------------------------------

/** The display's sleep times offered, in minutes (0 for never), as Settings offers them. */
export const SLEEP_CHOICES: readonly (readonly [number, string])[] = [
  [1, "1 minute"],
  [2, "2 minutes"],
  [5, "5 minutes"],
  [10, "10 minutes"],
  [15, "15 minutes"],
  [30, "30 minutes"],
  [60, "1 hour"],
  [0, "Never"],
];

/** The compositor's sleep time without the setting. */
export const DEFAULT_SLEEP_MINUTES = 10;

/** The `display.sleep_after_minutes` setting's value as minutes: the default without one. */
export function sleepMinutes(v: unknown): number {
  return typeof v === "number" && Number.isInteger(v) && v >= 0 ? v : DEFAULT_SLEEP_MINUTES;
}

/** How a sleep time reads: "10 minutes", "Never", "45 minutes". */
export function sleepText(minutes: number): string {
  const known = SLEEP_CHOICES.find(([m]) => m === minutes);
  if (known) return known[1];
  return minutes % 60 === 0 ? `${minutes / 60} hours` : `${minutes} minutes`;
}

// --- System stats ------------------------------------------------------------

/** One bar of the system stats widget. */
export interface Meter {
  readonly label: string;
  /** How full, 0 to 1. */
  readonly fraction: number;
  /** The number beside it: "23%", "1.2 / 3.7 GB". */
  readonly text: string;
}

/** The bars for a sysmond sample: CPU, memory, the GPU where the driver
 * counts it, and the data volume (or the root one). */
export function meters(s: Sample): Meter[] {
  const out: Meter[] = [{ label: "CPU", fraction: clamp(s.cpu.busy), text: pct(s.cpu.busy) }];
  const m = s.memory;
  out.push({ label: "Memory", fraction: clamp(m.total > 0 ? m.used / m.total : 0), text: `${gb(m.used)} / ${gb(m.total)}` });
  if (typeof s.gpu?.busy === "number") out.push({ label: "GPU", fraction: clamp(s.gpu.busy), text: pct(s.gpu.busy) });
  const vol = s.volumes.find((v) => v.mount === "/data") ?? s.volumes.find((v) => v.mount === "/");
  if (vol && vol.total > 0) out.push({ label: "Disk", fraction: clamp(vol.used / vol.total), text: `${gb(vol.used)} / ${gb(vol.total)}` });
  return out;
}

const clamp = (f: number) => Math.min(1, Math.max(0, Number.isFinite(f) ? f : 0));
const pct = (f: number) => `${Math.round(clamp(f) * 100)}%`;

/** Bytes as gigabytes, one decimal under 10: "1.2 GB", "31 GB". */
export function gb(bytes: number): string {
  const g = bytes / 1024 ** 3;
  return `${g < 10 ? (Math.round(g * 10) / 10).toFixed(1) : Math.round(g)} GB`;
}

// --- News --------------------------------------------------------------------

/** The query for a feed's newest unread items. */
export function unreadQuery(limit: number) {
  return { type: "FeedItem", where: { read: { $ne: true } }, orderBy: [["date", "desc"]] as [string, "asc" | "desc"][], limit };
}

/** An item as the news widget lists it. */
export interface NewsItem {
  readonly id: string;
  readonly title: string;
  readonly link: string | null;
  readonly date: number;
}

export function newsItem(d: Doc): NewsItem {
  const title = typeof d.data.title === "string" && d.data.title.trim() !== "" ? d.data.title.trim() : "Untitled";
  return {
    id: d.id,
    title,
    link: typeof d.data.link === "string" && /^https?:\/\//.test(d.data.link) ? d.data.link : null,
    date: typeof d.data.date === "number" ? d.data.date : d.created,
  };
}

/** How long ago, briefly: "now", "5m", "3h", "2d". */
export function shortAgo(then: number, now: number): string {
  const mins = Math.floor(Math.max(0, now - then) / 60_000);
  if (mins < 1) return "now";
  if (mins < 60) return `${mins}m`;
  const hours = Math.floor(mins / 60);
  return hours < 24 ? `${hours}h` : `${Math.floor(hours / 24)}d`;
}
