// Voice Lab's state and wording, apart from its window, so they can be tested
// in Node: what's happening to the utterance under way, the runs so far, and
// how each is said.

import type { Clip, ListenPart, Piece, Progress, RecognitionTiming, Recognizer, SpeakPart, Timing, Voice } from "moxonkit";
import { countText, numberText } from "../../../sdk/src/count.ts";

/** What the lab is doing. */
export type Phase =
  | { kind: "idle" }
  | { kind: "synthesizing"; voice: string }
  /** `piece` is which piece is playing, when it's streamed. */
  | { kind: "speaking"; voice: string; timing: Timing; piece?: Piece }
  | { kind: "failed"; message: string };

/** A finished (or stopped) utterance, newest first in the list. */
export interface Run {
  /** Counts up from 1, to key the list's rows. */
  n: number;
  voice: string;
  /** How many characters were said. */
  chars: number;
  timing?: Timing;
  /** Seconds from asking to hearing it start. */
  firstSound?: number;
  /** How many pieces it was made in, when it was streamed. */
  pieces?: number;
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
  if (part.state === "synthesizing") return { kind: "synthesizing", voice };
  return part.piece ? { kind: "speaking", voice, timing: part.timing, piece: part.piece } : { kind: "speaking", voice, timing: part.timing };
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
      if (phase.piece && phase.piece.count > 1) {
        return `Speaking piece ${phase.piece.index + 1} of ${phase.piece.count}. ${timingText(phase.timing)}.`;
      }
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
      return `${message ?? "That voice isn't installed."} Install the voices to use it.`;
    case "no_such_service":
      return "The speech service isn't running (speechd).";
    case "stopped":
      return "Stopped.";
    case "busy":
      return "The voices are already being installed.";
    default:
      return message ?? "It didn't work.";
  }
}

/** Where installing the voices (speechd's `install`) is. */
export type Install =
  | { kind: "idle" }
  | { kind: "installing"; progress: Progress | null }
  | { kind: "done" }
  | { kind: "failed"; message: string };

/** Whether any voice, recognizer or clip speechd knows of isn't installed (none known counts too: nothing to use). */
export function anyMissing(voices: Voice[], recognizers: Recognizer[], clips: Clip[]): boolean {
  if (voices.length === 0) return true;
  return [...voices, ...recognizers, ...clips].some((x) => !x.installed);
}

/** The line above the Install button. */
export function installText(install: Install, missing: boolean): string {
  switch (install.kind) {
    case "installing":
      return "Installing the voices. This fetches about 300 MB from GitHub and keeps 340 MB.";
    case "done":
      return "The voices are installed.";
    case "failed":
      return `Installing the voices failed: ${install.message}`;
    case "idle":
      return missing
        ? "Piper, Kitten and the recognizers aren't installed. Install them from GitHub: about 300 MB to fetch, 340 MB kept."
        : "The voices are installed.";
  }
}

/** Whether to show the install bar: while something is missing, or an install is under way or just ended. */
export function showInstall(install: Install, missing: boolean): boolean {
  return missing || install.kind !== "idle";
}

/** A run's row: the voice, how long, and how fast. */
export function runText(run: Run, voiceName: (id: string) => string, locale?: string): string {
  const head = `${voiceName(run.voice)}, ${countText(run.chars, "character", "characters", locale)}${run.pieces ? `, streamed in ${countText(run.pieces, "piece", "pieces", locale)}` : ""}`;
  if (run.error) return `${head}: ${run.error}`;
  if (!run.timing) return head;
  return `${head}: ${timingText(run.timing)}`;
}

/** When a run was first heard: `First sound after 0.84 s`, or nothing if not known. */
export function firstSoundText(run: Run): string {
  return run.firstSound && run.firstSound > 0 ? `First sound after ${secs(run.firstSound)}` : "";
}

// Recognizing: speechd's `listen` hears a sample clip, or speech it makes from
// the text (a round trip), with a recognizer.

/** What the Recognize tab is doing. */
export type ListenPhase =
  | { kind: "idle" }
  | { kind: "synthesizing" }
  | { kind: "recognizing"; speech?: Timing }
  | { kind: "loading" }
  | { kind: "listening"; input: string; speaking: boolean; ready: boolean }
  | { kind: "finishing" }
  | { kind: "failed"; message: string };

/** A finished (or failed) listen, newest first in the list. */
export interface ListenRun {
  n: number;
  recognizer: string;
  /** What was heard: a clip's name, the voice of a round trip, or the microphone. */
  source: string;
  /** What was said, to count the words heard wrong against: empty for the microphone, as nobody knows. */
  expected: string;
  heard?: string;
  timing?: RecognitionTiming;
  speech?: Timing;
  error?: string;
}

/** The phase after a streamed `listen` part, from `phase`. */
export function onListenPart(phase: ListenPhase, part: ListenPart): ListenPhase {
  // Asked to stop, it may still say that the speaking did.
  if (phase.kind === "finishing") return phase;
  switch (part.state) {
    case "synthesizing":
    case "loading":
      return { kind: part.state };
    case "recognizing":
      return { kind: "recognizing", speech: part.speech ?? undefined };
    case "listening":
      return { kind: "listening", input: part.input, speaking: part.speaking, ready: part.ready };
    case "heard":
      return phase;
  }
}

