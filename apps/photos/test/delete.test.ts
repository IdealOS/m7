// Deleting photos, against a fake db: Delete takes those asked for and Undo brings
// them all back, the viewer moves on to one that stays, and deleting for good only
// asks.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { Doc } from "moxonkit";
import type { Photo } from "../src/photos.ts";

// The app's bundler resolves `moxonkit` to the SDK's source; so does this.
const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({
  resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context),
});
const { openWindow, vstack } = await import("moxonkit");
/** What of the library these use. */
interface Library {
  photos: () => Photo[];
  current: () => Photo | undefined;
  open(index: number): void;
  picked: () => ReadonlySet<string>;
  setPicking(on: boolean): void;
  togglePick(id: string): void;
  remove(photos: readonly Photo[]): void;
  undoable: () => string | null;
  undo(): void;
  problem: () => string;
  askErase(photos: readonly Photo[]): void;
  erasing: () => { name: string; what: string; ids: readonly string[] } | null;
  letGo(ids: readonly string[]): void;
}
// Loaded by URL so the tests' type check (with Node's types) leaves it out.
const { createLibrary }: { createLibrary: () => Library } = await import(new URL("../src/library.ts", import.meta.url).href);

/** Stands in for app-host's `__moxon`: a window, and a database of photos that
 * deletes, undoes and tells its watchers. */
class FakeHost {
  docs: Map<string, Doc>;
  asked: string[] = [];
  refuses = new Set<string>();
  syncs: string[] = [];
  private gone = new Map<number, Doc>();
  private watches: { type: string; part: (p: unknown) => void }[] = [];

  constructor(ids: string[]) {
    this.docs = new Map(ids.map((id, i) => [id, { id, type: "Image", data: { blob: { $blob: id.repeat(64) }, caption: id.toUpperCase(), taken: 1000 - i } } as unknown as Doc]));
  }
  async request(to: string, method: string, params: Record<string, unknown>): Promise<unknown> {
    if (to !== "db") return null;
    this.asked.push(method);
    if (method === "sync_types") return { types: this.syncs };
    if (method === "delete") {
      const doc = this.docs.get(params.id as string);
      if (!doc || this.refuses.has(doc.id)) throw new Error("it can't go");
      this.docs.delete(doc.id);
      const set = 100 + this.gone.size;
      this.gone.set(set, doc);
      this.tell({ removed: [doc.id] });
      return { change_set: set };
    }
    if (method === "undo") {
      const doc = this.gone.get(params.change_set as number)!;
      this.docs.set(doc.id, doc);
      this.tell({ added: [doc] });
      return { change_set: 999 };
    }
    return null;
  }
  stream(to: string, method: string, params: { type?: string }, part: (p: unknown) => void) {
    if (to === "db") {
      const type = params.type ?? "";
      this.watches.push({ type, part });
      queueMicrotask(() => part({ kind: "initial", docs: [...this.docs.values()].filter((d) => d.type === type) }));
    } else if (method === "open_window") queueMicrotask(() => part({ kind: "opened", window: 1, width: 1000, height: 800 }));
    return () => {};
  }
  exit() {}
  private tell(change: object) {
    for (const w of this.watches) if (w.type === "Image") w.part({ kind: "diff", added: [], changed: [], removed: [], ...change });
  }
}

const settle = () => new Promise((r) => setTimeout(r, 5));

async function library(host: FakeHost): Promise<Library> {
  (globalThis as { __moxon?: unknown }).__moxon = host;
  let lib: Library | undefined;
  await openWindow({ title: "Photos" }, () => {
    lib = createLibrary();
    return vstack({});
  });
  await settle();
  return lib!;
}
const shown = (lib: Library) => lib.photos().map((p) => p.id).join("");

test("several go at once, the viewer moves to one that stays, and Undo brings them all back", async () => {
  const lib = await library(new FakeHost(["a", "b", "c", "d"]));
  assert.equal(shown(lib), "abcd");
  lib.open(1);
  lib.setPicking(true);
  for (const id of ["b", "c"]) lib.togglePick(id);
  lib.remove(lib.photos().filter((p) => lib.picked().has(p.id)));
  assert.equal(lib.current()?.id, "d", "past the one after it, which goes too");
  await settle();
  assert.equal(shown(lib), "ad");
  assert.equal(lib.picked().size, 0);
  assert.equal(lib.undoable(), "Deleted 2 photos");
  lib.undo();
  await settle();
  assert.equal(shown(lib), "abcd");
});

test("where photos sync it says so, and what did go can come back when one can't", async () => {
  const host = new FakeHost(["a", "b"]);
  host.syncs = ["Image"];
  host.refuses.add("b");
  const lib = await library(host);
  lib.remove(lib.photos());
  await settle();
  assert.equal(lib.undoable(), "Deleted “A” on all your devices. Its file is kept, so you can undo this.");
  assert.match(lib.problem(), /it can't go/);
  lib.undo();
  await settle();
  assert.equal(shown(lib), "ab");
});

test("deleting for good asks first, and the last photo open closes the viewer", async () => {
  const host = new FakeHost(["a"]);
  const lib = await library(host);
  lib.open(0);
  lib.askErase(lib.photos());
  assert.deepEqual(lib.erasing(), { name: "“A”", what: "The photo and its file are", ids: ["a"] });
  assert.ok(!host.asked.includes("delete") && !host.asked.includes("erase"));
  lib.letGo(["a"]);
  assert.equal(lib.current(), undefined);
});
