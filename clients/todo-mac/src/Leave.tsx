import { useState } from "react";
import { Button, Dialog, Heading, Modal } from "react-aria-components";
import type { Backend } from "./backend.ts";
import { deviceName } from "./device.ts";
import { errorText } from "./hooks.ts";

interface Props {
  backend: Backend;
  onClose(): void;
}

/** Leaving the vault, which empties the app here: asks first, and again if something would be lost. */
export function LeaveDialog({ backend, onClose }: Props) {
  const device = deviceName();
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const leave = async () => {
    setBusy(true);
    try {
      await backend.leave(problem !== null);
      onClose();
    } catch (e) {
      setProblem(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal className="modal" isOpen onOpenChange={(open) => !open && !busy && onClose()}>
      <Dialog className="dialog" role="alertdialog">
        <Heading slot="title">Leave your vault?</Heading>
        <p className="muted">
          This removes your to-dos, notes and library from this {device}. Your other devices keep them. To join again,
          you'll need a new invite code and your recovery code.
        </p>
        {problem !== null && (
          <div className="field-problem leave-problem" role="alert">
            <p>{problem}</p>
            <p>
              If you leave anyway, anything that's only on this {device} is lost, and the backup server may still list
              it.
            </p>
          </div>
        )}
        <div className="dialog-buttons">
          <Button onPress={onClose} isDisabled={busy}>
            Cancel
          </Button>
          <Button className="delete-button" onPress={() => void leave()} isDisabled={busy}>
            {busy ? "Leaving…" : problem === null ? "Leave Vault" : "Leave Anyway"}
          </Button>
        </div>
      </Dialog>
    </Modal>
  );
}
