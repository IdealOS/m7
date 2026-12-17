// Progress: requests that tell how they're going, kept in signals, in words.

import assert from "node:assert/strict";
import { test } from "node:test";

import { countText } from "../src/count.ts";
import { byteText } from "../src/bytes.ts";
import { loadWithProgress, progressFraction, progressText, requestWithProgress } from "../src/progress.ts";

type Stream = {
  to: string;
  method: string;
  params: unknown;
  part: (p: unknown) => void;
  end: (e?: Error, result?: unknown) => void;
  cancelled: boolean;
};

function fresh(): Stream[] {
  const streams: Stream[] = [];
  (globalThis as { __idealos?: unknown }).__idealos = {
    stream(to: string, method: string, params: unknown, part: (p: unknown) => void, end: Stream["end"]) {
      const s: Stream = { to, method, params, part, end, cancelled: false };
      streams.push(s);
      return () => {
        s.cancelled = true;
      };
    },
  };
  return streams;
}

const tick = () => new Promise((r) => setTimeout(r, 0));

test("a request with progress hears each progress part, then the answer", async () => {
  const streams = fresh();
  const heard: unknown[] = [];
  const req = requestWithProgress<{ ok: boolean }>("feed", "load_picture", { url: "u" }, (p) => heard.push(p));
  const s = streams[0];
  assert.deepEqual([s.to, s.method, s.params], ["feed", "load_picture", { url: "u" }]);
  s.part({ progress: { done: 10, total: 20 } });
  s.part({ something: "else" });
  s.part({ progress: { done: 20, total: 20, unit: "bytes" } });
  s.end(undefined, { ok: true });
  assert.deepEqual(await req.result, { ok: true });
  assert.deepEqual(heard, [
    { done: 10, total: 20 },
    { done: 20, total: 20, unit: "bytes" },
  ]);
});

test("a failed request rejects, and cancelling tells the service", async () => {
  const streams = fresh();
  const req = requestWithProgress("import", "import", null, () => {});
  streams[0].end(Object.assign(new Error("gone"), { code: "not_found" }));
  await assert.rejects(req.result, /gone/);
  const other = requestWithProgress("import", "import", null, () => {});
  other.cancel();
  assert.equal(streams[1].cancelled, true);
});

test("a load keeps its progress and state in signals", async () => {
  const streams = fresh();
  const load = loadWithProgress("feed", "load_picture", { url: "u" });
  assert.equal(load.state(), "loading");
  assert.equal(load.progress(), null);
  streams[0].part({ progress: { done: 5, total: 10 } });
  assert.deepEqual(load.progress(), { done: 5, total: 10 });
  streams[0].end(undefined, {});
  await tick();
  assert.equal(load.state(), "done");

  const failing = loadWithProgress("feed", "load_picture", { url: "v" });
  streams[1].end(Object.assign(new Error("too big"), { code: "bad_request" }));
  await tick();
  assert.equal(failing.state(), "failed");
  assert.equal(failing.error()?.message, "too big");
});

test("progress in words and as a fraction", () => {
  assert.equal(progressText({ done: 1_200_000, total: 4_500_000 }), "1.2 MB of 4.5 MB");
  assert.equal(progressText({ done: 3_100_000 }), "3.1 MB");
  assert.equal(progressText({ done: 12, total: 40, unit: "items" }, "files"), "12 of 40 files");
  assert.equal(progressText({ done: 3, total: 40, unit: "items", step: "IMG_2041.HEIC" }), "IMG_2041.HEIC · 3 of 40");
  assert.equal(progressText(null), "");
  assert.equal(byteText(1), "1 byte");
  assert.equal(byteText(940), "940 bytes");
  assert.equal(byteText(12_345), "12 KB");
  assert.equal(byteText(3_400_000_000), "3.4 GB");
  assert.equal(byteText(3_400_000_000, { locale: "de-DE" }), "3,4 GB");
  assert.equal(byteText(1536, { base: 1024, bytes: "B" }), "1.5 KB");
  assert.equal(byteText(1023, { base: 1024, bytes: "B" }), "1023 B");
  assert.equal(byteText(5120, { base: 1024, wholeKB: true, decimals: "one" }), "5 KB");
  assert.equal(byteText(12 * 2 ** 20, { base: 1024, decimals: "one" }), "12.0 MB");
  assert.equal(byteText(300, { from: "KB", wholeKB: true }), "0 KB");
  assert.equal(byteText(1.5 * 2 ** 30, { base: 1024, to: "MB" }), "1536 MB");
  assert.equal(byteText(12 * 2 ** 40, { base: 1024, to: "MB", locale: "en-US" }), "12,582,912 MB");
  assert.equal(progressFraction({ done: 5, total: 20 }), 0.25);
  assert.equal(progressFraction({ done: 50, total: 20 }), 1);
  assert.equal(progressFraction({ done: 0, total: 0 }), 1);
  assert.equal(progressFraction({ done: 5 }), null);
  assert.equal(progressFraction({ done: 5, total: null }), null);
  assert.equal(progressFraction(null), null);
});

test("counts: the number in the app's language and the word for it", () => {
  assert.equal(countText(1, "email", "emails", "en-US"), "1 email");
  assert.equal(countText(2000, "email", "emails", "en-US"), "2,000 emails");
  assert.equal(countText(0, "email", "emails", "en-US"), "0 emails");
  assert.equal(countText(1.5, "core", "cores", "en-US"), "1.5 cores");
  assert.equal(countText(2000, "E-Mail", "E-Mails", "de-DE"), "2.000 E-Mails");
});
