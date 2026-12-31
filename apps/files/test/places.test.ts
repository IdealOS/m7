// Sources typed as text, paths, and how entries and progress read.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Entry, ImportStatus, UsbDrive } from "moxonkit";
import {
  copiedText,
  copyPaths,
  MAX_COPY,
  addressOf,
  computerKey,
  driveName,
  failedText,
  openFailed,
  fileType,
  iconOf,
  loginFor,
  modifiedText,
  importable,
  openable,
  sidebarRows,
  sizeText,
  sortEntries,
  typedComputer,
  inside, loginOf, parseSource, progress, reachOf, shareOn, topOf, trail, up } from "../src/places.ts";

test("a computer found on the network is reached by its address", () => {
  const mac = { name: "Mac", host: "Mac.local", port: 445, address: "192.168.86.30" };
  assert.deepEqual(reachOf(mac), { host: "192.168.86.30" });
  assert.deepEqual(reachOf({ name: "NAS", host: "nas.local", port: 1445 }), { host: "nas.local", port: 1445 }, "no address: its name");
  assert.deepEqual(shareOn(mac, "Joshua Marinacci", "Music"), {
    share: { host: "192.168.86.30", share: "Music", user: "Joshua Marinacci" },
  });
});

test("entries sort by any column, folders first, equal ones by name", () => {
  const e = (name: string, kind: Entry["kind"], size: number, modified?: number): Entry => ({ name, kind, size, modified });
  const all = [
    e("b.mp3", "audio", 300, 3),
    e("Zoo", "folder", 0, 9),
    e("track 10.mp3", "audio", 100, 1),
    e("track 2.mp3", "audio", 100, 2),
    e("a.pdf", "pdf", 200),
    e("art", "folder", 0, 4),
  ];
  const by = (key: string, dir: "asc" | "desc") => sortEntries(all, (x) => x, { key, dir }).map((x) => x.name);
  assert.deepEqual(by("name", "asc"), ["art", "Zoo", "a.pdf", "b.mp3", "track 2.mp3", "track 10.mp3"]);
  assert.deepEqual(by("name", "desc"), ["Zoo", "art", "track 10.mp3", "track 2.mp3", "b.mp3", "a.pdf"]);
  assert.deepEqual(by("type", "asc"), ["art", "Zoo", "b.mp3", "track 2.mp3", "track 10.mp3", "a.pdf"]);
  assert.deepEqual(by("type", "desc"), ["art", "Zoo", "a.pdf", "b.mp3", "track 2.mp3", "track 10.mp3"]);
  assert.deepEqual(by("size", "desc"), ["art", "Zoo", "b.mp3", "a.pdf", "track 2.mp3", "track 10.mp3"]);
  assert.deepEqual(by("modified", "asc"), ["art", "Zoo", "a.pdf", "track 10.mp3", "track 2.mp3", "b.mp3"]);
  assert.equal(all[0]!.name, "b.mp3", "what was given stays as it was");
});

test("a source written out reads back the same", () => {
  for (const s of [
    { share: { host: "192.168.86.30", share: "Music", user: "Joshua Marinacci" } },
    { share: { host: "::1", share: "x", user: "me", port: 1445 } },
    { drive: { serial: "1A2B-3C4D" } },
    { dir: { path: "/data/inbox" } },
  ]) {
    assert.deepEqual(parseSource(addressOf(s)), s, addressOf(s));
  }
});

test("sources parse as importd writes them", () => {
  assert.deepEqual(parseSource(" smb://Joshua Marinacci@10.0.2.2/Music/ "), {
    share: { host: "10.0.2.2", share: "Music", user: "Joshua Marinacci" },
  });
  assert.deepEqual(parseSource("smb://me@[::1]:1445/x"), { share: { host: "::1", share: "x", user: "me", port: 1445 } });
  assert.deepEqual(parseSource("dir:/data/inbox"), { dir: { path: "/data/inbox" } });
  assert.deepEqual(parseSource("usb:1a2b-3C4D"), { drive: { serial: "1A2B-3C4D" } });
  for (const bad of ["", "smb://host/share", "smb://me@host", "smb://me@host/a/b", "smb://me@host:99999/x", "dir:", "usb:", "usb:1A2B3C4D", "usb:../x"]) {
    assert.equal(parseSource(bad), null, bad);
  }
  assert.deepEqual(loginOf(parseSource("smb://me@mac/M")!), { host: "mac", user: "me" });
  assert.equal(loginOf({ dir: { path: "/x" } }), null);
  assert.equal(loginOf({ drive: { serial: "1A2B-3C4D" } }), null);
});

