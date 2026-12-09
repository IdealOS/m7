// The Source tab's state: where the chosen node was made and its file's text,
// asked of devd (`source_read`) when the node shown changes. Nodes made by one
// call share their source, so moving between them asks nothing.

import { DEV_SERVICE, request, signal, untrack, type RequestError, type SourceReadParams, type SourceReadResult } from "@idealos/sdk";
import type { SourceKey } from "./source.ts";

export interface SourceStore {
  /** The source shown, or null before it's read (or with nothing to show). */
  source: () => SourceReadResult | null;
  /** Why it couldn't be read, until it can. */
  error: () => string;
  loading: () => boolean;
  /** Show where `key`'s node was made, or with undefined, nothing. */
  watch: (key: SourceKey | undefined) => void;
  /** Read it again (the file was edited, say). */
  reload: () => void;
}

export function createSourceStore(): SourceStore {
  const [source, setSource] = signal<SourceReadResult | null>(null);
  const [error, setError] = signal("");
  const [loading, setLoading] = signal(false);
  let shown: SourceKey | undefined;
  // Answers to a node no longer shown are dropped.
  let asked = 0;

  async function read(key: SourceKey) {
    const n = ++asked;
    setLoading(true);
    try {
      const params: SourceReadParams = { window: key.window, node: key.node };
      const r = await request<SourceReadResult>(DEV_SERVICE, "source_read", params);
      if (n !== asked) return;
      setSource(r);
      setError("");
    } catch (e) {
      if (n !== asked) return;
      setSource(null);
      setError(`Couldn't read the source: ${(e as RequestError).message ?? String(e)}`);
    } finally {
      if (n === asked) setLoading(false);
    }
  }

  // Untracked: called from an effect, which shouldn't follow what this sets.
  function watch(key: SourceKey | undefined) {
    untrack(() => {
      if (key?.window === shown?.window && key?.src === shown?.src) return;
      shown = key;
      if (key) void read(key);
      else {
        asked++;
        setSource(null);
        setError("");
        setLoading(false);
      }
    });
  }

  return {
    source,
    error,
    loading,
    watch,
    reload: () => {
      if (shown) void read(shown);
    },
  };
}
