// Sharing the Mac's messages with a device: how it stands, in words.

import { useCallback, useEffect, useRef, useState } from "react";
import type { Backend, Conversation, MessageChange, MessageSharing } from "./backend.ts";
import { errorText } from "./hooks.ts";

export interface MessageSharingState {
  /** Null until it's known, and where there are no messages to share. */
  status: MessageSharing | null;
  error: string | null;
  set(change: MessageChange): Promise<void>;
  /** Show where macOS lets this app read them. */
  ask(): Promise<void>;
}

/** How often it looks again while it's showing: for new messages, and for macOS's permission. */
const LOOK_EVERY_MS = 3000;

export function useMessageSharing(backend: Backend, showing: boolean): MessageSharingState {
  const [status, setStatus] = useState<MessageSharing | null>(null);
  const [error, setError] = useState<string | null>(null);
  // Only the answer to the last question counts: one asked before a change is out of date.
  const asked = useRef(0);
  const look = useCallback(async () => {
    const mine = ++asked.current;
    const now = await backend.messageSharing();
    if (mine === asked.current) setStatus(now);
  }, [backend]);
  useEffect(() => {
    void look();
    if (!showing) return;
    const timer = setInterval(() => void look(), LOOK_EVERY_MS);
    return () => clearInterval(timer);
  }, [look, showing]);
  const act = async (f: () => Promise<void>) => {
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(errorText(e));
    }
  };
  return {
    status,
    error,
    set: (change) =>
      act(async () => {
        await backend.setMessageSharing(change);
        await look();
      }),
    ask: () => act(() => backend.askForMessages()),
  };
}

/** What to call a conversation. */
export function conversationTitle({ id, name, group, people }: Conversation): string {
  if (name) return name;
  if (!group) return people[0] ?? id;
  if (people.length === 0) return "Group";
  const more = people.length - 3;
  return people.slice(0, 3).join(", ") + (more > 0 ? ` and ${more} more` : "");
}

/** What else there is to know it by. */
export function conversationNote({ name, group, people, service }: Conversation): string {
  if (!group) return service;
  return name && people.length > 0 ? `Group: ${people.join(", ")}` : `Group of ${people.length + 1}`;
}

/** Those with `query` in their title or among their people, spaces and signs in numbers aside. */
export function matching(all: Conversation[], query: string): Conversation[] {
  const plain = (s: string) => s.toLowerCase().replace(/[\s()-]/g, "");
  const q = plain(query);
  return all.filter((c) => [conversationTitle(c), ...c.people].some((s) => plain(s).includes(q)));
}

/** Why there are no conversations to show, and what to do about it. */
export function accessLine(access: MessageSharing["access"]): { title: string; text: string } | null {
  switch (access) {
    case "unknown":
    case "allowed":
      return null;
    case "denied":
      return {
        title: "macOS needs your permission",
        text: "In System Settings, under Privacy & Security, then Full Disk Access, switch on Ideal OS Companion. If it isn't in the list, add it with +. macOS may then ask to quit this app and open it again.",
      };
    case "missing":
      return {
        title: "There are no messages on this Mac",
        text: "Open Messages and sign in. To have SMS here too, turn on Text Message Forwarding on your iPhone.",
      };
    case "failed":
      return {
        title: "Your messages couldn't be read",
        text: "This version of macOS may keep them in a way this app doesn't know yet.",
      };
  }
}
