// The game being played, its clock and the statistics, kept in the database:
// the game in one MinesGame document, rewritten after each change, and each mode
// and size's statistics in a MinesStats document. The window reads the signals
// and sends actions to `dispatch`; the writes happen here, in order.

import { db, effect, signal, untrack } from "@idealos/sdk";

import { status } from "./board.ts";
import { classic, MODES } from "./modes.ts";
import { MINES_GAME, restore, saved, timeOf } from "./save.ts";
import { type Action, reduce, type Session, start } from "./session.ts";
import { empty, keyText, MINES_STATS, type Outcome, outcomes, record, type Stats, statsOf } from "./stats.ts";

export const newSeed = () => 1 + Math.floor(Math.random() * 999_999);

export interface Store {
  session: () => Session;
  dispatch(a: Action): void;
  /** How long the game has taken, in ms: it runs from the first cell opened to the end. */
  time: () => number;
  /** Stop the clock (the window is hidden), or let it go on. */
  pause(paused: boolean): void;
  /** Write the game with its time now, and wait for that and every write before it. */
  flush(): Promise<void>;
  /** Every mode and size played, in no order. */
  stats: () => readonly Stats[];
  /** The last write that failed, for the user. */
  problem: () => string;
}

/** Load the saved game and statistics, and keep them saved from here on. */
export async function openStore(): Promise<Store> {
  const [games, statDocs] = await Promise.all([
    db.query({ type: MINES_GAME, limit: 1 }),
    db.query({ type: MINES_STATS, limit: 1000 }),
  ]);
  let gameId = games[0]?.id;
  const loaded = games[0] ? restore(games[0].data, MODES) : null;
  const [session, setSession] = signal<Session>(loaded ?? start(classic, classic.sizes[0], newSeed(), true));

  const statIds = new Map<string, string>();
  const first: Stats[] = [];
  for (const d of statDocs) {
    const s = statsOf(d.data);
    if (!s || statIds.has(keyText(s))) continue;
    statIds.set(keyText(s), d.id);
    first.push(s);
  }
  const [stats, setStats] = signal<readonly Stats[]>(first);
  const [problem, setProblem] = signal("");

  // The clock adds what has passed since it was last read, while it runs.
  const [time, setTime] = signal(loaded && games[0] ? timeOf(games[0].data) : 0);
  let paused = false;
  let readAt = Date.now();
  const readClock = () => {
    const now = Date.now();
    // (The device's clock may be set back.)
    if (!paused && status(untrack(session).board) === "playing") setTime((t) => t + Math.max(0, now - readAt));
    readAt = now;
  };
  let ticking = false;
  const tick = () => {
    if (ticking) return;
    ticking = true;
    setTimeout(() => {
      ticking = false;
      readClock();
      if (!paused && status(untrack(session).board) === "playing") tick();
    }, 1000);
  };
  // Only a game being played needs it read each second.
  effect(() => {
    if (status(session().board) === "playing") tick();
  });

  // One write at a time, so a document is created once before it's updated.
  let writing: Promise<void> = Promise.resolve();
  const write = (job: () => Promise<unknown>) => {
    writing = writing
      .then(job)
      .then(() => setProblem(""))
      .catch((e: unknown) => setProblem(e instanceof Error ? e.message : String(e)));
  };

  const recordOutcome = (o: Outcome) => {
    const key = keyText(o);
    const next = record(stats().find((s) => keyText(s) === key) ?? empty(o), o);
    setStats([...stats().filter((s) => keyText(s) !== key), next]);
    write(async () => {
      const id = statIds.get(key);
      if (id) await db.update(id, { ...next });
      else statIds.set(key, (await db.put(MINES_STATS, { ...next })).id);
    });
  };

  // Save the game whenever what's saved of it changes (not as the cursor moves
  // or the clock runs), with the time then.
  let last = loaded ? JSON.stringify(saved(loaded)) : "";
  const writeGame = () => {
    const data = { ...saved(untrack(session)), time: Math.round(untrack(time)) };
    write(async () => {
      if (gameId) await db.update(gameId, data);
      else gameId = (await db.put(MINES_GAME, data)).id;
    });
  };
  effect(() => {
    const text = JSON.stringify(saved(session()));
    if (text === last) return;
    last = text;
    writeGame();
  });

  return {
    session,
    dispatch(a) {
      readClock();
      const before = session();
      const after = reduce(before, a);
      if (after.game !== before.game) setTime(0);
      setSession(after);
      outcomes(before, after, time()).forEach(recordOutcome);
    },
    time,
    pause(p) {
      readClock();
      paused = p;
      if (p) writeGame();
      else if (status(session().board) === "playing") tick();
    },
    async flush() {
      readClock();
      writeGame();
      await writing;
    },
    stats,
    problem,
  };
}
