// Times of day without a date, as ISO 8601 writes them: `09:30`. What the time
// picker (timepicker.ts) shows and gives back, apart from the widgets so it
// can be tested.

/** A time of day. */
export interface ClockTime {
  /** 0 to 23. */
  hour: number;
  /** 0 to 59. */
  minute: number;
}

/** `09:30` as a time; null if it isn't one. Seconds (`09:30:00`) are allowed and dropped. */
export function parseIsoTime(text: string): ClockTime | null {
  const m = /^(\d{2}):(\d{2})(?::\d{2}(?:\.\d+)?)?$/.exec(text.trim());
  if (!m) return null;
  const [hour, minute] = [Number(m[1]), Number(m[2])];
  return hour <= 23 && minute <= 59 ? { hour, minute } : null;
}

/** A time as ISO 8601 writes it: `09:30`. */
export function formatIsoTime(t: ClockTime): string {
  return `${String(t.hour).padStart(2, "0")}:${String(t.minute).padStart(2, "0")}`;
}

/** Whether `locale` (the app's language without it) writes times with AM and
 * PM, as en-US does, rather than 0 to 23, as en-GB and most others do. */
export function uses12Hour(locale?: string): boolean {
  const parts = new Intl.DateTimeFormat(locale, { hour: "numeric", timeZone: "UTC" }).formatToParts(Date.UTC(2001, 0, 1, 15));
  return parts.some((p) => p.type === "dayPeriod");
}

/** A time as `locale` writes it: "9:30 AM" in en-US, "09:30" in en-GB. */
export function clockText(t: ClockTime, locale?: string): string {
  return new Intl.DateTimeFormat(locale, { hour: "numeric", minute: "2-digit", timeZone: "UTC" }).format(Date.UTC(2001, 0, 1, t.hour, t.minute));
}

/**
 * A time as a person types it: `9:30`, `09:30`, `930`, `21.30`, `9`, `9pm`,
 * `9:30 p.m.`, `12am`. Without AM or PM, 0 to 23. Null if it isn't one.
 */
export function parseTypedTime(text: string): ClockTime | null {
  const s = text.trim().toLowerCase().replace(/\s+/g, "");
  const m = /^(\d{1,2})(?:[:.h]?(\d{2}))?(a|am|a\.m\.|p|pm|p\.m\.)?$/.exec(s);
  if (!m) return null;
  let hour = Number(m[1]);
  const minute = m[2] === undefined ? 0 : Number(m[2]);
  if (minute > 59) return null;
  const period = m[3]?.[0];
  if (period) {
    if (hour < 1 || hour > 12) return null;
    hour = (hour % 12) + (period === "p" ? 12 : 0);
  } else if (hour > 23) {
    return null;
  }
  return { hour, minute };
}

/** `t` moved by `minutes` (either way), round the clock. */
export function addMinutes(t: ClockTime, minutes: number): ClockTime {
  const total = (((t.hour * 60 + t.minute + minutes) % 1440) + 1440) % 1440;
  return { hour: Math.floor(total / 60), minute: total % 60 };
}

/** The minutes a picker offers for a `step`: 0, 15, 30, 45 for 15. */
export function minuteSteps(step: number): number[] {
  const s = Math.min(30, Math.max(1, Math.round(step)));
  return Array.from({ length: Math.ceil(60 / s) }, (_, i) => i * s);
}

/** The hours a picker offers: 1 to 12 with AM and PM, else 0 to 23. */
export function hourChoices(twelve: boolean): number[] {
  return twelve ? [12, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] : Array.from({ length: 24 }, (_, i) => i);
}

/** The hour as a picker's menu shows it: 1 to 12 with AM and PM, else 00 to 23. */
export function hourLabel(hour: number, twelve: boolean): string {
  return twelve ? String(hour % 12 === 0 ? 12 : hour % 12) : String(hour).padStart(2, "0");
}