/** The transcript so far with an utterance added. */
export function addHeard(transcript: string, utterance: string): string {
  return transcript ? `${transcript} ${utterance}` : utterance;
}

/** What went wrong listening to the microphone, in words. */
export function microphoneErrorText(code: string | undefined, message: string | undefined): string {
  switch (code) {
    case "busy":
      return "Another app is using the microphone.";
    case "no_input":
      return "No microphone is connected, or the one chosen in Settings isn't.";
    case "permission_denied":
      return "Voice Lab may not use the microphone. Allow it in Settings, Permissions.";
    default:
      return errorText(code, message);
  }
}

/** Speech made from the text. */
export const ROUND_TRIP = "Speech made from the text (round trip)";

/** What's said to the microphone, as it's said: the source to start with. */
export const MICROPHONE = "Microphone";

/** The choices of what to hear: the microphone, a round trip, then each installed clip. */
export function sourceOptions(clips: Clip[]): string[] {
  return [MICROPHONE, ROUND_TRIP, ...clips.filter((c) => c.installed).map((c) => c.name)];
}

/** The clip a source label names, or undefined for the other sources. */
export function clipFor(clips: Clip[], label: string): Clip | undefined {
  return clips.find((c) => c.name === label);
}

/** A recognizer's menu label, marked when it isn't installed. */
export function recognizerLabel(r: Recognizer): string {
  return r.installed ? r.name : `${r.name} (not installed)`;
}

/** The recognizer to start with: the first installed one, else the first. */
export function firstRecognizer(rs: Recognizer[]): Recognizer | undefined {
  return rs.find((r) => r.installed) ?? rs[0];
}

/** `text` as words to compare: lower case, without punctuation. */
export function words(text: string): string[] {
  return text
    .toLowerCase()
    .replace(/[’‘]/g, "'")
    .replace(/[^\p{L}\p{N}' ]+/gu, " ")
    .split(/\s+/)
    .map((w) => w.replace(/^'+|'+$/g, ""))
    .filter((w) => w.length > 0);
}

/** How many words were heard wrong (substituted, dropped or added) against
 * how many were said: the word error rate's parts. */
export function wordErrors(expected: string, heard: string): { errors: number; words: number } {
  const a = words(expected);
  const b = words(heard);
  let prev = Array.from({ length: b.length + 1 }, (_, j) => j);
  for (let i = 1; i <= a.length; i++) {
    const cur = [i];
    for (let j = 1; j <= b.length; j++) {
      cur[j] = Math.min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (a[i - 1] === b[j - 1] ? 0 : 1));
    }
    prev = cur;
  }
  return { errors: prev[b.length], words: a.length };
}

/** Word errors in words: `2 of 25 words wrong (8%)`, or `Every word right`. */
export function errorsText(expected: string, heard: string, locale?: string): string {
  const { errors, words: n } = wordErrors(expected, heard);
  if (n === 0) return "";
  if (errors === 0) return `Every word right (${countText(n, "word", "words", locale)})`;
  return `${numberText(errors, locale)} of ${countText(n, "word", "words", locale)} wrong (${Math.round((100 * errors) / n)}%)`;
}

/** A recognition's timing on one line: `3.85 s of speech, heard in 0.81 s (1.98 s with loading), RTF 0.21`. */
export function recognitionText(t: RecognitionTiming): string {
  return `${secs(t.audio)} of speech, heard in ${secs(t.decode)} (${secs(t.total)} with loading), RTF ${t.rtf.toFixed(2)}`;
}

/** The Recognize tab's status line. */
export function listenPhaseText(phase: ListenPhase): string {
  switch (phase.kind) {
    case "idle":
      return "Ready.";
    case "synthesizing":
      return "Making the speech to hear…";
    case "recognizing":
      return phase.speech ? `Listening to ${secs(phase.speech.audio)} of speech…` : "Listening…";
    case "loading":
      return "Turning on the microphone…";
    case "listening":
      if (phase.speaking) return "Hearing you…";
      return `Listening with ${phase.input || "the microphone"}. ${phase.ready ? "Say something, and Stop when you're done." : "Go ahead: your words come once the recognizer has loaded."}`;
    case "finishing":
      return "Recognizing the last words…";
    case "failed":
      return phase.message;
  }
}

/** A listen's row: the recognizer, what it heard, and how well and fast. */
export function listenRunText(run: ListenRun, recognizerName: (id: string) => string): string {
  const head = `${recognizerName(run.recognizer)} on ${run.source}`;
  if (run.error) return `${head}: ${run.error}`;
  const said = words(run.heard ?? "").length;
  const parts = [run.expected ? errorsText(run.expected, run.heard ?? "") : countText(said, "word", "words"), run.timing ? `RTF ${run.timing.rtf.toFixed(2)}` : ""];
  return `${head}: ${parts.filter((p) => p).join(", ")}`;
}

/** `runs` with `run` added at the front, keeping at most {@link MAX_RUNS}. */
export function addListenRun(runs: ListenRun[], run: ListenRun): ListenRun[] {
  return [run, ...runs].slice(0, MAX_RUNS);
}
