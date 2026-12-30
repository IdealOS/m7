import { ExternalLink, FolderOpen } from "lucide-react";
import { Button, ProgressBar } from "react-aria-components";
import { deviceName, usePhone } from "./device.ts";
import type { FileState, Files } from "./files.ts";
import type { Doc } from "./sdk-types.ts";

/** Opens a document's file: in its Mac app, or on a phone in a preview over this one. A Mac can also show it in the Finder. */
export function FileActions({ doc, files }: { doc: Doc; files: Files }) {
  const { busy } = files.of(doc.id);
  const hasFinder = !usePhone() && deviceName() === "Mac";
  return (
    <div className="file-actions">
      <Button isDisabled={busy} onPress={() => files.open(doc.id)}>
        <ExternalLink size={14} aria-hidden /> Open
      </Button>
      {hasFinder && (
        <Button isDisabled={busy} onPress={() => files.open(doc.id, true)}>
          <FolderOpen size={14} aria-hidden /> Show in Finder
        </Button>
      )}
    </div>
  );
}

/** How far a file has got, or why it didn't come. */
export function FileMessage({ state }: { state: FileState }) {
  const { busy, done, total, error } = state;
  if (error) {
    return (
      <p className="file-error" role="alert">
        {error}
      </p>
    );
  }
  if (!busy) return null;
  const known = done !== undefined && total !== undefined && total > 0;
  return (
    <ProgressBar
      className="file-progress"
      aria-label="Getting the file"
      isIndeterminate={!known}
      value={done ?? 0}
      maxValue={total ?? 100}
    >
      {({ percentage }) => (
        <>
          <span>Getting the file…</span>
          <span className="track">
            <span className="fill" data-unknown={!known || undefined} style={{ width: `${percentage ?? 30}%` }} />
          </span>
        </>
      )}
    </ProgressBar>
  );
}
