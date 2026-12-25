// Sharing the Mac's messages with a device: how it stands, in words.

import { useCallback, useEffect, useRef, useState } from "react";
import type { Backend, Conversation, MessageChange, MessageSharing, Person } from "./backend.ts";
import { errorText } from "./hooks.ts";

export interface MessageSharingState {
  /** Null until it's known, and where there are no messages to share. */
  status: MessageSharing | null;
  error: string | null;
  set(change: MessageChange): Promise<void>;
  /** Show where macOS lets this app read them. */
  ask(): Promise<void>;
  /** Have macOS ask whether this app may send with Messages, or show where to allow it. */
  askToSend(): Promise<void>;
  /** Have macOS ask for the names in the user's contacts. */
  askForNames(): Promise<void>;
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
    const stop = backend.onMessageSharing(() => void look());
    return () => {
      clearInterval(timer);
      stop();
    };
  }, [backend, look, showing]);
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
    askToSend: () => act(() => backend.askToSend()),
    askForNames: () =>
      act(async () => {
        await backend.askForNames();
        await look();
      }),
  };
}

const called = ({ address, name }: Person) => name ?? address;

/** What to call a conversation. */
export function conversationTitle({ id, name, group, people }: Conversation): string {
  if (name) return name;
  if (!group) return people[0] ? called(people[0]) : id;
  if (people.length === 0) return "Group";
  const more = people.length - 3;
  return people.slice(0, 3).map(called).join(", ") + (more > 0 ? ` and ${more} more` : "");
}

/** What else there is to know it by. */
export function conversationNote({ name, group, people, service }: Conversation): string {
  if (!group) return people[0]?.name ? `${people[0].address} · ${service}` : service;
  return name && people.length > 0 ? `Group: ${people.map(called).join(", ")}` : `Group of ${people.length + 1}`;
}

/** Those with `query` in their title or among their people, spaces and signs in numbers aside. */
export function matching(all: Conversation[], query: string): Conversation[] {
  const plain = (s: string) => s.toLowerCase().replace(/[\s()-]/g, "");
  const q = plain(query);
  const words = (c: Conversation) => [conversationTitle(c), ...c.people.flatMap((p) => [p.address, p.name ?? ""])];
  return all.filter((c) => words(c).some((s) => plain(s).includes(q)));
}

/** Why there are no conversations to show, and what to do about it. */
function accessLine(access: MessageSharing["access"]): { title: string; text: string } | null {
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

/** How passing them on stands, and what to do about it if anything. */
export function sharingLine(status: MessageSharing): { title: string; text: string } {
  const { access, device, conversations, progress } = status;
  const refused = accessLine(access);
  if (refused) return refused;
  const name = device?.name ?? "the device";
  const count = conversations.filter((c) => c.shared).length;
  switch (status.stage) {
    case "off":
    case "unread":
      return { title: "Starting…", text: "" };
    case "join":
      return {
        title: "This Mac hasn't joined your vault",
        text: "Devices only let in computers of the same vault, so join it first.",
      };
    case "looking":
      return {
        title: device ? `Looking for ${name}…` : "Looking for devices…",
        text: "On the device, turn on Messages from your Mac in Settings. It must be on the same network as this Mac.",
      };
    case "choose":
      return { title: "Choose a device", text: "Pick the one to read them on below." };
    case "connecting":
      return { title: `Connecting to ${name}…`, text: "" };
    case "waiting":
      return {
        title: `Allow this Mac on ${name}`,
        text: `On ${name}, open Settings and allow messages from this Mac. That's needed only once.`,
      };
    case "passing":
      return {
        title: `Sending messages to ${name}…`,
        text: progress.of > 50 ? `${progress.sent.toLocaleString()} of ${progress.of.toLocaleString()} sent` : "",
      };
    case "ready":
      return count === 0
        ? { title: `Connected to ${name}`, text: "Choose conversations below to read them there." }
        : { title: "Up to date", text: `The last 30 days of what you share are on ${name}.` };
    case "changed":
      return {
        title: `${name} isn't the device it was`,
        text: `Something calling itself ${name} has a different key. That's expected if you've set the device up again: then choose it again below. If you haven't, don't.`,
      };
    case "refused":
      return { title: `${name} didn't let this Mac in`, text: "It's not in the same vault as this Mac." };
    case "old":
      return { title: `${name} can't show messages yet`, text: "Update Ideal OS on it first." };
  }
}
