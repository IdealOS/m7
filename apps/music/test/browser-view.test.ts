// The Songs page against a fake app-host: the column browser comes and goes
// over the table, and picking in it leaves no song selected, since the rows
// have other songs in them.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { UiNode } from "moxonkit";
import { albumOf, artistOf, genreOf, shelve, type Shelving } from "../src/browse.ts";
import type { Track } from "../src/library.ts";

const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({ resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context) });
const { memo, openWindow, signal } = await import("moxonkit");
// By URL, as in grid.test.ts.
const { songsPage }: { songsPage: (p: unknown, c: unknown, props: unknown) => UiNode } = await import(new URL("../src/views.ts", import.meta.url).href);

type Op = { op: string; id?: number; type?: string; props?: Record<string, unknown> };
const tick = () => new Promise((r) => setTimeout(r, 0));

test("picking in the column browser narrows the songs and selects none", async () => {
  const ops: Op[] = [];
  let tell: (p: unknown) => void = () => assert.fail("no window");
  (globalThis as { __moxon?: unknown }).__moxon = {
    request(_to: string, method: string, params: { ops?: Op[] }) {
      if (method === "commit") ops.push(...(params.ops ?? []));
      return Promise.resolve(null);
    },
    stream(_to: string, _method: string, _params: unknown, part: (p: unknown) => void) {
      tell = part;
      return () => {};
    },
    exit() {},
  };
  const songs: Track[] = Array.from({ length: 6 }, (_, i) => ({ id: `t${i}`, title: `Song ${i}`, genre: i < 2 ? "Jazz" : "Rock", artist: `Artist ${i % 3}`, album: `Album ${i}` }));
  const [browsing, setBrowsing] = signal(false);
  const picks = [signal<string | null>(null), signal<string | null>(null), signal<string | null>(null)];
  const opened = openWindow({ title: "Music" }, () => {
    let before = () => songs;
    const columns = [genreOf, artistOf, albumOf].map((name, i) => {
      const from = before;
      const column = memo((): Shelving => shelve(from(), name, picks[i][0]()));
      before = () => column().tracks;
      return { one: "Name", many: "Names", column, pick: picks[i][1] };
    });
    const c = { playlists: () => [], eraseChoice: () => "Delete permanently…" };
    const p = { status: () => null };
    return songsPage(p, c, { songs: () => songs, browsing, columns, ratio: () => 0.3, setRatio: () => {} });
  });
  tell({ kind: "opened", window: 3, width: 900, height: 600 });
  await opened;
  await tick();
  const lists = () => ops.filter((op) => op.op === "create" && op.type === "vlist").map((op) => op.id!);
  /** What list `id`'s prop `key` was last set to. */
  const last = (id: number, key: string) => ops.filter((op) => op.id === id && op.props && key in op.props).at(-1)?.props?.[key];
  assert.equal(lists().length, 1, "just the songs");

  ops.length = 0;
  setBrowsing(true);
  await tick();
  const [genres, artists, albums, table] = lists();
  assert.deepEqual([genres, artists, albums, table].map((id) => last(id, "count")), [3, 4, 7, 6], "All, and each name; every song");

  tell({ kind: "event", node: table, event: "selection", value: [[4, 5]] });
  await tick();
  tell({ kind: "event", node: genres, event: "selection", value: [[1, 1]] });
  await tick();
  assert.equal(picks[0][0](), "Jazz");
  assert.deepEqual([artists, albums, table].map((id) => last(id, "count")), [3, 3, 2]);
  assert.deepEqual(last(table, "selected"), [], "no song is selected");
  assert.equal(last(table, "scroll_to_row"), 0);

  tell({ kind: "event", node: genres, event: "selection", value: [[0, 0]] });
  await tick();
  assert.equal(picks[0][0](), null, "All");
  assert.equal(last(table, "count"), 6);
  tell({ kind: "close" });
});
