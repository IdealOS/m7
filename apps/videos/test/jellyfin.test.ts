import assert from "node:assert/strict";
import { test } from "node:test";

import type { Doc } from "@idealos/sdk";
import {
  ago,
  arrangementFrom,
  columnsFor,
  continuing,
  episodeTitle,
  itemOf,
  labelOf,
  libraries,
  loginProblem,
  mixedTitle,
  NO_SUBTITLES,
  nextUp,
  placeKey,
  progressOf,
  seasons,
  serverOf,
  shelf,
  trackLabels,
  trackOf,
  sidebarRows,
  subtitle,
  syncText,
  type Item,
} from "../src/jellyfin.ts";

const doc = (id: string, data: Record<string, unknown>) => ({ id, type: "JellyfinItem", data }) as unknown as Doc;
const POSTER = "a".repeat(64);

const item = (jid: string, kind: string, name: string, more: Record<string, unknown> = {}): Item =>
  itemOf(doc(`d-${jid}`, { jid, kind, name, ...more }))!;

test("a JellyfinItem document is an item, its odd fields left out", () => {
  const it = itemOf(
    doc("d1", {
      jid: "m1", kind: "movie", name: "The Orchard", sortName: "Orchard", library: "L", year: 2018,
      runtime: 6240, position: 600, played: false, poster: POSTER, posterTag: "t", overview: "",
    }),
  );
  assert.deepEqual(it, {
    id: "d1", jid: "m1", kind: "movie", name: "The Orchard", sortName: "orchard", library: "L",
    year: 2018, runtime: 6240, position: 600, played: false, poster: POSTER,
  });
  assert.equal(itemOf(doc("d2", { jid: "x", kind: "song", name: "A" })), null);
  assert.equal(itemOf(doc("d3", { kind: "movie", name: "A" })), null);
  assert.equal(itemOf(doc("d4", { jid: "x", kind: "movie", poster: "short", year: -1 }))!.name, "Untitled");
  assert.equal(itemOf(doc("d4", { jid: "x", kind: "movie", poster: "short" }))!.poster, undefined);
});

test("the server document says how syncing goes", () => {
  const s = serverOf(doc("s", { address: "http://tv:8096", serverName: "Den", user: "josh", syncing: true, progress: { done: 1, total: 2 } }))!;
  assert.equal(s.progress, undefined, "progress comes from jellyfind's watch, not the document");
  assert.equal(syncText(s, 0), "Syncing…");
  assert.equal(syncText({ ...s, progress: { done: 1, total: 2 } }, 0), "Syncing… 1 of 2 libraries");
  assert.equal(syncText({ ...s, syncing: false, lastSync: 0 }, 5 * 60_000), "Synced 5 minutes ago");
  assert.equal(syncText({ ...s, syncing: false, error: "Couldn't sync." }, 0), "Couldn't sync.");
  assert.equal(serverOf(doc("s", { user: "x" })), null);
  assert.equal(serverOf(undefined), null);
  assert.equal(serverOf(doc("s", { address: "http://tv" }))!.name, "http://tv");
});

test("a library shows its films and series by name; a series its seasons in order", () => {
  const items = [
    item("L2", "library", "Shows", { collection: "tvshows" }),
    item("L1", "library", "Movies", { collection: "movies" }),
    item("m2", "movie", "The Zebra", { library: "L1", sortName: "Zebra" }),
    item("m1", "movie", "Apple", { library: "L1" }),
    item("s", "series", "Show", { library: "L2" }),
    item("s2", "season", "Season 2", { library: "L2", series: "s", index: 2 }),
    item("s1", "season", "Season 1", { library: "L2", series: "s", index: 1 }),
    item("e3", "episode", "Three", { library: "L2", series: "s", season: "s2", index: 1, parentIndex: 2 }),
    item("e2", "episode", "Two", { library: "L2", series: "s", season: "s1", index: 2, parentIndex: 1 }),
    item("e1", "episode", "One", { library: "L2", series: "s", season: "s1", index: 1, parentIndex: 1, position: 60, runtime: 600 }),
    item("x", "episode", "Special", { library: "L2", series: "s" }),
  ];
  assert.deepEqual(libraries(items).map((l) => l.jid), ["L1", "L2"]);
  assert.deepEqual(shelf(items, "L1").map((i) => i.jid), ["m1", "m2"]);
  assert.deepEqual(shelf(items, "L2").map((i) => i.jid), ["s"]);
  assert.deepEqual(
    seasons(items, "s").map((s) => [s.season?.jid ?? null, s.episodes.map((e) => e.jid)]),
    [["s1", ["e1", "e2"]], ["s2", ["e3"]], [null, ["x"]]],
  );
  assert.deepEqual(continuing(items).map((i) => i.jid), ["e1"]);
  assert.equal(progressOf(items[9]!), 0.1);
  assert.equal(progressOf(items[2]!), null);
});

