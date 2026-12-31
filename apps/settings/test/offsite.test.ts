// The Backup section's offsite part: the recovery code typed back, upload rates,
// and the lines about backups.

import assert from "node:assert/strict";
import { test } from "node:test";

import { codeWords, lastLine, backupPlaceLine, limitFrom, limitLabel, LIMITS, progressLine, kindSyncs, recoveryCodeText, SYNC_KINDS, syncChange, syncLine, typedBackProblem } from "../src/offsite.ts";

// As backupd's RecoveryCode::display lays it out.
const display = [
  " 1. abandon    2. ability    3. able",
  " 4. about      5. above      6. absent",
  " 7. absorb     8. abstract   9. absurd",
  "10. abuse     11. access    12. accident",
].join("\n");
const words = codeWords(display);

test("the code's words come out of its numbered display", () => {
  assert.equal(words.length, 12);
  assert.deepEqual(words.slice(0, 3), ["abandon", "ability", "able"]);
  assert.equal(words[11], "accident");
});

test("typing the code back is forgiving the way backupd is", () => {
  assert.equal(typedBackProblem(words.join(" "), words), null);
  assert.equal(typedBackProblem(display, words), null, "numbered, as shown");
  assert.equal(typedBackProblem(words.map((w) => w.slice(0, 4).toUpperCase()).join(", "), words), null);
});

test("typing it back wrong says what's wrong", () => {
  assert.equal(typedBackProblem("", words), "That's 0 words; the code has 12.");
  assert.equal(typedBackProblem(words.slice(0, 11).join(" "), words), "That's 11 words; the code has 12.");
  const swapped = [...words];
  [swapped[3], swapped[4]] = [swapped[4], swapped[3]];
  assert.equal(typedBackProblem(swapped.join(" "), words), "Word 4 isn't right.");
  assert.equal(typedBackProblem(words.map((w, i) => (i === 2 ? "abl" : w)).join(" "), words), "Word 3 isn't right.", "fewer than four letters");
});

test("upload rates have names both ways", () => {
  for (const [n, label] of LIMITS) assert.equal(limitFrom(limitLabel(n)), n, label);
  assert.equal(limitLabel(0), "No limit");
  assert.equal(limitLabel(1_000_000), "1 MB/s");
  assert.equal(limitLabel(300_000), "300 KB/s", "one set some other way");
  assert.equal(limitFrom("fast"), undefined);
});

const size = (n: number) => `${n} B`;

test("the last backup in a line, mail left out or not", () => {
  const last = {
    name: "snapshot-0123456789abcdef-5",
    taken: 5,
    docs: 120,
    blobs: 1,
    left_out_docs: 3000,
    left_out_bytes: 900,
    pieces_uploaded: 4,
    objects_uploaded: 1,
    bytes_uploaded: 70,
    bytes_total: 5000,
  };
  assert.equal(
    lastLine(last, (ms) => `at ${ms}`, size),
    "Last backup at 5: 120 documents and 1 file, 5000 B in all; 70 B sent. Mail and messages left out: 3000 items, 900 B.",
  );
  assert.equal(lastLine({ ...last, left_out_docs: 0, docs: 1, blobs: 2 }, (ms) => `at ${ms}`, size), "Last backup at 5: 1 document and 2 files, 5000 B in all; 70 B sent.");
});

test("a backup in progress in a line", () => {
  assert.equal(progressLine({ done: 0, total: 0 }, size), "Backing up offsite: looking for what changed…");
  assert.equal(progressLine({ done: 25, total: 200 }, size), "Backing up offsite: 12% (25 B of 200 B)");
});

test("sync in a line", () => {
  const when = (ms: number) => `at ${ms}`;
  const last = { at: 9, sent: 1, received: 3, changed: 2, skipped: 0 };
  assert.equal(syncLine({ on: false, types: [], busy: false }, when), "Off.");
  assert.equal(syncLine({ on: true, types: ["Todo"], busy: false }, when), "Not synced yet.");
  assert.equal(syncLine({ on: true, types: ["Todo"], busy: true, last }, when), "Syncing…");
  assert.equal(syncLine({ on: true, types: ["Todo"], busy: false, last }, when), "Synced at 9: 1 sent, 3 received.");
  assert.equal(syncLine({ on: true, types: ["Todo"], busy: false, last: { ...last, skipped: 2 } }, when), "Synced at 9: 1 sent, 3 received, 2 couldn't be read.");
  assert.equal(syncLine({ on: true, types: ["Todo"], busy: false, last, error: "unreachable" }, when), "Sync failed: unreachable");
});

test("to-dos and notes sync apart, each with its own switch", () => {
  const [todos, notes] = SYNC_KINDS;
  const off = { on: false, types: ["Todo", "Project", "Area"], busy: false };
  assert.equal(kindSyncs(null, todos), false);
  assert.equal(kindSyncs(off, todos), false);
  assert.deepEqual(syncChange(off, notes, true), { on: true, types: ["TextDocument"] });

  const both = syncChange({ ...off, on: true }, notes, true);
  assert.deepEqual(both, { on: true, types: ["Todo", "Project", "Area", "TextDocument"] });
  const status = { ...both, busy: false };
  assert.ok(kindSyncs(status, todos) && kindSyncs(status, notes));
  assert.deepEqual(syncChange(status, todos, false), { on: true, types: ["TextDocument"] });

  // The last one off: sync stops, and the types stay for when it's back on.
  assert.deepEqual(syncChange({ ...off, on: true }, todos, false), { on: false, types: off.types });
});

test("files sent from other computers have a switch of their own", () => {
  const sent = SYNC_KINDS.find((k) => (k.types as readonly string[]).includes("SentFile"))!;
  assert.deepEqual(sent.types, ["SentFile"]);
  const status = { on: true, types: ["Todo", "SentFile"], busy: false };
  assert.ok(kindSyncs(status, sent));
  assert.deepEqual(syncChange(status, sent, false), { on: true, types: ["Todo"] });
});

test("feeds sync with their items", () => {
  const feeds = SYNC_KINDS.find((k) => k.label === "Sync feeds")!;
  const on = syncChange({ on: true, types: ["Todo"], busy: false }, feeds, true);
  assert.deepEqual(on, { on: true, types: ["Todo", "Feed", "FeedItem"] });
  // Without their items, there'd be nothing to read.
  assert.equal(kindSyncs({ on: true, types: ["Feed"], busy: false }, feeds), false);
});

test("how the backups in a place are, in a line", () => {
  const when = (ms: number) => `at ${ms}`;
  assert.equal(backupPlaceLine({ place: "drive" }, when), "USB drive: none yet");
  assert.equal(backupPlaceLine({ place: "drive", good: 5 }, when), "USB drive: at 5");
  assert.equal(backupPlaceLine({ place: "server", good: 5, restored: 4 }, when), "Backup server: at 5 · test restore worked at 4");
});

test("a code not checked yet is asked to be, for the passwords", () => {
  assert.match(recoveryCodeText(false), /Check them once/);
  assert.match(recoveryCodeText(true), /and reset a forgotten passphrase/);
});
