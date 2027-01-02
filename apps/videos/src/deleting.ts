// Deleting this device's videos: from the library, which Undo takes back (their
// files stay on the disk), or for good, which frees their space once the user
// agrees. Where videos sync, either reaches the other devices, and says so. Made inside
// the window's build.

import { batch, button, db, eraseDialog, hstack, label, signal, syncs, type Erasing, type UiNode } from "moxonkit";
import { nameOf, type Clip } from "./videos.ts";

export interface Deleting {
  /** What last went wrong, or "". */
  problem: () => string;
  canUndo: () => boolean;
  /** Videos sync, so deleting one reaches the user's other devices. */
  synced: () => boolean;
  remove(clips: readonly Clip[]): void;
  undo(): void;
  /** Ask whether to delete them for good. */
  ask(clips: readonly Clip[]): void;
  /** Says what was deleted, with Undo, and what went wrong. */
  notice: () => UiNode;
  dialog: () => UiNode;
}

/** `gone` hears which are going, before they do; `back`, which came back. */
export function deleting(on: { gone: (ids: readonly string[]) => void; back: (ids: readonly string[]) => void }): Deleting {
  const [deleted, setDeleted] = signal<{ name: string; ids: string[]; changeSets: number[] } | null>(null);
  const [erasing, setErasing] = signal<Erasing | null>(null);
  const [problem, setProblem] = signal("");
  const synced = syncs("Video");
  const fail = (e: unknown) => setProblem(e instanceof Error ? e.message : String(e));

  const undo = () => {
    const d = deleted();
    if (!d) return;
    batch(() => {
      setDeleted(null);
      setProblem("");
    });
    Promise.all(d.changeSets.map((n) => db.undo(n))).then(
      () => on.back(d.ids),
      (e: unknown) => {
        // Still deleted: it can be tried again, unless something else was since.
        if (deleted() === null) setDeleted(d);
        fail(e);
      },
    );
  };
  const said = () => {
    const d = deleted();
    if (!d) return "";
    if (!synced()) return `Deleted ${d.name}.`;
    return `Deleted ${d.name} on all your devices. ${d.ids.length === 1 ? "Its file is" : "Their files are"} kept, so you can undo this.`;
  };
  return {
    problem,
    canUndo: () => deleted() !== null,
    synced,
    remove: (clips) => {
      if (clips.length === 0) return;
      setProblem("");
      on.gone(clips.map((c) => c.id));
      void Promise.allSettled(clips.map((c) => db.remove(c.id))).then((results) => {
        const went = clips.filter((_, i) => results[i].status === "fulfilled");
        const changeSets = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
        // What did go can still come back when some of it couldn't.
        if (went.length > 0) setDeleted({ name: nameOf(went), ids: went.map((c) => c.id), changeSets });
        const failed = results.find((r) => r.status === "rejected");
        if (failed) fail(failed.reason);
      });
    },
    undo,
    ask: (clips) => {
      const what = clips.length === 1 ? "The video and its file are" : "The videos and their files are";
      if (clips.length > 0) setErasing({ name: nameOf(clips), what, ids: clips.map((c) => c.id) });
    },
    notice: () =>
      hstack(
        { gap: 10, align: "center", padding: [8, 16], hidden: () => deleted() === null && problem() === "" },
        label({ text: said, truncate: true, hidden: () => deleted() === null }),
        button({ label: "Undo", onClick: undo, hidden: () => deleted() === null }),
        label({ text: () => `That didn’t work: ${problem()}`, color: "$danger", hidden: () => problem() === "" }),
      ),
    dialog: () => eraseDialog({ erasing, close: () => setErasing(null), onErase: on.gone }),
  };
}