test("drives read by name, or as a USB drive", () => {
  const photos: UsbDrive = { serial: "1A2B-3C4D", label: "PHOTOS", bytes: 16 * 1024 ** 3 };
  const unnamed: UsbDrive = { serial: "0000-00FF", bytes: 64 * 1024 ** 2 };
  assert.equal(driveName(photos), "PHOTOS · 16.0 GB");
  assert.equal(driveName(unnamed), "USB drive · 64.0 MB");
  assert.equal(topOf({ drive: { serial: "1A2B-3C4D" } }, [unnamed, photos]), "PHOTOS");
  assert.equal(topOf({ drive: { serial: "1A2B-3C4D" } }, []), "USB drive");
  assert.equal(topOf({ share: { host: "mac", share: "Music", user: "me" } }, []), "Music on mac");
  assert.equal(topOf({ dir: { path: "/x" } }, []), "/x");
});

test("paths go in and up, and read as a trail", () => {
  assert.equal(inside("", "Music"), "Music");
  assert.equal(inside("Music", "Enya"), "Music/Enya");
  assert.equal(up("Music/Enya"), "Music");
  assert.equal(up("Music"), "");
  assert.equal(trail("Music/Enya", "Music share"), "Music share › Music › Enya");
  assert.equal(trail("", "Music share"), "Music share");
});

test("entries and progress read plainly", () => {
  assert.equal(fileType({ name: "a.mp3", kind: "audio", size: 4_500_000 }), "MP3 audio");
  assert.equal(sizeText({ name: "a.mp3", kind: "audio", size: 4_500_000 }), "4.3 MB");
  assert.equal(fileType({ name: "Manual.pdf", kind: "pdf", size: 2_048 }), "PDF document");
  assert.equal(fileType({ name: "x.zip", kind: "other", size: 10 }), "ZIP archive");
  assert.equal(iconOf({ name: "x.zip", kind: "other", size: 10 }), "file-archive");
  assert.equal(fileType({ name: "notes.xyz", kind: "other", size: 10 }), "XYZ file");
  assert.equal(fileType({ name: "Makefile", kind: "other", size: 10 }), "File");
  assert.equal(fileType({ name: "song.weird", kind: "audio", size: 10 }), "Music", "importd's kind when the extension is unknown");
  assert.equal(fileType({ name: "Photos.jpg", kind: "folder", size: 0 }), "Folder");
  assert.equal(sizeText({ name: "Photos", kind: "folder", size: 0 }), "");
  const s: ImportStatus = { running: true, total: 30, done: 10, imported: 7, skipped: 3, failed: 0, ignored: 0 };
  assert.equal(progress(s), "Importing 10 of 30 · 7 imported, 3 already here");
  assert.equal(progress({ ...s, running: false, done: 30, imported: 27, failed: 1 }), "Done: 30 files · 27 imported, 3 already here, 1 failed");
  assert.equal(progress({ running: false, total: 0, done: 0, imported: 0, skipped: 0, failed: 0, ignored: 0 }), "");
});

test("a failed import or open says why", () => {
  const s: ImportStatus = { running: false, source: "USB drive", total: 9, done: 9, imported: 8, skipped: 0, failed: 1, ignored: 0, errors: ["Papers/a.pdf: not a PDF that can be read"] };
  assert.equal(failedText(s), "Couldn't import Papers/a.pdf: not a PDF that can be read");
  const errors = ["a: 1", "b: 2", "c: 3", "d: 4"];
  assert.equal(failedText({ ...s, failed: 6, errors }), "Couldn't import b: 2; c: 3; d: 4; and 3 more", "the last few");
  assert.equal(failedText({ ...s, running: true }), "", "not while it runs");
  assert.equal(failedText({ ...s, source: undefined }), "", "a refresh doesn't import");
  assert.equal(failedText({ ...s, failed: 0, errors: undefined }), "");

  const item = { path: "Papers/a.pdf", entry: { name: "a.pdf", kind: "pdf" as const, size: 16 } };
  assert.equal(openFailed(item, "Papers/a.pdf: not a PDF that can be read"), "a.pdf couldn't be opened: not a PDF that can be read");
  assert.equal(openFailed(item, "an import is already running"), "a.pdf couldn't be opened: an import is already running");
});

test("modified dates read short", () => {
  const now = new Date(2026, 10, 30, 12, 0).getTime();
  assert.equal(modifiedText(new Date(2026, 10, 30, 9, 5).getTime(), now, "en-GB"), "Today 9:05");
  assert.equal(modifiedText(new Date(2026, 2, 4, 9, 5).getTime(), now, "en-GB"), "4 Mar");
  assert.equal(modifiedText(new Date(2024, 2, 4).getTime(), now, "en-GB"), "4 Mar 2024");
  assert.equal(modifiedText(new Date(2024, 2, 4).getTime(), now, "en-US"), "Mar 4, 2024");
  assert.equal(modifiedText(undefined, now), "");
});

