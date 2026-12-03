// The Reader's remembered places, read once when it starts and written back as
// pages turn. Only the Reader writes `reader.places`, so one copy in memory is
// enough for all its windows; writes go one at a time, in order.

import { db } from "@idealos/sdk";
import { PLACES_KEY, placesFrom, withPlace, type Place } from "./places.ts";

export interface Places {
  /** Resolves once what's stored has been read (or failed to be). */
  readonly loaded: Promise<void>;
  get(doc: string): Place | undefined;
  /** Remember `place` for `doc`. A failure (no permission, say) is logged and
   * leaves it for this run. */
  save(doc: string, place: Place): void;
}

export function places(): Places {
  let all: Record<string, Place> = {};
  let id: string | undefined;
  let writing: Promise<unknown> = Promise.resolve();
  const loaded = db
    .query({ type: "Setting", where: { key: PLACES_KEY }, limit: 1 })
    .then(([doc]) => {
      id = doc?.id;
      all = placesFrom(doc?.data.value);
    })
    .catch((e: unknown) => console.error("Reader couldn't read where documents were left:", e instanceof Error ? e.message : e));
  return {
    loaded,
    get: (doc) => all[doc],
    save: (doc, place) => {
      all = withPlace(all, doc, place);
      writing = writing.then(async () => {
        try {
          const value = all;
          if (id) await db.update(id, { value });
          else id = (await db.put("Setting", { key: PLACES_KEY, value })).id;
        } catch (e) {
          console.error("Reader couldn't remember where it was:", e instanceof Error ? e.message : e);
        }
      });
    },
  };
}
