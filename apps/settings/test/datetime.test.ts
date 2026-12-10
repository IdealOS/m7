// The Date & Time and Location sections: time zones and places.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  cityOf,
  degreesLine,
  detailsLine,
  fahrenheitFor,
  placeFound,
  placeName,
  weatherIcon,
  weatherLine,
  coordinatesLine,
  offsetLabel,
  offsetsLine,
  zoneOffset,
  parseDegrees,
  placeFrom,
  placeLine,
  placeOf,
  searchZones,
  typedPlace,
  zoneLine,
  zoneNamed,
} from "../src/datetime.ts";
import { ZONES } from "../src/zones.ts";

test("zones read as their cities and offsets", () => {
  assert.equal(cityOf("America/Argentina/Buenos_Aires"), "Buenos Aires");
  assert.equal(cityOf("UTC"), "UTC");
  assert.equal(offsetLabel(0), "UTC");
  assert.equal(offsetLabel(330), "UTC+05:30");
  assert.equal(offsetLabel(-480), "UTC−08:00");
  assert.equal(offsetsLine(zoneNamed("America/Los_Angeles")!), "UTC−08:00, −07:00 in summer");
  assert.equal(offsetsLine(zoneNamed("Australia/Sydney")!), "UTC+10:00, +11:00 in summer", "summer in January");
  assert.equal(offsetsLine(zoneNamed("Asia/Kolkata")!), "UTC+05:30");
  assert.equal(zoneLine(undefined), "The device's own");
  assert.equal(zoneLine(null), "The device's own");
  assert.equal(zoneLine("Europe/Paris"), "Paris, France (UTC+01:00, +02:00 in summer)");
  assert.equal(zoneLine("Some/Other"), "Some/Other", "a zone Settings doesn't list still shows");
});

test("searching zones by city, region or country", () => {
  assert.equal(searchZones("").length, ZONES.length);
  assert.deepEqual(searchZones("los angeles").map((z) => z[0]), ["America/Los_Angeles"]);
  assert.ok(searchZones("japan").some((z) => z[0] === "Asia/Tokyo"));
  assert.ok(searchZones("AMERICA new").some((z) => z[0] === "America/New_York"));
  assert.deepEqual(searchZones("zzzz"), []);
  const cities = searchZones("").map((z) => cityOf(z[0]));
  assert.deepEqual(cities, [...cities].sort(), "by city");
  assert.ok(ZONES.every((z, i) => i === 0 || ZONES[i - 1][0] < z[0]), "sorted, no repeats");
});

test("places from zones and from the setting", () => {
  const la = placeOf(zoneNamed("America/Los_Angeles")!);
  assert.deepEqual(la, { name: "Los Angeles", country: "United States", latitude: 34.0522, longitude: -118.2428, zone: "America/Los_Angeles" });
  assert.equal(placeLine(la), "Los Angeles, United States (34.05° N, 118.24° W)");
  assert.equal(placeLine(null), "Not set");
  assert.deepEqual(placeFrom(la), la);
  assert.deepEqual(placeFrom({ name: "Home", latitude: -33.9, longitude: 18.4, country: "" }), { name: "Home", latitude: -33.9, longitude: 18.4 });
  assert.equal(placeFrom({ name: "Nowhere", latitude: 91, longitude: 0 }), null);
  assert.equal(placeFrom({ latitude: 1, longitude: 2 }), null);
  assert.equal(placeFrom("Paris"), null);
  assert.equal(coordinatesLine({ latitude: -33.9249, longitude: 18.4241 }), "33.92° S, 18.42° E");
});

