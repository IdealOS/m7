// Voice Lab's state and wording, apart from its window, so they can be tested
// in Node: what's happening to the utterance under way, the runs so far, and
// how each is said.

import type { SpeakPart, Timing, Voice } from "@idealos/sdk";

/** What the lab is doing. */
export type Phase =
  | { kind: "idle" }
  | { kind: "synthesizing"; voice: string }
  | { kind: "speaking"; voice: string; timing: Timing }
  | { kind: "failed"; message: string };

/** A finished (or stopped) utterance, newest first in the list. */
export interface Run {
  /** Counts up from 1, to key the list's rows. */
  n: number;
  voice: string;
  /** How many characters were said. */
  chars: number;
  timing?: Timing;
  /** Why it didn't finish, if it didn't. */
  error?: string;
}

/** The most runs the list keeps. */
export const MAX_RUNS = 20;

/** Something to say when the lab opens. */
export const SAMPLE =
  "Good afternoon. You have three new messages, and your backup finished at two fifteen. " +
  "The weather today is sunny with a high of sixty two degrees.";

/** The phase after a streamed `speak` part. */
export function onPart(phase: Phase, part: SpeakPart): Phase {
  const voice = phase.kind === "synthesizing" || phase.kind === "speaking" ? phase.voice : "";
  return part.state === "synthesizing" ? { kind: "synthesizing", voice } : { kind: "speaking", voice, timing: part.timing };
}

/** `runs` with `run` added at the front, keeping at most {@link MAX_RUNS}. */
export function addRun(runs: Run[], run: Run): Run[] {
  return [run, ...runs].slice(0, MAX_RUNS);
}

/** Seconds, to two places: `1.49 s`. */
export function secs(s: number): string {
  return `${s.toFixed(2)} s`;
}

/** How fast against real time, in words. */
export function speedText(rtf: number): string {
  if (!(rtf > 0)) return "";
  if (rtf < 1) return `${(1 / rtf).toFixed(1)}x faster than real time`;
  if (rtf === 1) return "as fast as real time";
  return `${rtf.toFixed(1)}x slower than real time`;
}

/** A timing on one line: `2.76 s of speech, made in 0.32 s (1.49 s with loading), RTF 0.11`. */
export function timingText(t: Timing): string {
  return `${secs(t.audio)} of speech, made in ${secs(t.generate)} (${secs(t.total)} with loading), RTF ${t.rtf.toFixed(2)}`;
}

/** The status line for a phase. */
export function phaseText(phase: Phase, voiceName: (id: string) => string): string {
  switch (phase.kind) {
    case "idle":
      return "Ready.";
    case "synthesizing":
      return `${voiceName(phase.voice)} is making the speech…`;
    case "speaking":
      return `Speaking. ${timingText(phase.timing)}.`;
    case "failed":
      return phase.message;
  }
}

/** The choices in the voice menu: each voice's name, marked when it isn't installed. */
export function voiceLabel(v: Voice): string {
  return v.installed ? v.name : `${v.name} (not installed)`;
}

/** The voice a menu label names. */
export function voiceFor(voices: Voice[], label: string): Voice | undefined {
  return voices.find((v) => voiceLabel(v) === label);
}

/** The voice to start with: the first installed one, else the first. */
export function firstVoice(voices: Voice[]): Voice | undefined {
  return voices.find((v) => v.installed) ?? voices[0];
}

/** A failed request's message in words, by its code. */
export function errorText(code: string | undefined, message: string | undefined): string {
  switch (code) {
    case "not_installed":
      return `${message ?? "That voice isn't installed."} Run tools/install-voices with the device's address to install the voices.`;
    case "no_such_service":
      return "The speech service isn't running (speechd).";
    case "stopped":
      return "Stopped.";
    default:
      return message ?? "It didn't work.";
  }
}

/** A run's row: the voice, how long, and how fast. */
export function runText(run: Run, voiceName: (id: string) => string): string {
  const head = `${voiceName(run.voice)}, ${run.chars} characters`;
  if (run.error) return `${head}: ${run.error}`;
  if (!run.timing) return head;
  return `${head}: ${timingText(run.timing)}`;
}
