// How to play: a game's own text (its Rules and the variant being played), then
// how cards are moved in this app, which is the same for every game.

import type { Rules } from "./game.ts";

/** Playing in this app, with the mouse and with the keys. */
export const CONTROLS: readonly string[] = [
  "Click a card to pick it up, with the cards on it, then click where it goes. Or drag it there.",
  "Click a picked-up card again, or double-click a card, to send it where it best goes: a foundation if it can, else another pile.",
  "Undo and Redo take moves back and make them again. Restart begins the same deal again. New Game lets you choose a game and its variety, and deals it.",
  "Keys: the arrows move the white outline, Space or Enter clicks where it is, D deals from the stock, Escape puts picked-up cards back, Command-Z undoes and Shift-Command-Z redoes.",
];

export interface Guide {
  /** "Klondike, Draw three". */
  readonly title: string;
  /** The game's paragraphs, then the variant's line, if it has variants. */
  readonly paragraphs: readonly string[];
}

/** How to play `rules`, in its variant named `variant`. */
export function guide(rules: Rules, variant: string): Guide {
  const v = rules.variants.find((x) => x.name === variant);
  return {
    title: v ? `${rules.name}, ${v.label}` : rules.name,
    paragraphs: v ? [...rules.howTo, v.howTo] : rules.howTo,
  };
}
