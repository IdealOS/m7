// Writes apps/settings/src/zones.ts, the time zones Settings offers, from the
// zoneinfo database's zone.tab and iso3166.tab: each zone's IANA name, its
// country, its main city's place, and its offsets from UTC in January and July
// (Settings runs without Intl, so it can't work those out itself).
//
//   node tools/gen-time-zones.ts [ZONEINFO]   (default /usr/share/zoneinfo)

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const OUT = "apps/settings/src/zones.ts";
const ZONEINFO = process.argv[2] ?? "/usr/share/zoneinfo";

const rows = (file: string) =>
  readFileSync(resolve(ZONEINFO, file), "utf8")
    .split("\n")
    .filter((l) => l && !l.startsWith("#"))
    .map((l) => l.split("\t"));

const countries = new Map(rows("iso3166.tab").map(([code, name]) => [code, name]));

/** `+DDMM[SS]` or `+DDDMM[SS]`, in degrees, to 4 places. */
function degrees(s: string, degreeDigits: number): number {
  const sign = s[0] === "-" ? -1 : 1;
  const d = Number(s.slice(1, 1 + degreeDigits));
  const m = Number(s.slice(1 + degreeDigits, 3 + degreeDigits));
  const sec = Number(s.slice(3 + degreeDigits) || "0");
  return Math.round(sign * (d + m / 60 + sec / 3600) * 1e4) / 1e4;
}

/** Minutes east of UTC in `zone` at `date`. */
function offset(zone: string, date: Date): number {
  const name = new Intl.DateTimeFormat("en", { timeZone: zone, timeZoneName: "longOffset" })
    .formatToParts(date)
    .find((p) => p.type === "timeZoneName")!.value;
  const m = /GMT([+-])(\d\d):(\d\d)/.exec(name);
  return m ? (m[1] === "-" ? -1 : 1) * (Number(m[2]) * 60 + Number(m[3])) : 0;
}

const year = new Date().getUTCFullYear();
const jan = new Date(Date.UTC(year, 0, 15));
const jul = new Date(Date.UTC(year, 6, 15));

const zones = rows("zone.tab").map(([code, coords, zone]) => {
  const m = /^([+-]\d+)([+-]\d+)$/.exec(coords)!;
  const lat = degrees(m[1], 2);
  const lon = degrees(m[2], 3);
  return [zone, countries.get(code) ?? code, lat, lon, offset(zone, jan), offset(zone, jul)] as const;
});
zones.push(["UTC", "", 0, 0, 0, 0]);
zones.sort((a, b) => (a[0] < b[0] ? -1 : 1));

const text = `// The time zones Settings offers, written by tools/gen-time-zones.ts from the
// zoneinfo database (${zones.length} zones). Don't edit by hand.

/** A time zone: its IANA name, its country, its main city's latitude and
 * longitude, and its offsets from UTC in minutes in January and in July. */
export type ZoneRow = readonly [name: string, country: string, lat: number, lon: number, jan: number, jul: number];

export const ZONES: readonly ZoneRow[] = [
${zones.map((z) => "  " + JSON.stringify(z) + ",").join("\n")}
];
`;
writeFileSync(resolve(REPO, OUT), text);
console.log(`wrote ${OUT}: ${zones.length} zones`);
