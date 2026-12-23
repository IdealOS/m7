// What the window asks of the app: the Rust side's commands and events under
// Tauri (src-tauri/src/lib.rs), or documents in memory for tests and for
// running the window alone in a browser.

import { spliced } from "../../../apps/editor/src/text.ts";
import type { Doc } from "./sdk-types.ts";

export type Patch = Record<string, unknown>;

export interface LastSync {
  at: number;
  sent: number;
  received: number;
  changed: number;
  skipped: number;
}

export interface SyncStatus {
  joined: boolean;
  server?: string;
  busy: boolean;
  last?: LastSync;
  error?: string;
}

export interface JoinParams {
  server: string;
  invite: string;
  recoveryCode: string;
  name: string;
}

/** An edit to a note's title or body. Positions count characters (code points), not UTF-16 units. */
export interface Splice {
  id: string;
  field: "title" | "body";
  /** The text the positions are in, as the database last gave it. */
  base: string;
  at: number;
  delete: number;
  insert: string;
}

export interface Spliced {
  /** False if the text was no longer `base`: nothing was edited. */
  applied: boolean;
  /** The note as it is now. */
  doc: Doc;
}

export interface Backend {
  /** The document types it syncs. An iPhone has no notes yet. */
  types(): Promise<string[]>;
  /** Every to-do, project and area. */
  docs(): Promise<Doc[]>;
  notes(): Promise<Doc[]>;
  splice(edit: Splice): Promise<Spliced>;
  create(type: string, data: Patch): Promise<Doc>;
  update(id: string, patch: Patch): Promise<Doc>;
  remove(id: string): Promise<void>;
  status(): Promise<SyncStatus>;
  join(p: JoinParams): Promise<SyncStatus>;
  syncNow(): Promise<void>;
  /** Calls `f` when sync brought changes in; returns a function that stops it. */
  onDocsChanged(f: () => void): () => void;
  onSyncStatus(f: (s: SyncStatus) => void): () => void;
}

/** Under Tauri: the app's commands. */
export async function tauriBackend(): Promise<Backend> {
  const { invoke } = await import("@tauri-apps/api/core");
  const { listen } = await import("@tauri-apps/api/event");
  const subscribe = <T>(event: string, f: (payload: T) => void) => {
    const stop = listen<T>(event, (e) => f(e.payload));
    return () => void stop.then((un) => un());
  };
  return {
    types: () => invoke<string[]>("types"),
    docs: () => invoke<Doc[]>("docs"),
    notes: () => invoke<Doc[]>("notes"),
    splice: (edit) => invoke<Spliced>("splice", { edit }),
    create: (docType, data) => invoke<Doc>("create", { docType, data }),
    update: (id, patch) => invoke<Doc>("update", { id, patch }),
    remove: async (id) => {
      await invoke("delete", { id });
    },
    status: () => invoke<SyncStatus>("status"),
    join: (p) => invoke<SyncStatus>("join", { ...p }),
    syncNow: async () => {
      await invoke("sync_now");
    },
    onDocsChanged: (f) => subscribe<null>("docs-changed", () => f()),
    onSyncStatus: (f) => subscribe<SyncStatus>("sync-status", f),
  };
}

const NOTE = "TextDocument";

export interface MemoryBackend extends Backend {
  /** A change from another device: as if sync had just brought it in. */
  receive(id: string, patch: Patch | null): void;
}

/** Documents in memory: tests, and the window alone in a browser (`npm run dev`). */
export function memoryBackend(seed: Doc[] = [], now: () => number = Date.now): MemoryBackend {
  const docs = new Map(seed.map((d) => [d.id, structuredClone(d)]));
  let n = 0;
  const id = () => `0193a0a0-0000-7000-8000-${String(++n).padStart(12, "0")}`;
  const merged = (data: Patch, patch: Patch) => {
    // null removes a field, as the database's update does.
    const all = Object.entries({ ...data, ...patch });
    return Object.fromEntries(all.filter(([, v]) => v !== null));
  };
  const every = (wanted: (d: Doc) => boolean) => [...docs.values()].filter(wanted).map((d) => structuredClone(d));
  const change = (d: Doc, patch: Patch) => {
    const next = { ...d, updated: now(), data: merged(d.data, patch) };
    docs.set(d.id, next);
    return structuredClone(next);
  };
  const listeners = new Set<() => void>();
  let status: SyncStatus = { joined: false, busy: false };
  return {
    types: async () => ["Todo", "Project", "Area", NOTE],
    docs: async () => every((d) => d.type !== NOTE),
    notes: async () => every((d) => d.type === NOTE),
    splice: async ({ id, field, base, at, delete: del, insert }) => {
      const d = docs.get(id);
      if (!d) throw new Error(`no document ${id}`);
      if ((d.data[field] ?? "") !== base) return { applied: false, doc: structuredClone(d) };
      return { applied: true, doc: change(d, { [field]: spliced(base, at, del, insert) }) };
    },
    receive: (id, patch) => {
      const d = docs.get(id);
      if (patch === null) docs.delete(id);
      else if (d) change(d, patch);
      for (const f of listeners) f();
    },
    create: async (type, data) => {
      const t = now();
      const d: Doc = { id: id(), type, created: t, updated: t, data: merged({}, data) };
      docs.set(d.id, d);
      return structuredClone(d);
    },
    update: async (docId, patch) => {
      const d = docs.get(docId);
      if (!d) throw new Error(`no document ${docId}`);
      if (d.type === NOTE) throw new Error("a note's text is edited with splice");
      return change(d, patch);
    },
    remove: async (docId) => {
      if (!docs.delete(docId)) throw new Error(`no document ${docId}`);
    },
    status: async () => status,
    join: async (p) => {
      if (!p.server.startsWith("https://")) throw new Error("the backup server's address must start with https://");
      status = { joined: true, server: p.server, busy: false };
      return status;
    },
    syncNow: async () => {},
    onDocsChanged: (f) => {
      listeners.add(f);
      return () => void listeners.delete(f);
    },
    onSyncStatus: () => () => {},
  };
}