test("typed coordinates", () => {
  assert.equal(parseDegrees("34.05", 90), 34.05);
  assert.equal(parseDegrees(" -118.24 ", 180), -118.24);
  assert.equal(parseDegrees("118.24 W", 180), -118.24);
  assert.equal(parseDegrees("33.9° s", 90), -33.9);
  assert.equal(parseDegrees("118 N", 180), null, "a latitude's direction for a longitude");
  assert.equal(parseDegrees("-5 S", 90), null);
  assert.equal(parseDegrees("95", 90), null);
  assert.equal(parseDegrees("north", 90), null);
  assert.deepEqual(typedPlace(" Home ", "47.6", "122.3 W"), { name: "Home", latitude: 47.6, longitude: -122.3 });
  assert.match(typedPlace("", "1", "2") as string, /name/);
  assert.match(typedPlace("Home", "x", "2") as string, /latitude/);
  assert.match(typedPlace("Home", "1", "200") as string, /longitude/);
});

test("places weatherd found", () => {
  const seattle = placeFound({ name: "Seattle", region: "Washington", country: "United States", latitude: 47.6, longitude: -122.33, zone: "America/Los_Angeles" });
  assert.deepEqual(seattle, { name: "Seattle", region: "Washington", country: "United States", latitude: 47.6, longitude: -122.33, zone: "America/Los_Angeles" });
  assert.equal(placeName(seattle), "Seattle, Washington, United States");
  assert.deepEqual(placeFrom(seattle), seattle, "the region is kept");
  assert.deepEqual(placeFound({ name: "Monaco", country: "Monaco", region: null, zone: null, latitude: 43.7, longitude: 7.4 }), {
    name: "Monaco",
    country: "Monaco",
    latitude: 43.7,
    longitude: 7.4,
  });
  assert.equal(placeName({ name: "Monaco", country: "Monaco", latitude: 0, longitude: 0 }), "Monaco");
});

test("the weather in words", () => {
  const w = { temperature: 8.4, feelsLike: 5.9, humidity: 81, windSpeed: 12.2, code: 2, description: "Partly cloudy", isDay: true, high: 10.1, low: 4.3, time: 0 };
  assert.equal(weatherLine(w, false), "Partly cloudy, 8°C (feels like 6°C). Today 4°C to 10°C.");
  assert.equal(weatherLine(w, true), "Partly cloudy, 47°F (feels like 43°F). Today 40°F to 50°F.");
  assert.equal(weatherLine({ ...w, feelsLike: 8.2, high: null }, false), "Partly cloudy, 8°C.");
  assert.equal(detailsLine(w, false), "Humidity 81%, wind 12 km/h");
  assert.equal(detailsLine(w, true), "Humidity 81%, wind 8 mph");
  assert.equal(detailsLine({ ...w, humidity: null, windSpeed: null }, true), "");
  assert.equal(degreesLine(-0.3, false), "0°C", "no minus zero");
  assert.equal(fahrenheitFor(undefined, { name: "Seattle", country: "United States", latitude: 0, longitude: 0 }), true);
  assert.equal(fahrenheitFor(undefined, { name: "Paris", country: "France", latitude: 0, longitude: 0 }), false);
  assert.equal(fahrenheitFor(false, { name: "Seattle", country: "United States", latitude: 0, longitude: 0 }), false);
  assert.equal(fahrenheitFor(undefined, null), false);
  assert.equal(weatherIcon(0, true), "sun");
  assert.equal(weatherIcon(1, false), "moon");
  assert.equal(weatherIcon(63, true), "cloud-rain");
  assert.equal(weatherIcon(73, true), "cloud-snow");
  assert.equal(weatherIcon(95, false), "cloud-lightning");
});

test("offsets come from Intl, for the year asked", () => {
  assert.equal(zoneOffset("Asia/Kathmandu", new Date(Date.UTC(2026, 0, 15))), 345);
  assert.equal(zoneOffset("America/Los_Angeles", new Date(Date.UTC(2026, 6, 15))), -420);
  assert.equal(zoneOffset("UTC", new Date()), 0);
  assert.equal(zoneOffset("Mars/Olympus", new Date()), 0, "not a zone");
  assert.equal(offsetsLine(zoneNamed("Europe/Paris")!, 2026), "UTC+01:00, +02:00 in summer");
});
