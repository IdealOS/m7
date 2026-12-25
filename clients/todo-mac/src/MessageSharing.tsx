import { X } from "lucide-react";
import { useState } from "react";
import type { ReactNode } from "react";
import { Button, Input, SearchField, Switch } from "react-aria-components";
import type { Conversation, MessageSharing as Status } from "./backend.ts";
import { conversationNote, conversationTitle, matching, sharingLine } from "./messageSharing.ts";
import type { MessageSharingState } from "./messageSharing.ts";
import { DeviceChoice } from "./DeviceChoice.tsx";

interface Props {
  sharing: MessageSharingState;
  status: Status;
  now: number;
  /** Opens the form for joining the vault. */
  onJoin(): void;
  /** What goes along the bottom. */
  children: ReactNode;
}

/** Choosing the conversations in the Mac's Messages to read on a device. */
export function MessageSharing({ sharing, status, now, onJoin, children }: Props) {
  const [query, setQuery] = useState("");
  const { on, all, over, access, contacts, conversations, device, replies, sending, found, stage, holding, why } =
    status;
  const line = sharingLine(status);
  const listed = matching(conversations, query);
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
        <Switch className="switch" isSelected={on} onChange={(on) => void sharing.set({ on })}>
          <span className="track" aria-hidden />
          Share messages from this Mac
        </Switch>
        {sharing.error && (
          <p className="error" role="alert">
            {sharing.error}
          </p>
        )}
        {holding.length > 0 && (
          <p>
            {holding.join(" and ")} may still have messages you shared before. They're removed as soon as{" "}
            {holding.length === 1 ? "it's" : "they're"} on this network.
          </p>
        )}
        {on && (
          <div className="control-state" role="status">
            <strong>{line.title}</strong>
            {line.text && <p>{line.text}</p>}
            {why && <p className="muted">{why}</p>}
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
            {access === "allowed" && stage === "join" && (
              <Button className="primary-button" onPress={onJoin}>
                Join your vault…
              </Button>
            )}
          </div>
        )}
        {on && access === "allowed" && (
          <DeviceChoice device={device} found={found} onChoose={(device) => void sharing.set({ device })} />
        )}
        {on && access === "allowed" && device && (
          <section className="replies" aria-label="Replies">
            <Switch className="switch" isSelected={replies} onChange={(replies) => void sharing.set({ replies })}>
              <span className="track" aria-hidden />
              Allow replies
            </Switch>
            <p className="muted">Apps on {device.name} with access to your messages can then text people as you.</p>
            {replies && (sending === "refused" || sending === "unasked") && (
              <>
                <p role="alert">
                  {sending === "refused"
                    ? "macOS doesn't let this app send with Messages. In System Settings, under Privacy & Security, then Automation, switch on Messages for Ideal OS Companion."
                    : "macOS must also allow this app to send with Messages."}
                </p>
                <Button className="primary-button" onPress={() => void sharing.askToSend()}>
                  {sending === "refused" ? "Open System Settings…" : "Allow in macOS…"}
                </Button>
              </>
            )}
          </section>
        )}
        {on && access === "allowed" && (
          <section className="conversations" aria-label="Conversations">
            <h2>Conversations to share</h2>
            <Switch className="switch" isSelected={all} onChange={(all) => void sharing.set({ all })}>
              <span className="track" aria-hidden />
              Share all conversations
            </Switch>
            <p className="muted">Those with messages in the last 30 days, and new ones as they come.</p>
            {over && <p className="muted">Only {count} can be shared at a time, so it's the newest ones.</p>}
            <p className="muted">{count === 0 ? "None yet" : `${count} shared`}</p>
            {contacts === "unasked" && (
              <div className="contacts">
                <p className="muted">
                  To show names and photos instead of numbers, macOS asks if this app may read your contacts. Only those
                  of the people in conversations you share are sent.
                </p>
                <Button className="link-button" onPress={() => void sharing.askForNames()}>
                  Show names from Contacts…
                </Button>
              </div>
            )}
            {contacts === "refused" && (
              <p className="muted">
                People go by their numbers. For names, allow Contacts in System Settings, under Privacy &amp; Security.
              </p>
            )}
            <SearchField className="notes-search" aria-label="Search conversations" value={query} onChange={setQuery}>
              <Input placeholder="Search" />
              <Button className="icon-button" aria-label="Clear search">
                <X size={14} aria-hidden />
              </Button>
            </SearchField>
            <ul>
              {listed.map((c) => (
                <li key={c.id}>
                  <Row
                    conversation={c}
                    now={now}
                    waits={all && !c.shared && !c.except}
                    onShare={(yes) => void sharing.set(yes ? { share: [c.id] } : { unshare: [c.id] })}
                  />
                </li>
              ))}
            </ul>
            {listed.length === 0 && (
              <p className="muted">{query ? "None match." : "There are no conversations yet."}</p>
            )}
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
  /** All are shared, but there's nothing recent in this one, or no room for it. */
  waits: boolean;
  onShare(yes: boolean): void;
}

function Row({ conversation: c, now, waits, onShare }: RowProps) {
  return (
    <Switch className="switch conversation" isSelected={c.shared} isDisabled={waits} onChange={onShare}>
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
