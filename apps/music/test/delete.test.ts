// Deleting songs and albums, against a fake app-host standing in for the
// compositor, db and audiod: the menus' and the album page's Delete remove just
// what was chosen and take it off Up Next, Undo brings it back, and Delete
// permanently only asks.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { Doc, UiNode } from "moxonkit";
import type { Collection } from "../src/collection.ts";
import { albumsOf, tracksOf, type Album, type Track } from "../src/library.ts";
import { entriesOf, linksTo, type Playlist } from "../src/playlists.ts";

// The app's bundler resolves `moxonkit` to the SDK's source; so does this.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context),
});
const { db, openWindow } = await import("moxonkit");
// Loaded by URL so the tests' type check (with Node's types) leaves these out:
// they're typed for the app's runtime (its timers, say).
const load = (file: string) => import(new URL(`../src/${file}`, import.meta.url).href);
type Page = (p: unknown, c: Collection, ...rest: unknown[]) => UiNode;
const { albumGrid, albumPage, playlistPage, songList }: Record<"albumGrid" | "albumPage" | "playlistPage" | "songList", Page> = await load("views.ts");
const { collection }: { collection: () => Collection } = await load("collection.ts");
const { player }: { player: () => unknown } = await load("player.ts");

const DELETE = "Delete from library";
const ERASE = "Delete permanently…";

type Op = { op: string; id?: number; type?: string; parent?: number; child?: number; props?: Record<string, unknown> };
type Watch = { type: string; part: (p: unknown) => void };

/** Stands in for app-host's `__moxon`: a window, a small database that
 * deletes, undoes and tells its watchers, and audiod's queue. */
class FakeHost {
  ops: Op[] = [];
  /** Every request to db and audiod, as `service.method`, with its parameters. */
  asked: { what: string; params: Record<string, unknown> }[] = [];
  docs: Map<string, Doc>;
  /** What each delete's change set took. */
  gone = new Map<number, Doc>();
  /** Documents db won't delete. */
  refuses = new Set<string>();
  /** The types that sync. */
  syncs: string[] = [];
  /** The tracks audiod has in Up Next. */
  queue: string[];
  /** Tells the window what the compositor would. */
  window: (p: unknown) => void = () => assert.fail("no window was opened");
  private watches: Watch[] = [];
  private changeSet = 100;

  constructor(docs: Doc[], queue: string[]) {
    this.docs = new Map(docs.map((d) => [d.id, d]));
    this.queue = queue;
  }

  async request(to: string, method: string, params: Record<string, unknown>): Promise<unknown> {
    if (method === "commit") this.ops.push(...(params as { ops: Op[] }).ops);
    if (to !== "db" && to !== "audio") return null;
    this.asked.push({ what: `${to}.${method}`, params });
    if (to === "audio" && method === "remove") this.queue.splice(params.index as number, 1);
    if (to === "db" && method === "delete") {
      const doc = this.docs.get(params.id as string);
      if (!doc || this.refuses.has(doc.id)) throw new Error(`can't delete ${String(params.id)}`);
      this.docs.delete(doc.id);
      this.gone.set(++this.changeSet, doc);
      this.tell(doc.type, { removed: [doc.id] });
      return { change_set: this.changeSet };
    }
    if (to === "db" && method === "sync_types") return { types: this.syncs };
    if (to === "db" && method === "undo") {
      const doc = this.gone.get(params.change_set as number);
      if (!doc) throw new Error("no such change set");
      this.docs.set(doc.id, doc);
      this.tell(doc.type, { added: [doc] });
      return { change_set: ++this.changeSet };
    }
    return null;
  }

  stream(to: string, method: string, params: { type?: string }, part: (p: unknown) => void) {
    if (to === "db") {
      const type = params.type ?? "";
      this.watches.push({ type, part });
      queueMicrotask(() => part({ kind: "initial", docs: [...this.docs.values()].filter((d) => d.type === type) }));
    } else if (to === "audio") {
      const queue = this.queue.map((id) => ({ id, title: id }));
      queueMicrotask(() => part({ state: "paused", queue, current: 0, position: 0, volume: 1 }));
    } else if (method === "open_window") this.window = part;
    return () => {};
  }
  exit() {}

  private tell(type: string, change: { added?: Doc[]; removed?: string[] }) {
    for (const w of this.watches) if (w.type === type) w.part({ kind: "diff", added: [], changed: [], removed: [], ...change });
  }

  /** The first tile of a grid: a stack with a context menu. */
  tile(): number | undefined {
    const stacks = new Set(this.ops.filter((op) => op.op === "create" && op.type === "vstack").map((op) => op.id));
    return this.ops.find((op) => stacks.has(op.id) && Array.isArray(op.props?.context_menu))?.id;
  }

