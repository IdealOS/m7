// Synth Lab's model: a design (a voice, a melody, whether it's an alarm), the
// sounds and melodies it plays as, the keyboard, a randomizer of sfxr-style
// blips, and the Sound documents designs are saved as. No UI here, so it's
// tested on its own.

import type { SynthFilterType, SynthMelody, SynthNode, SynthNote, SynthSound, SynthWave } from "@idealos/sdk";

export const WAVES: SynthWave[] = ["sine", "square", "sawtooth", "triangle"];
/** The filters the lab offers: none, or one of the Web Audio API's. */
export type Filter = "none" | Extract<SynthFilterType, "lowpass" | "highpass" | "bandpass">;
export const FILTERS: Filter[] = ["none", "lowpass", "highpass", "bandpass"];

/** A voice: an oscillator, an optional filter, and a gain with an envelope. */
export interface Voice {
  wave: SynthWave;
  /** Envelope times, in seconds, and the sustain as a share of the gain. */
  attack: number;
  decay: number;
  sustain: number;
  release: number;
  /** 0 to 1. */
  gain: number;
  filter: Filter;
  /** The filter's frequency, in Hz, and its Q. */
  cutoff: number;
  q: number;
}

/** A voice's numbers, which the lab shows as sliders. */
export type Param = "attack" | "decay" | "sustain" | "release" | "gain" | "cutoff" | "q";

export interface Range {
  label: string;
  min: number;
  max: number;
  step: number;
  unit: string;
}

export const RANGES: Record<Param, Range> = {
  attack: { label: "Attack", min: 0, max: 1, step: 0.005, unit: "s" },
  decay: { label: "Decay", min: 0, max: 1, step: 0.005, unit: "s" },
  sustain: { label: "Sustain", min: 0, max: 1, step: 0.01, unit: "" },
  release: { label: "Release", min: 0, max: 2, step: 0.01, unit: "s" },
  gain: { label: "Gain", min: 0, max: 1, step: 0.01, unit: "" },
  cutoff: { label: "Cutoff", min: 50, max: 12000, step: 10, unit: "Hz" },
  q: { label: "Q", min: 0.1, max: 20, step: 0.1, unit: "" },
};
export const PARAMS = Object.keys(RANGES) as Param[];

/** A sound in the making: its voice, a melody of note names (see
 * `parseMelody`), how long each of its steps lasts, and whether it plays as an
 * alarm. */
export interface Design {
  voice: Voice;
  melody: string;
  /** Seconds per step of the melody. */
  step: number;
  alarm: boolean;
}

export const STEP: Range = { label: "Step", min: 0.02, max: 0.5, step: 0.005, unit: "s" };

export const DEFAULT_VOICE: Voice = {
  wave: "triangle",
  attack: 0.01,
  decay: 0.1,
  sustain: 0.6,
  release: 0.2,
  gain: 0.4,
  filter: "lowpass",
  cutoff: 4000,
  q: 1,
};

export const DEFAULT_DESIGN: Design = { voice: DEFAULT_VOICE, melody: "C5 E5 G5 C6__", step: 0.12, alarm: false };

/** `voice` with `param` set to `value`, kept in its range and to its step. */
export function setParam(voice: Voice, param: Param, value: number): Voice {
  return { ...voice, [param]: fit(RANGES[param], value) };
}

/** `value` kept within `r` and rounded to its step. */
export function fit(r: Range, value: number): number {
  if (!Number.isFinite(value)) return r.min;
  const stepped = r.min + Math.round((value - r.min) / r.step) * r.step;
  // Rounding to the step's decimals keeps 0.1 + 0.2 from showing as 0.30000000000000004.
  const decimals = Math.max(0, -Math.floor(Math.log10(r.step)) + 1);
  return Number(Math.min(r.max, Math.max(r.min, stepped)).toFixed(decimals));
}

/** A param's value as the lab shows it. */
export function paramText(param: Param, value: number): string {
  const r = RANGES[param];
  const text = param === "cutoff" ? String(Math.round(value)) : value.toFixed(r.step < 0.01 ? 3 : 2);
  return r.unit ? `${text} ${r.unit}` : text;
}

/** The voice's nodes, its oscillator at `frequency`. */
export function voiceNodes(v: Voice, frequency = 440): SynthNode[] {
  const nodes: SynthNode[] = [{ node: "oscillator", type: v.wave, frequency }];
  if (v.filter !== "none") nodes.push({ node: "filter", type: v.filter, frequency: v.cutoff, q: v.q });
  nodes.push({
    node: "gain",
    gain: v.gain,
    envelope: { attack: v.attack, decay: v.decay, sustain: v.sustain, release: v.release },
  });
  return nodes;
}

/** The voice playing MIDI note `midi`, held `length` seconds: what the keyboard plays. */
export function noteSound(v: Voice, midi: number, length = 0.3): SynthSound {
  return { nodes: voiceNodes(v, hz(midi)), length };
}

