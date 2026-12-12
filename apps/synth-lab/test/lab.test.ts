import assert from "node:assert/strict";
import { test } from "node:test";

import {
  BLIPS,
  DEFAULT_DESIGN,
  DEFAULT_VOICE,
  designOf,
  exportJson,
  fit,
  hz,
  keys,
  melodyOf,
  noteMidi,
  noteName,
  noteSound,
  PARAMS,
  paramText,
  parseMelody,
  RANGES,
  randomize,
  savedData,
  setParam,
  STEP,
  uniqueName,
  voiceNodes,
  WAVES,
} from "../src/lab.ts";

test("editing a voice keeps each number in its range and to its step", () => {
  let v = setParam(DEFAULT_VOICE, "attack", 0.0123);
  assert.equal(v.attack, 0.01);
  v = setParam(v, "sustain", 7);
  assert.equal(v.sustain, 1);
  v = setParam(v, "cutoff", 10);
  assert.equal(v.cutoff, 50);
  v = setParam(v, "q", Number.NaN);
  assert.equal(v.q, RANGES.q.min);
  assert.equal(DEFAULT_VOICE.attack, 0.01, "the voice edited isn't changed");
  assert.equal(fit(RANGES.gain, 0.1 + 0.2), 0.3);
  assert.equal(paramText("attack", 0.01), "0.010 s");
  assert.equal(paramText("cutoff", 4000), "4000 Hz");
  assert.equal(paramText("gain", 0.4), "0.40");
});

test("a voice's nodes: oscillator, filter if any, then the gain's envelope", () => {
  assert.deepEqual(voiceNodes(DEFAULT_VOICE, 220), [
    { node: "oscillator", type: "triangle", frequency: 220 },
    { node: "filter", type: "lowpass", frequency: 4000, q: 1 },
    { node: "gain", gain: 0.4, envelope: { attack: 0.01, decay: 0.1, sustain: 0.6, release: 0.2 } },
  ]);
  const plain = voiceNodes({ ...DEFAULT_VOICE, filter: "none" });
  assert.deepEqual(plain.map((n) => n.node), ["oscillator", "gain"]);
  const s = noteSound(DEFAULT_VOICE, 69, 0.5);
  assert.equal(s.length, 0.5);
  assert.deepEqual(s.nodes[0], { node: "oscillator", type: "triangle", frequency: 440 });
});

test("note names, MIDI numbers and frequencies", () => {
  assert.equal(noteMidi("C4"), 60);
  assert.equal(noteMidi("A4"), 69);
  assert.equal(noteMidi("F#5"), 78);
  assert.equal(noteMidi("Bb3"), 58);
  assert.equal(noteMidi("c-1"), 0);
  assert.equal(noteMidi("G9"), 127);
  assert.equal(noteMidi("G#9"), undefined);
  assert.equal(noteMidi("H4"), undefined);
  assert.equal(noteName(60), "C4");
  assert.equal(noteName(70), "A#4");
  assert.ok(Math.abs(hz(60) - 261.6256) < 1e-3);
  const k = keys(4);
  assert.equal(k.length, 13);
  assert.deepEqual([k[0].label, k[1].black, k[12].label], ["C4", true, "C5"]);
});