  /** The parameter `key` of each request `what`, in the order they came. */
  sent(what: string, key: string): unknown[] {
    return this.asked.filter((r) => r.what === what).map((r) => r.params[key]);
  }
  /** The nodes of `type` made with these props, in the order they were made. */
  nodes(type: string, props: Record<string, unknown> = {}): number[] {
    return this.ops
      .filter((op) => op.op === "create" && op.type === type && Object.entries(props).every(([k, v]) => op.props?.[k] === v))
      .map((op) => op.id as number);
  }
  /** What the listener does to a node, as the compositor tells it. */
  async does(node: number | undefined, event: string, value?: unknown) {
    assert.ok(node !== undefined, `no node to send ${event} to`);
    this.window({ kind: "event", node, event, value });
    await settle();
  }
}

/** Let requests, their answers and the commits they lead to go through. */
const settle = async () => {
  for (let i = 0; i < 3; i++) await new Promise((r) => setTimeout(r, 0));
};

const doc = (id: string, type: string, data: Record<string, unknown>): Doc => ({ id, type, created: 1, updated: 1, data });
const song = (id: string, album: string, n: number) => doc(id, "Track", { title: `Song ${id}`, artist: "Someone", album, trackNumber: n });
const LIBRARY = [song("a", "First", 1), song("b", "First", 2), song("c", "First", 3), song("d", "Second", 1), song("e", "Second", 2)];

/** What's under test: a page of the app with its real player and collection. */
interface App {
  host: FakeHost;
  c: Collection;
  tracks: () => Track[];
}

/** Open a window showing `page` on the library, its first `rows` rows in view. */
async function show(
  page: (p: unknown, c: Collection, tracks: () => Track[]) => UiNode,
  { docs = LIBRARY, queue = [] as string[], rows = 5, syncs = [] as string[] } = {},
): Promise<App> {
  const host = new FakeHost(docs, queue);
  host.syncs = syncs;
  (globalThis as { __moxon?: unknown }).__moxon = host;
  let app: Omit<App, "host"> | undefined;
  const opened = openWindow({ title: "Music" }, () => {
    const live = db.live({ type: "Track" });
    const tracks = () => tracksOf(live());
    const c = collection();
    app = { c, tracks };
    return page(player(), c, tracks);
  });
  host.window({ kind: "opened", window: 3, width: 800, height: 600 });
  await opened;
  await settle();
  await host.does(host.nodes("vlist")[0], "range", [0, rows - 1]);
  assert.ok(app);
  return { host, ...app };
}

const songs = (p: unknown, c: Collection, tracks: () => Track[]) => songList(p, c, tracks);
const albums = (tracks: () => Track[]): Album[] => albumsOf(tracks()).sort((a, b) => (a.title < b.title ? -1 : 1));
const grid = (p: unknown, c: Collection, tracks: () => Track[]) => albumGrid(p, c, () => albums(tracks), () => 2, () => {}, () => {});
/** The page of the album First. */
const first = (p: unknown, c: Collection, tracks: () => Track[]) => albumPage(p, c, () => albums(tracks).find((a) => a.title === "First"), () => {});
const tableOf = (host: FakeHost) => host.nodes("vlist")[0];
const ids = (tracks: readonly { id: string }[]) => tracks.map((t) => t.id);

test("Delete from library deletes just the selected songs, and takes them off Up Next wherever they are", async () => {
  const { host, c, tracks } = await show(songs, { queue: ["b", "a", "d", "b", "e"] });
  await host.does(tableOf(host), "selection", [[1, 1], [3, 3]]);
  await host.does(tableOf(host), "context", DELETE);
  assert.deepEqual(host.sent("db.delete", "id"), ["b", "d"]);
  assert.deepEqual(host.queue, ["a", "e"]);
  assert.deepEqual(ids(tracks()), ["a", "c", "e"]);
  assert.equal(c.deleted()?.name, "2 songs");

  // The rows that moved up into the selection's places aren't selected.
  await host.does(tableOf(host), "context", DELETE);
  assert.deepEqual(host.sent("db.delete", "id"), ["b", "d"], "nothing more goes");
});

test("a row's ⋯ menu deletes the selection if the row is in it, or else just the row", async () => {
  const menuOf = (host: FakeHost, row: number) => host.nodes("menu", { icon: "ellipsis" })[row];
  const inside = await show(songs);
  await inside.host.does(tableOf(inside.host), "selection", [[0, 1]]);
  await inside.host.does(menuOf(inside.host, 1), "choose", DELETE);
  assert.deepEqual(inside.host.sent("db.delete", "id"), ["a", "b"]);

  const outside = await show(songs);
  await outside.host.does(tableOf(outside.host), "selection", [[0, 1]]);
  await outside.host.does(menuOf(outside.host, 3), "choose", DELETE);
  assert.deepEqual(outside.host.sent("db.delete", "id"), ["d"]);
  assert.equal(outside.c.deleted()?.name, "“Song d”", "one song is called by its title");
});

test("an album's context menu deletes all its songs, and no others", async () => {
  const { host, c, tracks } = await show(grid, { queue: ["d", "a", "c"], rows: 1 });
  const tile = host.tile();
  await host.does(tile, "context", DELETE);
  assert.deepEqual(host.sent("db.delete", "id"), ["a", "b", "c"]);
  assert.deepEqual(host.queue, ["d"]);
  assert.deepEqual(ids(tracks()), ["d", "e"]);
  assert.equal(c.deleted()?.name, "“First”");
});

