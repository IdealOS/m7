// The live queries of Settings' sections.

import { db, onCleanup } from "moxonkit";

/** `db.live`, until the window closes. One left open keeps Settings running with no
 * window, where a section opened from Mail, say, would show nothing. */
export function live(q: Parameters<typeof db.live>[0]): ReturnType<typeof db.live> {
  const docs = db.live(q);
  onCleanup(() => docs.close());
  return docs;
}