test("a melody's text: notes, holds and rests, on steps", () => {
  const p = parseMelody("C5 E5_ . G5 _ C6__", 0.1);
  assert.ok("notes" in p);
  assert.deepEqual(
    p.notes.map((n) => [n.note, n.start, n.length]),
    [
      ["C5", 0, 0.08],
      ["E5", 0.1, 0.18],
      ["G5", 0.4, 0.18],
      ["C6", 0.6, 0.28],
    ],
  );
  assert.deepEqual(parseMelody("Bb3", 0.2), { notes: [{ note: "A#3", start: 0, length: 0.18 }] });
  assert.match((parseMelody("C5 X9", 0.1) as { error: string }).error, /"X9" isn't a note/);
  assert.match((parseMelody("_ C5", 0.1) as { error: string }).error, /holds nothing/);
  assert.match((parseMelody("  ", 0.1) as { error: string }).error, /no notes/);
  assert.match((parseMelody("C4 ".repeat(300), 0.05) as { error: string }).error, /256/);
  assert.match((parseMelody("C4 ".repeat(200), 0.2) as { error: string }).error, /30 seconds/);
  const m = melodyOf(DEFAULT_DESIGN);
  assert.ok("melody" in m && m.melody.notes.length === 4 && m.melody.voice.length === 3);
});

test("Randomize makes each blip within its ranges, every time", () => {
  let seed = 1;
  const rand = () => {
    // A small LCG, so the run is the same every time.
    seed = (seed * 1103515245 + 12345) % 2 ** 31;
    return seed / 2 ** 31;
  };
  const ends = [() => 0, () => 0.999999];
  for (const kind of BLIPS) {
    for (const r of [...ends, rand, rand, rand, rand, rand]) {
      const d = randomize(kind, r);
      for (const p of PARAMS) {
        assert.ok(d.voice[p] >= RANGES[p].min && d.voice[p] <= RANGES[p].max, `${kind} ${p} ${d.voice[p]}`);
      }
      assert.ok(WAVES.includes(d.voice.wave));
      assert.ok(d.step >= STEP.min && d.step <= STEP.max);
      const m = parseMelody(d.melody, d.step);
      assert.ok("notes" in m, `${kind}: ${d.melody}`);
      const n = m.notes.map((x) => noteMidi(x.note as string)!);
      const end = m.notes.at(-1)!;
      assert.ok(end.start + end.length < 0.6, `${kind} is a blip: ${end.start + end.length} s`);
      if (kind === "coin" || kind === "jump") assert.ok(n.at(-1)! > n[0], `${kind} rises: ${d.melody}`);
      if (kind === "laser" || kind === "hit") assert.ok(n.at(-1)! < n[0], `${kind} falls: ${d.melody}`);
      if (kind === "hit") assert.ok(d.voice.filter === "lowpass" && d.voice.cutoff <= 1200);
    }
  }
});

test("a design is saved as a melody synthd plays, and opens again as it was", () => {
  const d = { ...DEFAULT_DESIGN, alarm: true };
  const data = savedData("wake up", d);
  assert.ok(!("error" in data));
  assert.equal(data.name, "wake up");
  assert.equal(data.alarm, true);
  assert.deepEqual(designOf(data), d);
  assert.deepEqual(savedData("x", { ...d, melody: "Q1" }), { error: `"Q1" isn't a note: write it as C4, F#5 or Bb3` });
  // A sound saved elsewhere opens as near as the lab can show it.
  const other = designOf({
    name: "beep",
    melody: {
      voice: [{ node: "oscillator", type: "square", frequency: 1 }, { node: "filter", frequency: 900, q: 2 }, { node: "gain", gain: 0.3 }],
      notes: [{ note: 72, start: 0, length: 0.1 }, { note: "E5", start: 0.25, length: 0.1 }],
    },
  });
  assert.equal(other.voice.wave, "square");
  assert.deepEqual([other.voice.filter, other.voice.cutoff, other.voice.q, other.voice.gain], ["lowpass", 900, 2, 0.3]);
  assert.equal(other.melody, "C5 E5");
  assert.equal(other.step, 0.25);
});

test("export is the JSON an app ships, and names are kept apart", () => {
  const json = exportJson({ ...DEFAULT_DESIGN, alarm: true });
  assert.equal(typeof json, "string");
  const parsed = JSON.parse(json as string);
  assert.equal(parsed.alarm, true);
  assert.equal(parsed.melody.notes.length, 4);
  assert.deepEqual(Object.keys(JSON.parse(exportJson(DEFAULT_DESIGN) as string)), ["melody"]);
  assert.equal(uniqueName([], "Untitled"), "Untitled");
  assert.equal(uniqueName(["Untitled", "Untitled 2"], "Untitled"), "Untitled 3");
});