test("the album page's Delete button deletes all its songs, and no others", async () => {
  const { host, c, tracks } = await show(first, { queue: ["d", "a", "c"] });
  await host.does(host.nodes("button", { label: "Delete" })[0], "click");
  assert.deepEqual(host.sent("db.delete", "id"), ["a", "b", "c"]);
  assert.deepEqual(host.queue, ["d"]);
  assert.deepEqual(ids(tracks()), ["d", "e"]);
  assert.equal(c.deleted()?.name, "“First”");
});

test("Delete permanently only asks: nothing is deleted, or taken off Up Next, by choosing it", async () => {
  const untouched = (host: FakeHost) => {
    assert.deepEqual(host.asked.filter((r) => r.what.startsWith("db.") && r.what !== "db.sync_types"), []);
    assert.deepEqual(host.queue, ["a", "b", "d"]);
  };
  const queue = () => ["a", "b", "d"];
  const list = await show(songs, { queue: queue() });
  await list.host.does(tableOf(list.host), "selection", [[0, 0], [3, 3]]);
  await list.host.does(tableOf(list.host), "context", ERASE);
  assert.deepEqual(list.c.erasing(), { name: "2 songs", what: "The songs and their files are", ids: ["a", "d"] });
  untouched(list.host);

  const tiles = await show(grid, { queue: queue(), rows: 1 });
  const tile = tiles.host.tile();
  await tiles.host.does(tile, "context", ERASE);
  assert.deepEqual(tiles.c.erasing(), { name: "“First”", what: "The songs and their files are", ids: ["a", "b", "c"] });
  untouched(tiles.host);
});

test("where songs sync, the menus say they go from all devices", async () => {
  const everywhere = "Delete permanently from all devices…";
  const { host, c } = await show(songs, { syncs: ["Track"] });
  await host.does(tableOf(host), "selection", [[0, 0]]);
  await host.does(tableOf(host), "context", everywhere);
  assert.deepEqual(c.erasing()?.ids, ["a"]);
  assert.equal(c.eraseChoice(), everywhere);
});

test("Undo undoes each song's change set, once", async () => {
  const { host, c, tracks } = await show(songs);
  c.deleteTracks("2 songs", ["a", "d"]);
  await settle();
  const sets = c.deleted()?.changeSets;
  assert.deepEqual(sets, [...host.gone.keys()]);
  assert.equal(sets?.length, 2);
  c.restore();
  assert.equal(c.deleted(), null, "the notice goes");
  c.restore();
  await settle();
  assert.deepEqual(host.sent("db.undo", "change_set"), sets);
  assert.deepEqual(ids(tracks()).sort(), ["a", "b", "c", "d", "e"]);
  assert.equal(c.problem(), "");
});

test("when some songs can't be deleted, it says so, and Undo brings back the ones that were", async () => {
  const { host, c, tracks } = await show(songs);
  host.refuses.add("b");
  c.deleteTracks("“First”", ["a", "b", "c"]);
  await settle();
  assert.deepEqual(ids(tracks()), ["b", "d", "e"]);
  assert.equal(c.problem(), "can't delete b");
  c.restore();
  await settle();
  assert.deepEqual(host.sent("db.undo", "change_set"), [...host.gone.keys()]);
  assert.deepEqual([...host.gone.values()].map((d) => d.id), ["a", "c"]);
  assert.deepEqual(ids(tracks()).sort(), ["a", "b", "c", "d", "e"]);

  // None could be: nothing to undo.
  host.refuses.add("d");
  c.deleteTracks("“Song d”", ["d"]);
  await settle();
  assert.equal(c.deleted(), null);
  assert.equal(c.problem(), "can't delete d");
});

test("a song in a playlist twice is deleted once; the playlist skips it, and Undo puts it back in both places", async () => {
  const stored = ["c", "a", "d", "a", "e"];
  const mix = doc("p", "Playlist", { name: "Mix", tracks: linksTo(stored) });
  let entries: () => { at: number; track: Track }[] = () => [];
  const { host, c } = await show(
    (p, c, tracks) => {
      const list = (): Playlist | undefined => c.playlists()[0];
      // As main.ts does.
      entries = () => entriesOf(list() ?? { id: "p", name: "", tracks: [] }, new Map(tracks().map((t) => [t.id, t])));
      return playlistPage(p, c, list, entries, () => {}, () => {});
    },
    { docs: [...LIBRARY, mix] },
  );
  const shown = () => entries().map((e) => e.track.id);
  assert.deepEqual(shown(), stored);

  // Both of its rows, and another song's.
  await host.does(tableOf(host), "selection", [[1, 3]]);
  await host.does(tableOf(host), "context", DELETE);
  assert.deepEqual(host.sent("db.delete", "id"), ["a", "d"]);
  assert.equal(c.deleted()?.name, "2 songs");
  assert.deepEqual(shown(), ["c", "e"]);
  assert.deepEqual(host.sent("db.update", "id"), [], "the playlist itself isn't changed");

  c.restore();
  await settle();
  assert.deepEqual(shown(), stored);
});
