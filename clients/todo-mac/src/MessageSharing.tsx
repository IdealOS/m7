import { X } from "lucide-react";
import { useState } from "react";
import type { ReactNode } from "react";
import { Button, Input, SearchField, Switch } from "react-aria-components";
import type { Conversation, MessageSharing as Status } from "./backend.ts";
import { accessLine, conversationNote, conversationTitle, matching } from "./messageSharing.ts";
import type { MessageSharingState } from "./messageSharing.ts";

interface Props {
  sharing: MessageSharingState;
  status: Status;
  now: number;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** Choosing the conversations in the Mac's Messages to read on a device. */
export function MessageSharing({ sharing, status: { on, access, conversations }, now, children }: Props) {
  const [query, setQuery] = useState("");
  const line = accessLine(access);
  const found = matching(conversations, query);
  const count = conversations.filter((c) => c.shared).length;
  return (
    <main className="main">
      <header className="main-header">
        <h1>Messages</h1>
      </header>
      <div className="devices">
        <p className="muted">
          Read conversations from this Mac's Messages on a device running Ideal OS. Only the ones you choose are shared,
          and only over your home network: never through your vault or a backup. One-time login codes are left out.
        </p>
        <p className="muted">You can choose them now. Reading them on the device comes in a later version.</p>
        <Switch className="switch" isSelected={on} onChange={(on) => void sharing.set({ on })}>
          <span className="track" aria-hidden />
          Share messages from this Mac
        </Switch>
        {sharing.error && (
          <p className="error" role="alert">
            {sharing.error}
          </p>
        )}
        {on && line && (
          <div className="control-state" role="status">
            <strong>{line.title}</strong>
            <p>{line.text}</p>
            {access === "denied" && (
              <>
                <p className="muted">
                  Full Disk Access is the only permission macOS has for this, and it covers far more than messages. This
                  app uses it for nothing else.
                </p>
                <Button className="primary-button" onPress={() => void sharing.ask()}>
                  Open System Settings…
                </Button>
              </>
            )}
          </div>
        )}
        {on && access === "allowed" && (
          <section className="conversations" aria-label="Conversations">
            <h2>Conversations to share</h2>
            <p className="muted" role="status">
              {count === 0 ? "None yet" : `${count} shared`}
            </p>
            <SearchField className="notes-search" aria-label="Search conversations" value={query} onChange={setQuery}>
              <Input placeholder="Search" />
              <Button className="icon-button" aria-label="Clear search">
                <X size={14} aria-hidden />
              </Button>
            </SearchField>
            <ul>
              {found.map((c) => (
                <li key={c.id}>
                  <Row
                    conversation={c}
                    now={now}
                    onShare={(yes) => void sharing.set(yes ? { share: [c.id] } : { unshare: [c.id] })}
                  />
                </li>
              ))}
            </ul>
            {found.length === 0 && <p className="muted">{query ? "None match." : "There are no conversations yet."}</p>}
          </section>
        )}
      </div>
      {children}
    </main>
  );
}

interface RowProps {
  conversation: Conversation;
  now: number;
  onShare(yes: boolean): void;
}

function Row({ conversation: c, now, onShare }: RowProps) {
  return (
    <Switch className="switch conversation" isSelected={c.shared} onChange={onShare}>
      <span className="who">
        <span className="title">{conversationTitle(c)}</span>
        <span className="muted">
          {conversationNote(c)} · {when(c.last, now)}
        </span>
      </span>
      <span className="track" aria-hidden />
    </Switch>
  );
}

/** The time today, else the day. */
function when(at: number, now: number): string {
  const [day, today] = [new Date(at), new Date(now)];
  if (day.toDateString() === today.toDateString()) {
    return day.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  }
  const year = day.getFullYear() === today.getFullYear() ? undefined : "numeric";
  return day.toLocaleDateString(undefined, { month: "short", day: "numeric", year });
}
