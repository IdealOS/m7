import assert from "node:assert/strict";
import { test } from "node:test";

import type { Timing, Voice } from "@idealos/sdk";
import { addRun, errorText, firstVoice, MAX_RUNS, onPart, phaseText, runText, speedText, timingText, voiceFor, voiceLabel, type Phase } from "../src/lab.ts";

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
  assert.match(errorText("not_installed", "Kitten nano isn't installed."), /tools\/install-voices/);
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
