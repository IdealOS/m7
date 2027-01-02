import assert from "node:assert/strict";
import { test } from "node:test";

import type { Clip, Recognizer, Timing, Voice } from "moxonkit";
import {
  addHeard,
  addListenRun,
  anyMissing,
  addRun,
  clipFor,
  errorsText,
  errorText,
  firstRecognizer,
  firstSoundText,
  firstVoice,
  installText,
  listenPhaseText,
  listenRunText,
  MAX_RUNS,
  MICROPHONE,
  microphoneErrorText,
  onListenPart,
  onPart,
  phaseText,
  recognitionText,
  recognizerLabel,
  ROUND_TRIP,
  runText,
  showInstall,
  sourceOptions,
  speedText,
  timingText,
  voiceFor,
  voiceLabel,
  wordErrors,
  type Phase,
} from "../src/lab.ts";

const timing: Timing = { total: 1.4873, generate: 0.317, audio: 2.763, rtf: 0.1147 };
const piper: Voice = { id: "piper", name: "Piper", description: "", license: "MIT", sampleRate: 22050, installed: true };
const kitten: Voice = { id: "kitten", name: "Kitten nano", description: "", license: "Apache-2.0", sampleRate: 24000, installed: false };
const name = (id: string) => (id === "piper" ? "Piper" : id);

test("the parts of a speak move it from making the speech to speaking, keeping the voice", () => {
  let p: Phase = { kind: "synthesizing", voice: "piper" };
  p = onPart(p, { state: "synthesizing" });
  assert.deepEqual(p, { kind: "synthesizing", voice: "piper" });
  p = onPart(p, { state: "speaking", timing });
  assert.deepEqual(p, { kind: "speaking", voice: "piper", timing });
  p = onPart(p, { state: "speaking", timing, piece: { index: 1, count: 3 } });
  assert.deepEqual(p, { kind: "speaking", voice: "piper", timing, piece: { index: 1, count: 3 } });
  assert.match(phaseText(p, name), /^Speaking piece 2 of 3\. 2\.76 s of speech/);
  // A piece that's all of it reads as plain speaking.
  p = onPart(p, { state: "speaking", timing, piece: { index: 0, count: 1 } });
  assert.match(phaseText(p, name), /^Speaking\. 2\.76 s/);
});

test("a streamed run says how many pieces, and runs say when they were first heard", () => {
  const run = { n: 1, voice: "piper", chars: 140, timing, firstSound: 0.8412, pieces: 3 };
  assert.match(runText(run, name), /^Piper, 140 characters, streamed in 3 pieces: 2\.76 s of speech/);
  assert.equal(runText({ ...run, pieces: 1, error: "Stopped." }, name), "Piper, 140 characters, streamed in 1 piece: Stopped.");
  assert.match(runText({ ...run, chars: 1234, pieces: 1 }, name, "de-DE"), /^Piper, 1\.234 characters, streamed in 1 piece/);
  assert.equal(firstSoundText(run), "First sound after 0.84 s");
  assert.equal(firstSoundText({ n: 2, voice: "piper", chars: 1 }), "");
});

test("timings read as seconds and a real-time factor", () => {
  assert.equal(timingText(timing), "2.76 s of speech, made in 0.32 s (1.49 s with loading), RTF 0.11");
  assert.equal(speedText(0.5), "2.0x faster than real time");
  assert.equal(speedText(1.15), "1.1x slower than real time");
  assert.equal(speedText(1), "as fast as real time");
  assert.equal(speedText(0), "");
  assert.equal(phaseText({ kind: "synthesizing", voice: "piper" }, name), "Piper is making the speech…");
  assert.match(phaseText({ kind: "speaking", voice: "piper", timing }, name), /^Speaking\. 2\.76 s of speech/);
});

