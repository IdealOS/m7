// The Logs tab's state: the app followed, its records as session streams them
// (session's `logs`), and the filter, search and selection over them.

import { memo, signal, stream, untrack, type LogRecord, type LogsResult } from "@idealos/sdk";
import { append, kept, type Filter } from "./logs.ts";

export interface LogStore {
  /** The app followed, if any. */
  app: () => string | undefined;
  /** Records since the last clear that the filter and search keep, oldest first. */
  shown: () => LogRecord[];
  /** Whether anything has arrived since the last clear, filtered out or not. */
  any: () => boolean;
  filter: () => Filter;
  setFilter: (f: Filter) => void;
  search: () => string;
  setSearch: (s: string) => void;
  /** Keep the newest record in view as more arrive. */
  follow: () => boolean;
  setFollow: (on: boolean) => void;
  selected: () => LogRecord | undefined;
  select: (seq: number | undefined) => void;
  /** Why the logs can't be read (no `inspect_logs`, say), until they can. */
  error: () => string;
  /** Hide what's arrived so far. */
  clear: () => void;
  /** Follow `app`'s logs (the stream starts again if it had ended), or with undefined, stop. */
  watch: (app: string | undefined) => void;
}

export function createLogStore(): LogStore {
  const [app, setApp] = signal<string | undefined>(undefined);
  const [records, setRecords] = signal<LogRecord[]>([]);
  const [after, setAfter] = signal(0);
  const [filter, setFilter] = signal<Filter>("Everything");
  const [search, setSearch] = signal("");
  const [follow, setFollow] = signal(true);
  const [selectedSeq, setSelectedSeq] = signal<number | undefined>(undefined);
  const [error, setError] = signal("");
  const visible = memo(() => records().filter((r) => r.seq >= after()));
  const shown = memo(() => visible().filter((r) => kept(r, filter(), search())));
  const selected = memo(() => {
    const seq = selectedSeq();
    return seq === undefined ? undefined : visible().find((r) => r.seq === seq);
  });
  let cancel: (() => void) | null = null;

  function stop() {
    cancel?.();
    cancel = null;
  }

  // Untracked: called from an effect, reading app() would subscribe that effect,
  // and setApp below would run it again at once, before `cancel` is set, opening
  // a second stream that nothing ever cancels (each line then shown twice).
  function watch(next: string | undefined) {
    untrack(() => start(next));
  }

  function start(next: string | undefined) {
    if (next === app() && (cancel !== null || next === undefined)) return;
    stop();
    setApp(next);
    setRecords([]);
    setAfter(0);
    setSelectedSeq(undefined);
    setError("");
    if (next === undefined) return;
    let first = true;
    const end = stream<LogsResult>(
      "session",
      "logs",
      { app: next },
      (part) => {
        // The first part is everything session kept; the rest is what's new.
        setRecords((old) => append(first ? [] : old, part.records));
        first = false;
        setError("");
      },
      (e) => {
        if (cancel === end) cancel = null;
        if (e) setError(e.message);
      },
    );
    cancel = end;
  }

  return {
    app,
    shown,
    any: () => visible().length > 0,
    filter,
    setFilter,
    search,
    setSearch,
    follow,
    setFollow,
    selected,
    select: setSelectedSeq,
    error,
    clear: () => {
      const all = records();
      setAfter(all.length > 0 ? all[all.length - 1].seq + 1 : 0);
      setSelectedSeq(undefined);
    },
    watch,
  };
}
