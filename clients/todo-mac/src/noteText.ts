// One text of an open note (its title or its body), between the database and the
// field it's typed in. It holds two texts: what the database last had, and what
// the field shows. What's different is what's been typed and not sent yet.

import { changes, charsOf, displayed, firstChange, merge, retyped } from "./merge.ts";
import type { Chars } from "./merge.ts";

/** A selection in a text field: start and end, in UTF-16 units as the DOM counts. */
export type Selected = readonly [number, number];

export interface Shown {
  value: string;
  /** Where the selection goes, when text that synced in moved it. */
  selection: Selected | null;
}

/** A change to send, its position in code points. */
export interface TextEdit {
  base: string;
  at: number;
  delete: number;
  insert: string;
}

export interface NoteText {
  shown(): Shown;
  subscribe(f: () => void): () => void;
  /** The field's text is now `value`. */
  typed(value: string): void;
  /** An input method started or finished composing. The field is left alone in between, and nothing is sent. */
  composing(on: boolean): void;
  /** How to find the field's selection, while it has the focus. */
  watchSelection(f: () => Selected | null): () => void;
  /** The next change to send, or null when the database has everything. */
  unsent(): TextEdit | null;
  /** The database took what `unsent` gave, and its text is now `text`. */
  sent(text: string): void;
  /** The database's text is now `text`: something synced in. */
  arrived(text: string): void;
}

const points = (chars: Chars) => chars.reduce((n, c) => n + [...c].length, 0);

export function noteText(text: string, onUnsent: () => void): NoteText {
  let base = charsOf(text);
  let mine = base;
  let shown: Shown = { value: displayed(mine), selection: null };
  let isComposing = false;
  let waiting: string | null = null;
  let selection: () => Selected | null = () => null;
  const watchers = new Set<() => void>();
  const show = (chars: Chars, selected: Selected | null) => {
    mine = chars;
    shown = { value: displayed(mine), selection: selected };
    for (const f of watchers) f();
  };

  const arrived = (now: string) => {
    if (isComposing) {
      waiting = now;
      return;
    }
    waiting = null;
    const theirs = charsOf(now);
    if (changes(base, theirs).length === 0) return;
    const at = selection();
    const carets = at?.map((units) => [...shown.value.slice(0, units)].length);
    const merged = merge(base, mine, theirs, carets);
    base = theirs;
    const units = (caret: number) => displayed(merged.chars.slice(0, caret)).length;
    show(merged.chars, at ? [units(merged.carets[0]), units(merged.carets[1])] : null);
  };

  return {
    shown: () => shown,
    subscribe: (f) => {
      watchers.add(f);
      return () => void watchers.delete(f);
    },
    typed: (value) => {
      show(retyped(mine, value), null);
      onUnsent();
    },
    composing: (on) => {
      isComposing = on;
      if (on) return;
      if (waiting !== null) arrived(waiting);
      onUnsent();
    },
    watchSelection: (f) => {
      selection = f;
      return () => {
        if (selection === f) selection = () => null;
      };
    },
    unsent: () => {
      const h = isComposing ? null : firstChange(base, mine);
      if (!h) return null;
      return {
        base: base.join(""),
        at: points(base.slice(0, h.at)),
        delete: points(base.slice(h.at, h.at + h.del)),
        insert: h.insert.join(""),
      };
    },
    sent: (now) => {
      base = charsOf(now);
    },
    arrived,
  };
}
