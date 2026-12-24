import { RefreshCw } from "lucide-react";
import { Button } from "react-aria-components";
import type { SyncStatus } from "./backend.ts";
import { syncLine } from "./hooks.ts";

interface Props {
  sync: SyncStatus | null;
  now: number;
  onJoin(): void;
  onSync(): void;
}

/** What sync last did, along the bottom, and how to start it. */
export function SyncBar({ sync, now, onJoin, onSync }: Props) {
  return (
    <footer className="sync-bar">
      <span className={sync?.error ? "sync-text error" : "sync-text"}>{sync ? syncLine(sync, now) : ""}</span>
      {sync && !sync.joined && <Button onPress={onJoin}>Join your vault…</Button>}
      {sync?.joined && (
        <Button className="icon-button" aria-label="Sync now" onPress={onSync}>
          <RefreshCw size={14} aria-hidden />
        </Button>
      )}
    </footer>
  );
}
