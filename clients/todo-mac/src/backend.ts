// What the window asks of the app: the Rust side's commands and events under
// Tauri (src-tauri/src/lib.rs), or documents in memory for tests and for
// running the window alone in a browser.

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

export interface Backend {
  docs(): Promise<Doc[]>;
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
    docs: () => invoke<Doc[]>("docs"),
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

/** Documents in memory: tests, and the window alone in a browser (`npm run dev`). */
export function memoryBackend(seed: Doc[] = [], now: () => number = Date.now): Backend {
  const docs = new Map(seed.map((d) => [d.id, structuredClone(d)]));
  let n = 0;
  const id = () => `0193a0a0-0000-7000-8000-${String(++n).padStart(12, "0")}`;
  const merged = (data: Patch, patch: Patch) => {
    // null removes a field, as the database's update does.
    const all = Object.entries({ ...data, ...patch });
    return Object.fromEntries(all.filter(([, v]) => v !== null));
  };
  let status: SyncStatus = { joined: false, busy: false };
  return {
    docs: async () => [...docs.values()].map((d) => structuredClone(d)),
    create: async (type, data) => {
      const t = now();
      const d: Doc = { id: id(), type, created: t, updated: t, data: merged({}, data) };
      docs.set(d.id, d);
      return structuredClone(d);
    },
    update: async (docId, patch) => {
      const d = docs.get(docId);
      if (!d) throw new Error(`no document ${docId}`);
      const next = { ...d, updated: now(), data: merged(d.data, patch) };
      docs.set(docId, next);
      return structuredClone(next);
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
    onDocsChanged: () => () => {},
    onSyncStatus: () => () => {},
  };
}
