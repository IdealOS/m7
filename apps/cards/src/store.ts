// The game being played and the statistics, kept in the database: the game in
// one CardGame document, rewritten after each change, and each game and
// variant's statistics in a CardStats document. The window reads the signals
// and sends actions to `dispatch`; the writes happen here, in order.

import { db, effect, signal } from "@idealos/sdk";

import { GAMES } from "./games.ts";
import { CARD_GAME, restore, saved } from "./save.ts";
import { type Action, reduce, type Session, start } from "./session.ts";
import { CARD_STATS, empty, type Outcome, outcomes, record, type Stats, statsOf } from "./stats.ts";

export const newSeed = () => 1 + Math.floor(Math.random() * 999_999);

const keyOf = (s: { game: string; variant: string }) => `${s.game}/${s.variant}`;

export interface Store {
  session: () => Session;
  dispatch(a: Action): void;
  /** Every game and variant played, in no order. */
  stats: () => readonly Stats[];
  /** The last write that failed, for the user. */
  problem: () => string;
}

/** Load the saved game and statistics, and keep them saved from here on. */
export async function openStore(): Promise<Store> {
  const [games, statDocs] = await Promise.all([
    db.query({ type: CARD_GAME, limit: 1 }),
    db.query({ type: CARD_STATS, limit: 1000 }),
  ]);
  let gameId = games[0]?.id;
  const loaded = games[0] ? restore(games[0].data, GAMES) : null;
  const [session, setSession] = signal<Session>(loaded ?? start(GAMES[0], newSeed()));

  const statIds = new Map<string, string>();
  const first: Stats[] = [];
  for (const d of statDocs) {
    const s = statsOf(d.data);
    if (!s || statIds.has(keyOf(s))) continue;
    statIds.set(keyOf(s), d.id);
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
    const key = keyOf(o);
    const next = record(stats().find((s) => keyOf(s) === key) ?? empty(o.game, o.variant), o);
    setStats([...stats().filter((s) => keyOf(s) !== key), next]);
    write(async () => {
      const id = statIds.get(key);
      if (id) await db.update(id, { ...next });
      else statIds.set(key, (await db.put(CARD_STATS, { ...next })).id);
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
      else gameId = (await db.put(CARD_GAME, { ...data })).id;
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
