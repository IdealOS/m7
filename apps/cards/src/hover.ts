// The card under the pointer: which cards light up for it, and where their
// outline goes. Only cards a click would do something with light up, so it says
// what can be moved, and what would come with it.

import type { Box, Table } from "./layout.ts";
import { find, moveTo, type Selection, type Session } from "./session.ts";

/** The card the pointer is on, and the pile it was in when the pointer came
 * onto it: a card that has since gone to another pile isn't under it any more. */
export interface Hovered {
  readonly id: string;
  readonly pile: number;
}

/** The cards that light up with the pointer on `hovered`, from their lowest:
 * where picked-up cards would go, or a card that can be picked up (with those on
 * it), or the stock's top while it deals. Null if a click there would do nothing,
 * or they're picked up already, which has a look of its own. */
export function lit(s: Session, hovered: Hovered | null): Selection | null {
  if (!hovered) return null;
  const at = find(s.state, hovered.id);
  if (!at || at.pile !== hovered.pile) return null;
  const { rules, state, selected } = s;
  const { pile } = at;
  const top = { pile, index: state.piles[pile].cards.length - 1 };
  if (state.piles[pile].kind === "stock") return rules.dealStock(state, s.variant) ? top : null;
  if (selected?.pile === pile && selected.index === at.index) return null;
  if (selected && selected.pile !== pile && rules.canDrop(state, moveTo(selected, pile))) return top;
  return rules.canPick(state, pile, at.index) ? at : null;
}

/** The box `out` pixels outside the cards of `at.pile` from `at.index` up, on the
 * table as laid out; null if they aren't there. */
export function boxOf(table: Table, at: Selection, out: number): Box | null {
  const cards = table.cards.filter((c) => c.pile === at.pile && c.index >= at.index);
  const from = cards.find((c) => c.index === at.index);
  if (!from) return null;
  const right = Math.max(...cards.map((c) => c.x)) + table.w;
  const bottom = Math.max(...cards.map((c) => c.y)) + table.h;
  return { x: from.x - out, y: from.y - out, w: right - from.x + 2 * out, h: bottom - from.y + 2 * out };
}
