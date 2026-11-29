// Puts 25 pretend songs (five albums, ratings, no real audio) into the database
// of the bus in IDEALOS_BUS, for trying the Music app without importing music.
// tools/run-hosted runs it on a fresh data directory.
// Usage: node tools/seed-music.ts   (with osctl built: cargo build -p osctl)

import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

const osctl = join(import.meta.dirname, "..", "target", "debug", "osctl");

/** Album, artist, year, genre and track titles. */
const ALBUMS: [string, string, number, string, string[]][] = [
  ["Northern Lights", "Aurora Vale", 2019, "Pop", ["Golden Hours", "Paper Moons", "Slow Tide", "Night Drive", "Ember", "Afterglow"]],
  ["Concrete Garden", "The Lanterns", 2016, "Rock", ["Static Bloom", "Rooftops", "Iron Rain", "Hollow Town", "Neon Saints"]],
  ["Blue Hour Sessions", "Mara Quinn Trio", 2021, "Jazz", ["Blue Hour", "Cobblestone", "Late Train", "Velvet Room"]],
  ["Field Recordings", "Elm & Ash", 2014, "Folk", ["River Song", "Old Roads", "Winter Wheat", "Lanternfly", "Home Again", "Sparrow"]],
  ["Signal Lost", "Kairo", 2023, "Electronic", ["Boot Sequence", "Low Orbit", "Carrier Wave", "Signal Lost"]],
];

const db = (...args: string[]) => execFileSync(osctl, ["db", ...args]).toString();

// A Track needs an audio blob. These songs share one that isn't really audio,
// so playing them fails; everything else in Music works.
const dir = mkdtempSync(join(tmpdir(), "seed-music-"));
const file = join(dir, "audio.bin");
writeFileSync(file, "not really audio");
const hash = db("put-blob", file).match(/[0-9a-f]{64}/)?.[0];
rmSync(dir, { recursive: true });
if (!hash) throw new Error("put-blob gave no hash");

let n = 0;
for (const [album, artist, year, genre, titles] of ALBUMS) {
  titles.forEach((title, i) => {
    n++;
    const rating = n % 3 === 0 ? {} : { rating: 1 + (n % 5) };
    const track = { audio: { $blob: hash }, title, artist, album, albumArtist: artist, year, genre, trackNumber: i + 1, duration: 150 + ((n * 37) % 160), ...rating };
    db("create", "Track", JSON.stringify(track));
  });
}
console.log(`seed-music: ${n} pretend songs`);
