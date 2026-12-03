// Sources typed as text, paths, and how entries and progress read.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { ImportStatus, UsbDrive } from "@idealos/sdk";
import { addressOf, describe, driveName, inside, loginOf, parseSource, progress, reachOf, shareOn, topOf, trail, up } from "../src/places.ts";

test("a computer found on the network is reached by its address", () => {
  const mac = { name: "Mac", host: "Mac.local", port: 445, address: "192.168.86.30" };
  assert.deepEqual(reachOf(mac), { host: "192.168.86.30" });
  assert.deepEqual(reachOf({ name: "NAS", host: "nas.local", port: 1445 }), { host: "nas.local", port: 1445 }, "no address: its name");
  assert.deepEqual(shareOn(mac, "Joshua Marinacci", "Music"), {
    share: { host: "192.168.86.30", share: "Music", user: "Joshua Marinacci" },
  });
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
  assert.equal(describe({ name: "a.mp3", kind: "audio", size: 4_500_000 }), "Music · 4.3 MB");
  assert.equal(describe({ name: "Manual.pdf", kind: "pdf", size: 2_048 }), "PDF · 2.0 KB");
  assert.equal(describe({ name: "x.zip", kind: "other", size: 10 }), "10 B · not imported");
  const s: ImportStatus = { running: true, total: 30, done: 10, imported: 7, skipped: 3, failed: 0, ignored: 0 };
  assert.equal(progress(s), "Importing 10 of 30 · 7 imported, 3 already here");
  assert.equal(progress({ ...s, running: false, done: 30, imported: 27, failed: 1 }), "Done: 30 files · 27 imported, 3 already here, 1 failed");
  assert.equal(progress({ running: false, total: 0, done: 0, imported: 0, skipped: 0, failed: 0, ignored: 0 }), "");
});
