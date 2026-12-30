// The files being sent to the device: those on their way, from the database, and those
// that have arrived since the window opened, which the database no longer has.

import { useEffect, useRef, useState } from "react";
import type { Backend, Outbox, PickFrom, SendingFile } from "./backend.ts";
import { errorText } from "./hooks.ts";

export interface Sending {
  files: SendingFile[];
  arrived: SendingFile[];
  refused: string[];
  problem?: string;
  /** How many aren't on the device yet. */
  waiting: number;
  /** Files are being dragged over the window. */
  over: boolean;
  /** Files were picked, and are being fetched. */
  fetching: boolean;
  pick(from: PickFrom): void;
  /** Stop sending a file, or put it away once there's nothing more to say of it. */
  remove(id: string): void;
  clearRefused(): void;
}

/** What was in `before` and isn't in `now` has arrived, but for what was `removed` here. */
export function arrivals(before: SendingFile[], now: SendingFile[], removed: ReadonlySet<string>): SendingFile[] {
  const still = new Set(now.map((f) => f.id));
  return before.filter((f) => !still.has(f.id) && !removed.has(f.id));
}

const NONE: Outbox = { files: [], refused: [] };

/** Calls `onAdded` when files are dropped or picked. */
export function useSending(backend: Backend, onAdded: () => void): Sending {
  const [outbox, setOutbox] = useState(NONE);
  const [arrived, setArrived] = useState<SendingFile[]>([]);
  const [failed, setFailed] = useState<string | undefined>();
  const [over, setOver] = useState(false);
  const [picking, setPicking] = useState(0);
  const last = useRef<SendingFile[]>([]);
  const removed = useRef(new Set<string>());
  const added = useRef(onAdded);
  useEffect(() => {
    added.current = onAdded;
  });
  useEffect(() => {
    let live = true;
    let asked = 0;
    const load = async () => {
      const mine = ++asked;
      try {
        const now = await backend.sending();
        // An answer to an earlier question may come late.
        if (!live || mine !== asked) return;
        const came = arrivals(last.current, now.files, removed.current);
        last.current = now.files;
        setOutbox(now);
        setFailed(undefined);
        if (came.length > 0) setArrived((a) => [...came, ...a]);
      } catch (e) {
        if (live) setFailed(errorText(e));
      }
    };
    void load();
    const stops = [
      backend.onSendingChanged(() => void load()),
      backend.onFilesDragged((d) => {
        setOver(d === "over");
        if (d === "added") added.current();
      }),
    ];
    // Those that started the app were added before this could hear of it.
    backend.filesAdded().then(
      (yes) => live && yes && added.current(),
      () => {},
    );
    return () => {
      live = false;
      for (const stop of stops) stop();
    };
  }, [backend]);
  const act = (f: () => Promise<void>) => {
    f()
      .then(() => backend.sending())
      .then(
        (now) => {
          last.current = now.files;
          setOutbox(now);
        },
        (e: unknown) => setFailed(errorText(e)),
      );
  };
  return {
    files: outbox.files,
    arrived,
    refused: outbox.refused,
    problem: failed ?? outbox.problem,
    waiting: outbox.files.filter((f) => !f.error).length,
    over,
    fetching: picking > 0,
    pick: (from) => {
      setPicking((n) => n + 1);
      backend
        .pickFiles(from)
        .catch((e: unknown) => setFailed(errorText(e)))
        .finally(() => setPicking((n) => n - 1));
    },
    remove: (id) => {
      if (arrived.some((f) => f.id === id)) {
        setArrived((a) => a.filter((f) => f.id !== id));
        return;
      }
      removed.current.add(id);
      act(() => backend.stopSending(id));
    },
    clearRefused: () => act(() => backend.clearRefused()),
  };
}

/** "340 KB", "1.2 GB", as the Finder counts. */
export function fileSize(bytes: number): string {
  const units = ["bytes", "KB", "MB", "GB"];
  let n = bytes;
  let u = 0;
  while (n >= 999.5 && u < units.length - 1) {
    n /= 1000;
    u++;
  }
  return `${n >= 10 || u === 0 ? Math.round(n) : Math.round(n * 10) / 10} ${units[u]}`;
}
