// Asks before songs are deleted for good, saying how much space that frees.
// "Delete from library" can be undone, so their files stay on the disk; this
// can't, and they go.

import { button, db, dialog, each, hstack, label, signal, untrack, vstack, type UiNode } from "@idealos/sdk";
import type { Collection, Erasing } from "./collection.ts";
import { eraseText } from "./library.ts";

/** The dialog for what `c.askErase` asked about. `unqueue` takes the songs off Up
 * Next, since audiod couldn't play them. */
export function eraseDialog(c: Collection, unqueue: (ids: readonly string[]) => void): UiNode {
  const [working, setWorking] = signal(false);
  const close = () => {
    if (!untrack(working)) c.stopErasing();
  };
  return dialog(
    { hidden: () => c.erasing() === null, onCancel: close, padding: 20, w: 440 },
    // Built afresh each time it opens.
    each(
      () => {
        const e = c.erasing();
        return e ? [e] : [];
      },
      (e) => e.trackIds.join(),
      (e) => form(untrack(e)),
    ),
  );

  function form({ name, trackIds }: Erasing): UiNode {
    const [bytes, setBytes] = signal<number | null>(null);
    const [problem, setProblem] = signal("");
    const fail = (e: Error) => setProblem(e.message);
    db.eraseSize(trackIds).then((size) => setBytes(size.blob_bytes), fail);

    const erase = () => {
      setProblem("");
      setWorking(true);
      unqueue(trackIds);
      db.erase(trackIds).then(
        () => {
          setWorking(false);
          c.stopErasing();
        },
        (e: Error) => {
          setWorking(false);
          fail(e);
        },
      );
    };
    return vstack(
      { gap: 14 },
      label({ text: `Delete ${name} permanently?`, size: 18, weight: "bold" }),
      label({ text: () => eraseText(trackIds.length, bytes()) }),
      label({ text: problem, color: "$danger", hidden: () => problem() === "" }),
      hstack(
        { gap: 8, justify: "end" },
        label({ text: "Deleting…", color: "$muted", hidden: () => !working() }),
        button({ label: "Cancel", hidden: working, onClick: close }),
        button({ label: "Delete Permanently", class: "danger", hidden: working, onClick: erase }),
      ),
    );
  }
}
