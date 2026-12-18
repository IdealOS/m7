// What the Clock app's window shows, and what changes it: the alarms, timers
// and stopwatch as live queries of their documents, the clock, and what's
// ringing. Whenever the alarms or timers change, the wakeups schedd holds for
// them are brought into line (`sync`), so they go off with the app closed;
// when one comes due, `onWake` rings it.

import { db, effect, signal, sound, untrack, wakeups, type Doc, type Wakeup } from "@idealos/sdk";
import {
  ALARM,
  type Alarm,
  isNote,
  LATE_MS,
  newTimer,
  pauseTimer,
  readAlarm,
  readStopwatch,
  readTimer,
  reconcile,
  resetTimer,
  RING_FOR_MS,
  SNOOZE_MS,
  startTimer,
  STOPWATCH,
  type Stopwatch,
  TIMER,
  type Timer,
  wanted,
} from "./clock.ts";

/** Something going off: an alarm or a finished timer. */
export interface Ring {
  readonly kind: "alarm" | "timer";
  readonly id: string;
  readonly title: string;
  readonly detail: string;
  readonly since: number;
}

export type Store = ReturnType<typeof createStore>;

export function createStore() {
  const alarmDocs = db.live({ type: ALARM });
  const timerDocs = db.live({ type: TIMER });
  const watchDocs = db.live({ type: STOPWATCH });
  const [now, setNow] = signal(Date.now());
  const [ringing, setRinging] = signal<Ring[]>([]);
  const [status, setStatus] = signal("");

  const byCreated = (a: Doc, b: Doc) => a.created - b.created;
  const alarms = () =>
    alarmDocs()
      .map((d) => ({ id: d.id, data: readAlarm(d.data) }))
      .sort((a, b) => a.data.time.localeCompare(b.data.time) || a.id.localeCompare(b.id));
  const timers = () => [...timerDocs()].sort(byCreated).map((d) => ({ id: d.id, data: readTimer(d.data) }));
  const watchDoc = () => [...watchDocs()].sort(byCreated)[0];
  const stopwatch = (): Stopwatch => readStopwatch(watchDoc()?.data);

  const failed = (what: string) => (e: unknown) => setStatus(`${what}: ${e instanceof Error ? e.message : String(e)}`);

  // The clock: ticks often enough for what's on screen to move smoothly,
  // and no more.
  const tick = () => {
    setNow(Date.now());
    const fast = untrack(stopwatch).startedAt !== null;
    const timing = untrack(timers).some((t) => t.data.endsAt !== null);
    setTimeout(tick, fast ? 50 : timing ? 250 : 1000);
  };
  setTimeout(tick, 0);

  // Keep schedd's wakeups in step, one sync at a time, and only once both
  // queries have their first result (before that, an empty list would cancel
  // every wakeup).
  let syncing: Promise<void> = Promise.resolve();
  const sync = () => {
    // One whose time has come is schedd's to send (or sent): setting it again
    // would only send it twice. A timer that's run out says so until the wake
    // resets it.
    const now = Date.now();
    const want = wanted(untrack(alarms), untrack(timers), now).filter((w) => w.at > now);
    syncing = syncing
      .then(async () => {
        const { set, cancel } = reconcile(want, await wakeups.list());
        for (const w of set) await wakeups.set(w.key, w.at, w.note);
        for (const key of cancel) await wakeups.cancel(key);
      })
      .catch(failed("Couldn't set the alarm to go off with the app closed"));
  };
  effect(() => {
    alarms();
    timers();
    if (alarmDocs.ready() && timerDocs.ready()) sync();
  });

  // Ringing: the alarm sound, again and again, until it's stopped or has
  // rung for long enough.
  let playing: string | undefined;
  let again: ReturnType<typeof setTimeout> | undefined;
  const ringOnce = () => {
    again = undefined;
    const rings = untrack(ringing);
    const fresh = rings.filter((r) => Date.now() - r.since < RING_FOR_MS);
    if (fresh.length !== rings.length) setRinging(fresh);
    if (fresh.length === 0) return;
    sound
      .play("alarm", { alarm: true })
      .then((r) => {
        playing = r.id;
        again = setTimeout(ringOnce, r.duration * 1000 + 700);
      })
      .catch((e) => {
        failed("Couldn't play the alarm")(e);
        again = setTimeout(ringOnce, 3000);
      });
  };
  effect(() => {
    const on = ringing().length > 0;
    untrack(() => {
      if (on && again === undefined && playing === undefined) ringOnce();
      if (!on) {
        if (again !== undefined) clearTimeout(again);
        again = undefined;
        if (playing) void sound.stop(playing).catch(() => {});
        playing = undefined;
      }
    });
  });

  const ring = (r: Ring) => setRinging([...untrack(ringing).filter((x) => x.id !== r.id), r]);
  const unring = (id: string) => setRinging(untrack(ringing).filter((r) => r.id !== id));

  /** A wakeup came due: ring what it's for. */
  const onWake = async (w: Wakeup) => {
    if (!isNote(w.note)) return;
    const late = Date.now() - w.at > LATE_MS;
    const when = new Date(w.at).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
    try {
      const doc = await db.get(w.note.id);
      if (w.note.kind === "alarm") {
        const a = readAlarm(doc.data);
        // Once rung, a one-off alarm is off; a repeating one is set for its
        // next day by the sync its change brings on.
        await db.update(doc.id, { enabled: a.days.length > 0, snoozedUntil: null });
        if (late) setStatus(`Missed the ${when} alarm${a.label ? ` (${a.label})` : ""}: the device was off.`);
        else ring({ kind: "alarm", id: doc.id, title: a.label || "Alarm", detail: when, since: Date.now() });
      } else {
        const t = readTimer(doc.data);
        await db.update(doc.id, { ...resetTimer(t) });
        if (late) setStatus(`A timer${t.label ? ` (${t.label})` : ""} finished at ${when}, while the device was off.`);
        else ring({ kind: "timer", id: doc.id, title: t.label || "Timer", detail: "Time's up", since: Date.now() });
      }
    } catch {
      // Deleted since: nothing to ring.
    }
    sync();
  };
  const listen = () =>
    wakeups.onWake(
      (w) => void onWake(w),
      // schedd restarted: listen again.
      () => setTimeout(listen, 1000),
    );
  listen();

  const updateAlarm = (id: string, patch: Partial<Alarm>) => db.update(id, { ...patch }).catch(failed("Couldn't save the alarm"));
  const updateTimer = (id: string, t: Timer) => db.update(id, { ...t }).catch(failed("Couldn't save the timer"));

  let makingWatch: Promise<unknown> | undefined;
  const saveStopwatch = (w: Stopwatch) => {
    const doc = untrack(watchDoc);
    if (doc) void db.update(doc.id, { ...w }).catch(failed("Couldn't save the stopwatch"));
    else if (!makingWatch) {
      makingWatch = db
        .put(STOPWATCH, { ...w })
        .catch(failed("Couldn't save the stopwatch"))
        .finally(() => (makingWatch = undefined));
    }
  };

  return {
    alarms,
    timers,
    stopwatch,
    now,
    ringing,
    status,
    setStatus,
    loading: () => alarmDocs.loading() || timerDocs.loading(),
    addAlarm: (a: Alarm) => db.put(ALARM, { ...a }).catch(failed("Couldn't add the alarm")),
    updateAlarm,
    removeAlarm: (id: string) => db.remove(id).catch(failed("Couldn't delete the alarm")),
    addTimer: (duration: number, label: string) =>
      db.put(TIMER, { ...startTimer(newTimer(duration, label), Date.now()) }).catch(failed("Couldn't add the timer")),
    startTimer: (id: string, t: Timer) => updateTimer(id, startTimer(t, Date.now())),
    pauseTimer: (id: string, t: Timer) => updateTimer(id, pauseTimer(t, Date.now())),
    resetTimer: (id: string, t: Timer) => updateTimer(id, resetTimer(t)),
    removeTimer: (id: string) => db.remove(id).catch(failed("Couldn't delete the timer")),
    saveStopwatch,
    /** Stop what's ringing for `id`. */
    stop: (id: string) => unring(id),
    /** Ring alarm `id` again in a few minutes. */
    snooze: (id: string) => {
      unring(id);
      void updateAlarm(id, { enabled: true, snoozedUntil: Date.now() + SNOOZE_MS });
    },
  };
}
