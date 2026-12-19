// An app's test data for the web host, from the setup files app-shot reads
// (apps/NAME/screenshot.json and screenshot-NAME.json; see
// crates/app-host/examples/app-shot.rs): the documents, with the same ids and
// times app-shot gives them, and the blobs they name.
//
//   {"docs": [{"type": "Track", "as": "dawn", "data": {...}}, ...]}
//
// In `data`, `{"$blob": {"text": "..."}}` or `{"$blob": {"file": "a.jpg"}}`
// (beside the setup file) is a blob of that text or file, `$cached` the same as
// a plain hash, and `{"$link": "@dawn"}` links to the document made `"as":
// "dawn"`. A setup's `steps` (clicks for the picture) are app-shot's alone.

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";

/** When seeded documents were made, as app-shot has it: 2026-11-30 09:00 UTC. */
export const SEEDED = 1_796_029_200_000;
/** The time app-shot shows apps at, three hours later: the web host's clock
 * starts here when a setup is loaded, so times in the test data read alike. */
export const NOW = 1_796_040_000_000;

export interface Doc {
  id: string;
  type: string;
  created: number;
  updated: number;
  data: Record<string, unknown>;
}

export interface Blob {
  bytes: Buffer;
  /** Its file's name, for its content type, if it came from a file. */
  name?: string;
}

/** Document `i`'s id (from 0), as app-shot gives it. */
export function docId(i: number): string {
  return `01960000-0000-7000-8000-${(i + 1).toString(16).padStart(12, "0")}`;
}

export function hash(bytes: Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

/** The documents and blobs of setup `setup`, whose files are in `dir`. */
export function seed(setup: unknown, dir: string): { docs: Doc[]; blobs: Map<string, Blob> } {
  const blobs = new Map<string, Blob>();
  const raw = (setup as { docs?: unknown } | null)?.docs;
  if (raw !== undefined && !Array.isArray(raw)) throw new Error("a setup's docs are a list");
  const list = (raw ?? []) as { type?: unknown; as?: unknown; data?: unknown }[];
  const named = new Map<string, string>();
  list.forEach((d, i) => {
    if (typeof d.as === "string") named.set(d.as, docId(i));
  });
  const blob = (spec: unknown, at: string): string => {
    const s = spec as { text?: unknown; file?: unknown } | null;
    if (typeof s?.text === "string") {
      const bytes = Buffer.from(s.text);
      const h = hash(bytes);
      blobs.set(h, { bytes });
      return h;
    }
    if (typeof s?.file === "string") {
      const bytes = readFileSync(join(dir, s.file));
      const h = hash(bytes);
      blobs.set(h, { bytes, name: s.file });
      return h;
    }
    throw new Error(`${at}: a $blob is {"text": ...} or {"file": ...}`);
  };
  const resolve = (v: unknown, at: string): unknown => {
    if (Array.isArray(v)) return v.map((x, i) => resolve(x, `${at}[${i}]`));
    if (v === null || typeof v !== "object") return v;
    const o = v as Record<string, unknown>;
    if (typeof o.$link === "string" && o.$link.startsWith("@")) {
      const id = named.get(o.$link.slice(1));
      if (!id) throw new Error(`${at}: no document made "as": "${o.$link.slice(1)}"`);
      return { $link: id };
    }
    if ("$blob" in o) return { $blob: blob(o.$blob, at) };
    if ("$cached" in o) return blob(o.$cached, at);
    return Object.fromEntries(Object.entries(o).map(([k, x]) => [k, resolve(x, `${at}.${k}`)]));
  };
  const docs = list.map((d, i): Doc => {
    if (typeof d.type !== "string") throw new Error(`docs[${i}] has no type`);
    const t = SEEDED + 60_000 * i;
    return { id: docId(i), type: d.type, created: t, updated: t, data: resolve(d.data ?? {}, `docs[${i}].data`) as Record<string, unknown> };
  });
  return { docs, blobs };
}
