// Wakeups, through the `sched` service (it needs the `service:sched` grant):
// the app asks to be woken at a time, and hears of it then, started by the
// system if it isn't running. The Clock app's alarms and timers work this way.
//
//   await wakeups.set("alarm:7", at.getTime(), { label: "Wake up" });
//   wakeups.onWake((w) => ring(w.key, w.note));   // as the app starts
//
// Listen as the app starts: a wakeup that started the app waits for it to
// listen, and goes to it then. Each wakeup is heard once; set it again for the
// next time (a repeating alarm sets its next one when it goes off). One that
// came due while the device was off arrives late, with its own `at`, so check
// `at` against the clock before ringing.

import { request, stream } from "./bus.ts";
import type { RequestError } from "./bus.ts";
import type { Wakeup, WakeupsResult } from "./protocol.ts";

export type { Wakeup };

/** Wake the app at `at` (milliseconds since the Unix epoch), with `note` back.
 * Setting a key again moves it; a time already past comes due at once. */
export async function set(key: string, at: number, note?: unknown): Promise<void> {
  await request("sched", "set", note === undefined ? { key, at } : { key, at, note });
}

/** Don't wake the app for `key`, set or already due. */
export async function cancel(key: string): Promise<void> {
  await request("sched", "cancel", { key });
}

/** The app's wakeups not yet due, soonest first. */
export async function list(): Promise<Wakeup[]> {
  return (await request<WakeupsResult>("sched", "list", {})).wakeups;
}

/** Every app's wakeups not yet due, soonest first, each with its `app` and
 * without its note. Needs the `wakeups` capability (the Activity Monitor). */
export async function listAll(): Promise<Wakeup[]> {
  return (await request<WakeupsResult>("sched", "list", { all: true })).wakeups;
}

/** Call `onWake` with each of the app's wakeups as it comes due, those
 * already due (the one that started the app) first. Returns a function that
 * stops listening. `onEnd` hears if schedd ends the stream (it restarted,
 * say: listen again). */
export function onWake(onWake: (w: Wakeup) => void, onEnd?: (error?: RequestError) => void): () => void {
  return stream<Wakeup>("sched", "wakeups", null, onWake, onEnd);
}
