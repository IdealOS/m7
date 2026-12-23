import { useState } from "react";
import { Button, Dialog, Form, Heading, Input, Label, Modal, TextArea, TextField } from "react-aria-components";
import type { Backend } from "./backend.ts";
import { deviceName } from "./device.ts";
import { errorText } from "./hooks.ts";

interface Props {
  backend: Backend;
  isOpen: boolean;
  onClose(): void;
}

/** Joining the vault the IdealOS device backs up to: its server, an invite to the
 * vault from the server's owner, and the recovery code the device showed. */
export function JoinDialog({ backend, isOpen, onClose }: Props) {
  const device = deviceName();
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async (e: React.FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    const f = new FormData(e.currentTarget);
    const text = (k: string) => String(f.get(k) ?? "").trim();
    setBusy(true);
    setProblem(null);
    try {
      await backend.join({
        server: text("server"),
        invite: text("invite"),
        recoveryCode: text("code"),
        name: text("name") || device,
      });
      onClose();
    } catch (err) {
      setProblem(errorText(err));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal className="modal" isOpen={isOpen} onOpenChange={(open) => !open && onClose()} isDismissable>
      <Dialog className="dialog">
        <Heading slot="title">Join your vault</Heading>
        <p className="muted">
          This {device} syncs {device === "Mac" ? "to-dos and notes" : "to-dos"} with your IdealOS device through its
          backup server. Everything is encrypted here before it's sent.
        </p>
        <Form onSubmit={submit} className="join-form">
          <TextField className="field" name="server" isRequired defaultValue="https://">
            <Label>Backup server</Label>
            <Input placeholder="https://backup.example.com" inputMode="url" autoCapitalize="none" autoCorrect="off" />
          </TextField>
          <TextField className="field" name="invite" isRequired>
            <Label>Invite code</Label>
            <Input autoCapitalize="none" autoCorrect="off" />
          </TextField>
          <TextField className="field" name="code" isRequired>
            <Label>Recovery code (the twelve words your device showed)</Label>
            <TextArea rows={3} spellCheck={false} autoCapitalize="none" autoCorrect="off" />
          </TextField>
          <TextField className="field" name="name" defaultValue={device}>
            <Label>This {device}'s name</Label>
            <Input />
          </TextField>
          {problem && (
            <p className="field-problem" role="alert">
              {problem}
            </p>
          )}
          <div className="dialog-buttons">
            <Button onPress={onClose}>Cancel</Button>
            <Button type="submit" className="primary-button" isDisabled={busy}>
              {busy ? "Joining…" : "Join"}
            </Button>
          </div>
        </Form>
      </Dialog>
    </Modal>
  );
}
