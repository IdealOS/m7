// Title cards: where they go among the pieces and on the timeline, and playing them,
// against a fake videod and clock.

import assert from "node:assert/strict";
import { registerHooks } from "node:module";
import { mock, test } from "node:test";

import { faded, type Film, type Pieces, read, split, sped, toggled, untouched, whole, written } from "../src/pieces.ts";
import { fromLine, length, level, lines, parted, placeFor, plan, readTitles, reel, span, type Titles, titled, toLine } from "../src/titles.ts";

const sdkUrl = new URL("../../../sdk/src/index.ts", import.meta.url).href;
registerHooks({ resolve: (specifier, context, next) => next(specifier === "moxonkit" ? sdkUrl : specifier, context) });
const { player } = (await import(new URL("../src/player.ts", import.meta.url).href)) as typeof import("../src/player.ts");

const film: Film = { frameRate: 30, frames: 100, points: [0, 30, 60, 90], exact: true };
const card = (id: string, at: number, frames = 15) => ({ id, at, frames, text: id, more: "" });
/** Kept but for 30 to 60. */
const gap = toggled(split(split(whole(100), 30), 60), 1);
const said = (pieces: Pieces, titles: Titles) => reel(pieces, titles).map((i) => (i.kind === "card" ? i.title.id : `${i.from}-${i.to}${i.speed > 1 ? `x${i.speed}` : ""}`)).join(" ");

test("cards go between what's kept, wherever they are", () => {
  assert.equal(said(whole(100), [card("a", 0), card("b", 0), card("c", 100)]), "a b 0-100 c");
  assert.equal(said(whole(100), [card("a", 40)]), "0-40 a 40-100");
  // In what's taken out, at either end of it, or with nothing kept.
  for (const at of [30, 45, 60]) assert.equal(said(gap, [card("a", at)]), "0-30 a 60-100");
  assert.equal(said(toggled(whole(100), 0), [card("a", 40)]), "a");
  assert.equal(said(sped(whole(100), 0, 4), [card("a", 50)]), "0-50x4 a 50-100x4");

  const items = reel(gap, [card("a", 0), card("b", 45), card("c", 100)]);
  assert.deepEqual(plan(items).parts, [{ from: 0, to: 30 }, { from: 60, to: 100 }]);
  assert.deepEqual(plan(items).cards.map((c) => `${c.title.id}${c.before}`), ["a0", "b1", "c2"]);
  assert.equal(length(items), 70 + 45);
});

test("a new one goes at the playhead, or after the last frame of a part", () => {
  assert.deepEqual([0, 12, 29, 60, 98, 99].map((f) => placeFor(gap, f)), [0, 12, 30, 60, 98, 100]);
  let t = titled(film, [], 50, "b");
  t = titled(film, t, 0, "a");
  t = titled(film, t, 50, "c");
  assert.deepEqual(t.map((c) => [c.id, c.at, c.frames]), [["a", 0, 90], ["b", 50, 90], ["c", 50, 90]]);
  assert.deepEqual(parted(whole(100), t).map((p) => p.from), [0, 50]);
});

test("the timeline's longer by them, and every place on it is one place", () => {
  const t = [card("a", 0), card("b", 50), card("c", 50, 5), card("d", 100)];
  assert.equal(span(film, t), 150);
  for (let at = 0; at < 150; at++) assert.equal(toLine(t, fromLine(film, t, at)), at);
  assert.deepEqual(fromLine(film, t, 14), { frame: 0, card: { id: "a", into: 14 } });
  assert.deepEqual(fromLine(film, t, 15), { frame: 0 });
  assert.deepEqual(fromLine(film, t, 82), { frame: 50, card: { id: "c", into: 2 } });
  assert.deepEqual(fromLine(film, t, 149), { frame: 99, card: { id: "d", into: 14 } });
});

test("its lines are in the middle, the smaller one under", () => {
  const size = { w: 1920, h: 1080 };
  const [big, small] = lines({ ...card("a", 0), text: "Hello", more: "a word" }, size);
  assert.ok(big!.size > small!.size && big!.y + big!.size < small!.y);
  assert.ok(big!.y > 400 && small!.y + small!.size < 680);
  assert.deepEqual(lines({ ...card("a", 0), text: " " }, size), []);
});

test("what isn't a title is left out of a document's", () => {
  const good = card("a", 50);
  const bad = [null, { ...good, at: 101 }, { ...good, frames: 0 }, { ...good, frames: 1e6 }, { ...good, text: 3 }, { id: "x" }];
  assert.deepEqual(readTitles([good, ...bad, card("b", 0)], film).map((t) => t.id), ["b", "a"]);
  assert.deepEqual(readTitles("no", film), []);
});

test("a piece fades at its own ends, however it's split and whatever's put in it", () => {
  const all = faded(film, faded(film, whole(100), 0, "fadeIn"), 0, "fadeOut");
  assert.deepEqual(all, [{ from: 0, to: 100, kept: true, fadeIn: 15, fadeOut: 15 }]);
  assert.equal(untouched(all), false);
  assert.deepEqual(read(JSON.parse(JSON.stringify(written(all))), film), all);
  assert.deepEqual(faded(film, faded(film, all, 0, "fadeIn"), 0, "fadeOut"), whole(100));

  assert.deepEqual(plan(reel(split(all, 40), [])).parts, [{ from: 0, to: 100, fade_in: 15, fade_out: 15 }]);
  const between = plan(reel(all, [{ ...card("a", 40, 20), fadeIn: 15 }]));
  assert.deepEqual(between.parts, [{ from: 0, to: 40, fade_in: 15 }, { from: 40, to: 100, fade_out: 15 }]);
  // Pieces that meet are apart where one fades, and a short one's fades are shorter.
  const two = faded(film, split(whole(100), 20), 0, "fadeOut");
  assert.deepEqual(plan(reel(two, [])).parts, [{ from: 0, to: 20, fade_out: 10 }, { from: 20, to: 100 }]);
  assert.deepEqual(plan(reel(sped(two, 0, 4), [])).parts[0], { from: 0, to: 20, speed: 4, fade_out: 2 });
});

