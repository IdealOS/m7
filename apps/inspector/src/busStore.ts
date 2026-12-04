// The Bus tab's state: the app followed, its traffic as the broker taps it
// (tap_app), and the peer filter, search, pause and selection over it.

import { memo, signal, stream, untrack, type TapAppEvent } from "@idealos/sdk";
import { append, EVERY_PEER, kept, peers, toRow, type BusRow, type Waiting } from "./bus.ts";

/** How long arriving parts gather before the list is redrawn with them. */
const BATCH_MS = 100;

export interface BusStore {
  /** The app followed, if any. */
  app: () => string | undefined;
  /** Rows since the last clear that the filter and search keep, oldest first. */
  shown: () => BusRow[];
  /** Whether anything has arrived since the last clear, filtered out or not. */
  any: () => boolean;
  /** The peers seen since the last clear, for the filter. */
  peers: () => string[];
  peer: () => string;
  setPeer: (p: string) => void;
  search: () => string;
  setSearch: (s: string) => void;
  /** While paused, what arrives is counted, not listed. */
  paused: () => boolean;
  setPaused: (on: boolean) => void;
  /** How many messages went by unlisted while paused. */
  missed: () => number;
  selected: () => BusRow | undefined;
  select: (seq: number | undefined) => void;
  /** Why the traffic can't be followed (no `inspect_bus`, say), until it can. */
  error: () => string;
  /** Forget what's arrived so far. */
  clear: () => void;
  /** Follow `app`'s traffic (the tap starts again if it had ended), or with undefined, stop. */
  watch: (app: string | undefined) => void;
}

export function createBusStore(): BusStore {
  const [app, setApp] = signal<string | undefined>(undefined);
  const [rows, setRows] = signal<BusRow[]>([]);
  const [peer, setPeer] = signal(EVERY_PEER);
  const [search, setSearch] = signal("");
  const [paused, setPaused] = signal(false);
  const [missed, setMissed] = signal(0);
  const [selectedSeq, setSelectedSeq] = signal<number | undefined>(undefined);
  const [error, setError] = signal("");
  const shown = memo(() => rows().filter((r) => kept(r, peer(), search())));
  const seen = memo(() => peers(rows()));
  const selected = memo(() => {
    const seq = selectedSeq();
    return seq === undefined ? undefined : rows().find((r) => r.seq === seq);
  });
  let cancel: (() => void) | null = null;
  // Not signals: bookkeeping between parts, and parts not drawn yet.
  let waiting: Waiting = new Map();
  let seq = 0;
  let batch: BusRow[] = [];
  let flushing: ReturnType<typeof setTimeout> | null = null;

  function flush() {
    flushing = null;
    const incoming = batch;
    batch = [];
    setRows((old) => append(old, incoming));
  }

  function arrived(e: TapAppEvent) {
    // Answers are paired with requests even while paused, so times stay right.
    const row = toRow(e, seq++, Date.now(), waiting);
    if (paused()) {
      setMissed((n) => n + 1);
      return;
    }
    batch.push(row);
    flushing ??= setTimeout(flush, BATCH_MS);
  }

  function reset() {
    if (flushing !== null) clearTimeout(flushing);
    flushing = null;
    batch = [];
    setRows([]);
    setMissed(0);
    setSelectedSeq(undefined);
  }

  // Untracked: called from an effect, reading app() would subscribe that effect,
  // and setApp below would run it again at once, before `cancel` is set, opening
  // a second tap that nothing ever cancels.
  function watch(next: string | undefined) {
    untrack(() => follow(next));
  }

  function follow(next: string | undefined) {
    if (next === app() && (cancel !== null || next === undefined)) return;
    cancel?.();
    cancel = null;
    setApp(next);
    reset();
    waiting = new Map();
    setPeer(EVERY_PEER);
    setError("");
    if (next === undefined) return;
    const end = stream<TapAppEvent>(
      "bus",
      "tap_app",
      { app: next },
      (part) => {
        setError("");
        arrived(part);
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
    any: () => rows().length > 0,
    peers: seen,
    peer,
    setPeer,
    search,
    setSearch,
    paused,
    setPaused: (on) => {
      setPaused(on);
      if (!on) setMissed(0);
    },
    missed,
    selected,
    select: setSelectedSeq,
    error,
    clear: reset,
    watch,
  };
}
