// Label changes the user has made that the threads don't show yet. A change is
// written to a thread's emails, and maild then sums the thread up again, which
// can take a second or two. Until it has, these stand in for it, so a thread
// leaves the list as soon as it's archived or deleted.

import { inLabels, type Thread } from "./mail.ts";

/** Labels put on and taken off a thread, and when. */
export interface Change {
  add: readonly string[];
  remove: readonly string[];
  at: number;
}

/** The changes waiting to show, by thread (its `threadId`). */
export type Changes = ReadonlyMap<string, Change>;

/** How long a change stands in for its thread: after this, what the database
 * says shows again (maild isn't running, say). */
export const WAIT = 30_000;

/** `all` with thread `id`'s labels changed at `now`, on top of any change
 * still waiting: the later one wins. */
export function changed(all: Changes, id: string, add: readonly string[], remove: readonly string[], now: number): Changes {
  const old = all.get(id);
  const next = new Map(all);
  next.set(id, {
    add: [...new Set([...(old?.add ?? []).filter((l) => !remove.includes(l)), ...add])],
    remove: [...new Set([...(old?.remove ?? []).filter((l) => !add.includes(l)), ...remove])],
    at: now,
  });
  return next;
}

/** `all` without thread `id`'s change (it couldn't be saved). */
export function dropped(all: Changes, id: string): Changes {
  if (!all.has(id)) return all;
  const next = new Map(all);
  next.delete(id);
  return next;
}

/** Whether thread `t` shows change `c` already. */
const shows = (t: Thread, c: Change) => c.add.every((l) => inLabels(t, l)) && !c.remove.some((l) => inLabels(t, l));

/** The changes in `all` still waiting at `now`: the threads don't show them
 * yet, and they haven't waited too long. `all` itself if that's all of them. */
export function waiting(all: Changes, threads: readonly Thread[], now: number): Changes {
  if (all.size === 0) return all;
  const byId = new Map(threads.map((t) => [t.threadId, t]));
  const left = [...all].filter(([id, c]) => {
    const t = byId.get(id);
    return t !== undefined && now - c.at < WAIT && !shows(t, c);
  });
  return left.length === all.size ? all : new Map(left);
}

/** `threads` with the changes in `all` made. */
export function withChanges(threads: readonly Thread[], all: Changes): readonly Thread[] {
  if (all.size === 0) return threads;
  return threads.map((t) => {
    const c = all.get(t.threadId);
    if (!c || shows(t, c)) return t;
    const labels = [...t.labels.filter((l) => !c.remove.includes(l)), ...c.add.filter((l) => l !== "UNREAD" && !t.labels.includes(l))];
    const unread = c.remove.includes("UNREAD") ? 0 : c.add.includes("UNREAD") ? Math.max(1, t.unread) : t.unread;
    return { ...t, labels, unread };
  });
}
