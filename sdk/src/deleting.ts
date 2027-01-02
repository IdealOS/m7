// Deleting documents that hold files, such as videos and PDFs: from the library,
// which Undo takes back (their files stay on the disk), or for good, which frees
// their space once the user agrees. Where they sync, either reaches the other
// devices, and says so. Made inside the window's build.

import { countText } from "./count.ts";
import { remove as removeDoc, undo as undoChange } from "./db.ts";
import { eraseDialog, syncs, type Erasing } from "./erase.ts";
import { batch, signal } from "./signals.ts";
import { button, hstack, label, type UiNode } from "./ui.ts";

/** A document to delete. */
export interface Deletable {
  id: string;
  title: string;
}

export interface DeletingProps {
  /** The documents' type, such as `Video`. */
  type: string;
  /** What one is called, and several: "video", "videos". */
  one: string;
  many: string;
  /** Hears which are going, before they do. */
  gone?: (ids: readonly string[]) => void;
  /** Hears which are going for good, before they do, after `gone`. */
  erase?: (ids: readonly string[]) => void;
  /** Hears which came back. */
  back?: (ids: readonly string[]) => void;
}

export interface Deleting {
  /** What last went wrong, or "". */
  problem: () => string;
  canUndo: () => boolean;
  /** They sync, so deleting one reaches the user's other devices. */
  synced: () => boolean;
  remove(docs: readonly Deletable[]): void;
  undo(): void;
  /** Ask whether to delete them for good (see `eraseChoice` for the menu's words). */
  ask(docs: readonly Deletable[]): void;
  /** Says what was deleted, with Undo, and what went wrong. */
  notice: () => UiNode;
  /** The question `ask` asks: put it last in the window. */
  dialog: () => UiNode;
}

/** What deleting `docs` calls them: the one's title, or how many. */
export function namesOf(docs: readonly Deletable[], one: string, many: string): string {
  return docs.length === 1 ? `“${docs[0].title}”` : countText(docs.length, one, many);
}

export function deleting(p: DeletingProps): Deleting {
  const [deleted, setDeleted] = signal<{ name: string; ids: string[]; changeSets: number[] } | null>(null);
  const [erasing, setErasing] = signal<Erasing | null>(null);
  const [problem, setProblem] = signal("");
  const synced = syncs(p.type);
  const fail = (e: unknown) => setProblem(e instanceof Error ? e.message : String(e));
  const nameOf = (docs: readonly Deletable[]) => namesOf(docs, p.one, p.many);

  const going = (ids: readonly string[]) => {
    p.gone?.(ids);
    p.erase?.(ids);
  };

  const undo = () => {
    const d = deleted();
    if (!d) return;
    batch(() => {
      setDeleted(null);
      setProblem("");
    });
    Promise.all(d.changeSets.map((n) => undoChange(n))).then(
      () => p.back?.(d.ids),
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
    remove: (docs) => {
      if (docs.length === 0) return;
      setProblem("");
      p.gone?.(docs.map((c) => c.id));
      void Promise.allSettled(docs.map((c) => removeDoc(c.id))).then((results) => {
        const went = docs.filter((_, i) => results[i].status === "fulfilled");
        const changeSets = results.flatMap((r) => (r.status === "fulfilled" ? [r.value] : []));
        // What did go can still come back when some of it couldn't.
        if (went.length > 0) setDeleted({ name: nameOf(went), ids: went.map((c) => c.id), changeSets });
        const failed = results.find((r) => r.status === "rejected");
        if (failed) fail(failed.reason);
      });
    },
    undo,
    ask: (docs) => {
      const what = docs.length === 1 ? `The ${p.one} and its file are` : `The ${p.many} and their files are`;
      if (docs.length > 0) setErasing({ name: nameOf(docs), what, ids: docs.map((c) => c.id) });
    },
    notice: () =>
      hstack(
        { gap: 10, align: "center", padding: [8, 16], hidden: () => deleted() === null && problem() === "" },
        label({ text: said, truncate: true, hidden: () => deleted() === null }),
        button({ label: "Undo", onClick: undo, hidden: () => deleted() === null }),
        label({ text: () => `That didn’t work: ${problem()}`, color: "$danger", hidden: () => problem() === "" }),
      ),
    dialog: () => eraseDialog({ erasing, close: () => setErasing(null), onErase: going }),
  };
}