test("a library is arranged by name or newest first, watched things left out if asked", () => {
  const items = [
    item("a", "movie", "Apple", { library: "L", added: 1, played: true }),
    item("b", "movie", "Banana", { library: "L", added: 3 }),
    item("c", "series", "Cherry", { library: "L", added: 2 }),
    item("d", "movie", "Damson", { library: "L" }),
  ];
  const shown = (sort: "name" | "added", unwatched: boolean) => shelf(items, "L", { sort, unwatched }).map((i) => i.jid).join("");
  assert.equal(shown("name", false), "abcd");
  assert.equal(shown("added", false), "bcad", "one with no date comes last");
  assert.equal(shown("name", true), "bcd");
  assert.equal(shown("added", true), "bcd");
  assert.deepEqual(arrangementFrom({ sort: "added", unwatched: true }), { sort: "added", unwatched: true });
  for (const odd of [undefined, null, 3, "x", { sort: "size", unwatched: "yes" }]) {
    assert.deepEqual(arrangementFrom(odd), { sort: "name", unwatched: false });
  }
});

test("Next up is in the server's order, without what's started or watched", () => {
  const ep = (jid: string, more: Record<string, unknown>) =>
    item(jid, "episode", `Ep ${jid}`, { seriesName: "Show", index: 2, parentIndex: 1, ...more });
  const items = [ep("a", { nextUp: 2 }), ep("b", { nextUp: 0 }), ep("c", {}), ep("d", { nextUp: 1, position: 60 }), ep("e", { nextUp: 3, played: true })];
  assert.deepEqual(nextUp(items).map((i) => i.jid), ["b", "a"]);
  assert.deepEqual(mixedTitle(items[0]!), { name: "Show", under: "S1 E2 · Ep a" });
  assert.deepEqual(mixedTitle(item("s", "episode", "Special", { seriesName: "Show" })), { name: "Show", under: "Special" });
  assert.deepEqual(mixedTitle(item("m", "movie", "Film", { year: 2019 })), { name: "Film", under: "2019" });
});

test("items are said in words", () => {
  assert.equal(subtitle(item("m", "movie", "A", { year: 2019, runtime: 6720 })), "2019 · 1:52:00");
  assert.equal(subtitle(item("e", "episode", "A", { index: 2, parentIndex: 1, runtime: 2520, year: 2020 })), "S1 · E2 · 42:00");
  assert.equal(subtitle(item("s", "series", "A")), "");
  assert.equal(episodeTitle(item("e", "episode", "Fog Horn", { index: 2 })), "2. Fog Horn");
  assert.equal(episodeTitle(item("e", "episode", "Fog Horn")), "Fog Horn");
  assert.equal(ago(0, 30_000, "en-US"), "now");
  assert.equal(ago(0, 60_000, "en-US"), "1 minute ago");
  assert.equal(ago(0, 3 * 3_600_000, "en-US"), "3 hours ago");
  assert.equal(ago(0, 30 * 3_600_000, "en-US"), "yesterday");
  assert.equal(ago(0, 3 * 86_400_000, "en-US"), "3 days ago");
  assert.equal(ago(0, 30 * 3_600_000, "de-DE"), "gestern");
  assert.equal(loginProblem({ code: "denied", message: "x" }), "The server turned down that user name and password.");
  assert.equal(loginProblem({ code: "unreachable", message: "the server didn't answer" }), "Couldn't reach the server: the server didn't answer");
  assert.equal(columnsFor(880, 150, 18, 24), 5);
  assert.equal(columnsFor(100, 150, 18, 24), 1);
});

test("the sidebar has this device, then the server's libraries or a sign-in", () => {
  const texts = (rows: ReturnType<typeof sidebarRows>) => rows.map((r) => ("heading" in r ? `# ${r.heading}` : r.text));
  assert.deepEqual(texts(sidebarRows(null, [], 0, 0)), ["# This device", "Videos", "# Jellyfin", "Sign in…"]);
  const server = serverOf(doc("s", { address: "http://tv", serverName: "Den", user: "j" }))!;
  const libs = [item("L1", "library", "Movies", { collection: "movies" })];
  const rows = sidebarRows(server, libs, 2, 1);
  assert.deepEqual(texts(rows), ["# This device", "Videos", "# Den", "Continue watching", "Next up", "Movies"]);
  const last = rows.at(-1)!;
  assert.ok("place" in last && placeKey(last.place) === "library:L1" && last.icon === "film");
});

test("tracks are told apart by their labels, and found by them", () => {
  const tracks = [
    { index: 3, label: "English - SUBRIP" },
    { index: 4, label: "English - SUBRIP" },
    { index: 7, label: "Norwegian" },
  ];
  assert.deepEqual(trackLabels(tracks), ["English - SUBRIP", "English - SUBRIP (2)", "Norwegian"]);
  for (const t of tracks) assert.equal(trackOf(tracks, labelOf(tracks, t.index)), t.index);
  assert.equal(labelOf(tracks, null, NO_SUBTITLES), NO_SUBTITLES);
  assert.equal(trackOf(tracks, NO_SUBTITLES), null);
});