test("a voice that isn't installed says so in the menu, and the first installed one is chosen", () => {
  assert.equal(voiceLabel(kitten), "Kitten nano (not installed)");
  assert.equal(voiceFor([piper, kitten], "Kitten nano (not installed)"), kitten);
  assert.equal(voiceFor([piper, kitten], "Kitten nano"), undefined);
  assert.equal(firstVoice([kitten, piper]), piper);
  assert.equal(firstVoice([kitten]), kitten);
  assert.equal(firstVoice([]), undefined);
});

test("errors say what to do", () => {
  assert.match(errorText("not_installed", "Kitten nano isn't installed."), /Install the voices/);
  assert.equal(errorText("busy", "x"), "The voices are already being installed.");
  assert.equal(errorText("no_such_service", "x"), "The speech service isn't running (speechd).");
  assert.equal(errorText("failed", "the runtime failed"), "the runtime failed");
  assert.equal(errorText(undefined, undefined), "It didn't work.");
});

test("runs are kept newest first, at most MAX_RUNS", () => {
  let runs = addRun([], { n: 1, voice: "piper", chars: 10, timing });
  runs = addRun(runs, { n: 2, voice: "kitten", chars: 5, error: "Stopped." });
  assert.deepEqual(runs.map((r) => r.n), [2, 1]);
  assert.equal(runText(runs[0], name), "kitten, 5 characters: Stopped.");
  assert.match(runText(runs[1], name), /^Piper, 10 characters: 2\.76 s of speech/);
  for (let n = 3; n < 40; n++) runs = addRun(runs, { n, voice: "piper", chars: 1 });
  assert.equal(runs.length, MAX_RUNS);
  assert.equal(runs[0].n, 39);
});

test("word errors count substitutions, drops and additions, ignoring case and punctuation", () => {
  assert.deepEqual(wordErrors("Ask not what your country can do for you.", "ask not, what your country can do for you"), { errors: 0, words: 9 });
  assert.deepEqual(wordErrors("the cat sat", "the bat sat down"), { errors: 2, words: 3 });
  assert.deepEqual(wordErrors("the cat sat", ""), { errors: 3, words: 3 });
  assert.equal(errorsText("the cat sat", "the bat sat down"), "2 of 3 words wrong (67%)");
  assert.equal(errorsText("It’s here", "it's here"), "Every word right (2 words)");
  assert.equal(errorsText("hello", "Hello", "en-US"), "Every word right (1 word)");
  assert.equal(errorsText("", "anything"), "");
});

test("the sources are the microphone, a round trip, then each installed clip", () => {
  const jfk: Clip = { id: "jfk", name: "JFK", text: "Ask not", installed: true };
  const gone: Clip = { id: "x", name: "Gone", text: "", installed: false };
  assert.deepEqual(sourceOptions([jfk, gone]), [MICROPHONE, ROUND_TRIP, "JFK"]);
  assert.equal(clipFor([jfk], "JFK"), jfk);
  assert.equal(clipFor([jfk], ROUND_TRIP), undefined);
});

test("listening moves from making the speech to recognizing, and says so", () => {
  const p = onListenPart({ kind: "idle" }, { state: "recognizing", speech: timing });
  assert.deepEqual(p, { kind: "recognizing", speech: timing });
  assert.equal(listenPhaseText(p), "Listening to 2.76 s of speech…");
  assert.equal(listenPhaseText(onListenPart({ kind: "idle" }, { state: "synthesizing" })), "Making the speech to hear…");
  assert.equal(listenPhaseText(onListenPart({ kind: "idle" }, { state: "recognizing" })), "Listening…");
});

