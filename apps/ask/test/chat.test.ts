import { test } from "node:test";
import assert from "node:assert/strict";
import { answerNote, conversationOf, failureText, forModel, phaseAfter, phaseText, textOf, titleOf, installText, updateAvailable } from "../src/chat.ts";

test("a title is the first question's first line, cut at a word", () => {
  assert.equal(titleOf("  What is a Raspberry Pi?\nAnd more"), "What is a Raspberry Pi?");
  assert.equal(titleOf(""), "New chat");
  const long = "Tell me about the history of the lighthouse at the north end of the harbour please";
  const t = titleOf(long);
  assert.ok(t.endsWith("…") && t.length <= 61, t);
  assert.ok(long.startsWith(t.slice(0, -1)));
});

test("a document becomes a conversation, keeping only real messages", () => {
  const c = conversationOf("d1", {
    title: "Cats",
    updated: 5,
    messages: [{ role: "user", content: "Hi" }, { role: "system", content: "x" }, { role: "assistant", content: "Hello", stopped: true }, 3],
  });
  assert.deepEqual(c, {
    id: "d1",
    title: "Cats",
    updated: 5,
    messages: [{ role: "user", content: "Hi" }, { role: "assistant", content: "Hello", stopped: true }],
  });
  assert.equal(conversationOf("d2", null), null);
  assert.equal(conversationOf("d3", {})!.title, "New chat");
});

test("the model is sent only roles and text", () => {
  assert.deepEqual(forModel([{ role: "assistant", content: "Hi", stopped: true, seconds: 3, tokens: 2 }]), [
    { role: "assistant", content: "Hi" },
  ]);
});

test("streamed parts move the phase and carry the text", () => {
  let p = phaseAfter("loading", { kind: "reading" });
  assert.equal(p.kind, "loading");
  p = phaseAfter("writing", p);
  assert.equal(p.kind, "writing");
  assert.equal(phaseAfter({ text: "a" }, { kind: "reading" }).kind, "writing");
  assert.equal(phaseAfter(42, { kind: "reading" }).kind, "reading");
  assert.equal(textOf({ text: "Hello" }), "Hello");
  assert.equal(textOf("writing"), "");
  assert.match(phaseText({ kind: "loading" }), /Loading the model/);
  assert.equal(phaseText({ kind: "idle" }), "");
});

test("failures are said plainly", () => {
  assert.match(failureText("no_model", ""), /No language model/);
  assert.match(failureText("low_memory", ""), /enough free memory/);
  assert.match(failureText("failed", "boom"), /boom/);
});

test("an answer's note says how long it took and whether it was stopped", () => {
  assert.equal(answerNote({ role: "assistant", content: "x", seconds: 4.25 }), "4.3 s");
  assert.equal(answerNote({ role: "assistant", content: "x", seconds: 31.6, stopped: true }), "Stopped · 32 s");
  assert.equal(answerNote({ role: "assistant", content: "x" }), "");
});

test("the install line says how big the model is and what went wrong", () => {
  const d = { file: "idealos-0.8b-v2-q4_0.gguf", size: 501_450_368, installed: false };
  assert.match(installText({ kind: "idle" }, d), /501 MB/);
  assert.match(installText({ kind: "installing" }, d), /Fetching.*501 MB/);
  assert.match(installText({ kind: "failed", message: "no network" }, d), /no network/);
  assert.equal(installText({ kind: "idle" }, null), "No language model is installed yet.");
});

test("a newer Moxon model is offered in place of the old one, not of someone's own", () => {
  const d = { file: "idealos-0.8b-v2-q4_0.gguf", size: 501_450_368, installed: false };
  assert.equal(updateAvailable("idealos-0.8b-q4_0.gguf", d), true);
  assert.equal(updateAvailable("idealos-0.8b-v2-q4_0.gguf", { ...d, file: "moxon-0.8b-v3-q4_0.gguf" }), true);
  assert.equal(updateAvailable("moxon-0.8b-v3-q4_0.gguf", { ...d, file: "moxon-0.8b-v4-q4_0.gguf" }), true);
  assert.equal(updateAvailable("idealos-0.8b-v2-q4_0.gguf", { ...d, installed: true }), false);
  assert.equal(updateAvailable("my-own.gguf", d), false);
  assert.equal(updateAvailable(null, d), false);
  assert.match(installText({ kind: "idle" }, d, true), /newer model.*501 MB/);
});
