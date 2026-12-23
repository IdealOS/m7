import { CircleAlert, CircleCheck, Clock, Plus, Upload, X } from "lucide-react";
import type { ReactNode } from "react";
import { Button } from "react-aria-components";
import type { SendingFile } from "./backend.ts";
import { fileSize } from "./sending.ts";
import type { Sending } from "./sending.ts";

interface Props {
  sending: Sending;
  /** Joined to a vault: files can go. */
  joined: boolean;
  /** The bar along the bottom. */
  children: ReactNode;
}

/** The files on their way to the device, what became of them, and how to add more. */
export function SendFiles({ sending: s, joined, children }: Props) {
  const row = (f: SendingFile, icon: ReactNode, state: string, put: string) => (
    <li key={f.id} className="send-row">
      {icon}
      <div className="send-name">
        <span>{f.name}</span>
        <span className={f.error ? "send-state error" : "send-state"}>{state}</span>
      </div>
      <Button className="icon-button" aria-label={`${put} ${f.name}`} onPress={() => s.remove(f.id)}>
        <X size={16} aria-hidden />
      </Button>
    </li>
  );
  const waiting = (f: SendingFile) => {
    const size = fileSize(f.size);
    if (f.error) return row(f, <CircleAlert size={18} aria-hidden />, `Not imported: ${f.error}`, "Dismiss");
    if (!joined)
      return row(f, <Clock size={18} aria-hidden />, `${size}. It goes once you join your vault.`, "Stop sending");
    if (!f.uploaded) return row(f, <Upload size={18} aria-hidden />, `${size}. Uploading…`, "Stop sending");
    return row(f, <Clock size={18} aria-hidden />, `${size}. Uploaded, waiting for your device.`, "Stop sending");
  };
  return (
    <main className="main">
      <header className="send-header">
        <h1>Send Files</h1>
        <Button onPress={s.pick}>
          <Plus size={16} aria-hidden /> Add Files…
        </Button>
      </header>
      <div className="send-body">
        <p className="send-about">
          Drop photos, PDFs, music, videos or text files anywhere on this window, or on the app’s icon in the Dock. Your
          Ideal OS device imports them once “Import files sent from my other computers” is on in its settings, under
          Backup.
        </p>
        {s.problem && (
          <p className="send-refused" role="alert">
            Couldn’t send: {s.problem} It tries again every minute.
          </p>
        )}
        {s.refused.length > 0 && (
          <div className="send-refused" role="alert">
            <ul>
              {s.refused.map((why, i) => (
                <li key={i}>{why}</li>
              ))}
            </ul>
            <Button onPress={s.clearRefused}>Dismiss</Button>
          </div>
        )}
        <ul className="send-list" aria-label="Files">
          {s.files.map(waiting)}
          {s.arrived.map((f) =>
            row(f, <CircleCheck size={18} aria-hidden />, `${fileSize(f.size)}. On your device.`, "Dismiss"),
          )}
        </ul>
      </div>
      {children}
    </main>
  );
}