const NAMES = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
const LETTERS: Record<string, number> = { C: 0, D: 2, E: 4, F: 5, G: 7, A: 9, B: 11 };

/** A note name (`C4` is middle C, 60; `F#5`, `Bb3`) as a MIDI number, if it is one. */
export function noteMidi(name: string): number | undefined {
  const m = /^([A-Ga-g])([#b]?)(-1|[0-9])$/.exec(name);
  if (!m) return undefined;
  const n = LETTERS[m[1].toUpperCase()] + (m[2] === "#" ? 1 : m[2] === "b" ? -1 : 0) + (Number(m[3]) + 1) * 12;
  return n >= 0 && n <= 127 ? n : undefined;
}

/** MIDI note `midi`'s name, with sharps. */
export function noteName(midi: number): string {
  return `${NAMES[((midi % 12) + 12) % 12]}${Math.floor(midi / 12) - 1}`;
}

/** MIDI note `midi`'s frequency, in Hz (A4, 69, is 440). */
export function hz(midi: number): number {
  return 440 * 2 ** ((midi - 69) / 12);
}

/**
 * A melody's notes from its text: steps separated by spaces, each a note name
 * (`C5`), `.` for a rest, or `_` to hold the note before one more step. A
 * note's name can carry its holds, as in `C6__` (three steps). Each note lasts
 * its steps less a little, so repeated notes are heard apart.
 */
export function parseMelody(text: string, step: number): { notes: SynthNote[] } | { error: string } {
  const notes: SynthNote[] = [];
  let at = 0;
  let last: SynthNote | undefined;
  for (const token of text.trim().split(/\s+/).filter((t) => t !== "")) {
    const m = /^([^_]*)(_*)$/.exec(token)!;
    const [name, holds] = [m[1], m[2].length];
    if (name === "" || name === ".") {
      if (name === "" && !last) return { error: `"${token}" holds nothing: put a note first` };
      if (name === "" && last) last.length += holds * step;
      at += Math.max(holds, 1) * step;
      if (name === ".") last = undefined;
      continue;
    }
    const midi = noteMidi(name);
    if (midi === undefined) return { error: `"${name}" isn't a note: write it as C4, F#5 or Bb3` };
    last = { note: noteName(midi), start: round(at), length: (1 + holds) * step };
    notes.push(last);
    at += (1 + holds) * step;
  }
  for (const n of notes) n.length = round(Math.max(n.length - Math.min(0.02, step * 0.2), 0.01));
  if (notes.length === 0) return { error: "The melody has no notes." };
  if (notes.length > 256) return { error: "A melody has at most 256 notes." };
  if (notes.at(-1)!.start + notes.at(-1)!.length > 30) return { error: "A melody lasts at most 30 seconds." };
  return { notes };
}

function round(x: number): number {
  return Math.round(x * 1e6) / 1e6;
}

/** What a design plays as: its melody, in its voice. */
export function melodyOf(d: Design): { melody: SynthMelody } | { error: string } {
  const parsed = parseMelody(d.melody, d.step);
  if ("error" in parsed) return parsed;
  return { melody: { voice: voiceNodes(d.voice), notes: parsed.notes } };
}

/** One key of the on-screen keyboard. */
export interface Key {
  midi: number;
  label: string;
  black: boolean;
}

/** An octave of keys from C in octave `octave`, and the C above. */
export function keys(octave: number): Key[] {
  const first = (octave + 1) * 12;
  return Array.from({ length: 13 }, (_, i) => {
    const midi = first + i;
    return { midi, label: noteName(midi), black: NAMES[i % 12].includes("#") };
  });
}

/** The kinds of blip Randomize makes. */
export type Blip = "coin" | "jump" | "laser" | "hit";
export const BLIPS: Blip[] = ["coin", "jump", "laser", "hit"];

/** A number from `[lo, hi)`. */
type Rand = () => number;
const between = (r: Rand, lo: number, hi: number) => lo + r() * (hi - lo);
const pick = <T>(r: Rand, xs: readonly T[]): T => xs[Math.min(xs.length - 1, Math.floor(r() * xs.length))];
const whole = (r: Rand, lo: number, hi: number) => Math.floor(between(r, lo, hi + 1));

/**
 * A random blip of `kind`, as sfxr makes them, to start from. The synth's
 * oscillators hold their pitch, so a slide is a run of quick notes: a coin
 * jumps up, a jump climbs, a laser falls fast, a hit thuds low and filtered.
 * `r` gives numbers in [0, 1), `Math.random` unless given.
 */
export function randomize(kind: Blip, r: Rand = Math.random): Design {
  const voice = (v: Partial<Voice>): Voice => {
    const all = { ...DEFAULT_VOICE, attack: 0.002, ...v };
    for (const p of PARAMS) all[p] = fit(RANGES[p], all[p]);
    return all;
  };
  const run = (start: number, by: number, n: number) =>
    Array.from({ length: n }, (_, i) => noteName(Math.min(127, Math.max(0, start + i * by))));
  switch (kind) {
    case "coin": {
      const base = whole(r, 81, 88);
      return {
        voice: voice({ wave: pick(r, ["square", "triangle"] as const), decay: between(r, 0.05, 0.15), sustain: between(r, 0.3, 0.6), release: between(r, 0.05, 0.2), gain: 0.3, filter: "none" }),
        melody: `${noteName(base)} ${noteName(base + pick(r, [5, 7, 12]))}__`,
        step: fit(STEP, between(r, 0.05, 0.09)),
        alarm: false,
      };
    }
    case "jump": {
      const n = whole(r, 3, 5);
      return {
        voice: voice({ wave: pick(r, ["square", "triangle"] as const), decay: between(r, 0.05, 0.1), sustain: between(r, 0.5, 0.8), release: between(r, 0.03, 0.1), gain: 0.3, filter: "lowpass", cutoff: between(r, 2000, 6000) }),
        melody: run(whole(r, 60, 67), whole(r, 2, 4), n).join(" "),
        step: fit(STEP, between(r, 0.03, 0.05)),
        alarm: false,
      };
    }
    case "laser": {
      const n = whole(r, 5, 7);
      return {
        voice: voice({ wave: pick(r, ["sawtooth", "square"] as const), decay: between(r, 0.02, 0.06), sustain: between(r, 0.4, 0.7), release: between(r, 0.02, 0.06), gain: 0.25, filter: "lowpass", cutoff: between(r, 2000, 6000), q: between(r, 1, 6) }),
        melody: run(whole(r, 84, 96), -whole(r, 2, 5), n).join(" "),
        step: fit(STEP, between(r, 0.02, 0.035)),
        alarm: false,
      };
    }
    case "hit": {
      const base = whole(r, 36, 48);
      return {
        voice: voice({ wave: pick(r, ["square", "sawtooth"] as const), decay: between(r, 0.04, 0.12), sustain: 0, release: between(r, 0.02, 0.08), gain: 0.5, filter: "lowpass", cutoff: between(r, 400, 1200), q: between(r, 1, 4) }),
        melody: `${noteName(base)} ${noteName(base - whole(r, 3, 7))}`,
        step: fit(STEP, between(r, 0.03, 0.05)),
        alarm: false,
      };
    }
  }
}

/** A Sound document's data for `design` saved as `name`: the melody synthd
 * plays, and the design itself, under `lab`, to edit it again. */
export type SavedData = {
  name: string;
  melody: SynthMelody;
  alarm?: true;
  lab: Design;
};

export function savedData(name: string, d: Design): SavedData | { error: string } {
  const m = melodyOf(d);
  if ("error" in m) return m;
  return { name, melody: m.melody, ...(d.alarm ? { alarm: true as const } : {}), lab: d };
}

/** The design a Sound document was saved from, or one near what it plays. */
export function designOf(data: Record<string, unknown>): Design {
  const lab = data.lab as Partial<Design> | undefined;
  if (lab && typeof lab === "object" && lab.voice && typeof lab.melody === "string") {
    return { ...DEFAULT_DESIGN, ...lab, voice: { ...DEFAULT_VOICE, ...lab.voice } };
  }
  // A sound saved elsewhere: its first voice, and its notes on the nearest steps.
  const melody = data.melody as SynthMelody | undefined;
  const sound = data.sound as SynthSound | undefined;
  const nodes = melody?.voice ?? sound?.nodes ?? [];
  const voice: Voice = { ...DEFAULT_VOICE, filter: "none" };
  for (const n of nodes) {
    if (n.node === "oscillator") voice.wave = n.type ?? "sine";
    if (n.node === "filter") {
      const kind = n.type ?? "lowpass";
      if (FILTERS.includes(kind as Filter)) Object.assign(voice, { filter: kind, cutoff: n.frequency, q: n.q ?? 1 });
    }
    if (n.node === "gain") Object.assign(voice, { gain: n.gain ?? 1 }, n.envelope ?? {});
  }
  const notes = melody?.notes ?? [];
  const step = notes.length > 1 ? Math.max(STEP.min, notes[1].start - notes[0].start) : 0.12;
  const text = notes.map((n) => (typeof n.note === "number" ? noteName(n.note) : n.note)).join(" ");
  return { voice, melody: text || "A4", step: fit(STEP, step), alarm: data.alarm === true };
}

/** The JSON an app ships the design as, for `sound.define({name: ...})`. */
export function exportJson(d: Design): string | { error: string } {
  const m = melodyOf(d);
  if ("error" in m) return m;
  return JSON.stringify(d.alarm ? { ...m, alarm: true } : m, null, 2);
}

/** `base`, or `base 2`, `base 3`... whichever isn't in `names`. */
export function uniqueName(names: readonly string[], base: string): string {
  if (!names.includes(base)) return base;
  for (let i = 2; ; i++) if (!names.includes(`${base} ${i}`)) return `${base} ${i}`;
}
