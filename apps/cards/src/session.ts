// A game being played: its rules, the cards now, what's selected, and the states
// before (for undo) and after (for redo). Everything the player does is an
// action that `reduce` turns into the next session, so pointer and button
// presses go through one place, and the history is part of the data. Keys move
// a cursor and press where it is, which does what clicking there does.
//
// Each change also records the step that made it, so a game can be saved as its
// seed and steps, and rebuilt, undo history and all, by replaying them (`resume`).

import { clamp, type Direction, home, move } from "./cursor.ts";
import { type Move, type Rules, type State, apply } from "./game.ts";

/** What made a change, to replay it: a move (from, index, to), a stock deal, or
 * a restart. The safe moves that follow a move aren't steps: replaying the move
 * makes them again. */
export type Step = readonly [number, number, number] | "stock" | "restart";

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
  /** The step that made each state after the first: one per `past` state. */
  readonly steps: readonly Step[];
  /** The steps undone, to redo: one per `future` state. */
  readonly undone: readonly Step[];
  /** Whether a move has been made in this game (it counts as played), and
   * whether it has been won (even if since undone). */
  readonly played: boolean;
  readonly won: boolean;
  readonly selected: Selection | null;
  /** The keyboard's cursor, shown once a key is used and hidden by a click. */
  readonly cursor: Selection | null;
  /** Cards that changed pile in the last change, drawn above the rest as they move. */
  readonly moved: readonly string[];
  /** The states the last change passed through on its way to `state`: after the
   * player's move, then after each safe move but the last, so they can be shown
   * one card at a time. Empty when it went straight there. */
  readonly between: readonly State[];
}

export type Action =
  | { readonly type: "card"; readonly id: string }
  | { readonly type: "pile"; readonly pile: number }
  /** Card `id` and the cards on it dragged to pile `to` (null: let go elsewhere). */
  | { readonly type: "drag"; readonly id: string; readonly to: number | null }
  | { readonly type: "cursor"; readonly dir: Direction }
  /** Space or Enter: what clicking the cursor's card (or empty pile) does. */
  | { readonly type: "press" }
  /** Deal from the stock, wherever the cursor is. */
  | { readonly type: "deal" }
  /** Put the picked-up cards back. */
  | { readonly type: "deselect" }
  | { readonly type: "undo" }
  | { readonly type: "redo" }
  | { readonly type: "restart" }
  | { readonly type: "new"; readonly seed: number; readonly rules?: Rules; readonly variant?: string };

/** A new session: game `seed` of `rules`' variant `variant` (its first if not given). */
export function start(rules: Rules, seed: number, variant = rules.variants[0]?.name ?? ""): Session {
  const state = rules.deal(seed, variant);
  return { rules, variant, seed, state, past: [], future: [], steps: [], undone: [], played: false, won: false, selected: null, cursor: null, moved: [], between: [] };
}

/** Game `seed` of `rules`' variant `variant`, rebuilt by making `steps`, then
 * making and undoing `undone`, so undo and redo work as they did. Steps that no
 * longer apply (a saved game from other rules) end the replay there. */
export function resume(rules: Rules, seed: number, variant: string, steps: readonly Step[], undone: readonly Step[] = []): Session {
  let s = start(rules, seed, variant);
  for (const step of steps) {
    const next = replay(s, step);
    if (!next) return s;
    s = next;
  }
  let redoable = 0;
  for (const step of undone) {
    const next = replay(s, step);
    if (!next) break;
    s = next;
    redoable++;
  }
  for (let i = 0; i < redoable; i++) s = reduce(s, { type: "undo" });
  return { ...s, moved: [], between: [] };
}

/** `s` with `step` made, or null if it can't be. */
function replay(s: Session, step: Step): Session | null {
  if (step === "restart") return reduce(s, { type: "restart" });
  if (step === "stock") {
    const dealt = s.rules.dealStock(s.state, s.variant);
    return dealt ? change(s, settleAndPlay(s.rules, s.rules.settle(dealt)), "stock") : null;
  }
  const move = { from: step[0], index: step[1], to: step[2] };
  const { piles } = s.state;
  if (!piles[move.from] || !piles[move.to] || !s.rules.canPick(s.state, move.from, move.index) || !s.rules.canDrop(s.state, move)) return null;
  return play(s, move);
}

