// A game being played: its rules, the cards now, what's selected, and the states
// before (for undo) and after (for redo). Everything the player does is an
// action that `reduce` turns into the next session, so pointer and button
// presses go through one place, and the history is part of the data.

import { type Move, type Rules, type State, apply } from "./game.ts";

/** Picked-up cards: pile `pile` from `index` up. */
export interface Selection {
  readonly pile: number;
  readonly index: number;
}

export interface Session {
  readonly rules: Rules;
  readonly variant: string;
  readonly seed: number;
  readonly state: State;
  readonly past: readonly State[];
  readonly future: readonly State[];
  readonly selected: Selection | null;
  /** Cards that changed pile in the last change, drawn above the rest as they move. */
  readonly moved: readonly string[];
}

export type Action =
  | { readonly type: "card"; readonly id: string }
  | { readonly type: "pile"; readonly pile: number }
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  | { readonly type: "restart" }
  | { readonly type: "new"; readonly seed: number; readonly rules?: Rules; readonly variant?: string };

/** A new session: game `seed` of `rules`' variant `variant` (its first if not given). */
export function start(rules: Rules, seed: number, variant = rules.variants[0]?.name ?? ""): Session {
  return { rules, variant, seed, state: rules.deal(seed, variant), past: [], future: [], selected: null, moved: [] };
}

export function reduce(s: Session, a: Action): Session {
  switch (a.type) {
    case "new": {
      const rules = a.rules ?? s.rules;
      const variant = a.variant ?? (rules === s.rules ? s.variant : rules.variants[0]?.name ?? "");
      return start(rules, a.seed, variant);
    }
    case "restart":
      return change(s, s.rules.deal(s.seed, s.variant));
    case "undo": {
      const before = s.past[s.past.length - 1];
      if (!before) return { ...s, selected: null };
      return { ...s, state: before, past: s.past.slice(0, -1), future: [s.state, ...s.future], selected: null, moved: movedBetween(s.state, before) };
    }
    case "redo": {
      const after = s.future[0];
      if (!after) return { ...s, selected: null };
      return { ...s, state: after, past: [...s.past, s.state], future: s.future.slice(1), selected: null, moved: movedBetween(s.state, after) };
    }
    case "pile":
      return clickPile(s, a.pile);
    case "card": {
      const at = find(s.state, a.id);
      return at ? clickCard(s, at.pile, at.index) : s;
    }
  }
}

/** Where card `id` is. */
export function find(s: State, id: string): Selection | null {
  for (const [pile, p] of s.piles.entries()) {
    const index = p.cards.findIndex((c) => c.card.id === id);
    if (index >= 0) return { pile, index };
  }
  return null;
}

function clickCard(s: Session, pile: number, index: number): Session {
  const { rules, state, selected } = s;
  if (state.piles[pile].kind === "stock") return clickPile(s, pile);
  if (selected) {
    if (selected.pile === pile && selected.index === index) {
      // The selected card again: send it where it best goes.
      const to = bestTarget(rules, state, selected);
      return to === null ? { ...s, selected: null } : play(s, moveTo(selected, to));
    }
    const move = moveTo(selected, pile);
    if (selected.pile !== pile && rules.canDrop(state, move)) return play(s, move);
  }
  return { ...s, selected: rules.canPick(state, pile, index) ? { pile, index } : null };
}

function clickPile(s: Session, pile: number): Session {
  const { rules, state, selected } = s;
  if (state.piles[pile].kind === "stock") {
    const dealt = rules.dealStock(state, s.variant);
    return dealt ? change(s, settleAndPlay(rules, rules.settle(dealt))) : { ...s, selected: null };
  }
  if (selected && selected.pile !== pile) {
    const move = moveTo(selected, pile);
    if (rules.canDrop(state, move)) return play(s, move);
  }
  return { ...s, selected: null };
}

/** Where picked-up cards best go: a foundation, then a pile with cards they go
 * on, then an empty pile, then a free cell; null if nowhere. */
export function bestTarget(rules: Rules, state: State, from: Selection): number | null {
  const fits = (to: number) => to !== from.pile && rules.canDrop(state, moveTo(from, to));
  const order = (kind: string, filled?: boolean) =>
    state.piles.flatMap((p, i) =>
      p.kind === kind && (filled === undefined || (p.cards.length > 0) === filled) && fits(i) ? [i] : [],
    );
  return [...order("foundation"), ...order("tableau", true), ...order("tableau", false), ...order("cell")][0] ?? null;
}

/** The move that takes the selection to pile `to`. */
export function moveTo(sel: Selection, to: number): Move {
  return { from: sel.pile, index: sel.index, to };
}

/** Make move `m` (it's been checked), then any safe moves that follow. */
function play(s: Session, m: Move): Session {
  return change(s, settleAndPlay(s.rules, s.rules.settle(apply(s.state, m), m)));
}

/** `state`, with the rules' safe moves to the foundations made. */
function settleAndPlay(rules: Rules, state: State): State {
  for (let i = 0; i < 200; i++) {
    const m = rules.autoplay(state);
    if (!m) break;
    state = rules.settle(apply(state, m), m);
  }
  return state;
}

/** `s` moved on to `next`, with the old state kept for undo. */
function change(s: Session, next: State): Session {
  return { ...s, state: next, past: [...s.past, s.state], future: [], selected: null, moved: movedBetween(s.state, next) };
}

/** The cards in a different pile in `b` than in `a`. */
export function movedBetween(a: State, b: State): string[] {
  const where = new Map<string, number>();
  a.piles.forEach((p, i) => p.cards.forEach((c) => where.set(c.card.id, i)));
  const out: string[] = [];
  b.piles.forEach((p, i) => p.cards.forEach((c) => where.get(c.card.id) !== i && out.push(c.card.id)));
  return out;
}
