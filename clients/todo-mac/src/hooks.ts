// The window's state from the backend: the documents, and sync's status. The
// documents are the database's; the window keeps none of its own copies, and
// reloads them after each change and when sync brings changes in.

import { useEffect, useState } from "react";
import { AREA, PROJECT, TODO, areaOf, projectOf, todoOf } from "../../../apps/todo/src/todo.ts";
import type { Area, Project, Todo } from "../../../apps/todo/src/todo.ts";
import { deviceName } from "./device.ts";
import type { Backend, Patch, SyncStatus, Texts } from "./backend.ts";
import type { Doc } from "./sdk-types.ts";

export const errorText = (e: unknown) => (e instanceof Error ? e.message : String(e));

export interface TodoState {
  loaded: boolean;
  todos: Todo[];
  projects: Project[];
  areas: Area[];
  error: string | null;
  clearError(): void;
  create(type: string, data: Patch): Promise<Doc | null>;
  /** Resolves to whether it was saved. */
  update(id: string, patch: Patch, base?: Texts): Promise<boolean>;
  /** Several at once. They show before they're saved, so what was dragged stays where it's let go. */
  updateAll(patches: [string, Patch][]): Promise<void>;
  remove(id: string): Promise<void>;
}

export function useTodos(backend: Backend): TodoState {
  const [docs, setDocs] = useState<Doc[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    const load = () =>
      backend.docs().then(
        (d) => live && setDocs(d),
        (e: unknown) => live && setError(errorText(e)),
      );
    void load();
    const stop = backend.onDocsChanged(() => void load());
    return () => {
      live = false;
      stop();
    };
  }, [backend]);
  // A change, then the documents as they are after it.
  async function act<T>(f: () => Promise<T>): Promise<T | null> {
    try {
      const out = await f();
      setDocs(await backend.docs());
      return out;
    } catch (e) {
      setError(errorText(e));
      return null;
    }
  }
  const all = docs ?? [];
  return {
    loaded: docs !== null,
    todos: all.filter((d) => d.type === TODO).map(todoOf),
    projects: all.filter((d) => d.type === PROJECT).map(projectOf),
    areas: all.filter((d) => d.type === AREA).map(areaOf),
    error,
    clearError: () => setError(null),
    create: (type, data) => act(() => backend.create(type, data)),
    update: async (id, patch, base) => (await act(() => backend.update(id, patch, base))) !== null,
    updateAll: async (patches) => {
      if (patches.length === 0) return;
      const patch = new Map(patches);
      setDocs((was) => was?.map((d) => ({ ...d, data: { ...d.data, ...patch.get(d.id) } })) ?? null);
      const saved = await act(async () => {
        for (const [id, p] of patches) await backend.update(id, p);
        return true;
      });
      // Back to how they are.
      if (!saved) await act(async () => {});
    },
    remove: async (id) => void (await act(() => backend.remove(id))),
  };
}

/** The document types the app syncs; none until it has said. */
export function useTypes(backend: Backend): string[] {
  const [types, setTypes] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    backend.types().then(
      (t) => live && setTypes(t),
      () => {},
    );
    return () => {
      live = false;
    };
  }, [backend]);
  return types;
}

export function useSyncStatus(backend: Backend): SyncStatus | null {
  const [status, setStatus] = useState<SyncStatus | null>(null);
  useEffect(() => {
    let live = true;
    backend.status().then(
      (s) => live && setStatus(s),
      () => {},
    );
    const stop = backend.onSyncStatus((s) => live && setStatus(s));
    return () => {
      live = false;
      stop();
    };
  }, [backend]);
  return status;
}

/** "just now", "3 min ago", "2 h ago", then the date. */
export function since(ms: number, now: number): string {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 45) return "just now";
  const rtf = new Intl.RelativeTimeFormat(undefined, { numeric: "auto", style: "short" });
  if (s < 3600) return rtf.format(-Math.round(s / 60), "minute");
  if (s < 86400) return rtf.format(-Math.round(s / 3600), "hour");
  return new Date(ms).toLocaleDateString();
}

/** Sync's status in a line. */
export function syncLine(s: SyncStatus, now: number): string {
  if (!s.joined) return `Not syncing: this ${deviceName()} hasn't joined your vault.`;
  if (s.busy) return "Syncing…";
  if (s.error) return `Sync failed: ${s.error}`;
  if (!s.last) return "Waiting to sync…";
  const skipped = s.last.skipped > 0 ? `, ${s.last.skipped} couldn't be read` : "";
  return `Synced ${since(s.last.at, now)}: ${s.last.sent} sent, ${s.last.received} received${skipped}.`;
}