export function reduce(s: Session, a: Action): Session {
  const next = act(s, a);
  // A click or a drag hides the cursor; anything else keeps it on its pile.
  if (a.type === "card" || a.type === "pile" || a.type === "drag") return next.cursor ? { ...next, cursor: null } : next;
  return next.cursor ? { ...next, cursor: clamp(next.state, next.cursor) } : next;
}

function act(s: Session, a: Action): Session {
  switch (a.type) {
    case "new": {
      const rules = a.rules ?? s.rules;
      const variant = a.variant ?? (rules === s.rules ? s.variant : rules.variants[0]?.name ?? "");
      const next = start(rules, a.seed, variant);
      return s.cursor ? { ...next, cursor: home(next.state, null) } : next;
    }
    case "cursor": {
      // The first key shows the cursor where it starts; the next ones move it.
      const cursor = s.cursor ? move(s.state, s.rules.places(s.variant), s.cursor, a.dir) : home(s.state, s.selected);
      return { ...s, cursor };
    }
    case "press": {
      if (!s.cursor) return { ...s, cursor: home(s.state, s.selected) };
      const { pile, index } = s.cursor;
      return s.state.piles[pile].cards[index] ? clickCard(s, pile, index) : clickPile(s, pile);
    }
    case "deal": {
      const stock = s.state.piles.findIndex((p) => p.kind === "stock");
      return stock < 0 ? s : clickPile(s, stock);
    }
    case "deselect":
      return { ...s, selected: null };
    case "drag": {
      // The move clicking the card, then the pile, makes; else nothing moves.
      const at = find(s.state, a.id);
      if (!at || a.to === null || !s.state.piles[a.to]) return { ...s, selected: null };
      const move = moveTo(at, a.to);
      const ok = at.pile !== a.to && s.rules.canPick(s.state, at.pile, at.index) && s.rules.canDrop(s.state, move);
      return ok ? play(s, move) : { ...s, selected: null };
    }
    case "restart":
      return change(s, [s.rules.deal(s.seed, s.variant)], "restart");
    case "undo": {
      const before = s.past[s.past.length - 1];
      const step = s.steps[s.steps.length - 1];
      if (!before || step === undefined) return { ...s, selected: null };
      return {
        ...s,
        state: before,
        past: s.past.slice(0, -1),
        future: [s.state, ...s.future],
        steps: s.steps.slice(0, -1),
        undone: [step, ...s.undone],
        selected: null,
        moved: movedBetween(s.state, before),
        between: [],
      };
    }
    case "redo": {
      const after = s.future[0];
      const step = s.undone[0];
      if (!after || step === undefined) return { ...s, selected: null };
      return {
        ...s,
        state: after,
        past: [...s.past, s.state],
        future: s.future.slice(1),
        steps: [...s.steps, step],
        undone: s.undone.slice(1),
        won: s.won || s.rules.won(after),
        selected: null,
        moved: movedBetween(s.state, after),
        between: [],
      };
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
    return dealt ? change(s, settleAndPlay(rules, rules.settle(dealt)), "stock") : { ...s, selected: null };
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
  return change(s, settleAndPlay(s.rules, s.rules.settle(apply(s.state, m), m)), [m.from, m.index, m.to]);
}

/** `state`, then the states after each of the rules' safe moves to the
 * foundations, one at a time: the last is where they end. */
function settleAndPlay(rules: Rules, state: State): State[] {
  const out = [state];
  for (let i = 0; i < 200; i++) {
    const m = rules.autoplay(state);
    if (!m) break;
    state = rules.settle(apply(state, m), m);
    out.push(state);
  }
  return out;
}

/** `s` moved on by `step` to `states`' last, passing through the others, with
 * the old state kept for undo. */
function change(s: Session, states: readonly State[], step: Step): Session {
  const next = states[states.length - 1];
  return {
    ...s,
    state: next,
    past: [...s.past, s.state],
    future: [],
    steps: [...s.steps, step],
    undone: [],
    played: s.played || next.moves > 0,
    won: s.won || s.rules.won(next),
    selected: null,
    moved: movedBetween(s.state, next),
    between: states.slice(0, -1),
  };
}

/** The cards in a different pile in `b` than in `a`. */
export function movedBetween(a: State, b: State): string[] {
  const where = new Map<string, number>();
  a.piles.forEach((p, i) => p.cards.forEach((c) => where.set(c.card.id, i)));
  const out: string[] = [];
  b.piles.forEach((p, i) => p.cards.forEach((c) => where.get(c.card.id) !== i && out.push(c.card.id)));
  return out;
}
