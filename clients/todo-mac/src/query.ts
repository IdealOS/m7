// The query box's state, kept while the window shows something else.

import { useState } from "react";
import type { Backend, QueryResult } from "./backend.ts";
import examples from "./examples.json";
import { errorText } from "./hooks.ts";

export interface Example {
  name: string;
  sql: string;
}

/** Queries to start from. The Rust tests run them too. */
export const EXAMPLES: readonly Example[] = examples;

export interface QueryState {
  sql: string;
  setSql(sql: string): void;
  /** Run a query, putting it in the box. */
  run(sql: string): void;
  busy: boolean;
  result: QueryResult | null;
  error: string | null;
}

export function useQuery(backend: Backend): QueryState {
  const [sql, setSql] = useState("");
  const [busy, setBusy] = useState(false);
  const [{ result, error }, setAnswer] = useState<Pick<QueryState, "result" | "error">>({ result: null, error: null });
  const run = async (asked: string) => {
    setSql(asked);
    if (busy || !asked.trim()) return;
    setBusy(true);
    try {
      setAnswer({ result: await backend.query(asked), error: null });
    } catch (e) {
      setAnswer({ result: null, error: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  return { sql, setSql, run: (s) => void run(s), busy, result, error };
}
