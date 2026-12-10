// A value an app keeps in a Setting document, so it lasts between runs:
//
//   const sort = stored("org.example.notes.sort", (v) => (v === "title" ? "title" : "date"));
//   label({ text: () => `Sorted by ${sort.value()}` });
//   sort.save("title");
//
// Setting keys are shared by every app, so start yours with your app's id. The
// app needs {"type": "Setting", "access": ["read", "write", "create"]} in its
// manifest's permissions (narrow it with a filter on `key` if you like).

import * as db from "./db.ts";
import { logError } from "./env.ts";
import { memo, onCleanup } from "./signals.ts";

export interface Stored<T> {
  /** The value now: what's stored, checked, or the fallback until it loads. */
  value: () => T;
  /** Store a new value. A failure (no permission, say) leaves it for this run. */
  save: (value: T) => void;
}

/** The Setting with key `key`, its value checked by `parse`. Make it inside
 * the window's build function: it follows the document until the window goes. */
export function stored<T>(key: string, parse: (v: unknown) => T): Stored<T> {
  const docs = db.live({ type: "Setting", where: { key }, limit: 1 });
  onCleanup(() => docs.close());
  // The document made by the first save, until the live query shows it, so a
  // second save soon after updates it instead of making another.
  let made: string | undefined;
  // One write at a time, in order.
  let writing: Promise<unknown> = Promise.resolve();
  return {
    value: memo(() => parse(docs()[0]?.data.value)),
    save: (value) => {
      writing = writing.then(async () => {
        try {
          const id = docs()[0]?.id ?? made;
          if (id) await db.update(id, { value });
          else made = (await db.put("Setting", { key, value })).id;
        } catch (e) {
          logError(`couldn't store setting ${key}:`, e instanceof Error ? e.message : e);
        }
      });
    },
  };
}
