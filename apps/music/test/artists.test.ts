// The artists view against a fake app-host: a list of artists, and the picked
// one's albums in a panel beside it.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { UiNode } from "moxonkit";
import { artistsOf, type Album, type Shelf } from "../src/library.ts";

// The app's bundler resolves `moxonkit` to the SDK's source; so does this.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context),
});
const { openWindow, signal } = await import("moxonkit");
// Loaded by URL so the tests' type check (with Node's types) leaves out the
// views, which are typed for the app's runtime (its timers, say).
const { artistsPage }: { artistsPage: (p: unknown, c: unknown, props: Record<string, unknown>) => UiNode } = await import(
  new URL("../src/views.ts", import.meta.url).href
);

type Op = { op: string; id?: number; type?: string; parent?: number; child?: number; props?: Record<string, unknown> };

/** Stands in for app-host's `__moxon`: applies the commits the window sends,
 * so a node's props are what the compositor would have. */
class FakeHost {
  nodes = new Map<number, { type: string; props: Record<string, unknown> }>();
  made: number[] = [];
  /** Every `scroll_to_row` sent, as [list, row]. */
  scrolls: [number, unknown][] = [];
  window: (p: unknown) => void = () => {};
  request(_to: string, method: string, params: unknown) {
    if (method !== "commit") return Promise.resolve(null);
    for (const op of (params as { ops: Op[] }).ops) {
      const id = op.id as number;
      if (op.op === "create") {
        this.nodes.set(id, { type: op.type as string, props: { ...op.props } });
        this.made.push(id);
      } else if (op.op === "destroy") this.nodes.delete(id);
      else if (op.op === "set") {
        const props = this.nodes.get(id)?.props;
        if (props) Object.assign(props, op.props);
      }
      if (op.props?.scroll_to_row !== undefined) this.scrolls.push([id, op.props.scroll_to_row]);
    }
    return Promise.resolve(null);
  }
  stream(_to: string, _method: string, _params: unknown, part: (p: unknown) => void) {
    this.window = part;
    return () => {};
  }
  exit() {}
  /** The nodes of `type` there are now, in the order they were made. */
  of(type: string): number[] {
    return this.made.filter((id) => this.nodes.get(id)?.type === type);
  }
  prop(id: number, name: string): unknown {
    return this.nodes.get(id)?.props[name];
  }
  async does(node: number, event: string, value?: unknown) {
    this.window({ kind: "event", node, event, value });
    await tick();
  }
}

const tick = () => new Promise((r) => setTimeout(r, 0));

const album = (title: string, artist: string): Album => ({ key: title, title, artist, tracks: [{ id: title, title, artist }] });
const ARTISTS = artistsOf([album("Ash", "Alder"), album("Birch", "Bramble"), album("Bark", "Bramble"), album("Cedar", "Clover")]);

async function show(picked: string | null = null) {
  const host = new FakeHost();
  (globalThis as { __moxon?: unknown }).__moxon = host;
  const [artists, setArtists] = signal<Shelf[]>(ARTISTS);
  const [name, setName] = signal<string | null>(picked);
  const opened: string[] = [];
  const window = openWindow({ title: "Music" }, () =>
    artistsPage({}, { eraseChoice: () => "Delete permanently…" }, {
      artists,
      picked: name,
      pick: setName,
      ratio: () => 0.3,
      setRatio: () => {},
      cols: () => 3,
      open: (a: Album) => opened.push(a.title),
      findCover: () => {},
    }),
  );
  host.window({ kind: "opened", window: 3, width: 800, height: 600 });
  await window;
  await tick();
  const [list, grid] = host.of("vlist");
  await host.does(list, "range", [0, ARTISTS.length - 1]);
  await host.does(grid, "range", [0, 0]);
  /** The titles of the albums in the panel. */
  const albums = () =>
    host
      .of("button")
      .filter((b) => host.prop(b, "max_w") !== undefined)
      .map((b) => host.prop(b, "label"))
      .filter((t) => t !== "");
  return { host, list, grid, albums, opened, setArtists, name };
}

test("the first artist's albums show until another is picked, and the panel follows the selection", async () => {
  const { host, list, grid, albums } = await show();
  assert.equal(host.prop(list, "selectable"), "single");
  assert.deepEqual(host.prop(list, "selected"), [[0, 0]]);
  assert.deepEqual(albums(), ["Ash"]);

  // As the arrow keys or a click select a row. The grid stays, back at its top.
  host.scrolls.length = 0;
  await host.does(list, "selection", [[1, 1]]);
  assert.deepEqual(albums(), ["Birch", "Bark"]);
  assert.deepEqual(host.of("vlist"), [list, grid], "neither list is made again");
  assert.deepEqual(host.scrolls, [[grid, 0]]);
  assert.ok(host.of("label").some((l) => host.prop(l, "text") === "2 albums, 2 songs"));
});

test("an album in the panel opens", async () => {
  const { host, opened } = await show("Clover");
  const title = host.of("button").find((b) => host.prop(b, "label") === "Cedar");
  assert.ok(title !== undefined);
  await host.does(title, "click");
  assert.deepEqual(opened, ["Cedar"]);
});

test("coming back, the artist picked before is still selected, and in view", async () => {
  const { host, list, albums } = await show("Clover");
  assert.deepEqual(host.prop(list, "selected"), [[2, 2]]);
  assert.deepEqual(albums(), ["Cedar"]);
  assert.ok(host.scrolls.some(([id, row]) => id === list && row === 2));
});

test("a search that leaves out the picked artist shows the first it finds; clearing it brings the pick back", async () => {
  const { host, list, albums, setArtists, name } = await show("Clover");
  setArtists(ARTISTS.filter((a) => a.name === "Bramble"));
  await tick();
  assert.deepEqual(host.prop(list, "selected"), [[0, 0]]);
  assert.deepEqual(albums(), ["Birch", "Bark"]);
  setArtists(ARTISTS);
  await tick();
  assert.equal(name(), "Clover");
  assert.deepEqual(host.prop(list, "selected"), [[2, 2]]);
  assert.deepEqual(albums(), ["Cedar"]);
});
