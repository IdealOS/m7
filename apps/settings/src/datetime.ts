// The Date & Time and Location sections, apart from the widgets so they can be
// tested: the time zones Settings offers (zones.ts), searching them, and the
// place the `location.place` setting keeps for the weather.

import type { Place as FoundPlace, Weather } from "@idealos/sdk";

import { type ZoneRow, ZONES } from "./zones.ts";

/** The setting for the time zone: an IANA name, such as "Europe/Paris"; the
 * device's own without it (or with null). The compositor's clock follows it,
 * and apps started after it changes run in it. */
export const TIME_ZONE_KEY = "time.zone";
/** The setting for where the device is, for the weather: a {@link Place}. */
export const LOCATION_KEY = "location.place";

/** Where the device is: a name to show, and the latitude and longitude a
 * weather service looks up (degrees north and east). */
export type Place = { name: string; region?: string; country?: string; latitude: number; longitude: number; zone?: string };

/** The setting for showing temperatures in °F (true) or °C (false); without
 * it, °F for a place in the United States and °C elsewhere. */
export const FAHRENHEIT_KEY = "weather.fahrenheit";

/** The zone's main city, as its name has it: "America/Argentina/Buenos_Aires" is "Buenos Aires". */
export function cityOf(zone: string): string {
  return (zone.split("/").pop() ?? zone).replaceAll("_", " ");
}

/** Minutes east of UTC as "UTC+05:30", "UTC−08:00" or "UTC". */
export function offsetLabel(minutes: number): string {
  if (minutes === 0) return "UTC";
  const a = Math.abs(minutes);
  const pad = (n: number) => String(n).padStart(2, "0");
  return `UTC${minutes < 0 ? "−" : "+"}${pad(Math.floor(a / 60))}:${pad(a % 60)}`;
}

/** Minutes east of UTC in `zone` at `at`, from Intl; 0 if it can't tell. */
export function zoneOffset(zone: string, at: Date): number {
  try {
    const name = new Intl.DateTimeFormat("en", { timeZone: zone, timeZoneName: "longOffset" })
      .formatToParts(at)
      .find((p) => p.type === "timeZoneName")?.value;
    const m = /GMT([+-])(\d\d):(\d\d)/.exec(name ?? "");
    return m ? (m[1] === "-" ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3])) : 0;
  } catch {
    return 0;
  }
}

/** Each zone's offsets in mid-January and mid-July of a year, by "zone year". */
const offsetsCache = new Map<string, readonly [jan: number, jul: number]>();

/** A zone's offsets in mid-January and mid-July of `year`. */
function seasonOffsets(zone: string, year: number): readonly [number, number] {
  const key = `${zone} ${year}`;
  let o = offsetsCache.get(key);
  if (!o) {
    o = [zoneOffset(zone, new Date(Date.UTC(year, 0, 15))), zoneOffset(zone, new Date(Date.UTC(year, 6, 15)))];
    offsetsCache.set(key, o);
  }
  return o;
}

/** A zone's offsets this year (or `year`): "UTC+05:30", or with daylight saving
 * "UTC−08:00, −07:00 in summer". */
export function offsetsLine(row: ZoneRow, year = new Date().getUTCFullYear()): string {
  const [jan, jul] = seasonOffsets(row[0], year);
  if (jan === jul) return offsetLabel(jan);
  const standard = Math.min(jan, jul);
  const daylight = Math.max(jan, jul);
  return `${offsetLabel(standard)}, ${offsetLabel(daylight).replace("UTC", "")} in summer`;
}

/** The zone called `name`, if Settings offers it. */
export function zoneNamed(name: unknown): ZoneRow | undefined {
  return typeof name === "string" ? ZONES.find((z) => z[0] === name) : undefined;
}

/** How the time zone setting reads: the zone's city, country and offsets. */
export function zoneLine(name: unknown): string {
  if (typeof name !== "string" || name === "") return "The device's own";
  const row = zoneNamed(name);
  if (!row) return name;
  return `${cityOf(row[0])}${row[1] ? `, ${row[1]}` : ""} (${offsetsLine(row)})`;
}

/** The zones by their cities' names, as the lists show them. */
const BY_CITY: readonly ZoneRow[] = [...ZONES].sort((a, b) => {
  const [x, y] = [cityOf(a[0]), cityOf(b[0])];
  return x < y ? -1 : x > y ? 1 : a[0] < b[0] ? -1 : 1;
});

/** The zones whose name, city or country hold every word of `query`, ignoring
 * case, by city: all of them for an empty query. */
export function searchZones(query: string, zones: readonly ZoneRow[] = BY_CITY): ZoneRow[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  return zones.filter((z) => {
    const text = `${z[0].replaceAll("_", " ")} ${z[1]}`.toLowerCase();
    return words.every((w) => text.includes(w));
  });
}

/** A zone's main city as a place. */
export function placeOf(row: ZoneRow): Place {
  const [zone, country, latitude, longitude] = row;
  return { name: cityOf(zone), ...(country ? { country } : {}), latitude, longitude, zone };
}

