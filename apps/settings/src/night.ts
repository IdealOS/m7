// Night Shift's setting: one document the compositor follows, read here as it
// reads it (crates/compositor/src/night.rs).

export const NIGHT_KEY = "display.night_shift";

export type Schedule = "off" | "sunset" | "times" | "always";

/** Times are minutes after midnight. */
export interface Night {
  schedule: Schedule;
  kelvin: number;
  from: number;
  to: number;
}

/** The choices, as the setting stores them and as they read. */
export const SCHEDULES: readonly (readonly [Schedule, string])[] = [
  ["off", "Off"],
  ["sunset", "Sunset to sunrise"],
  ["times", "Between two times"],
  ["always", "Always on"],
];

/** The warmest and coolest it goes; sRGB's own white is 6500 K. */
export const WARMEST = 2700;
export const COOLEST = 6000;

const DEFAULT: Night = { schedule: "off", kelvin: 4000, from: 22 * 60, to: 7 * 60 };

/** What the setting's value means: the default for any part missing or not valid. */
export function nightOf(value: unknown): Night {
  const v = (typeof value === "object" && value !== null ? value : {}) as Record<string, unknown>;
  const time = (t: unknown, or: number) =>
    typeof t === "number" && Number.isInteger(t) && t >= 0 && t < 24 * 60 ? t : or;
  return {
    schedule: SCHEDULES.find(([s]) => s === v.schedule)?.[0] ?? DEFAULT.schedule,
    kelvin:
      typeof v.kelvin === "number" && Number.isFinite(v.kelvin)
        ? Math.min(COOLEST, Math.max(WARMEST, v.kelvin))
        : DEFAULT.kelvin,
    from: time(v.from, DEFAULT.from),
    to: time(v.to, DEFAULT.to),
  };
}

export function scheduleLabel(s: Schedule): string {
  return SCHEDULES.find(([v]) => v === s)![1];
}

export function scheduleFrom(label: string): Schedule | undefined {
  return SCHEDULES.find(([, l]) => l === label)?.[0];
}

/** `HH:MM`, as the menu bar's clock shows the time. */
export function timeLabel(minutes: number): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${two(Math.floor(minutes / 60))}:${two(minutes % 60)}`;
}

/** Every half hour of the day, with `now` among them if it's some other time. */
export function timeOptions(now: number): string[] {
  const times = Array.from({ length: 48 }, (_, i) => i * 30);
  if (!times.includes(now)) times.push(now);
  return times.sort((a, b) => a - b).map(timeLabel);
}

export function timeFrom(label: string): number | undefined {
  const m = /^(\d\d):(\d\d)$/.exec(label);
  return m ? Number(m[1]) * 60 + Number(m[2]) : undefined;
}
