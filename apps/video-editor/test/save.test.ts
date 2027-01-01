// Saving, against a fake videod: the picture's let go of while the video's cut, as both
// at once can be more than a Pi's video chip has room for.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { test } from "node:test";

import type { Player } from "../src/player.ts";

const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({ resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context) });
const { player } = (await import(new URL("../src/player.ts", import.meta.url).href)) as typeof import("../src/player.ts");
const { save } = (await import(new URL("../src/save.ts", import.meta.url).href)) as typeof import("../src/save.ts");

const film = { frameRate: 30, frames: 100, points: [0, 30, 60, 90], exact: true };
const pieces = () => [{ from: 0, to: 100, kept: true }];
const settle = async () => {
  for (let i = 0; i < 4; i++) await new Promise((r) => setTimeout(r, 0));
};

/** A videod that says what it's asked, and cuts when told. */
function videod() {
  const heard: string[] = [];
  let opens = 0;
  let part: (p: unknown) => void = () => {};
  const cuts: { resolve: (r: unknown) => void; reject: (e: unknown) => void }[] = [];
  const host = {
    request(_to: string, method: string, params: { id?: string; frame?: number }) {
      heard.push(method === "seek" ? `seek ${params.id} ${params.frame}` : method);
      if (method !== "cut") return Promise.resolve(null);
      return new Promise((resolve, reject) => cuts.push({ resolve, reject }));
    },
    stream(_to: string, method: string, _params: unknown, onPart: (p: unknown) => void) {
      const id = String(++opens);
      heard.push(`${method} ${id}`);
      part = onPart;
      queueMicrotask(() => onPart({ event: "opened", id, width: 640, height: 360, frame_rate: 30, frames: 100 }));
      return () => void heard.push(`close ${id}`);
    },
  };
  Object.assign(globalThis, { __moxon: host });
  return { heard, cuts, tell: (p: unknown) => part(p) };
}

const begun = async (p: Player) => {
  const saved = save("v", "New", [{ from: 0, to: 100 }], async () => ({ covers: [], overlays: [], cards: [] }), p);
  await settle();
  return saved;
};

test("the picture's let go of before the video's cut, and comes back where it was", async () => {
  const v = videod();
  const p = player("v", film, pieces);
  await settle();
  p.seek(42);
  v.tell({ event: "position", frame: 42, playing: false });
  v.heard.length = 0;

  const saved = begun(p);
  await settle();
  assert.deepEqual(v.heard, ["close 1", "cut"]);
  assert.equal(p.session(), null);
  assert.equal(p.resting(), true);
  // What was still on its way from the picture let go of changes nothing.
  v.tell({ event: "position", frame: 7, playing: true });
  assert.deepEqual([p.frame(), p.playing(), p.problem()], [42, false, ""]);

  v.cuts[0].resolve({ doc: "new" });
  assert.equal(await saved, "new");
  await settle();
  assert.deepEqual(v.heard.slice(2), ["open 2", "seek 2 42"]);
  assert.equal(p.session()?.id, "2");
  assert.equal(p.resting(), false);
  p.close();
});

test("it comes back when saving fails too, but not once the video's closed", async () => {
  const v = videod();
  const p = player("v", film, pieces);
  await settle();
  const failed = assert.rejects(begun(p), /no room/);
  await settle();
  v.cuts[0].reject(new Error("no room"));
  await failed;
  await settle();
  assert.equal(p.session()?.id, "2");

  const saved = begun(p);
  await settle();
  p.close();
  v.cuts[1].resolve({ doc: "new" });
  await saved;
  await settle();
  assert.ok(!v.heard.includes("open 3"));
});