/** The setting's value as a place, if it is one. */
export function placeFrom(value: unknown): Place | null {
  if (typeof value !== "object" || value === null) return null;
  const v = value as Record<string, unknown>;
  const ok = (n: unknown, max: number) => typeof n === "number" && Number.isFinite(n) && Math.abs(n) <= max;
  if (typeof v.name !== "string" || !ok(v.latitude, 90) || !ok(v.longitude, 180)) return null;
  return {
    name: v.name,
    ...(typeof v.region === "string" && v.region ? { region: v.region } : {}),
    ...(typeof v.country === "string" && v.country ? { country: v.country } : {}),
    latitude: v.latitude as number,
    longitude: v.longitude as number,
    ...(typeof v.zone === "string" && v.zone ? { zone: v.zone } : {}),
  };
}

/** "34.05° N, 118.24° W". */
export function coordinatesLine(p: { latitude: number; longitude: number }): string {
  const f = (n: number, pos: string, neg: string) => `${Math.abs(n).toFixed(2)}° ${n < 0 ? neg : pos}`;
  return `${f(p.latitude, "N", "S")}, ${f(p.longitude, "E", "W")}`;
}

/** "Seattle, Washington, United States": its name, region and country. */
export function placeName(p: Place): string {
  return [p.name, ...[p.region, p.country].filter((s) => s && s !== p.name)].join(", ");
}

/** "Los Angeles, United States (34.05° N, 118.24° W)". */
export function placeLine(p: Place | null): string {
  if (!p) return "Not set";
  return `${placeName(p)} (${coordinatesLine(p)})`;
}

/** A place weatherd found, as the setting keeps it. */
export function placeFound(f: FoundPlace): Place {
  return {
    name: f.name,
    ...(f.region ? { region: f.region } : {}),
    ...(f.country ? { country: f.country } : {}),
    latitude: f.latitude,
    longitude: f.longitude,
    ...(f.zone ? { zone: f.zone } : {}),
  };
}

/** Whether to show °F: the setting's choice, or by the place's country. */
export function fahrenheitFor(setting: unknown, place: Place | null): boolean {
  if (typeof setting === "boolean") return setting;
  return place?.country === "United States";
}

/** A temperature in °C as a whole number of degrees, in °F if asked. */
export function degreesLine(celsius: number, fahrenheit: boolean): string {
  const n = Math.round(fahrenheit ? (celsius * 9) / 5 + 32 : celsius);
  return `${n === 0 ? 0 : n}°${fahrenheit ? "F" : "C"}`;
}

/** "Partly cloudy, 8°C (feels like 6°C). Today 4°C to 10°C." */
export function weatherLine(w: Weather, fahrenheit: boolean): string {
  const d = (c: number) => degreesLine(c, fahrenheit);
  let line = `${w.description}, ${d(w.temperature)}`;
  if (typeof w.feelsLike === "number" && d(w.feelsLike) !== d(w.temperature)) line += ` (feels like ${d(w.feelsLike)})`;
  line += ".";
  if (typeof w.low === "number" && typeof w.high === "number") line += ` Today ${d(w.low)} to ${d(w.high)}.`;
  return line;
}

/** "Humidity 81%, wind 12 km/h" (8 mph with °F), or "" without either. */
export function detailsLine(w: Weather, fahrenheit: boolean): string {
  const parts: string[] = [];
  if (typeof w.humidity === "number") parts.push(`Humidity ${Math.round(w.humidity)}%`);
  if (typeof w.windSpeed === "number") {
    parts.push(fahrenheit ? `wind ${Math.round(w.windSpeed / 1.609344)} mph` : `wind ${Math.round(w.windSpeed)} km/h`);
  }
  return parts.join(", ");
}

/** A weather icon (Lucide's names) for a WMO code, by day or night. */
export function weatherIcon(code: number, isDay: boolean): string {
  if (code === 0 || code === 1) return isDay ? "sun" : "moon";
  if (code === 2) return isDay ? "cloud-sun" : "cloud-moon";
  if (code === 3) return "cloud";
  if (code === 45 || code === 48) return "cloud-fog";
  if (code >= 51 && code <= 57) return "cloud-drizzle";
  if ((code >= 61 && code <= 67) || (code >= 80 && code <= 82)) return "cloud-rain";
  if ((code >= 71 && code <= 77) || code === 85 || code === 86) return "cloud-snow";
  if (code >= 95) return "cloud-lightning";
  return "cloud";
}

/** A typed latitude (`max` 90) or longitude (180), in degrees: a number such
 * as "-118.24", or one with a direction, "118.24 W"; null if it isn't one. */
export function parseDegrees(text: string, max: 90 | 180): number | null {
  const m = /^\s*([+-]?\d+(?:\.\d+)?)\s*°?\s*([NSEWnsew])?\s*$/.exec(text);
  if (!m) return null;
  let n = Number(m[1]);
  const dir = m[2]?.toUpperCase();
  if (dir) {
    if ((max === 90) !== (dir === "N" || dir === "S") || n < 0) return null;
    if (dir === "S" || dir === "W") n = -n;
  }
  return Math.abs(n) <= max ? n : null;
}

/** A place typed by hand, or why it can't be one. */
export function typedPlace(name: string, lat: string, lon: string): Place | string {
  if (name.trim() === "") return "Give the place a name.";
  const latitude = parseDegrees(lat, 90);
  if (latitude === null) return "The latitude is a number of degrees from −90 to 90, or such as 34.05 N.";
  const longitude = parseDegrees(lon, 180);
  if (longitude === null) return "The longitude is a number of degrees from −180 to 180, or such as 118.24 W.";
  return { name: name.trim(), latitude, longitude };
}
