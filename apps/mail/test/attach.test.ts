import assert from "node:assert/strict";
import { test } from "node:test";
import type { Doc, Entry } from "moxonkit";
import { docPicks, entryPicks, fileOf, matching, placesOf } from "../src/attach.ts";
import { MAX_DRAFT_BYTES, MAX_DRAFT_FILES, outboxEmail, tooMuch, withFiles } from "../src/mail.ts";

const blob = "ab".repeat(32);
const doc = (type: string, data: Record<string, unknown>, updated = 1, id = `${type}-${updated}`): Doc => ({ id, type, created: 0, updated, data: { blob: { $blob: blob }, ...data } });

test("a document's file has the name it came with, else its title with its type's ending", () => {
  const name = (d: Doc) => fileOf(d)?.name;
  assert.equal(name(doc("Document", { type: "application/pdf", title: "Quick start", source: { from: "usb:1A2B-3C4D", path: "manuals/quick-start.pdf" } })), "quick-start.pdf");
  assert.equal(name(doc("Document", { type: "application/pdf", title: "Boat/ferry" })), "Boat ferry.pdf");
  assert.equal(name(doc("Document", { type: "application/pdf" })), "Untitled.pdf");
  assert.equal(name(doc("Image", { type: "image/jpeg", caption: "Harbour" })), "Harbour.jpg");
  assert.equal(name(doc("Image", { type: "image/heic" })), "Picture.heic");
  assert.equal(name(doc("SheetFile", { type: "text/csv", title: "Garden budget.CSV" })), "Garden budget.CSV", "an ending it has already");
  assert.deepEqual(fileOf(doc("WordFile", { title: "Letter", size: 9 })), {
    name: "Letter.docx", type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document", blob, size: 9,
  });
  assert.equal(fileOf(doc("Document", { blob: null })), null);
  assert.equal(fileOf(doc("SheetFile", { type: "application/x-other" })), null, "a kind it doesn't know");
  assert.equal(fileOf(doc("TextDocument", {})), null);
});

test("documents of every type are listed together, last changed first", () => {
  const picks = docPicks([doc("Document", { title: "a" }, 5), doc("WordFile", { title: "b", size: 2048 }, 9), doc("SheetFile", { type: "text/csv", title: "c" }, 7)], 10, "en-US");
  assert.deepEqual(picks.map((p) => p.name), ["b.docx", "c.csv", "a.pdf"]);
  assert.match(picks[0]!.detail, /^2 KB · /);
  assert.equal(picks[0]!.kind, "Word document");
  assert.equal(docPicks([doc("Image", { type: "image/png", thumb: { $blob: "cd" } })], 10)[0]!.thumb, "cd");
});

test("a folder's rows open folders and pick files by path", () => {
  const entries: Entry[] = [{ name: "2026", kind: "folder", size: 0 }, { name: "Menu.pdf", kind: "pdf", size: 300 }];
  const [folder, file] = entryPicks("Trips", entries, 10);
  assert.deepEqual(folder!.from, { folder: "Trips/2026" });
  assert.ok(!("size" in folder!));
  assert.deepEqual(file!.from, { path: "Trips/Menu.pdf" });
  assert.equal(file!.size, 300);
  assert.deepEqual(matching([folder!, file!], "PDF men").map((p) => p.name), ["Menu.pdf"], "every word, in any order");
  assert.equal(matching([folder!, file!], "  ").length, 2);
});

test("the places are the database's, then drives, then shares", () => {
  const login = { host: "10.0.0.5", user: "you" };
  const drive = { serial: "1A2B-3C4D", label: "TRAVEL", bytes: 1 << 30 };
  const places = placesOf([drive as never], [{ computer: "Studio", login, port: 1445, share: { name: "Scans" } as never }]);
  assert.deepEqual(places.map((p) => p.name), ["Documents", "Pictures", "TRAVEL · 1.0 GB", "Scans on Studio"]);
  const share = places[3]!;
  assert.ok(share.kind === "source");
  assert.deepEqual(share.source, { share: { host: "10.0.0.5", user: "you", share: "Scans", port: 1445 } });
});

test("files that are too many or too big are refused before they're sent", () => {
  assert.equal(tooMuch([{ size: MAX_DRAFT_BYTES }, {}]), "", "a size that isn't known counts as nothing");
  assert.equal(tooMuch([{ size: 20_000_000 }, { size: 11_000_000 }]), "That's too much to send. Gmail takes at most 25 MB with a message.");
  assert.notEqual(tooMuch([{ size: MAX_DRAFT_BYTES + 1 }]), "");
  assert.match(tooMuch(Array.from({ length: MAX_DRAFT_FILES + 1 }, () => ({}))), /20 files, and this is 21/);
  const draft = { title: "", to: "rosa@example.com", cc: "", subject: "", text: "", attachments: [{ name: "a", type: "a/b", blob, size: 26_000_000 }] };
  assert.ok("problem" in outboxEmail(draft, "you@example.com", 5, "outbox-1"));
});

test("files added to a draft get names of their own", () => {
  const f = { name: "a.pdf", type: "application/pdf", blob };
  assert.deepEqual(withFiles([f], [f, f]).map((x) => x.name), ["a.pdf", "a 2.pdf", "a 3.pdf"]);
});
