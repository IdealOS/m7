// Emoji typed by name in a note: a colon and a letter list those whose names match,
// and a whole name and a colon (`:tada:`) becomes its emoji. The same as in the
// device's text areas (crates/compositor/src/emoji.rs), whose test writes emoji.json.

import { acceptCompletion, autocompletion, completionStatus } from "@codemirror/autocomplete";
import type { CompletionContext, CompletionResult } from "@codemirror/autocomplete";
import type { Extension } from "@codemirror/state";
import { EditorView, keymap } from "@codemirror/view";
import names from "./emoji.json";

/** How many are listed. */
const LISTED = 8;
/** A name being typed: its colon isn't in or after a word (`10:30`, `std::fs`). */
const TYPED = /(?<![\p{L}\p{N}:/]):((?:[a-z]|\+)[\w+-]{0,39})$/iu;
const EMOJI = names as [string, string][];

/** The emoji whose names match `name`, each with the name that does: those that start
 * with it, then those with a word that does, then any with it. */
export function emojiMatching(name: string, most = LISTED): [string, string][] {
  const rank = (n: string) => {
    if (n === name) return 0;
    if (n.startsWith(name)) return 1;
    if (n.split(/[_-]/).some((w) => w.startsWith(name))) return 2;
    return n.includes(name) ? 3 : null;
  };
  const found: [string, string][][] = [[], [], [], []];
  for (const entry of EMOJI) {
    const r = rank(entry[0]);
    if (r !== null) found[r].push(entry);
  }
  const once = new Map<string, string>();
  for (const [n, emoji] of found.flat()) {
    if (once.size === most) break;
    if (!once.has(emoji)) once.set(emoji, n);
  }
  return [...once].map(([emoji, n]) => [n, emoji]);
}

function complete(context: CompletionContext): CompletionResult | null {
  const typed = context.matchBefore(TYPED);
  if (!typed) return null;
  return {
    from: typed.from,
    // Matched and in order already.
    filter: false,
    options: emojiMatching(typed.text.slice(1).toLowerCase()).map(([name, emoji]) => ({
      label: `:${name}:`,
      displayLabel: `${emoji}  ${name}`,
      apply: emoji,
    })),
  };
}

const closing = EditorView.inputHandler.of((view, from, to, text) => {
  if (text !== ":" || from !== to || view.composing) return false;
  const line = view.state.doc.lineAt(from);
  const name = TYPED.exec(line.text.slice(0, from - line.from))?.[1].toLowerCase();
  const emoji = EMOJI.find((e) => e[0] === name)?.[1];
  if (!name || !emoji) return false;
  const start = from - name.length - 1;
  view.dispatch({
    changes: { from: start, to, insert: emoji },
    selection: { anchor: start + emoji.length },
    userEvent: "input.complete",
    scrollIntoView: true,
  });
  return true;
});

export const noteEmoji: Extension = [
  autocompletion({ override: [complete], icons: false, interactionDelay: 0 }),
  closing,
  // With no list, Tab goes on to the next control.
  keymap.of([{ key: "Tab", run: (view) => completionStatus(view.state) !== null && acceptCompletion(view) }]),
];