test("a computer typed in by address", () => {
  assert.deepEqual(typedComputer(" nas.local "), { name: "nas.local", host: "nas.local", port: 445, address: "nas.local" });
  assert.deepEqual(typedComputer("smb://10.0.2.2:1445"), { name: "10.0.2.2", host: "10.0.2.2", port: 1445, address: "10.0.2.2" });
  assert.equal(typedComputer("me@nas"), null);
  assert.equal(typedComputer(""), null);
});

test("the sidebar lists drives, then computers with their shares under the ones logged in to", () => {
  const mac = { name: "Mac", host: "Mac.local", port: 445, address: "192.168.86.30" };
  const nas = { name: "NAS", host: "nas.local", port: 445 };
  const login = { host: "192.168.86.30", user: "josh" };
  assert.deepEqual(loginFor(mac, [login]), login);
  assert.equal(loginFor(nas, [login]), undefined);
  const drive = { serial: "1A2B-3C4D", label: "PHOTOS", bytes: 1024 };
  const shares = new Map([[computerKey(mac), [{ name: "Music" }, { name: "Photos" }]]]);
  const rows = sidebarRows([drive], [mac, nas], [login], shares);
  assert.deepEqual(
    rows.map((r) => `${r.kind}:${r.kind === "heading" || r.kind === "note" ? r.text : r.kind === "drive" ? r.drive.serial : r.kind === "computer" ? r.computer.name : r.share.name}`),
    ["heading:USB drives", "drive:1A2B-3C4D", "heading:Network", "computer:Mac", "share:Music", "share:Photos", "computer:NAS"],
  );
  const loading = sidebarRows([], [mac], [login], new Map([[computerKey(mac), "loading" as const]]));
  assert.deepEqual(loading.map((r) => r.kind), ["heading", "computer", "note"]);
  assert.deepEqual(sidebarRows([], [], [], new Map()).map((r) => r.kind), ["heading", "note"], "still looking");
});

test("PDFs, Word, Excel and CSV files open from here", () => {
  const entry = (name: string, kind: Entry["kind"]): Entry => ({ name, kind, size: 1 });
  assert.equal(openable(entry("Plan.pdf", "pdf")), true);
  assert.equal(openable(entry("Letter.docx", "word")), true);
  assert.equal(openable(entry("Budget.xlsx", "excel")), true);
  assert.equal(openable(entry("Budget.csv", "table")), true);
  assert.equal(importable(entry("Budget.csv", "table")), false, "it may be a file of passwords");
  assert.equal(openable(entry("Notes.md", "text")), false);
  assert.equal(openable(entry("Trip", "folder")), false);
});

test("Copy takes the ticked files, else the chosen one, never folders", () => {
  const file = (name: string): Entry => ({ name, kind: "pdf", size: 10, modified: 0 }) as Entry;
  const folder = (name: string): Entry => ({ name, kind: "folder", size: 0, modified: 0 }) as Entry;
  const listed = new Map<string, Entry>([["a.pdf", file("a.pdf")], ["Trips", folder("Trips")], ["Trips/b.pdf", file("b.pdf")]]);
  const entryOf = (p: string) => listed.get(p);
  assert.deepEqual(copyPaths(["a.pdf", "Trips", "Trips/b.pdf"], undefined, entryOf), ["a.pdf", "Trips/b.pdf"]);
  assert.deepEqual(copyPaths([], { path: "a.pdf", entry: file("a.pdf") }, entryOf), ["a.pdf"]);
  assert.deepEqual(copyPaths([], { path: "Trips", entry: folder("Trips") }, entryOf), [], "a folder isn't copied");
  assert.deepEqual(copyPaths(["Trips"], { path: "a.pdf", entry: file("a.pdf") }, entryOf), ["a.pdf"], "only folders ticked: the chosen file");
  assert.deepEqual(copyPaths(["gone.pdf"], undefined, entryOf), [], "not listed");
  const many = Array.from({ length: 30 }, (_, i) => `${i}.pdf`);
  assert.equal(copyPaths(many, undefined, () => file("x.pdf")).length, MAX_COPY);
  assert.equal(copiedText(2, []), "Copied 2 files: paste them into a message in Mail.");
  assert.equal(copiedText(1, []), "Copied 1 file: paste it into a message in Mail.");
  assert.equal(copiedText(0, ["big.mov: it is over 25 MB"]), "Couldn't copy big.mov: it is over 25 MB");
});
