// The library's files on their way from the backup server: which are being fetched or
// opened, how far each has got, and why one didn't come.

import { useEffect, useState, useSyncExternalStore } from "react";
import type { Backend } from "./backend.ts";
import { errorText } from "./hooks.ts";

export interface FileState {
  busy: boolean;
  /** Bytes there so far and in all, once it's known. */
  done?: number;
  total?: number;
  /** A photo is here to be shown large. */
  ready: boolean;
  error?: string;
}

const NOTHING: FileState = { busy: false, ready: false };

export interface Files {
  /** What's known of a document's file. */
  of(id: string): FileState;
  /** Open a document's file in its Mac app, or show it in the Finder. */
  open(id: string, inFinder?: boolean): void;
  /** Fetch a photo to show large. */
  picture(id: string): void;
}

export interface FileStore {
  state(): ReadonlyMap<string, FileState>;
  subscribe(f: () => void): () => void;
  start(): () => void;
  open(id: string, inFinder?: boolean): void;
  picture(id: string): void;
}

export function fileStore(backend: Backend): FileStore {
  let states: ReadonlyMap<string, FileState> = new Map();
  const watchers = new Set<() => void>();
  const set = (id: string, patch: Partial<FileState>) => {
    states = new Map(states).set(id, { ...(states.get(id) ?? NOTHING), ...patch });
    for (const f of watchers) f();
  };
  const run = async (id: string, f: () => Promise<void>, ready: boolean) => {
    if (states.get(id)?.busy) return;
    set(id, { busy: true, done: undefined, total: undefined, error: undefined });
    try {
      await f();
      set(id, ready ? { busy: false, ready } : { busy: false });
    } catch (e) {
      set(id, { busy: false, error: errorText(e) });
    }
  };
  return {
    state: () => states,
    subscribe: (f) => {
      watchers.add(f);
      return () => void watchers.delete(f);
    },
    start: () => backend.onFileProgress(({ id, done, total }) => set(id, { done, total })),
    open: (id, inFinder = false) => void run(id, () => backend.openFile(id, inFinder), false),
    picture: (id) => void run(id, () => backend.fetchPicture(id), true),
  };
}

export function useFiles(backend: Backend): Files {
  const [store] = useState(() => fileStore(backend));
  useEffect(() => store.start(), [store]);
  const states = useSyncExternalStore(store.subscribe, store.state);
  return { of: (id) => states.get(id) ?? NOTHING, open: store.open, picture: store.picture };
}
