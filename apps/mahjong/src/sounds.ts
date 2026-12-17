// The game's sounds: a bright click of two tiles for a match, and a dull knock
// for two that don't match.

import type { sound } from "@idealos/sdk";
import type { Action, Session } from "./session.ts";

const note = (frequency: number, gain: number, decay: number): sound.Playable => ({
  sound: {
    nodes: [
      { node: "oscillator", type: "triangle", frequency },
      { node: "gain", gain, envelope: { attack: 0.001, decay, sustain: 0, release: 0.01 } },
    ],
    length: decay,
  },
});

export const SOUNDS: Record<"match" | "miss", sound.Playable> = {
  match: {
    melody: {
      voice: [
        { node: "oscillator", type: "triangle", frequency: 440 },
        { node: "gain", gain: 0.35, envelope: { attack: 0.001, decay: 0.12, sustain: 0, release: 0.03 } },
      ],
      notes: [
        { note: "E6", start: 0, length: 0.05 },
        { note: "B6", start: 0.07, length: 0.14 },
      ],
    },
  },
  miss: note(150, 0.5, 0.12),
};

/** Which sound goes with the player's action `a` taking the game from
 * `before` to `after`, if any. */
export function soundOf(before: Session, after: Session, a: Action): "match" | "miss" | null {
  if (a.type !== "tile" && a.type !== "drag" && a.type !== "press") return null;
  if (after.steps.length > before.steps.length) return "match";
  // Two tiles were tried and they don't match, or the second isn't free.
  if (a.type === "drag") return a.to !== null && a.to !== a.spot ? "miss" : null;
  const spot = a.type === "tile" ? a.spot : before.cursor;
  return before.selected !== null && spot !== null && spot !== before.selected ? "miss" : null;
}
