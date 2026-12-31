// Gmail's keyboard shortcuts, for who has them in their fingers: letters alone,
// and two keys one after the other (g then i). They're Mail's own rather than in
// keymap.json, whose keys are always on and pressed at once. What each key does
// is here, apart from the UI, so it can be tested.

import type { KeyEvent } from "moxonkit";

/** The setting that turns them on. Settings > Mail shows and changes it. */
export const SHORTCUTS_KEY = "mail.gmailKeys";
export const shortcutsOn = (v: unknown): boolean => v === true;

/** What a shortcut does. */
export type Command =
  | "compose"
  | "search"
  | "older"
  | "newer"
  | "open"
  | "close"
  | "archive"
  | "trash"
  | "spam"
  | "star"
  | "reply"
  | "reply-all"
  | "forward"
  | "undo"
  | "read"
  | "unread"
  | "label"
  | "move"
  | "inbox"
  | "starred"
  | "sent"
  | "all"
  | "help";

export interface Shortcut {
  /** The keys, each as `KeyEvent.key` has it: "#" and "I" are with Shift. */
  keys: readonly string[];
  command: Command;
  /** What the list of shortcuts says it does. */
  text: string;
}

const one = (key: string, command: Command, text: string): Shortcut => ({ keys: [key], command, text });

/** Every shortcut, in the order the list shows them. */
export const SHORTCUTS: readonly Shortcut[] = [
  one("c", "compose", "Write a message"),
  one("/", "search", "Search"),
  one("j", "older", "Next conversation down"),
  one("k", "newer", "Next conversation up"),
  one("o", "open", "Open the first conversation"),
  one("u", "close", "Close the conversation"),
  one("r", "reply", "Reply"),
  one("a", "reply-all", "Reply all"),
  one("f", "forward", "Forward"),
  one("e", "archive", "Archive"),
  one("#", "trash", "Move to Trash"),
  one("!", "spam", "Move to Spam"),
  one("s", "star", "Star, or take the star off"),
  one("I", "read", "Mark as read"),
  one("U", "unread", "Mark as unread"),
  one("l", "label", "Label as"),
  one("v", "move", "Move to"),
  one("z", "undo", "Undo"),
  { keys: ["g", "i"], command: "inbox", text: "Go to the Inbox" },
  { keys: ["g", "s"], command: "starred", text: "Go to Starred" },
  { keys: ["g", "t"], command: "sent", text: "Go to Sent" },
  { keys: ["g", "a"], command: "all", text: "Go to All Mail" },
  one("?", "help", "Show these shortcuts"),
];

/** How the list writes a shortcut's keys: "Shift I", "g then i". */
export function keysText(s: Shortcut): string {
  return s.keys.map((k) => (/^[A-Z]$/.test(k) ? `Shift ${k}` : k)).join(" then ");
}

/** How long the second of two keys may take, in ms. */
export const SECOND_KEY = 1500;

/** Follows the keys pressed, and says what each asks for. */
export function shortcutReader(): (e: KeyEvent, now: number) => Command | null {
  let first: { key: string; at: number } | null = null;
  return (e, now) => {
    const before = first && now - first.at <= SECOND_KEY ? first.key : null;
    first = null;
    // With Ctrl, Alt or Command it's some other shortcut.
    if (e.mods.ctrl || e.mods.alt || e.mods.logo) return null;
    const is = (keys: readonly string[]) => SHORTCUTS.find((s) => s.keys.length === keys.length && s.keys.every((k, i) => k === keys[i]));
    if (before !== null) {
      const both = is([before, e.key]);
      if (both) return both.command;
    }
    if (SHORTCUTS.some((s) => s.keys.length > 1 && s.keys[0] === e.key)) {
      first = { key: e.key, at: now };
      return null;
    }
    return is([e.key])?.command ?? null;
  };
}
