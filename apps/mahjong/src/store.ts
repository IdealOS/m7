// The game being played and the statistics, kept in the database: the game in
// one MahjongGame document, rewritten after each change, and each layout's
// statistics in a MahjongStats document. The window reads the signals and sends
// actions to `dispatch`; the writes happen here, in order.

import { db, effect, signal } from "@idealos/sdk";

import { LAYOUTS } from "./layouts.ts";
import { MAHJONG_GAME, restore, saved } from "./save.ts";
import { type Action, reduce, type Session, start } from "./session.ts";
import { empty, MAHJONG_STATS, type Outcome, outcomes, record, type Stats, statsOf } from "./stats.ts";

export const newSeed = () => 1 + Math.floor(Math.random() * 999_999);

export interface Store {
  session: () => Session;
  dispatch(a: Action): void;
  /** Every layout played, in no order. */
  stats: () => readonly Stats[];
  /** The last write that failed, for the user. */
  problem: () => string;
}

/** Load the saved game and statistics, and keep them saved from here on. */
export async function openStore(): Promise<Store> {
  const [games, statDocs] = await Promise.all([
    db.query({ type: MAHJONG_GAME, limit: 1 }),
    db.query({ type: MAHJONG_STATS, limit: 1000 }),
  ]);
  let gameId = games[0]?.id;
  const loaded = games[0] ? restore(games[0].data, LAYOUTS) : null;
  const [session, setSession] = signal<Session>(loaded ?? start(LAYOUTS[0], newSeed()));

  const statIds = new Map<string, string>();
  const first: Stats[] = [];
  for (const d of statDocs) {
    const s = statsOf(d.data);
    if (!s || statIds.has(s.layout)) continue;
    statIds.set(s.layout, d.id);
    first.push(s);
  }
  const [stats, setStats] = signal<readonly Stats[]>(first);
  const [problem, setProblem] = signal("");

  // One write at a time, so a document is created once before it's updated.
  let writing: Promise<void> = Promise.resolve();
  const write = (job: () => Promise<unknown>) => {
    writing = writing
      .then(job)
      .then(() => setProblem(""))
      .catch((e: unknown) => setProblem(e instanceof Error ? e.message : String(e)));
  };

  const recordOutcome = (o: Outcome) => {
    const next = record(stats().find((s) => s.layout === o.layout) ?? empty(o.layout), o);
    setStats([...stats().filter((s) => s.layout !== o.layout), next]);
    write(async () => {
      const id = statIds.get(o.layout);
      if (id) await db.update(id, { ...next });
      else statIds.set(o.layout, (await db.put(MAHJONG_STATS, { ...next })).id);
    });
  };

  // Save the game whenever what's saved of it changes (not on a pick-up).
  let last = loaded ? JSON.stringify(saved(loaded)) : "";
  effect(() => {
    const data = saved(session());
    const text = JSON.stringify(data);
    if (text === last) return;
    last = text;
    write(async () => {
      if (gameId) await db.update(gameId, { ...data });
      else gameId = (await db.put(MAHJONG_GAME, { ...data })).id;
    });
  });

  return {
    session,
    dispatch(a) {
      const before = session();
      const after = reduce(before, a);
      setSession(after);
      outcomes(before, after).forEach(recordOutcome);
    },
    stats,
    problem,
  };
}