test("the microphone is heard an utterance at a time, until the last words are in", () => {
  const on = onListenPart({ kind: "loading" }, { state: "listening", input: "USB Headset", speaking: false, ready: false });
  assert.match(listenPhaseText(on), /^Listening with USB Headset\. Go ahead: .* once the recognizer has loaded/);
  const ready = onListenPart(on, { state: "listening", input: "USB Headset", speaking: false, ready: true });
  assert.match(listenPhaseText(ready), /^Listening with USB Headset\. Say something/);
  const speaking = onListenPart(on, { state: "listening", input: "USB Headset", speaking: true, ready: true });
  assert.equal(listenPhaseText(speaking), "Hearing you…");
  const heard = { state: "heard" as const, text: "Hello there.", timing: { total: 0.2, decode: 0.2, audio: 1, rtf: 0.2 } };
  assert.equal(onListenPart(speaking, heard), speaking, "it goes on listening");
  assert.deepEqual(onListenPart({ kind: "finishing" }, { state: "listening", input: "", speaking: false, ready: true }), { kind: "finishing" });
  assert.equal(addHeard(addHeard("", "Hello there."), "How are you?"), "Hello there. How are you?");
  const run = { n: 1, recognizer: "tiny", source: "the microphone", expected: "", heard: "Hello there. How are you?" };
  assert.equal(listenRunText(run, (id) => id), "tiny on the microphone: 5 words");
  assert.match(microphoneErrorText("busy", "x is recording"), /Another app/);
  assert.equal(microphoneErrorText("stopped", undefined), "Stopped.");
});

test("a listen's row and timing read in words", () => {
  const tiny: Recognizer = { id: "tiny", name: "Moonshine v2 tiny", description: "", license: "MIT", installed: true };
  assert.equal(recognizerLabel({ ...tiny, installed: false }), "Moonshine v2 tiny (not installed)");
  assert.equal(firstRecognizer([{ ...tiny, id: "a", installed: false }, tiny]), tiny);
  const t = { total: 1.98, decode: 0.81, audio: 3.845, rtf: 0.2107 };
  assert.equal(recognitionText(t), "3.85 s of speech, heard in 0.81 s (1.98 s with loading), RTF 0.21");
  const run = { n: 1, recognizer: "tiny", source: "JFK", expected: "the cat sat", heard: "the cat sat", timing: t };
  assert.equal(listenRunText(run, (id) => (id === "tiny" ? "Moonshine v2 tiny" : id)), "Moonshine v2 tiny on JFK: Every word right (3 words), RTF 0.21");
  assert.equal(listenRunText({ ...run, error: "Stopped." }, (id) => id), "tiny on JFK: Stopped.");
  assert.equal(addListenRun(Array.from({ length: MAX_RUNS }, (_, i) => ({ ...run, n: i })), run).length, MAX_RUNS);
});

test("the install bar shows while anything is missing or an install is under way", () => {
  const tiny: Recognizer = { id: "tiny", name: "Moonshine v2 tiny", description: "", license: "MIT", installed: true };
  const jfk: Clip = { id: "jfk", name: "JFK", text: "Ask not", installed: true };
  assert.equal(anyMissing([piper], [tiny], [jfk]), false);
  assert.equal(anyMissing([piper, kitten], [tiny], [jfk]), true);
  assert.equal(anyMissing([piper], [{ ...tiny, installed: false }], [jfk]), true);
  assert.equal(anyMissing([piper], [tiny], [{ ...jfk, installed: false }]), true);
  assert.equal(anyMissing([], [], []), true, "no voices at all is nothing to use");

  assert.equal(showInstall({ kind: "idle" }, false), false);
  assert.equal(showInstall({ kind: "idle" }, true), true);
  assert.equal(showInstall({ kind: "installing", progress: null }, false), true, "a reinstall shows too");
  assert.equal(showInstall({ kind: "done" }, false), true);

  assert.match(installText({ kind: "idle" }, true), /aren't installed/);
  assert.match(installText({ kind: "installing", progress: { done: 1, total: 2 } }, true), /^Installing/);
  assert.equal(installText({ kind: "done" }, false), "The voices are installed.");
  assert.equal(installText({ kind: "failed", message: "no network" }, true), "Installing the voices failed: no network");
});
