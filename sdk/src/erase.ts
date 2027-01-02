// Asks before documents are deleted for good, with their files, saying how much
// space that frees. A plain `db.remove` can be undone, so its files stay on the
// disk; this can't, and they go. Documents that sync go from the user's other
// devices too, and then the dialog is about that.

import { byteText } from "./bytes.ts";
import { erase, eraseSize, syncTypes } from "./db.ts";
import { batch, signal, untrack } from "./signals.ts";
import { button, dialog, each, hstack, label, vstack, type UiNode } from "./ui.ts";

/** Documents to delete for good, if the user says so. */
export interface Erasing {
  /** What the dialog calls them, such as “Beach day”. */
  name: string;
  /** What goes, to begin a sentence: "The video and its file are". */
  what: string;
  ids: readonly string[];
}

/** What a menu calls deleting documents for good; `synced` if they go from the other
 * devices too. */
export function eraseChoice(synced: boolean): string {
  return synced ? "Delete permanently from all devices…" : "Delete permanently…";
}

/** Whether documents of `docType` sync, so that deleting one reaches the user's other
 * devices: false until it's known. */
export function syncs(docType: string): () => boolean {
  const [yes, setYes] = signal(false);
  syncTypes().then(
    (types) => setYes(types.includes(docType)),
    () => {}, // The dialog finds out for itself, and says.
  );
  return yes;
}

/** What the dialog says: what goes, and what it frees once that's known; `synced` if
 * they go from the other devices too. */
export function eraseText(what: string, bytes: number | null, synced = false): string {
  if (synced) {
    // None, if something else uses the files, or they never came to this device.
    const frees = bytes === null ? "" : ` It frees ${bytes === 0 ? "no space" : byteText(bytes)} on this device.`;
    return (
      `${what} deleted from this device now, and from each of your other devices the next time it syncs. ` +
      `You can’t undo this on any of them. After 30 days the sync server removes its encrypted copy of any files nothing else uses. Backups you already have on a drive keep theirs.${frees}`
    );
  }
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
    // Null until it's known, and nothing can be deleted before the dialog has said it.
    const [synced, setSynced] = signal<boolean | null>(null);
    const [problem, setProblem] = signal("");
    eraseSize(ids, { everywhere: true }).then(
      (size) => {
        batch(() => {
          setBytes(size.blob_bytes);
          setSynced(size.synced > 0);
        });
      },
      (e: Error) => setProblem(e.message),
    );

    const go = () => {
      setProblem("");
      setWorking(true);
      p.onErase?.(ids);
      // As the dialog said: refused if they began to sync since.
      erase(ids, { everywhere: synced() === true }).then(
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
      label({ text: () => (synced() ? `Permanently delete ${name} from all your devices?` : `Delete ${name} permanently?`), size: 18, weight: "bold" }),
      label({
        text: () => (synced() === null ? "Checking what this would delete…" : eraseText(what, bytes(), synced() === true)),
        hidden: () => synced() === null && problem() !== "",
      }),
      label({ text: problem, color: "$danger", hidden: () => problem() === "" }),
      hstack(
        { gap: 8, justify: "end" },
        label({ text: "Deleting…", color: "$muted", hidden: () => !working() }),
        button({ label: "Cancel", hidden: working, onClick: cancel }),
        button({
          label: "Delete Permanently",
          class: "danger",
          hidden: () => working() || synced() === null,
          onClick: go,
        }),
      ),
    );
  }
}
