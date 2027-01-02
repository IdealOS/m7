// Asks before documents are deleted for good, with their files, saying how much
// space that frees. A plain `db.remove` can be undone, so its files stay on the
// disk; this can't, and they go.

import { byteText } from "./bytes.ts";
import { erase, eraseSize } from "./db.ts";
import { signal, untrack } from "./signals.ts";
import { button, dialog, each, hstack, label, vstack, type UiNode } from "./ui.ts";

/** Documents to delete for good, if the user says so. */
export interface Erasing {
  /** What the dialog calls them, such as “Beach day”. */
  name: string;
  /** What goes, to begin a sentence: "The video and its file are". */
  what: string;
  ids: readonly string[];
}

/** What the dialog says: what goes, and what it frees once that's known. */
export function eraseText(what: string, bytes: number | null): string {
  const frees =
    bytes === null ? "" : bytes === 0 ? " It frees no space: something else uses the files too." : ` It frees ${byteText(bytes)}.`;
  return `${what} deleted from this device and its restore points. This can’t be undone.${frees}`;
}

export interface EraseDialogProps {
  /** What's being asked about; null while nothing is, which hides it. */
  erasing: () => Erasing | null;
  /** It was cancelled, or they're deleted. */
  close: () => void;
  /** They're about to go: let go of them, if they're in use. */
  onErase?: (ids: readonly string[]) => void;
}

/** A dialog that deletes documents for good, once the user agrees. */
export function eraseDialog(p: EraseDialogProps): UiNode {
  const [working, setWorking] = signal(false);
  const cancel = () => {
    if (!untrack(working)) p.close();
  };
  return dialog(
    { hidden: () => p.erasing() === null, onCancel: cancel, padding: 20, w: 440 },
    // Built afresh each time it opens.
    each(
      () => {
        const e = p.erasing();
        return e ? [e] : [];
      },
      (e) => e.ids.join(),
      (e) => form(untrack(e)),
    ),
  );

  function form({ name, what, ids }: Erasing): UiNode {
    const [bytes, setBytes] = signal<number | null>(null);
    const [problem, setProblem] = signal("");
    // Why they can't be deleted for good at all: those that sync can't.
    const [refused, setRefused] = signal("");
    eraseSize(ids).then(
      (size) => setBytes(size.blob_bytes),
      (e: Error) => setRefused(e.message),
    );

    const go = () => {
      setProblem("");
      setWorking(true);
      p.onErase?.(ids);
      erase(ids).then(
        () => {
          setWorking(false);
          p.close();
        },
        (e: Error) => {
          setWorking(false);
          setProblem(e.message);
        },
      );
    };
    return vstack(
      { gap: 14 },
      label({ text: () => (refused() === "" ? `Delete ${name} permanently?` : `${name} can’t be deleted permanently`), size: 18, weight: "bold" }),
      label({ text: () => (refused() === "" ? eraseText(what, bytes()) : `${refused()}.`) }),
      label({ text: problem, color: "$danger", hidden: () => problem() === "" }),
      hstack(
        { gap: 8, justify: "end" },
        label({ text: "Deleting…", color: "$muted", hidden: () => !working() }),
        button({ label: () => (refused() === "" ? "Cancel" : "Close"), hidden: working, onClick: cancel }),
        button({ label: "Delete Permanently", class: "danger", hidden: () => working() || refused() !== "", onClick: go }),
      ),
    );
  }
}