test("the picture's as dark as it will be", () => {
  const items = reel(faded(film, faded(film, whole(100), 0, "fadeIn"), 0, "fadeOut"), [{ ...card("a", 100, 10), fadeOut: 5 }]);
  const at = (frame: number) => level(items, { frame });
  assert.deepEqual([0, 3, 15, 50, 85, 96, 99].map(at), [0, 0.2, 1, 1, 14 / 15, 0.2, 0]);
  const on = (into: number) => level(items, { frame: 99, card: { id: "a", into } });
  assert.deepEqual([0, 4, 5, 9].map(on), [1, 1, 0.8, 0]);
  assert.equal(level(reel(gap, []), { frame: 45 }), 1);
});

/** A videod whose picture is where it was last asked to be, and which says so when told to. */
function videod() {
  const heard: string[] = [];
  let part: (p: unknown) => void = () => {};
  let playing = false;
  const host = {
    request(_to: string, method: string, params: { frame?: number }) {
      heard.push(method === "seek" ? `seek ${params.frame}` : method);
      if (method === "play" || method === "pause") playing = method === "play";
      if (method === "seek") queueMicrotask(() => part({ event: "position", frame: params.frame, playing }));
      return Promise.resolve(null);
    },
    stream(_to: string, _method: string, _params: unknown, onPart: (p: unknown) => void) {
      part = onPart;
      queueMicrotask(() => onPart({ event: "opened", id: "1", width: 640, height: 360, frame_rate: 30, frames: 100 }));
      return () => {};
    },
  };
  Object.assign(globalThis, { __moxon: host });
  return { heard, tell: (p: unknown) => part(p) };
}
const settle = async () => {
  for (let i = 0; i < 4; i++) await new Promise((r) => setImmediate(r));
};
/** Time goes by. */
const pass = async (ms: number) => {
  for (let t = 0; t < ms; t += 50) {
    mock.timers.tick(50);
    await settle();
  }
};

test("playing shows each card for its time, in its place", async () => {
  mock.timers.enable({ apis: ["setTimeout", "Date"] });
  try {
    const v = videod();
    const p = player("v", film, () => gap, () => [card("a", 0, 30), card("b", 45, 30), card("c", 100, 30)]);
    await settle();
    assert.deepEqual([p.frame(), p.card()], [0, { id: "a", into: 0 }]);

    p.toggle();
    await pass(500);
    assert.equal(p.card()?.id, "a");
    assert.equal(p.playing(), true);
    assert.ok(!v.heard.includes("play"));
    await pass(600);
    assert.equal(p.card(), null);
    assert.equal(v.heard.at(-1), "play");

    // To 30, where the next is: the picture goes on ahead to what comes after it.
    v.heard.length = 0;
    await pass(1100);
    assert.equal(p.card()?.id, "b");
    assert.deepEqual(v.heard, ["pause", "seek 60"]);
    await pass(1100);
    assert.deepEqual([p.card(), p.playing(), v.heard.at(-1)], [null, true, "play"]);

    // videod stops at the end by itself, and the last card's still to come, and stays.
    v.tell({ event: "position", frame: 99, playing: false });
    v.tell({ event: "ended" });
    await settle();
    assert.deepEqual([p.card()?.id, p.playing()], ["c", true]);
    await pass(1200);
    assert.deepEqual([p.card(), p.playing()], [{ id: "c", into: 29 }, false]);
    // And again from the top.
    p.toggle();
    assert.equal(p.card()?.id, "a");
    p.close();
  } finally {
    mock.timers.reset();
  }
});

test("pausing on a card stays there, and seeking leaves it", async () => {
  mock.timers.enable({ apis: ["setTimeout", "Date"] });
  try {
    const v = videod();
    let titles: Titles = [card("a", 0, 30)];
    const p = player("v", film, () => whole(100), () => titles);
    await settle();
    p.toggle();
    await pass(400);
    p.toggle();
    await pass(2000);
    assert.equal(p.playing(), false);
    const into = p.card()?.into ?? 0;
    assert.ok(into > 5 && into < 15, String(into));

    // On from there, then off it while playing: the video's what plays.
    p.toggle();
    await pass(200);
    p.seek(50);
    await settle();
    assert.deepEqual([p.card(), p.frame(), p.playing()], [null, 50, true]);
    assert.ok(v.heard.includes("play"));

    p.seek(0, false, { id: "a", into: 3 });
    titles = [];
    p.changed();
    assert.equal(p.card(), null);
    p.close();
  } finally {
    mock.timers.reset();
  }
});

test("in a part that fades, where playing is is counted between what videod says", async () => {
  mock.timers.enable({ apis: ["setTimeout", "Date"] });
  try {
    videod();
    const p = player("v", film, () => faded(film, whole(100), 0, "fadeIn"));
    await settle();
    p.toggle();
    await pass(300);
    assert.equal(p.frame(), 0);
    assert.ok(p.closely() >= 7 && p.closely() <= 9, String(p.closely()));
    p.toggle();
    assert.equal(p.closely(), p.frame());
    p.close();
  } finally {
    mock.timers.reset();
  }
});
